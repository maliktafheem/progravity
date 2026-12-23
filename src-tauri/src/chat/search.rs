//! Search inside chats (the sidebar and Ctrl+K): what the user wrote, what Gemini answered, the files and
//! commands of its steps, and the messages that left a long chat (recall.rs). Case and accents do not count.
//!
//! There is no index on disk. The words of every chat are gathered at the first search, stay in memory
//! while the user searches, and go two minutes later. The messages in chats.json come first; the older ones
//! are a file each, so they are read for a moment per search, and the answer says when there are more.
//! A newer search stops the one before it, and what that one had read stays.
use super::recall;
use crate::store::{self, Chat, ChatSummary, Message};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::Path,
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tauri::Webview;

/// How long one search reads older messages before it answers with what it has.
const READ: Duration = Duration::from_millis(200);
const KEEP: Duration = Duration::from_secs(120);
/// Chats listed at most.
const MOST: usize = 50;
const MOST_WORDS: usize = 12;
const TOO_LONG: &str = "This is too long to search for.";
/// The excerpt: what stands before the first match, short enough for the sidebar, and its whole length, in letters.
const LEAD: usize = 14;
const EXCERPT: usize = 180;

// ---------- letters ----------

/// Letters with an accent below U+2000, each line a plain letter and its forms. The window compares the same way (logic.ts `plainText`).
static PLAIN: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let mut plain: Vec<u16> = (0..0x2000).collect();
    for line in include_str!("letters.txt").lines() {
        let mut letters = line.chars().filter(|c| *c != ' ');
        let Some(base) = letters.next() else { continue };
        for form in letters { plain[form as usize] = base as u16; }
    }
    plain
});

/// A letter as search compares it. None: an accent of its own, which belongs to the letter before it.
fn plain(c: char) -> Option<char> {
    if c.is_ascii() { return Some(c.to_ascii_lowercase()); }
    let small = c.to_lowercase().next().unwrap_or(c);
    match small as usize {
        0x300..=0x36f => None,
        n @ ..0x2000 => char::from_u32(PLAIN[n].into()),
        _ => Some(small),
    }
}

fn fold(text: &str) -> String { text.chars().filter_map(plain).collect() }

// ---------- what a message says ----------

/// The messages the app writes for the user's own commands, as the thread shows them (logic.ts `typedText`).
const TYPED: [(&str, &str); 4] = [
    ("Generate an image with generate_image (with a path if the project needs it):\n\n", "/imagine "),
    ("Generate a video with generate_video (with a path if the project needs it):\n\n", "/video "),
    ("Generate music with generate_music (with a path if the project needs it):\n\n", "/music "),
    ("Run a deep research with deep_research and save its report as a new Markdown file in the project (a fitting path such as docs/research/<topic>.md):\n\n", "/deepresearch "),
];

fn split(text: &str, out: &mut Vec<String>) { out.extend(text.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned)); }

/// The lines of a message as the chat shows them: each paragraph, list item and row, each step's files and
/// command, each source. Not what a tool gave back: one listing of files would match nearly every word.
fn lines(m: &Message) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    match TYPED.iter().find_map(|(ask, command)| m.text.strip_prefix(ask).map(|text| format!("{command}{text}"))) {
        Some(typed) => split(&typed, &mut out),
        None => split(&m.text, &mut out),
    }
    if m.role == "user" { out.extend(m.files.iter().filter_map(|f| f["name"].as_str()).map(str::to_owned)); }
    let answer = m.segments.as_ref().map(|s| &s["answer"]).filter(|a| a.is_array()).unwrap_or(&m.blocks);
    if m.role != "bang" { blocks(answer, &mut out); }
    out.extend(m.sources.iter().map(|s| format!("{} {}", s.site, s.title)));
    for part in m.segments.iter().flat_map(|s| s["work"].as_array()).flatten() { blocks(&part["blocks"], &mut out); }
    for step in &m.tools {
        let args = &step["args"];
        // Of keys side by side the step shows the first it has (logic.ts `stepArg`).
        for keys in ["path prompt question", "dir_path", "cmd", "pattern", "url", "agent brief", "name", "text", "explanation", "server", "tool"] {
            split(keys.split(' ').find_map(|k| args[k].as_str().filter(|s| !s.is_empty())).unwrap_or(""), &mut out);
        }
        let list = |key: &str, field: Option<&'static str>| args[key].as_array().into_iter().flatten()
            .filter_map(move |v| field.map_or(v, |f| &v[f]).as_str()).map(str::to_owned).collect::<Vec<_>>();
        out.extend(list("files", Some("path")).into_iter().chain(list("include", None)).chain(list("plan", Some("step"))));
        out.extend(step["saved"].as_str().map(str::to_owned));
        for said in step["steered"].as_array().into_iter().flatten() { split(said["text"].as_str().unwrap_or(""), &mut out); }
    }
    out
}

