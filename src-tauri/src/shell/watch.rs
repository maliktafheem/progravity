//! A watch: Gemini asks to hear of the lines a running command prints that hold some text or fit an expression.
//! The command's reader looks at each finished line ([`Watch::read`]), and its monitor takes what was found
//! ([`Watch::due`]). When that reaches Gemini is decided where a command's end is, too (shell.rs, chat/wake.rs).
use super::scrub::{strip_controls, Scrub};
use crate::chat::{interaction::Config, wake::News};
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;

/// Watches of one chat at a time. Each can start a reply there, and four already follow more than one task does.
pub(super) const PER_CHAT: usize = 4;
/// How long a watch lasts when Gemini names no time, and at most. One without an end would go on for a task that
/// is long done; Gemini hears of the end and can set the watch again.
const MINUTES: u64 = 10;
const MAX_MINUTES: u64 = 30;
/// Lines that come within this time make one event: an error is mostly several lines.
const BATCH: Duration = Duration::from_secs(2);
/// What one event shows. Enough to see what happened; the rest is in the command's output.
const LINES: usize = 20;
const LINE: usize = 300;
/// More matching lines within a minute than this end the watch: over three a second are the command's normal
/// output, and Gemini would read a tenth of them at most.
const FLOOD: u32 = 200;
const FLOOD_TIME: Duration = Duration::from_secs(60);
const PATTERN: usize = 200;
/// The start of a line that is looked at. A longer one is data, not a message.
const LINE_BYTES: usize = 16 * 1024;

/// What Gemini asks for with `watch` and `watch_minutes`.
pub(crate) struct Asked {
    shown: String,
    fits: Regex,
    minutes: u64,
}

impl Asked {
    pub(super) fn pattern(&self) -> String {
        self.shown.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(&self.shown).to_owned()
    }
    /// None without a `watch`, or with an empty one, which ends a watch.
    pub(crate) fn of(args: &Value) -> Result<Option<Self>, String> {
        let Some(text) = args["watch"].as_str().map(str::trim).filter(|text| !text.is_empty()) else { return Ok(None) };
        if text.chars().count() > PATTERN || text.contains(['\n', '\r']) {
            return Err(format!("watch must be one line of at most {PATTERN} characters."));
        }
        let expression = text.strip_prefix('/').and_then(|rest| rest.strip_suffix('/').map(|e| (e, false))
            .or_else(|| rest.strip_suffix("/i").map(|e| (e, true))));
        let (pattern, any_case) = match expression {
            Some(("", _)) => return Err("watch needs an expression between the slashes.".into()),
            Some((expression, any_case)) => (expression.to_owned(), any_case),
            None => (regex::escape(text), true),
        };
        let fits = RegexBuilder::new(&pattern).case_insensitive(any_case).size_limit(1 << 20).build().map_err(|e| {
            let why = e.to_string();
            format!("watch is not a valid regular expression: {}. Correct it, or write plain text without the slashes.",
                why.lines().last().unwrap_or_default().trim().trim_start_matches("error: ").trim_end_matches('.'))
        })?;
        Ok(Some(Self {
            shown: if expression.is_some() { text.to_owned() } else { format!("\"{text}\"") }, fits,
            minutes: args["watch_minutes"].as_u64().unwrap_or(MINUTES).clamp(1, MAX_MINUTES),
        }))
    }

    pub(super) fn note(&self, server: bool) -> String {
        if server { format!("for {} for {} min", self.shown, self.minutes) }
        else { format!("for {} until the command ends", self.shown) }
    }
}

/// Matching lines, with where each ends in the command's output.
#[derive(Clone, Default)]
struct Found {
    lines: Vec<(u64, String)>,
    more: u64,
    upto: u64,
}

impl Found {
    fn add(&mut self, end: u64, line: String) {
        if self.lines.len() < LINES { self.lines.push((end, line)); } else { self.more += 1; }
        self.upto = end;
    }

    fn join(&mut self, later: Self) {
        for (end, line) in later.lines { self.add(end, line); }
        self.more += later.more;
        self.upto = self.upto.max(later.upto);
    }

    fn count(&self) -> u64 { self.lines.len() as u64 + self.more }

    /// Gemini read the output up to `seen`.
    fn read_to(&mut self, seen: u64) {
        self.lines.retain(|(end, _)| *end > seen);
        if self.upto <= seen { self.more = 0; }
    }

