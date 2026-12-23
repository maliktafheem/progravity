//! Render a run's saved transcript as text an editor can read.
//!
//! The input is the run chat's saved messages as JSON (`store::Message`), so this module stays
//! free of the store and can be tested anywhere. Tool events carry the name, arguments,
//! outcome, a one-line summary and a bounded detail (server.rs keeps detail under 8000
//! characters); the reply is the saved text.

use serde_json::Value;

/// Where a rollout's task is, instead of a copy per run.
pub(crate) const TASK_NOTE: &str = "The task for this run is the owner's request in `context/task.md`, the same for every run.";
/// A rollout is written in full and read in parts (`split_parts`); this only bounds the disk.
/// Harness² serves whole trajectories and cuts each observation at 50,000 characters, warning that
/// cuts below about 10,000 make editors see faults that are not there (`spec.obs_trunc`).
pub(crate) const ROLLOUT_LIMIT: usize = 4 * 1024 * 1024;
/// A write's arguments carry the file it wrote, so they get the room an output gets.
const ARGS_LIMIT: usize = 16 * 1024;
/// Above the 32,000 characters `server.rs` keeps per call in a run chat, so it never cuts more.
const DETAIL_LIMIT: usize = 128 * 1024;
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
        if from.contains('\\') {
            text = text.replace(&from.replace('\\', "\\\\"), to);
        }
        let slashed = from.replace('\\', "/");
        if slashed != *from {
            text = text.replace(&slashed, to);
        }
    }
    text
}