fn blocks(v: &Value, out: &mut Vec<String>) {
    let line = |spans: &Value, out: &mut Vec<String>| split(&spans.as_array().into_iter().flatten().filter_map(|s| s["s"].as_str()).collect::<String>(), out);
    for b in v.as_array().into_iter().flatten() {
        line(&b["c"], out);
        split(b["s"].as_str().unwrap_or(""), out);
        for (i, item) in b["items"].as_array().into_iter().flatten().enumerate() { line(item, out); blocks(&b["subs"][i], out); }
        for row in b["rows"].as_array().into_iter().flatten() {
            out.push(row.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("  "));
        }
        blocks(&b["blocks"], out);
    }
}

// ---------- the words of all chats ----------

/// Messages one after the other: their plain text in one piece, which the system gets back whole once it is
/// dropped, and for each message where it ends there and when it was said.
#[derive(Default)]
struct Said { text: String, ends: Vec<(usize, u64)> }

impl Said {
    fn add(&mut self, lines: &[String], time: Option<u64>) {
        for line in lines { self.text.extend(line.chars().filter_map(plain)); self.text.push('\n'); }
        self.ends.push((self.text.len(), time.unwrap_or(0)));
    }

    /// Only the first `n` messages.
    fn keep(&mut self, n: usize) {
        self.ends.truncate(n);
        self.text.truncate(self.ends.last().map_or(0, |(end, _)| *end));
    }

    fn fit(&mut self) { self.text.shrink_to_fit(); self.ends.shrink_to_fit(); }

    /// The newest message with every word, and its time.
    fn newest(&self, words: &[Regex]) -> Option<(usize, u64)> {
        (0..self.ends.len()).rev().find(|&i| {
            let from = if i == 0 { 0 } else { self.ends[i - 1].0 };
            words.iter().all(|w| w.is_match(&self.text[from..self.ends[i].0]))
        }).map(|i| (i, self.ends[i].1))
    }
}

/// What is known of one chat. `stamp`: when it last changed and how many messages had left it then.
#[derive(Default)]
struct Words {
    stamp: Option<(u64, u64)>,
    /// The messages that left the chat, as far as they are read: they never change.
    older: Said,
    recent: Said,
}

/// A chat in one search. `live`: a reply is being written in it, which its stamp does not show.
struct Item { id: String, stamp: (u64, u64), live: bool, words: Words, hit: Option<(usize, u64)> }

static WORDS: Mutex<Option<HashMap<String, Words>>> = Mutex::new(None);
/// The newest search. One that is not it any more stops.
static LATEST: AtomicU64 = AtomicU64::new(0);

/// Look at one chat with its messages. The only place here that reads them from the store: a chat at a time,
/// so nothing else waits long for it.
fn look<T>(id: &str, f: impl FnOnce(&Chat) -> T) -> Option<T> {
    store::glance(id, f)
}

impl Item {
    /// How many messages left the chat.
    fn gone(&self) -> usize { self.words.stamp.map_or(0, |(_, gone)| gone as usize) }

    /// Take in what the chat's own messages say now, as far as it changed.
    fn read_recent(&mut self) {
        // Most chats did not change since the last search: they are not opened.
        if self.words.stamp == Some(self.stamp) && !self.live { return; }
        let Words { stamp: known, older, recent } = &mut self.words;
        let read = look(&self.id, |c| {
            let stamp = Some((c.updated, c.recall_archived));
            // In a chat with a running reply only that one changes.
            let from = if *known == stamp { c.messages.len().saturating_sub(1) } else { 0 };
            (stamp, from, c.messages.iter().skip(from).map(|m| (lines(m), m.time)).collect::<Vec<_>>())
        });
        // None: it was deleted a moment ago.
        let (stamp, from, said) = read.unwrap_or_default();
        recent.keep(from);
        for (lines, time) in &said { recent.add(lines, *time); }
        recent.fit();
        older.keep(stamp.map_or(0, |(_, gone)| gone as usize));
        *known = stamp;
    }

