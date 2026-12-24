//! Why checks failed, short enough for a message: of a long log the lines that say it, and the end.
use super::{fetch, one_line, visible, Check, CheckState, Trouble, ANSWER, TIME};
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock, time::Duration};

/// All of it together. A chat takes 12 KB of such text before a message (chat.rs).
pub(super) const REPORT: usize = 10_000;
/// So many failed checks bring their logs. They mostly fail for the same reason.
const LOGS: usize = 4;
/// A log is held only while its lines are picked. One that is longer is cut here, and its page has the rest.
const LOG: usize = 64 * 1024 * 1024;
const LOG_TIME: Duration = Duration::from_secs(90);
const LINE: usize = 400;
/// Lines shown after one that says an error.
const AFTER: usize = 4;
const NOTES: usize = 10;

static STAMP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\u{feff}?\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z ?").unwrap());
/// What tools print where something went wrong.
static CAUSE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(
    r"(?i)(?:^|[^a-z0-9_])(?:error(?:\[\w+\])?:|error [a-z]{2,4}\d+|panicked at|assertion|traceback \(|fatal:|exception:|undefined reference)|assertion(?:error|failed)|^\s*(?:FAIL\b|--- FAIL|E   |npm error|[✖✗●×] )").unwrap());
/// And where they count or name it.
static SAYS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(
    r"(?i)(?:^|[^a-z0-9_])(?:errors?|failed|failures?|fail|fatal|exception|not ok|denied)(?:[^a-z0-9_]|$)").unwrap());
/// Lines that only sound like it: "0 errors", and a test about errors that passed.
static CALM: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(
    r"(?i)(?:^|[^0-9])(?:0|no) (?:failed|failures?|errors?)|(?:^|\s)(?:fail|failed|failures|errors):? 0\b|\.\.\. ok$|^\s*(?:[✔✓√]|ok\b|PASS\b)").unwrap());

/// None when no check failed.
pub(super) async fn report(repo: &str, sha: &str, checks: &[Check]) -> Option<String> {
    let failed: Vec<_> = checks.iter().filter(|c| c.state == CheckState::Failed).collect();
    if failed.is_empty() { return None; }
    let names = failed.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
    let mut out = one_line(&format!("Failed on commit {}: {names}", &sha[..sha.len().min(7)]), 1_000);
    let shown = &failed[..failed.len().min(LOGS)];
    let share = (REPORT - out.len()) / shown.len();
    for check in shown {
        let why = why(repo, check, share.saturating_sub(300)).await;
        out.push_str(&format!("\n\n--- {} ---\n{why}", check.name));
        if let Some(job) = check.job { out.push_str(&format!("\nThe whole log: gh run view --repo {repo} --job {job} --log-failed")); }
    }
    if failed.len() > shown.len() { out.push_str(&format!("\n\n[The logs of {} more are left out.]", failed.len() - shown.len())); }
    Some(out)
}

/// What GitHub knows of one failed check. A log that cannot be read is said, never left out in silence.
async fn why(repo: &str, check: &Check, room: usize) -> String {
    let mut parts = Vec::new();
    if let Some(id) = check.id.filter(|_| check.job.is_some() || check.run) {
        let (run, notes) = (format!("repos/{repo}/check-runs/{id}"), format!("repos/{repo}/check-runs/{id}/annotations?per_page=50"));
        let (run, notes) = tokio::join!(read(&run), read(&notes));
        parts.extend(run.ok().and_then(|run| summary(&run["output"], room / 3)));
        parts.extend(notes.ok().and_then(|notes| annotations(&notes, room / 3)));
    }
    if let Some(job) = check.job {
        let left = room.saturating_sub(parts.iter().map(String::len).sum());
        parts.push(match fetch("GET", &format!("repos/{repo}/actions/jobs/{job}/logs"), None, LOG, LOG_TIME).await {
            Ok(log) => {
                let cut = log.len() > LOG;
                let text = excerpt(&String::from_utf8_lossy(&log), left);
                if cut { format!("{text}\n[The log is longer than the app reads. Its end is on GitHub.]") } else { text }
            }
            Err(Trouble::NotFound) => "Its log is not there any more, or not yet.".into(),
            Err(e) => format!("Its log could not be read. {}", String::from(e)),
        });
    }
    if parts.is_empty() {
        parts.push(match &check.url { Some(url) => format!("GitHub has no log of it. Its page: {url}"), None => "GitHub has no log of it.".into() });
    }
    parts.join("\n")
}