    fn text(&self) -> String {
        let mut text = self.lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        if self.more > 0 { text.push_str(&format!("\n({} more {})", self.more, if self.more == 1 { "line" } else { "lines" })); }
        text
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Over { Time, Flood }

/// What a watch has to tell. Several that wait are one ([`Told::join`]).
#[derive(Clone)]
pub(super) struct Told {
    shown: String,
    minutes: u64,
    found: Found,
    /// Every line that matched so far.
    matched: u64,
    over: Option<Over>,
}

impl Told {
    pub(super) fn is_over(&self) -> bool { self.over.is_some() }

    pub(super) fn empty_expiry(&self) -> bool { matches!(self.over, Some(Over::Time)) && self.found.count() == 0 }

    pub(super) fn join(&mut self, later: Self) {
        self.found.join(later.found);
        self.matched = later.matched;
        self.over = later.over.or(self.over);
    }

    /// Returns whether anything is left to tell.
    pub(super) fn read_to(&mut self, seen: u64) -> bool {
        self.found.read_to(seen);
        self.is_over() || self.found.count() > 0
    }

    /// "No line matched "error"." or "3 lines matched "error"."
    pub(super) fn sum(&self) -> String {
        format!("{} matched {}.", if self.matched == 0 { "No line".into() } else { lines(self.matched) }, self.shown)
    }

    pub(super) fn lines(&self) -> String { self.found.text() }

    /// What Gemini reads.
    pub(super) fn text(&self, id: u32, what: &str) -> String {
        let found = if self.found.count() > 0 { format!("\n{}", self.found.text()) } else { String::new() };
        let shown = &self.shown;
        match self.over {
            None => format!("Command {id} ({what}) printed {} that match{} {shown}:{found}\nIt goes on and stays watched. Its other output is there with write_stdin.",
                lines(self.found.count()), if self.found.count() == 1 { "es" } else { "" }),
            Some(over) => {
                let (why, next) = match over {
                    Over::Time => (format!("after its {} min", self.minutes), "Set the watch again with write_stdin only if the task still needs it."),
                    Over::Flood => (format!("because more than {FLOOD} lines matched within a minute"), "Watch for something narrower if the task still needs it."),
                };
                format!("The watch of command {id} ({what}) ended {why}. {} The command goes on. {next}{found}", self.sum())
            }
        }
    }

    /// What the thread shows.
    pub(super) fn news(&self, what: &str) -> News {
        let text = match self.over {
            None => format!("{what}: {} matched {}.", lines(self.found.count()), self.shown),
            Some(Over::Time) => format!("The watch of {what} ended after {} min. {}", self.minutes, self.sum()),
            Some(Over::Flood) => format!("The watch of {what} ended because more than {FLOOD} lines matched {} within a minute.", self.shown),
        };
        News { text, output: self.found.text(), ask: String::new(), ..Default::default() }
    }
}

fn lines(count: u64) -> String { if count == 1 { "1 line".into() } else { format!("{count} lines") } }

pub(super) struct Watch {
    asked: Asked,
    scrub: Scrub,
    /// The reply that set it, and how that one went once it has ended.
    pub(super) turn: Option<u64>,
    pub(super) reply: Option<Config>,
    since: Instant,
    /// When it ends, as a clock shows it.
    pub(super) until: u64,
    rest: Vec<u8>,
    private_key: bool,
    found: Found,
    /// When the first line of `found` came.
    first: Option<Instant>,
    matched: u64,
    minute: (Instant, u32),
    flooded: bool,
}

impl Watch {
    pub(super) fn new(asked: Asked, scrub: Scrub, turn: Option<u64>) -> Self {
        let now = Instant::now();
        let until = crate::store::now() + asked.minutes * 60_000;
        Self { asked, scrub, turn, reply: None, since: now, until, rest: Vec::new(), private_key: false,
            found: Found::default(), first: None, matched: 0, minute: (now, 0), flooded: false }
    }

    pub(super) fn shown(&self) -> &str { &self.asked.shown }

    pub(super) fn resume(&mut self, gap: Duration) {
        self.since += gap;
        self.until += gap.as_millis() as u64;
    }

    /// New output, which ends at `total` of the whole.
    pub(super) fn read(&mut self, bytes: &[u8], total: u64, now: Instant) {
        let mut end = total - bytes.len() as u64;
        for piece in bytes.split_inclusive(|&b| b == b'\n') {
            end += piece.len() as u64;
            let room = LINE_BYTES.saturating_sub(self.rest.len());
            self.rest.extend_from_slice(&piece[..piece.len().min(room)]);
            if piece.ends_with(b"\n") { self.line(end, now); }
        }
    }

    fn line(&mut self, end: u64, now: Instant) {
        let rest = std::mem::take(&mut self.rest);
        if self.flooded { return; }
        let line = strip_controls(&String::from_utf8_lossy(&rest));
        // A line that a program draws over itself counts as it stands in the end.
        let line = line.trim_end().rsplit('\r').next().unwrap_or_default();
        let fits = |line: &str| self.asked.fits.is_match(line);
        if !fits(line) && !self.private_key && !line.contains("-----") { return; }
        // Gemini hears only of what it may read, so it also cannot search for what is hidden from it.
        let shown = self.scrub.record_line(line, &mut self.private_key);
        if !fits(&shown) { return; }
        let shown = match shown.char_indices().nth(LINE) { Some((cut, _)) => format!("{}…", &shown[..cut]), None => shown };
        if now >= self.minute.0 + FLOOD_TIME { self.minute = (now, 0); }
        self.minute.1 += 1;
        self.flooded = self.minute.1 > FLOOD;
        self.matched += 1;
        self.found.add(end, shown);
        self.first.get_or_insert(now);
    }

    /// Gemini read the output up to `seen`, so those lines are no news.
    pub(super) fn read_to(&mut self, seen: u64) {
        self.found.read_to(seen);
        if self.found.count() == 0 { self.first = None; }
    }

    /// What is to be told now. The watch is over when that says so.
    pub(super) fn due(&mut self, now: Instant, server: bool) -> Option<Told> {
        let over = if self.flooded { Some(Over::Flood) } else { (server && now >= self.since + Duration::from_secs(self.asked.minutes * 60)).then_some(Over::Time) };
        (over.is_some() || self.first.is_some_and(|at| now >= at + BATCH)).then(|| self.tell(over))
    }

    /// The command ended: what was found since the last time, its last line included.
    pub(super) fn end(&mut self, total: u64) -> Told {
        if !self.rest.is_empty() { self.line(total, Instant::now()); }
        self.tell(None)
    }

    fn tell(&mut self, over: Option<Over>) -> Told {
        self.first = None;
        Told { shown: self.asked.shown.clone(), minutes: self.asked.minutes, found: std::mem::take(&mut self.found), matched: self.matched, over }
    }

    /// Tests only: its time is up.
    #[cfg(test)]
    pub(super) fn expire(&mut self) { self.since = Instant::now().checked_sub(Duration::from_secs(MAX_MINUTES * 60)).unwrap(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn asked(text: &str) -> Result<Option<Asked>, String> { Asked::of(&json!({ "watch": text })) }

    fn watch(text: &str) -> Watch {
        let scrub = Scrub::new(true, Path::new(r"C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")), &[], None, &[]);
        Watch::new(asked(text).unwrap().unwrap(), scrub, Some(1))
    }

    /// Reads `chunks` as they came and returns what is told after the batch time.
    fn told(watch: &mut Watch, chunks: &[&str]) -> Option<Told> {
        let (now, mut total) = (Instant::now(), 0);
        for chunk in chunks {
            total += chunk.len() as u64;
            watch.read(chunk.as_bytes(), total, now);
        }
        assert!(watch.flooded || watch.due(now, true).is_none(), "close lines wait for each other");
        watch.due(now + BATCH, true)
    }

    #[test]
    fn plain_text_fits_in_any_case_and_an_expression_as_written() {
        for (pattern, line, fits) in [
            ("error", "ERROR: no such file", true), ("a.b", "axb", false), ("a.b", "A.B", true), ("/a.b/", "axb", true),
            ("/error/", "ERROR", false), ("/error/i", "ERROR", true), ("/^ready$/", "ready", true), ("/^ready$/", "not ready", false),
            ("/", "a/b", true), ("src/app", "in src/app.ts", true), (" error ", "error", true),
        ] {
            assert_eq!(told(&mut watch(pattern), &[line, "\n"]).is_some(), fits, "{pattern} {line}");
        }
        assert!(asked("").unwrap().is_none() && asked("  ").unwrap().is_none() && Asked::of(&json!({})).unwrap().is_none());
        for (bad, says) in [("/(/", "not a valid regular expression: unclosed group"), ("//", "between the slashes"), ("a\nb", "one line"),
            (&"x".repeat(201), "at most 200"), (r"/(\w{1000}){1000}/", "not a valid regular expression")] {
            let error = asked(bad).err().unwrap();
            assert!(error.contains(says) && !error.contains('\n'), "{error}");
        }
        for (minutes, kept) in [(json!(null), 10), (json!(0), 1), (json!(25), 25), (json!(600), 30)] {
            assert_eq!(Asked::of(&json!({ "watch": "x", "watch_minutes": minutes })).unwrap().unwrap().minutes, kept);
        }
    }

    #[test]
    fn finished_lines_are_told_clean_and_together() {
        let mut w = watch("error");
        let told = told(&mut w, &["ok\n\x1b[31mERR", "OR\x1b[0m one\r\n10% error\r100% done\n", "C:\\Users\\Alice\\project\\a.ts: error two\nerror, not fini"]).unwrap();
        assert_eq!(told.lines(), "ERROR one\n.\\a.ts: error two");
        assert_eq!(told.news("npm run dev"), News { text: "npm run dev: 2 lines matched \"error\".".into(), output: told.lines(), ask: String::new(), ..Default::default() });
        let text = told.text(7, "npm run dev");
        assert!(text.starts_with("Command 7 (npm run dev) printed 2 lines that match \"error\":\nERROR one\n") && text.contains("stays watched"), "{text}");
        assert!(w.due(Instant::now() + BATCH, true).is_none(), "told once");
        // The last line of a command needs no line end.
        let end = w.end(200);
        assert_eq!((end.lines().as_str(), end.sum().as_str()), ("error, not fini", "3 lines matched \"error\"."));
        assert_eq!(watch("error").end(0).sum(), "No line matched \"error\".");
    }

    #[test]
    fn what_is_hidden_from_gemini_is_neither_told_nor_found() {
        assert!(told(&mut watch("alice"), &["C:\\Users\\Alice\\notes.txt\n"]).is_none());
        assert!(told(&mut watch("hunter2"), &["password=hunter2\n"]).is_none());
        let key = "-----BEGIN PRIVATE KEY-----\nMIIabc\n-----END PRIVATE KEY-----\nMIIabc\n";
        assert_eq!(told(&mut watch("/^MII/"), &[key]).unwrap().lines(), "MIIabc", "only the one after the key");
    }

    #[test]
    fn an_event_shows_twenty_lines_of_three_hundred_characters() {
        let mut w = watch("é");
        let first = told(&mut w, &[&format!("{}\n", "é".repeat(400)).repeat(25)]).unwrap();
        let text = first.lines();
        assert_eq!((text.lines().count(), text.lines().next().unwrap().chars().count()), (21, 301));
        assert!(text.ends_with("(5 more lines)"), "{text}");
        // What still waits and what comes later are one event, with the same limit.
        let mut both = first;
        both.join(told(&mut w, &["é\n"]).unwrap());
        assert!(both.lines().ends_with("(6 more lines)") && both.news("x").text.starts_with("x: 26 lines"), "{}", both.lines());
        assert!(!both.read_to(u64::MAX), "Gemini read them all");
    }

    #[test]
    fn output_that_gemini_read_is_no_news() {
        let mut w = watch("e");
        w.read(b"one e\ntwo e\n", 12, Instant::now());
        w.read_to(6);
        assert_eq!(w.due(Instant::now() + BATCH, true).unwrap().lines(), "two e");
        w.read(b"three e\n", 20, Instant::now());
        w.read_to(20);
        assert!(w.due(Instant::now() + BATCH, true).is_none());
    }

    #[test]
    fn its_time_and_too_many_lines_end_a_watch() {
        let mut w = watch("e");
        w.expire();
        assert!(w.due(Instant::now(), false).is_none());
        let over = w.due(Instant::now(), true).unwrap();
        assert!(over.is_over() && over.news("npm run dev").text == "The watch of npm run dev ended after 10 min. No line matched \"e\".");
        assert!(over.text(3, "npm run dev").contains("ended after its 10 min. No line matched \"e\". The command goes on."), "{}", over.text(3, "x"));
        let slow = "e\n".repeat(FLOOD as usize);
        assert!(!told(&mut watch("e"), &[&slow]).unwrap().is_over());
        let mut w = watch("e");
        let over = told(&mut w, &[&slow, "e\n", &slow]).unwrap();
        assert!(over.is_over() && over.matched == u64::from(FLOOD) + 1, "nothing is counted after that");
        assert_eq!(over.news("tail").text, "The watch of tail ended because more than 200 lines matched \"e\" within a minute.");
    }
}