    /// Read the messages that left the chat, while `wanted`. False when some are left for the next search.
    fn read_older(&mut self, root: &Path, wanted: impl Fn() -> bool) -> bool {
        let (gone, had) = (self.gone(), self.words.older.ends.len());
        let older = &mut self.words.older;
        while older.ends.len() < gone && wanted() {
            let message = recall::archived_in(root, &self.id, older.ends.len() as u64).unwrap_or_default();
            older.add(&lines(&message), message.time);
        }
        if older.ends.len() > had { older.fit(); }
        older.ends.len() >= gone
    }

    /// The newest message with every word. Older ones count once all of them are read.
    fn search(&mut self, words: &[Regex]) {
        let gone = self.gone();
        self.hit = self.words.recent.newest(words).map(|(i, time)| (gone + i, time))
            .or_else(|| (self.words.older.ends.len() == gone).then(|| self.words.older.newest(words)).flatten())
            .map(|(i, time)| (i, if time == 0 { self.stamp.0 } else { time }));
    }
}

#[derive(Serialize)]
pub struct Found {
    /// The newest first.
    hits: Vec<Hit>,
    /// Older messages are still to be read: the same search again finds more.
    more: bool,
}

#[derive(Serialize)]
struct Hit {
    chat: ChatSummary,
    /// Its place in the whole chat, counted from its first message (recall.rs).
    message: usize,
    time: u64,
    /// One line of it, in pieces: whether each is a match.
    excerpt: Vec<(String, bool)>,
}

/// Do `work` for every chat, on as many threads as help.
fn each(items: &mut [Item], work: impl Fn(&mut Item) + Sync) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8)).min(items.len());
    let queue = Mutex::new(items.iter_mut());
    let next = || queue.lock().unwrap().next();
    std::thread::scope(|scope| for _ in 0..threads { scope.spawn(|| while let Some(item) = next() { work(item) }); });
}

/// None: a newer search took its place. `running`: the chats with a reply that is being written.
fn find(query: &str, ticket: u64, read: Duration, running: &[String]) -> Result<Option<Found>, String> {
    let until = Instant::now() + read;
    let wanted = || LATEST.load(Ordering::SeqCst) == ticket;
    let folded = fold(query);
    let mut asked: Vec<&str> = folded.split_whitespace().collect();
    asked.sort_unstable_by_key(|w| (std::cmp::Reverse(w.len()), *w));
    asked.dedup();
    asked.truncate(MOST_WORDS);
    if asked.is_empty() { return Ok(Some(Found { hits: vec![], more: false })); }
    let words: Vec<Regex> = asked.iter().map(|w| Regex::new(&regex::escape(w))).collect::<Result<_, _>>().map_err(|_| TOO_LONG)?;
    let root = store::folder()?;

    let mut kept = WORDS.lock().unwrap();
    if !wanted() { return Ok(None); }
    let mut known = kept.take().unwrap_or_default();
    // The user's own chats. Not a subagent's or a Harness run's, which no list of the app opens by itself,
    // and not what is in the bin, which the store does not have.
    let mut items: Vec<Item> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.parent.is_none() && c.harness_run.is_none())
        .map(|c| Item { id: c.id.clone(), stamp: (c.updated, c.recall_archived), live: running.contains(&c.id), words: Words::default(), hit: None }).collect());
    items.sort_by_key(|i| std::cmp::Reverse(i.stamp.0));
    for item in &mut items { if let Some(words) = known.remove(&item.id) { item.words = words; } }
    let more = AtomicBool::new(false);
    // Every chat's own messages first, so they are found at once; then the files of the older ones.
    each(&mut items, |item| if wanted() { item.read_recent() });
    each(&mut items, |item| {
        if !item.read_older(&root, || wanted() && Instant::now() < until) { more.store(true, Ordering::Relaxed); }
        if wanted() { item.search(&words); }
    });
    let mut hits: Vec<_> = items.iter().filter_map(|i| i.hit.map(|(message, time)| (i.id.clone(), message, time))).collect();
    *kept = Some(items.into_iter().map(|i| (i.id, i.words)).collect());
    drop(kept);
    if !wanted() { return Ok(None); }
    hits.sort_by_key(|(_, message, time)| std::cmp::Reverse((*time, *message)));
    let mut found = vec![];
    for (id, message, time) in hits {
        if found.len() == MOST { break; }
        // None: it was deleted while this ran.
        let Some(chat) = store::chat_summary(&id) else { continue };
        let own = look(&id, |c| message.checked_sub(c.recall_archived as usize).and_then(|i| c.messages.get(i)).map(lines)).flatten();
        let said = own.or_else(|| recall::archived_in(&root, &id, message as u64).map(|m| lines(&m)));
        found.push(Hit { chat, message, time, excerpt: excerpt(&said.unwrap_or_default(), &words) });
    }
    Ok(Some(Found { hits: found, more: more.into_inner() }))
}