fn fence(text: &str) -> String {
    let longest = text.as_bytes().split(|&b| b != b'`').map(|run| run.len()).max().unwrap_or(0);
    let ticks = "`".repeat((longest + 1).max(3));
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

/// The largest part of an oversized diff or rollout, well inside one `read_file` (256 KiB).
pub(crate) const DIFF_PART: usize = 64 * 1024;
/// The most files or sections one index names.
const INDEX_FILES: usize = 400;

/// A diff (`.diff`) or a rollout (`.md`) over `DIFF_PART` as bounded parts plus a small line index
/// (usage study #10). The parts are cut at line ends, at a file's or a turn's first line where
/// one is near, and joined they are the exact file. `name` is the file's name, for the index.
/// `None` when it fits one part.
pub(crate) fn split_parts(name: &str, diff: &[u8]) -> Option<(String, Vec<Vec<u8>>)> {
    if diff.len() <= DIFF_PART {
        return None;
    }
    let (extension, marker, what, list) = if name.ends_with(".md") {
        ("md", &b"## "[..], "the run's full trajectory", "Sections")
    } else {
        ("diff", &b"diff --git "[..], "the exact change", "Files")
    };
    let lines = diff.split_inclusive(|&b| b == b'\n');
    let mut number = 0;
    let mut headers = 0;
    // Each part with the first and last line it holds.
    let mut parts: Vec<(Vec<u8>, usize, usize)> = Vec::new();
    let mut files: Vec<(usize, String)> = Vec::new();
    let mut part: (Vec<u8>, usize, usize) = (Vec::new(), 1, 1);
    for line in lines {
        number += 1;
        let header = line.starts_with(marker);
        headers += usize::from(header);
        if header && files.len() <= INDEX_FILES {
            let text = String::from_utf8_lossy(&line[marker.len()..]);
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
    let file = |n: usize| format!("{n:0width$}.{extension}");
    let part_of = |line: usize| ranges.iter().position(|&(a, b)| a <= line && line <= b).unwrap_or(0) + 1;
    let stem = name.strip_suffix(&format!(".{extension}")).unwrap_or(name);
    let mut index = format!(
        "# Index of `{name}`\n\n`{name}` is {what}, {} bytes in {} lines: too large for one \
read_file, so read it in these parts (each at most {} KiB, cut at line ends except inside one overlong line; joined they \
are the exact file) or search it with grep_search. Read every part you need: the end matters \
as much as the start.\n\n## Parts\n\n",
        diff.len(),
        number,
        DIFF_PART / 1024
    );
    for (i, (a, b)) in ranges.iter().enumerate() {
        index.push_str(&format!("- `{stem}.parts/{}`: lines {a}–{b}\n", file(i + 1)));
    }
    index.push_str(&format!("\n## {list} ({headers})\n\n"));
    for (n, (line, header)) in files.iter().enumerate().take(INDEX_FILES) {
        let end = files.get(n + 1).map_or(number, |(next, _)| next - 1);
        index.push_str(&format!(
            "- lines {line}–{end} (part {}): {header}\n",
            file(part_of(*line)).trim_end_matches(&format!(".{extension}"))
        ));
    }
    if headers > INDEX_FILES {
        index.push_str(&format!(
            "- … {} more: search the parts for `^{}`\n",
            headers - INDEX_FILES,
            String::from_utf8_lossy(marker).trim_end()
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

    /// The structured replies as the app saves them: through the Markdown parser and back.
    #[test]
    fn tagged_replies_survive_the_markdown_parser() {
        let through = |md: &str| answer("", &crate::gemini::blocks::markdown_to_blocks(md));
        let full = "Here it is.\n\n<edits>\ncomponent: AGENTS.md\ncandidates: A, B\n\ncomponent: skills/x_y.md\nverdict: helped\n</edits>\n\n<experience>\ncue: renames\nlesson: read `<file>` first\nevidence: row 1\nconfidence: low, one run\n</experience>";
        let r = crate::harness::reply::reflection(&through(full)).unwrap();
        assert!(r.edits.starts_with("component: AGENTS.md\ncandidates: A, B"), "{}", r.edits);
        assert!(r.edits.ends_with("component: skills/x_y.md\nverdict: helped"), "{}", r.edits);
        assert_eq!(r.experience.unwrap().lesson, "read `<file>` first");
        assert_eq!(crate::harness::reply::notes(&through("<notes>\n- Changed `a.md`.\n\n- And <b.md>.\n</notes>")), "- Changed `a.md`.\n\n- And <b.md>.");
        let choice = crate::harness::reply::choice(&through("<why>\nB is complete.\n</why>\n\n```choice\nB\n```"), &['A', 'B']).unwrap();
        assert_eq!((choice.id, choice.why.as_str()), ('B', "B is complete."));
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
        assert_eq!(fence(&"`".repeat(32_000)).lines().next().unwrap().len(), 32_001);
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
        // A long run is kept whole: 40 calls of 30,000 characters (run chats keep 32,000) and the
        // final reply, well past the old 192 KiB cut, arrive in full, the end included.
        let output = "y".repeat(30_000);
        let calls: Vec<_> = (0..40).map(|_| json!({"name":"exec_command","args":{"cmd":"cargo test"},"detail":output})).collect();
        let long = vec![json!({"role":"gemini","text":"FINAL REPLY","tools":calls})];
        let text = rollout("base", &long, &[]);
        assert!(text.len() > 1_200_000 && text.contains("FINAL REPLY") && !text.contains("[... "));
        let (index, parts) = split_parts("base.md", text.as_bytes()).unwrap();
        assert_eq!(parts.concat(), text.as_bytes(), "the parts join to the exact rollout");
        assert!(parts.iter().all(|p| p.len() <= DIFF_PART));
        assert!(index.contains("the run's full trajectory") && index.contains("base.parts/01.md") && index.contains("## Sections"));
        let many = "## heading\n".repeat(10_000);
        let (index, parts) = split_parts("many.md", many.as_bytes()).unwrap();
        assert!(index.contains("## Sections (10000)") && index.contains("9600 more"));
        assert!(index.contains("lines 400–400"));
        assert_eq!(parts.concat(), many.as_bytes());
        assert!(rollout("dom", &[], &[]).contains("Gemini never answered."));
        assert_eq!(scrub(r"a\\b\\c", &[(r"a\b".into(), "R".into())]), r"R\\c");
        assert_eq!(scrub("a/b/c", &[("a\\b".into(), "R".into())]), "R/c");
    }
}
