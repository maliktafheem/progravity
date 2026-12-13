//! Render a run's saved transcript as text an editor can read.
//!
//! The input is the run chat's saved messages as JSON (`store::Message`), so this module stays
//! free of the store and can be tested anywhere. Tool events carry the name, arguments,
//! outcome, a one-line summary and a bounded detail (server.rs keeps detail under 8000
//! characters); the reply is the saved text.

use serde_json::Value;

/// Where a rollout's task is, instead of a copy per run.
pub(crate) const TASK_NOTE: &str = "The task for this run is the owner's request in `context/task.md`, the same for every run.";
/// Total size of one rendered rollout.
pub(crate) const ROLLOUT_LIMIT: usize = 192 * 1024;
const ARGS_LIMIT: usize = 2 * 1024;
const DETAIL_LIMIT: usize = 6 * 1024;
const REPLY_LIMIT: usize = 48 * 1024;

fn cut(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[... {} more bytes]", &text[..end], text.len() - end)
}

/// Replace each private prefix (for example the run checkout's absolute path) before the text
/// reaches Gemini or disk.
pub(crate) fn scrub(text: &str, private: &[(String, String)]) -> String {
    let mut text = text.to_owned();
    for (from, to) in private.iter().filter(|(from, _)| !from.is_empty()) {
        text = text.replace(from.as_str(), to);
        let slashed = from.replace('\\', "/");
        if slashed != *from {
            text = text.replace(&slashed, to);
        }
    }
    text
}

fn fence(text: &str) -> String {
    let mut ticks = "```".to_owned();
    while text.contains(&ticks) {
        ticks.push('`');
    }
    format!("{ticks}\n{text}\n{ticks}")
}