/// The line that holds the most of the words, from shortly before the first of them.
fn excerpt(lines: &[String], words: &[Regex]) -> Vec<(String, bool)> {
    let count = |line: &String| { let line = fold(line); words.iter().filter(|w| w.is_match(&line)).count() };
    let Some(line) = lines.iter().rev().max_by_key(|l| count(l)) else { return vec![] };
    let letters: Vec<char> = line.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    // The plain line, and which letter each of its bytes stands for.
    let (mut folded, mut at) = (String::new(), vec![]);
    for (i, c) in letters.iter().enumerate() {
        if let Some(c) = plain(*c) { folded.push(c); at.resize(folded.len(), i); }
    }
    let mut marked = vec![false; letters.len()];
    for w in words {
        for m in w.find_iter(&folded) {
            // An accent written on its own belongs to the match before it.
            let end = at.get(m.end()).copied().unwrap_or(letters.len());
            marked[at[m.start()]..end].fill(true);
        }
    }
    let first = marked.iter().position(|m| *m).unwrap_or(0);
    let mut from = first.saturating_sub(LEAD);
    if from > 0 { from += letters[from..first].iter().position(|c| *c == ' ').map_or(0, |i| i + 1); }
    let to = letters.len().min(from + EXCERPT);
    let mut parts: Vec<(String, bool)> = vec![];
    if from > 0 { parts.push(("…".into(), false)); }
    for i in from..to {
        match parts.last_mut() {
            Some((text, mark)) if *mark == marked[i] => text.push(letters[i]),
            _ => parts.push((letters[i].into(), marked[i])),
        }
    }
    parts
}

/// The chats with a message that has every word of `query`, each with its newest one. Null when a newer search began.
#[tauri::command]
pub async fn chat_find(webview: Webview, query: String) -> Result<Option<Found>, String> {
    crate::attach::main_only(&webview)?;
    if query.len() > 1000 { return Err(TOO_LONG.into()); }
    let ticket = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
    let running = super::active_chats(&*super::RUN.lock().unwrap());
    let found = tauri::async_runtime::spawn_blocking(move || find(&query, ticket, READ, &running)).await.map_err(|_| "The search failed.")?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(KEEP).await;
        rest(ticket);
    });
    found
}

/// Give the memory back, unless there was another search since.
fn rest(ticket: u64) {
    if LATEST.load(Ordering::SeqCst) == ticket { *WORDS.lock().unwrap() = None; }
}