async fn read(path: &str) -> Result<Value, Trouble> {
    fetch("GET", path, None, ANSWER, TIME).await.map(|bytes| serde_json::from_slice(&bytes).unwrap_or_default())
}

fn cut(text: &str, room: usize) -> String {
    if text.len() <= room { return text.to_owned(); }
    format!("{} [cut]", &text[..text.floor_char_boundary(room)])
}

/// What a service other than GitHub Actions says of its own check.
fn summary(output: &Value, room: usize) -> Option<String> {
    let text = ["title", "summary", "text"].iter().filter_map(|part| output[part].as_str()).map(|t| visible(t).trim().to_owned())
        .filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
    (!text.is_empty()).then(|| cut(&text, room))
}

/// The files and lines a check points at. ".github" is what a step's bare "exit code 1" stands on.
fn annotations(notes: &Value, room: usize) -> Option<String> {
    let list: Vec<_> = notes.as_array()?.iter().filter(|n| n["annotation_level"] == "failure" && n["path"] != ".github").take(NOTES).map(|n| {
        let place = n["path"].as_str().unwrap_or_default();
        format!("{}:{}: {}", visible(place), n["start_line"].as_u64().unwrap_or(1), one_line(n["message"].as_str().unwrap_or_default(), LINE))
    }).collect();
    (!list.is_empty()).then(|| cut(&list.join("\n"), room))
}

/// The steps that failed in a log of GitHub Actions: each with its end and with the lines that say an error,
/// first ones first, a cause before a count.
pub(super) fn excerpt(log: &str, room: usize) -> String {
    let lines: Vec<String> = log.lines().map(|line| {
        let line = crate::shell::plain_line(&STAMP.replace(line, ""));
        let line = visible(line.trim_end());
        if line.len() > LINE { format!("{}…", &line[..line.floor_char_boundary(LINE)]) } else { line }
    }).collect();
    // A step starts with "##[group]Run …"; the job's own end is "Post job cleanup.".
    let starts: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.starts_with("##[group]Run ") || *l == "Post job cleanup.").map(|(i, _)| i).collect();
    let mut steps: Vec<(usize, usize)> = Vec::new();
    for (at, _) in lines.iter().enumerate().filter(|(_, l)| l.starts_with("##[error]")) {
        let start = starts.iter().copied().take_while(|s| *s <= at).last().unwrap_or(0);
        match steps.last_mut() {
            Some((from, end)) if *from == start => *end = at,
            _ => steps.push((start, at)),
        }
    }
    // Later steps mostly fail because of the first.
    steps.truncate(3);
    if steps.is_empty() { steps.push((0, lines.len().saturating_sub(1))); }
    if lines.is_empty() { return "Its log is empty.".into(); }
    let share = room / steps.len();
    steps.iter().map(|(start, end)| {
        let name = lines[*start].strip_prefix("##[group]Run ").map(|name| format!("Step: {}\n", one_line(name, 160))).unwrap_or_default();
        format!("{name}{}", pick(&lines[*start..=*end], share.saturating_sub(name.len())))
    }).collect::<Vec<_>>().join("\n")
}