/// One rollout as markdown: each Gemini turn's tool calls in order and its reply. The task is not
/// repeated: every reader gets one copy in `context/task.md` (usage study #10).
pub(crate) fn rollout(label: &str, messages: &[Value], private: &[(String, String)]) -> String {
    let mut out = format!("# Run `{label}`\n\n{TASK_NOTE}\n");
    let mut turn = 0;
    for message in messages {
        match message["role"].as_str() {
            Some("user") if turn > 0 => {
                out.push_str(&format!(
                    "\n## Follow-up prompt\n\n{}\n",
                    fence(message["text"].as_str().unwrap_or("").trim())
                ));
            }
            Some("gemini") => {
                turn += 1;
                out.push_str(&format!("\n## Gemini turn {turn}\n"));
                let tools = message["tools"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if tools.is_empty() {
                    out.push_str("\nNo tool calls.\n");
                }
                for (i, tool) in tools.iter().enumerate() {
                    let name = tool["name"].as_str().unwrap_or("unknown");
                    let outcome = if tool["ok"] == false { "error" } else { "ok" };
                    let args = cut(&tool["args"].to_string(), ARGS_LIMIT);
                    out.push_str(&format!(
                        "\n{}. `{name}` → {outcome}\n   args: {}\n",
                        i + 1,
                        args.replace('\n', " ")
                    ));
                    if let Some(reason) = tool["denialReason"].as_str() {
                        out.push_str(&format!("   refused: {reason}\n"));
                    }
                    if let Some(summary) = tool["summary"].as_str().filter(|s| !s.is_empty()) {
                        out.push_str(&format!("   summary: {}\n", summary.replace('\n', " ")));
                    }
                    if let Some(detail) = tool["detail"].as_str().filter(|s| !s.is_empty()) {
                        out.push_str(&format!("{}\n", fence(&cut(detail, DETAIL_LIMIT))));
                    }
                }
                if let Some(error) = message["error"].as_str() {
                    out.push_str(&format!("\n### Turn ended with an error\n\n{error}\n"));
                }
                let reply = answer(message["text"].as_str().unwrap_or(""), &message["blocks"]);
                let reply = reply.trim();
                out.push_str("\n### Reply\n\n");
                out.push_str(&if reply.is_empty() {
                    "(empty)".to_owned()
                } else {
                    fence(&cut(reply, REPLY_LIMIT))
                });
                out.push('\n');
            }
            _ => {}
        }
    }
    if turn == 0 {
        out.push_str("\nGemini never answered.\n");
    }
    cut(&scrub(&out, private), ROLLOUT_LIMIT)
}

/// Gemini's saved answer as text. A reply is saved as `blocks` and its `text` stays empty; only
/// plain replies fill `text`. The first live run (2026-12-12) showed every reply as "(empty)".
pub(crate) fn answer(text: &str, blocks: &Value) -> String {
    if text.trim().is_empty() {
        crate::agents::blocks_text(blocks)
    } else {
        text.to_owned()
    }
}

/// The final reply of a run, for the selector.
pub(crate) fn last_reply(messages: &[Value], private: &[(String, String)]) -> String {
    let text = messages
        .iter()
        .rev()
        .find(|m| m["role"] == "gemini")
        .map(|m| answer(m["text"].as_str().unwrap_or(""), &m["blocks"]))
        .unwrap_or_default();
    cut(&scrub(text.trim(), private), REPLY_LIMIT)
}

/// The largest part of an oversized diff, well inside one `read_file` (256 KiB).
pub(crate) const DIFF_PART: usize = 64 * 1024;
/// The most files one diff index names.
const INDEX_FILES: usize = 400;

/// A diff over `DIFF_PART` as bounded parts plus a small line index (usage study #10). The parts
/// are cut at line ends, at a file's first line where one is near, and joined they are the exact
/// diff. `name` is the diff's file name, for the index. `None` when the diff fits one part.
pub(crate) fn diff_parts(name: &str, diff: &[u8]) -> Option<(String, Vec<Vec<u8>>)> {
    if diff.len() <= DIFF_PART {
        return None;
    }
    let lines: Vec<&[u8]> = diff.split_inclusive(|&b| b == b'\n').collect();
    // Each part with the first and last diff line it holds.
    let mut parts: Vec<(Vec<u8>, usize, usize)> = Vec::new();
    let mut files: Vec<(usize, String)> = Vec::new();
    let mut part: (Vec<u8>, usize, usize) = (Vec::new(), 1, 1);
    for (i, line) in lines.iter().enumerate() {
        let number = i + 1;
        let header = line.starts_with(b"diff --git ");
        if header {
            let text = String::from_utf8_lossy(&line[11..]);
            files.push((number, cut(text.trim_end(), 200).replace('\n', " ")));
        }
        let full = part.0.len() + line.len() > DIFF_PART;
        if !part.0.is_empty() && (full || (header && part.0.len() > DIFF_PART * 3 / 4)) {
            parts.push(std::mem::replace(&mut part, (Vec::new(), number, number)));
        }
        part.2 = number;
        let mut rest: &[u8] = line;
        while part.0.len() + rest.len() > DIFF_PART {
            // One line longer than a part: split it, at a UTF-8 boundary where possible.
            let mut at = DIFF_PART - part.0.len();
            while at > 1 && rest.get(at).is_some_and(|b| b & 0xC0 == 0x80) {
                at -= 1;
            }
            part.0.extend_from_slice(&rest[..at]);
            rest = &rest[at..];
            parts.push(std::mem::replace(&mut part, (Vec::new(), number, number)));
        }
        part.0.extend_from_slice(rest);
    }
    if !part.0.is_empty() {
        parts.push(part);
    }
    let ranges: Vec<(usize, usize)> = parts.iter().map(|p| (p.1, p.2)).collect();
    let width = parts.len().to_string().len().max(2);
    let file = |n: usize| format!("{n:0width$}.diff");
    let part_of = |line: usize| ranges.iter().position(|&(a, b)| a <= line && line <= b).unwrap_or(0) + 1;
    let stem = name.strip_suffix(".diff").unwrap_or(name);
    let mut index = format!(
        "# Index of `{name}`\n\n`{name}` is the exact change, {} bytes in {} lines: too large for one \
read_file, so read it in these parts (each at most {} KiB, cut at line ends except inside one overlong line; joined they \
are the exact file) or search it with grep_search. Read every part you need: the end of a change matters \
as much as its start.\n\n## Parts\n\n",
        diff.len(),
        lines.len(),
        DIFF_PART / 1024
    );
    for (i, (a, b)) in ranges.iter().enumerate() {
        index.push_str(&format!("- `{stem}.parts/{}`: lines {a}–{b}\n", file(i + 1)));
    }
    index.push_str(&format!("\n## Files ({})\n\n", files.len()));
    for (n, (line, header)) in files.iter().enumerate().take(INDEX_FILES) {
        let end = files.get(n + 1).map_or(lines.len(), |(next, _)| next - 1);
        index.push_str(&format!(
            "- lines {line}–{end} (part {}): {header}\n",
            file(part_of(*line)).trim_end_matches(".diff")
        ));
    }
    if files.len() > INDEX_FILES {
        index.push_str(&format!(
            "- … {} more files: search the parts for `^diff --git`\n",
            files.len() - INDEX_FILES
        ));
    }
    Some((index, parts.into_iter().map(|p| p.0).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reply_saved_as_blocks_is_read_back_as_text() {
        let blocks = json!([
            {"t":"p","c":[{"s":"<notes>\n"},{"s":"Changed "},{"code":true,"s":"AGENTS.md"}]},
            {"t":"p","c":[{"s":"</notes>"}]}
        ]);
        let messages = vec![
            json!({"role":"user","text":"fix it"}),
            json!({"role":"gemini","text":"","blocks":blocks.clone(),"tools":[]}),
        ];
        let reply = last_reply(&messages, &[]);
        assert_eq!(reply, "<notes>\nChanged `AGENTS.md`\n\n</notes>");
        assert_eq!(crate::harness::reply::notes(&reply), "Changed `AGENTS.md`");
        assert!(rollout("base", &messages, &[]).contains("Changed `AGENTS.md`"));
        assert!(!rollout("base", &messages, &[]).contains("(empty)"));
        assert_eq!(answer("plain", &blocks), "plain", "a plain reply keeps its text");
    }

    #[test]
    fn rollout_keeps_order_outcomes_and_scrubs_private_paths() {
        let messages = vec![
            json!({"role":"user","text":"fix it"}),
            json!({"role":"gemini","text":"Done in C:\\Users\\me\\run\\checkout\\a.rs","tools":[
                {"name":"read_file","args":{"path":"a.rs"},"ok":true,"summary":"read 3 lines","detail":"```\nfn a()\n```"},
                {"name":"exec_command","args":{"cmd":"cargo test"},"ok":false,"summary":"refused","denialReason":"sandbox"}
            ]}),
        ];
        let private = vec![("C:\\Users\\me\\run\\checkout".to_owned(), ".".to_owned())];
        let text = rollout("base", &messages, &private);
        let read = text.find("`read_file` → ok").unwrap();
        let exec = text.find("`exec_command` → error").unwrap();
        assert!(read < exec);
        assert!(text.contains("refused: sandbox"));
        assert!(text.contains("Done in .\\a.rs"));
        assert!(!text.contains("Users"));
        // A detail with a fence inside gets a longer fence.
        assert!(text.contains("````\n```\nfn a()"));
        assert_eq!(last_reply(&messages, &private), "Done in .\\a.rs");
    }

    #[test]
    fn rollout_is_bounded_and_reports_a_missing_answer() {
        let huge = "x".repeat(ROLLOUT_LIMIT * 2);
        let messages = vec![
            json!({"role":"gemini","text":huge,"tools":[{"name":"read_file","args":{},"detail":huge}]}),
        ];
        assert!(rollout("inv", &messages, &[]).len() < ROLLOUT_LIMIT + 64);
        assert!(rollout("dom", &[], &[]).contains("Gemini never answered."));
        assert_eq!(scrub("a/b/c", &[("a\\b".into(), "R".into())]), "R/c");
    }
}