/// Where a search ends up: each chat's id and the message, for the tests of what else keeps chats.
#[cfg(test)]
pub(crate) fn places(query: &str) -> Vec<(String, usize)> {
    let ticket = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
    find(query, ticket, KEEP, &[]).unwrap().unwrap().hits.into_iter().map(|h| (h.chat.id, h.message)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{store::TEST_STORE, test_dir::{test_dir, TestDir}};
    use serde_json::json;

    fn bench() -> (TestDir, String, std::sync::MutexGuard<'static, ()>) {
        let store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let data = test_dir();
        store::load(data.path().join("chats.json")).unwrap();
        *WORDS.lock().unwrap() = None;
        let project = store::add_project(data.path().join("work").display().to_string()).id;
        (data, project, store)
    }
    fn user(text: &str, time: u64) -> Message { Message { role: "user".into(), text: text.into(), time: Some(time), ..Default::default() } }
    fn reply(text: &str, time: u64) -> Message {
        Message { role: "gemini".into(), id: store::new_id(), blocks: json!([{ "t": "p", "c": [{ "s": text }] }]), time: Some(time), done: Some(time + 1), ..Default::default() }
    }
    fn chat(project: &str, title: &str, ask: &str, answer: Message) -> String {
        let time = answer.time.unwrap();
        store::start_turn(None, &[], None, project, title, [user(ask, time), answer], None).unwrap()
    }
    fn ask_for(query: &str, read: Duration) -> Found { while_running(query, read, &[]) }
    fn while_running(query: &str, read: Duration, running: &[String]) -> Found { find(query, LATEST.fetch_add(1, Ordering::SeqCst) + 1, read, running).unwrap().unwrap() }
    fn ask(query: &str) -> Vec<String> { ask_for(query, KEEP).hits.into_iter().map(|h| format!("{} {}", h.chat.title, h.message)).collect() }
    fn marked(query: &str) -> String {
        ask_for(query, KEEP).hits[0].excerpt.iter().map(|(text, hit)| if *hit { format!("[{text}]") } else { text.clone() }).collect()
    }

    #[test]
    fn the_words_of_a_message_are_found_wherever_the_chat_shows_them() {
        let (_data, p, _store) = bench();
        let mut m = reply("ignored: the answer below counts", 20);
        m.segments = Some(json!({ "work": [{ "blocks": [{ "t": "p", "c": [{ "s": "Looking around" }] }] }, { "tool": 0 }], "answer": [
            { "t": "p", "c": [{ "s": "The parser " }, { "s": "fails", "b": true }, { "s": " on leap days." }] },
            { "t": "ul", "items": [[{ "s": "February" }]], "subs": [[{ "t": "p", "c": [{ "s": "nested point" }] }]] },
            { "t": "table", "rows": [["Year", "Days"], ["2028", "366"]] }, { "t": "code", "s": "let days = 29;\n" }, { "t": "quote", "c": [], "blocks": [{ "t": "p", "c": [{ "s": "quoted" }] }] }] }));
        m.tools = vec![json!({ "name": "read_file", "args": { "path": "src/dates.rs" }, "ok": true, "summary": "SUMMARY" }), json!({ "name": "exec_command", "args": { "cmd": "cargo test leap" }, "ok": true, "steered": [{ "text": "use chrono" }] })];
        chat(&p, "a", "why does it fail?", m);
        for words in ["why FAIL", "parser fails on leap", "parser days february", "nested", "2028 366", "let days = 29", "quoted", "looking", "dates.rs", "cargo leap", "chrono"] {
            assert!(!ask(words).is_empty(), "{words}");
        }
        assert_eq!(ask("why"), ["a 0"]);
        assert_eq!(ask("fail"), ["a 1"], "the newest message of a chat");
        for words in ["why parser", "ignored", "summary", "parserfails", ""] { assert!(ask(words).is_empty(), "{words}"); }
        assert_eq!(marked("leap PARSER"), "The [parser] fails on [leap] days.");

        // What stands beside the text, and a message the app wrote for the user's own command.
        let mut m = reply("Done.", 30);
        m.sources = vec![crate::store::WebSource { url: "https://example.com".into(), title: "Rounding rules".into(), site: "Wikipedia".into(), quote: "unseen quote".into() }];
        m.tools = vec![json!({ "name": "update_plan", "args": { "explanation": "Two steps", "plan": [{ "step": "Measure the baseline", "status": "completed" }] }, "ok": true }),
            json!({ "name": "start_agent", "args": { "agent": "reviewer", "brief": "unseen brief" }, "ok": true }), json!({ "name": "start_agent", "args": { "brief": "Count the tables" }, "ok": true }),
            json!({ "name": "read_many_files", "args": { "files": [{ "path": "a/one.rs" }], "include": ["b/*.toml"] }, "ok": true, "detail": "unseen output" })];
        chat(&p, "b", "Generate an image with generate_image (with a path if the project needs it):\n\na red fox", m);
        for words in ["wikipedia rounding", "two steps baseline", "reviewer", "count tables", "one.rs", "toml"] { assert_eq!(ask(words), ["b 1"], "{words}"); }
        assert_eq!(ask("fox"), ["b 0"]);
        assert_eq!(marked("imagine fox"), "/[imagine] a red [fox]");
        for words in ["unseen", "path project needs"] { assert!(ask(words).is_empty(), "{words}"); }
    }

    #[test]
    fn case_and_accents_do_not_count_and_the_excerpt_keeps_the_text_as_it_is() {
        let (_data, p, _store) = bench();
        chat(&p, "a", "x", reply("Zażółć gęślą jaźń. Ünïcödé Straße Ελλάδα Ёлка TIẾNG Việt cafe\u{301} 東京", 1));
        for words in ["zazolc", "GESLA jazn", "unicode", "straße", "ελλαδα", "елка", "tieng viet", "café", "cafe", "東京"] { assert_eq!(ask(words), ["a 1"], "{words}"); }
        assert_eq!(marked("gesla"), "Zażółć [gęślą] jaźń. Ünïcödé Straße Ελλάδα Ёлка TIẾNG Việt cafe\u{301} 東京");
        assert_eq!(marked("cafe"), "…TIẾNG Việt [cafe\u{301}] 東京");
        assert_eq!(fold("İIıŁØ"), "iiilo");
        assert_eq!(fold("한글 が"), "한글 が", "letters that only look composed stay");
        let long = excerpt(&["first line".into(), format!("{}  needle\tin {}", "far away ".repeat(50), "hay ".repeat(200))], &[Regex::new("needle").unwrap()]);
        assert_eq!((long[0].0.as_str(), long[1].0.as_str(), long[2].0.starts_with(" in hay")), ("…far away ", "needle", true));
        assert!(long.iter().map(|(t, _)| t.chars().count()).sum::<usize>() <= EXCERPT + 1);
    }

    #[test]
    fn the_newest_messages_come_first_from_every_chat_the_user_has() {
        let (_data, p, _store) = bench();
        let (old, new) = (chat(&p, "old", "needle", reply("one", 10)), chat(&p, "new", "x", reply("a needle", 30)));
        chat(store::PLAIN, "plain", "needle", reply("two", 20));
        store::start_turn(None, &[], Some(&new), &p, "subagent", [user("needle", 40), reply("needle", 40)], None).unwrap();
        let run = chat(&p, "run", "needle", reply("needle", 50));
        store::update_chat(&run, |c| { c.harness_run = Some("r".into()); Ok(()) }).unwrap();
        store::organize_chat(&old, |c| { c.archived = true; Ok(()) }).unwrap();
        assert_eq!(ask("needle"), ["new 1", "plain 0", "old 0"]);
        assert_eq!(ask_for("needle", KEEP).hits.iter().map(|h| h.chat.archived).collect::<Vec<_>>(), [false, false, true]);
        store::bin_chat(&new).unwrap();
        assert_eq!(ask("needle"), ["plain 0", "old 0"], "not from the bin");
        crate::chat::bin::restore(std::slice::from_ref(&new)).unwrap();
        assert_eq!(ask("needle"), ["new 1", "plain 0", "old 0"], "but once it is back");
    }

    #[test]
    fn older_messages_are_read_bit_by_bit_and_what_changes_is_found() {
        let (data, p, _store) = bench();
        let id = chat(&p, "long", "here", reply("there", 9));
        for i in 0..6 { recall::archive(data.path(), &id, i, &user(&format!("old needle {i}"), i)).unwrap(); }
        store::update_chat(&id, |c| { c.recall_archived = 6; Ok(()) }).unwrap();
        let first = ask_for("needle", Duration::ZERO);
        assert!(first.hits.is_empty() && first.more, "no time to read them yet");
        assert_eq!(ask_for("there", Duration::ZERO).hits[0].message, 7, "its own messages are found at once");
        assert_eq!(ask("needle"), ["long 5"]);
        assert!(!ask_for("needle 3", Duration::ZERO).more, "they are read once");
        assert_eq!(marked("needle 3"), "old [needle] [3]");

        // A reply that is being written, a message that left the chat, one that was taken back.
        store::start_turn(Some(&id), &[], None, &p, "", [user("more", 20), Message { id: "live".into(), done: None, ..reply("", 20) }], None).unwrap();
        assert!(ask("growing").is_empty());
        store::edit_for_test(|_, chats| chats[0].messages[3].blocks = json!([{ "t": "p", "c": [{ "s": "growing words" }] }]));
        assert!(ask("growing").is_empty(), "a chat that did not change is not opened again");
        assert_eq!(while_running("growing", KEEP, std::slice::from_ref(&id)).hits[0].message, 9, "a running reply is read each time");
        store::update_chat(&id, |c| {
            recall::archive(data.path(), &c.id, 6, &c.messages[0]).unwrap();
            c.messages.remove(0);
            c.recall_archived = 7;
            Ok(())
        }).unwrap();
        assert_eq!((ask("here"), ask("growing")), (vec!["long 7".to_owned()], vec!["long 9".to_owned()]));
        store::update_chat(&id, |c| { c.messages.truncate(1); Ok(()) }).unwrap();
        assert!(ask("growing").is_empty());
    }

    #[test]
    fn a_newer_search_stops_the_one_before_it() {
        let (data, p, _store) = bench();
        let id = chat(&p, "long", "here", reply("there", 9));
        for i in 0..50 { recall::archive(data.path(), &id, i, &user("old needle", i)).unwrap(); }
        store::update_chat(&id, |c| { c.recall_archived = 50; Ok(()) }).unwrap();
        let first = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
        let newer = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(find("needle", first, KEEP, &[]).unwrap().is_none());
        assert_eq!(find("there", newer, KEEP, &[]).unwrap().unwrap().hits.len(), 1);
        rest(first);
        assert!(WORDS.lock().unwrap().is_some(), "the user went on searching");
        rest(newer);
        assert!(WORDS.lock().unwrap().is_none());
        assert_eq!(ask("there"), ["long 51"]);
    }

    /// What the index costs, on a history as large as the store allows: 300 chats with 200 messages each, and
    /// then the same with 300 older messages each in recall. `cargo test --profile fast-release -- --ignored --nocapture measure_300`
    #[test]
    #[ignore]
    fn measure_300_long_chats() {
        let (data, p, _store) = bench();
        let words: Vec<String> = (0..4000).map(|i| format!("w{:x}rd{}", i * 7919 % 65536, i % 13)).collect();
        let text = |seed: usize, n: usize| (0..n).map(|i| words[(seed * 31 + i * i * 17 + i) % words.len()].as_str()).collect::<Vec<_>>().join(" ");
        let turn = |seed: usize| {
            let mut m = reply("", seed as u64);
            m.blocks = json!((0..6).map(|b| json!({ "t": "p", "c": [{ "s": text(seed * 7 + b, 25) }, { "s": text(seed * 5 + b, 5), "b": true }] })).collect::<Vec<_>>());
            m.tools = (0..4).map(|t| json!({ "name": "read_file", "args": { "path": format!("src/{}/file{t}.rs", text(seed + t, 1)) }, "ok": true, "summary": "Read", "detail": text(seed, 40) })).collect();
            [user(&text(seed, 30), seed as u64), m]
        };
        let one = store::chat(&chat(&p, "one", "x", reply("y", 1))).unwrap();
        store::edit_for_test(|_, chats| {
            chats.clear();
            for n in 0..300usize {
                let mut c = one.clone();
                (c.id, c.title, c.updated) = (format!("measure{n:05}"), format!("Chat {n}"), n as u64 + 1);
                c.messages = (150..250).flat_map(|i| turn(n * 1000 + i)).collect();
                chats.push(c);
            }
        });
        println!("chats.json: {} MB", data.path().join("chats.json").metadata().unwrap().len() >> 20);
        // The memory of this process that is its own, where Linux says so.
        let own = || std::fs::read_to_string("/proc/self/status").ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("RssAnon:")?.trim().strip_suffix(" kB")?.parse::<usize>().ok())).unwrap_or(0) / 1024;
        let timed = |what: &str, query: &str| {
            let t = Instant::now();
            let found = ask_for(query, READ);
            println!("{what}: {:?}, {} hits{}", t.elapsed(), found.hits.len(), if found.more { ", more" } else { "" });
            found.more
        };
        let report = || {
            let (before, whole) = (own(), Instant::now());
            let mut n = 1;
            while timed(&format!("search {n}"), "w1eefrd1") { n += 1; }
            let size: usize = WORDS.lock().unwrap().as_ref().unwrap().values().flat_map(|w| [&w.older, &w.recent]).map(|s| s.text.capacity() + s.ends.capacity() * 16).sum();
            println!("all read after {:?}: {} MB of words, the process {before} MB before and {} MB now", whole.elapsed(), size >> 20, own());
            for query in ["w", "w1", "w1ee", "src file3.rs", "w1eefrd1 w2", "nowhere at all", "rd1 rd2 rd3 zzz"] { timed(query, query); }
            *WORDS.lock().unwrap() = None;
            println!("dropped: {} MB", own());
        };
        report();
        for n in 0..300usize {
            let id = format!("measure{n:05}");
            for i in 0..150 { for (k, m) in turn(n * 1000 + i).iter().enumerate() { recall::archive(data.path(), &id, (i * 2 + k) as u64, m).unwrap(); } }
        }
        store::edit_for_test(|_, chats| for c in chats { c.recall_archived = 300; });
        report();
    }
}