fn pick(lines: &[String], room: usize) -> String {
    let worth = |line: &str| !line.trim().is_empty() && !["##[group]Run ", "##[endgroup]", "##[debug]"].iter().any(|mark| line.starts_with(mark));
    let cost = |i: &usize| lines[*i].len() + 1;
    let mut chosen = BTreeSet::new();
    let mut used = 0;
    // The end takes half: there a tool sums up what failed.
    for i in (0..lines.len()).rev().filter(|i| worth(&lines[*i])) {
        if used + cost(&i) > room / 2 { break; }
        used += cost(&i);
        chosen.insert(i);
    }
    for sign in [&CAUSE, &SAYS] {
        'sign: for at in (0..lines.len()).filter(|i| sign.is_match(&lines[*i]) && !CALM.is_match(&lines[*i])) {
            for i in (at..lines.len().min(at + 1 + AFTER)).filter(|i| worth(&lines[*i]) && !CALM.is_match(&lines[*i])) {
                if chosen.contains(&i) { continue; }
                // Room for the notes about what is left out.
                if used + cost(&i) + 40 > room { break 'sign; }
                used += cost(&i);
                chosen.insert(i);
            }
        }
    }
    let mut out = String::new();
    let mut last = None;
    for i in chosen {
        let gap = last.map_or(0, |last| (last + 1..i).filter(|i| worth(&lines[*i])).count());
        if gap > 0 { out.push_str(&format!("[… {gap} lines …]\n")); }
        out.push_str(&lines[i]);
        out.push('\n');
        last = Some(i);
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: &str = "2026-12-23T02:40:16.6538310Z ";

    fn log(lines: &[String]) -> String { lines.iter().map(|l| format!("{STAMP}{l}\r\n")).collect() }

    #[test]
    fn an_excerpt_names_the_step_and_keeps_its_first_error_and_its_end() {
        let mut lines = vec!["##[group]Run npm ci".to_owned(), "added 200 packages, 0 errors".into(), "##[endgroup]".into(),
            "##[group]Run cargo test".into(), "\x1b[36;1mcargo test\x1b[0m".into(), "##[endgroup]".into(),
            "\x1b[31merror[E0432]\x1b[0m: unresolved import `x`".into(), "  --> src/main.rs:3:5".into()];
        lines.extend((0..5_000).map(|i| format!("test number_{i} ... ok")));
        lines.extend(["failures:".into(), "    git::tests::pushes".into(), "test result: FAILED. 4999 passed; 1 failed".into(),
            "##[error]Process completed with exit code 101.".into(), "Post job cleanup.".into(), "error: nothing to clean".into()]);
        let text = excerpt(&log(&lines), 3_000);
        assert!(text.starts_with("Step: cargo test\n"), "{text}");
        for wanted in ["error[E0432]: unresolved import `x`", "--> src/main.rs:3:5", "git::tests::pushes", "1 failed", "exit code 101", " lines …]"] {
            assert!(text.contains(wanted), "{wanted} is missing in {text}");
        }
        for other in ["npm ci", "2026-12-23", "\x1b", "nothing to clean", "endgroup"] { assert!(!text.contains(other), "{other} is in {text}"); }
        assert!(text.len() <= 3_000, "{}", text.len());
    }

    #[test]
    fn a_cause_goes_before_names_that_only_failed_and_before_what_passed() {
        let mut lines = vec!["##[group]Run cargo test".to_owned()];
        lines.extend((0..300).map(|i| format!("test number_{i} ... FAILED")));
        lines.extend(["✔ says why an upload failed (3 ms)", "thread 'number_7' panicked at src/a.rs:9:5:", "assertion `left == right` failed", "  left: 1", " right: 2"].map(str::to_owned));
        lines.extend((0..300).map(|i| format!("    number_{i}")));
        lines.push("##[error]Process completed with exit code 101.".into());
        let text = excerpt(&log(&lines), 1_200);
        assert!(text.contains("panicked at src/a.rs:9:5:\nassertion `left == right` failed\n  left: 1\n right: 2"), "{text}");
        assert!(!text.contains("✔") && text.contains("number_0 ... FAILED"), "{text}");
    }

    #[test]
    fn a_log_without_a_marked_error_gives_its_end_and_never_more_than_asked() {
        let lines: Vec<_> = (0..500).map(|i| format!("line {i} {}", "é".repeat(600))).collect();
        let text = excerpt(&log(&lines), 2_000);
        assert!(text.contains("line 499") && !text.contains("line 100 "), "{text}");
        assert!(text.len() <= 2_000);
        assert_eq!(excerpt("", 100), "Its log is empty.");
        assert!(excerpt(&log(&["##[error]x".into()]), 0).is_empty());
    }

    #[test]
    fn several_failed_steps_share_the_room() {
        let mut lines = Vec::new();
        for step in ["one", "two"] {
            lines.push(format!("##[group]Run {step}"));
            lines.extend((0..200).map(|i| format!("{step} says {i}")));
            lines.push(format!("##[error]{step} is over"));
        }
        let text = excerpt(&log(&lines), 1_000);
        assert!(text.contains("Step: one") && text.contains("one is over") && text.contains("Step: two") && text.contains("two is over"), "{text}");
    }

    #[test]
    fn files_and_lines_a_check_points_at_come_first_without_the_bare_exit_code() {
        let notes = serde_json::json!([
            { "path": ".github", "start_line": 12, "annotation_level": "failure", "message": "Process completed with exit code 1." },
            { "path": "ui/src/a.ts", "start_line": 22, "annotation_level": "failure", "message": "expected\n1 to be 2" },
            { "path": "ui/src/b.ts", "start_line": 2, "annotation_level": "warning", "message": "unused" }]);
        assert_eq!(annotations(&notes, 1_000).as_deref(), Some("ui/src/a.ts:22: expected 1 to be 2"));
        assert_eq!(annotations(&serde_json::json!([]), 1_000), None);
        assert_eq!(summary(&serde_json::json!({ "title": "3 problems", "summary": "Look\u{202e}here", "text": null }), 1_000).as_deref(), Some("3 problems\nLookhere"));
    }
}
