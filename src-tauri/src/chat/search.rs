//! Search inside chats (the sidebar and Ctrl+K): what the user wrote, what Gemini answered, the files and
//! commands of its steps, and the messages that left a long chat (recall.rs). Case and accents do not count.
//!
//! There is no index on disk. The words of the chats are gathered at the first search, stay in memory
//! while the user searches, squeezed and up to `ROOM`, and go two minutes later. The newest chats keep their
//! words; those beyond the room are read again by each new search. The messages in a chat's file come first; the
//! older ones are a file each, so they are read for a moment per search, and the answer says when there are more.
//! A newer search stops the one before it, and what that one had read stays. Gemini looks through the other chats of
//! its project the same way (recall.rs).
use super::recall;
use crate::store::{self, Chat, ChatSummary, Message};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::Path,
    sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tauri::Webview;

/// How long one search reads older messages before it answers with what it has.
const READ: Duration = Duration::from_millis(200);
const KEEP: Duration = Duration::from_secs(120);
/// What the words of all chats may take, squeezed: two to three times as much text. Only a test changes it.
static ROOM: AtomicUsize = AtomicUsize::new(48 << 20);
/// The text that is squeezed as one piece. A search opens a piece at a time.
const PIECE: usize = 128 << 10;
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
    if m.role != "bang" { out.extend(answer_lines(m)); }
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
        // A pull request it worked on, by its number or its address.
        out.extend(step["pulls"].as_array().into_iter().flatten().filter_map(|p| Some(format!("#{0} https://github.com/{1}/pull/{0}", p["number"].as_u64()?, p["repo"].as_str()?))));
        for said in step["steered"].as_array().into_iter().flatten() { split(said["text"].as_str().unwrap_or(""), &mut out); }
    }
    out
}

/// Only the answer of a reply, without the words between its steps.
pub(super) fn answer_lines(m: &Message) -> Vec<String> {
    let mut out = vec![];
    blocks(m.segments.as_ref().map(|s| &s["answer"]).filter(|a| a.is_array()).unwrap_or(&m.blocks), &mut out);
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

/// Which three letters (bytes) stand next to each other in a text: a bit for each, and rarely one for two of them. A text
/// that lacks three of a word lacks the word, and need not be opened to know it.
struct Threes(Vec<u64>);

impl Threes {
    fn of(text: &str) -> Self {
        let mut bits = Self(vec![0; (text.len() / 32).next_power_of_two().min(PIECE / 256)]);
        for three in text.as_bytes().windows(3) { let at = bits.place(three); bits.0[at / 64] |= 1 << (at % 64); }
        bits
    }

    fn place(&self, three: &[u8]) -> usize {
        let n = u32::from_le_bytes([three[0], three[1], three[2], 0]).wrapping_mul(0x9e37_79b1);
        (n >> 12) as usize % (self.0.len() * 64)
    }

    fn may_have(&self, word: &str) -> bool { word.as_bytes().windows(3).all(|three| { let at = self.place(three); self.0[at / 64] & 1 << (at % 64) != 0 }) }
}

/// The plain text of some messages, one after the other, squeezed, and for each where it ends there and when it was said.
struct Piece { packed: Vec<u8>, threes: Threes, ends: Vec<(usize, u64)> }

impl Piece {
    fn pack(text: &str, ends: Vec<(usize, u64)>) -> Self {
        // Writing to memory cannot fail.
        let mut packed = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::fast());
        let _ = packed.write_all(text.as_bytes());
        let mut packed = packed.finish().unwrap_or_default();
        packed.shrink_to_fit();
        Self { packed, threes: Threes::of(text), ends }
    }

    fn open(&self, text: &mut String) {
        text.clear();
        text.reserve(self.ends.last().map_or(0, |(end, _)| *end));
        let _ = flate2::read::DeflateDecoder::new(&*self.packed).read_to_string(text);
    }
}

/// Messages one after the other. `text` and `ends`: those that are not squeezed yet, until `fit`.
#[derive(Default)]
struct Said { pieces: Vec<Piece>, text: String, ends: Vec<(usize, u64)> }

impl Said {
    fn count(&self) -> usize { self.ends.len() + self.pieces.iter().map(|p| p.ends.len()).sum::<usize>() }

    fn size(&self) -> usize {
        let ends = |ends: &Vec<_>| ends.capacity() * size_of::<(usize, u64)>();
        self.text.capacity() + ends(&self.ends) + self.pieces.iter().map(|p| size_of::<Piece>() + p.packed.capacity() + p.threes.0.capacity() * 8 + ends(&p.ends)).sum::<usize>()
    }

    fn add(&mut self, lines: &[String], time: Option<u64>) {
        for line in lines { self.text.extend(line.chars().filter_map(plain)); self.text.push('\n'); }
        self.ends.push((self.text.len(), time.unwrap_or(0)));
        if self.text.len() >= PIECE { self.pack(); }
    }

    fn pack(&mut self) {
        if self.ends.is_empty() { return; }
        let mut ends = std::mem::take(&mut self.ends);
        ends.shrink_to_fit();
        self.pieces.push(Piece::pack(&self.text, ends));
        self.text.clear();
    }

    /// Only the first `n` messages. The piece that holds the last of them is open again.
    fn keep(&mut self, n: usize) {
        self.pack();
        let mut count = self.count();
        while count > n {
            let Some(mut last) = self.pieces.pop() else { return };
            count -= last.ends.len();
            if count >= n { continue; }
            last.open(&mut self.text);
            last.ends.truncate(n - count);
            self.text.truncate(last.ends.last().map_or(0, |(end, _)| *end));
            self.ends = last.ends;
            return;
        }
    }

    fn fit(&mut self) {
        self.pack();
        self.text = String::new();
        self.pieces.shrink_to_fit();
    }

    fn threes(&self) -> impl Iterator<Item = &Threes> { self.pieces.iter().map(|p| &p.threes) }

    /// Look for the words, from the newest message on, until one has them all. `first`: the place of the first message here.
    fn look(&self, words: &[Word], first: usize, seen: &mut Seen) {
        let (mut text, mut at) = (String::new(), first + self.count());
        for piece in self.pieces.iter().rev() {
            at -= piece.ends.len();
            // Is there a word that no message had yet, or can one here have more of them than the one that is known?
            let news = |here: u16| here & !seen.anywhere != 0 || here.count_ones() > seen.best.map_or(0, |b| b.words.count_ones());
            if !news(mask(words, |w| piece.threes.may_have(&w.text))) { continue; }
            piece.open(&mut text);
            let here = which(words, &text);
            if !news(here) { continue; }
            seen.anywhere |= here;
            for i in (0..piece.ends.len()).rev() {
                let from = if i == 0 { 0 } else { piece.ends[i - 1].0 };
                let has = which(words, &text[from..piece.ends[i].0]);
                if has.count_ones() > seen.best.map_or(0, |b| b.words.count_ones()) { seen.best = Some(Best { message: at + i, time: piece.ends[i].1, words: has }); }
                if has == every(words) { return; }
            }
        }
    }
}

/// Some of the words, a bit for each.
fn mask(words: &[Word], f: impl Fn(&Word) -> bool) -> u16 { words.iter().enumerate().fold(0, |has, (i, w)| has | u16::from(f(w)) << i) }
/// Those that are in a text.
fn which(words: &[Word], text: &str) -> u16 { mask(words, |w| text.contains(&w.text)) }
fn every(words: &[Word]) -> u16 { mask(words, |_| true) }

/// What a search saw in a chat: the words in any of its messages, and the newest message with the most of them.
#[derive(Clone, Copy, Default)]
struct Seen { anywhere: u16, best: Option<Best> }
#[derive(Clone, Copy)]
struct Best { message: usize, time: u64, words: u16 }

impl Seen {
    fn has(&self, words: u16) -> bool { self.best.is_some_and(|b| b.words == words) }
}

/// What is known of one chat. `stamp`: when it last changed and how many messages had left it then.
#[derive(Default)]
struct Words {
    stamp: Option<(u64, u64)>,
    /// The messages that left the chat, as far as they are read: they never change.
    older: Said,
    recent: Said,
    /// The last search that saw all of it: its words, the chat's stamp then and which of them were in the title, and what
    /// it saw. The same search again need not look, also where the words had no room.
    asked: Option<(String, (u64, u64), u16, Seen)>,
    /// Of a chat whose words had no room: its stamp then, and what tells that a word is not in it. A thirtieth of the text.
    lacks: Option<((u64, u64), Vec<Threes>)>,
}

/// A chat in one search. `titled`: the words in its title. `live`: a reply is being written in it, which its stamp does not
/// show. `read`: its stamp when its own messages were looked through. `threes`: of those, once they had no room. `holds`: the
/// room its words take. `done`: `seen` is all there is to see.
struct Item { id: String, titled: u16, stamp: (u64, u64), live: bool, words: Words, seen: Seen, read: Option<(u64, u64)>, threes: Vec<Threes>, holds: usize, done: bool }

static WORDS: Mutex<Option<HashMap<String, Words>>> = Mutex::new(None);
/// The newest search. One that is not it any more stops.
static LATEST: AtomicU64 = AtomicU64::new(0);

/// Look at one chat with its messages. The only place here that reads them from the store: a chat at a time,
/// so nothing else waits long for it.
fn look<T>(id: &str, f: impl FnOnce(&Chat) -> T) -> Option<T> {
    store::glance(id, f)
}

impl Item {
    /// Its own messages are in memory as they are now. Most chats did not change since the last search.
    fn ready(&self) -> bool { self.words.stamp == Some(self.stamp) && !self.live }

    /// Look through the chat's own messages.
    fn recent(&mut self, words: &[Word]) {
        if !self.ready() { self.read_recent(); }
        self.read = Some(self.words.stamp.unwrap_or_default());
        let gone = self.gone();
        let Words { older, recent, .. } = &self.words;
        self.done = older.count() == gone && !self.may_have(words, || older.threes().chain(recent.threes()));
        if self.done { return; }
        recent.look(words, gone, &mut self.seen);
        self.done = gone == 0 || self.seen.has(every(words));
    }

    /// How many messages left the chat.
    fn gone(&self) -> usize { self.read.map_or(0, |(_, gone)| gone as usize) }

    /// False: one of the words is nowhere in this chat, and nothing in it needs a look.
    fn may_have<'a, T: Iterator<Item = &'a Threes>>(&self, words: &[Word], threes: impl Fn() -> T) -> bool {
        self.titled | mask(words, |w| threes().any(|t| t.may_have(&w.text))) == every(words)
    }

    /// The same, of a chat whose words had no room.
    fn lacks(&self, words: &[Word]) -> bool {
        !self.live && self.words.lacks.as_ref().is_some_and(|(stamp, threes)| *stamp == self.stamp && !self.may_have(words, || threes.iter()))
    }

    /// Take in what its own messages say now, as far as it changed.
    fn read_recent(&mut self) {
        let Words { stamp: known, older, recent, .. } = &mut self.words;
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
        older.fit();
        *known = stamp;
    }

    /// Read the messages that left the chat, while `wanted`, and look through them once all are read. What is
    /// left waits for the next search.
    fn older(&mut self, words: &[Word], root: &Path, wanted: impl Fn() -> bool) {
        let gone = self.gone();
        let older = &mut self.words.older;
        let mut had = older.count();
        if had < gone && wanted() {
            let archive = recall::open_archive(root, &self.id);
            let mut read_any = false;
            while had < gone && (!read_any || wanted()) {
                let message = archive.as_ref().and_then(|a| a.archived(had as u64)).unwrap_or_default();
                older.add(&lines(&message), message.time);
                had += 1;
                read_any = true;
            }
            older.fit();
        }
        if had < gone { return; }
        older.look(words, 0, &mut self.seen);
        self.done = true;
    }

    /// Remember what this search saw, and keep the words while there is `room`. False: there is none.
    fn settle(&mut self, query: &str, room: &AtomicUsize) -> bool {
        if self.done && !self.live && !self.knows(query) { self.words.asked = Some((query.into(), self.stamp, self.titled, self.seen)); }
        let size = self.words.older.size() + self.words.recent.size();
        let fits = room.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| (left + self.holds).checked_sub(size)).is_ok();
        if fits {
            self.holds = size;
            if self.read.is_some() { self.words.lacks = None; }
        }
        // A chat with a running reply changes with every search: its words stay.
        if fits || self.live { return fits; }
        room.fetch_add(std::mem::take(&mut self.holds), Ordering::Relaxed);
        let threes = |said: &mut Said| std::mem::take(said).pieces.into_iter().map(|p| p.threes);
        self.words.stamp = None;
        self.threes.extend(threes(&mut self.words.recent));
        // Half read, the older messages stay, or no search would come to their end.
        if self.read.is_some() && self.words.older.count() == self.gone() {
            self.threes.extend(threes(&mut self.words.older));
            self.words.lacks = self.read.map(|read| (read, std::mem::take(&mut self.threes)));
        }
        false
    }

    /// The same search saw this chat as it is now.
    fn knows(&self, query: &str) -> bool { !self.live && self.words.asked.as_ref().is_some_and(|(asked, stamp, titled, _)| asked == query && (*stamp, *titled) == (self.stamp, self.titled)) }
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
    /// Those of the words that are in this message, when no message of the chat has them all: the chat has the others elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    words: Option<String>,
    #[serde(skip)]
    has: u16,
}

/// Do `work` for every item, on as many threads as help.
fn each<T: Send>(items: &mut [T], work: impl Fn(&mut T) + Sync) {
    if items.len() <= 1 {
        for item in items { work(item); }
        return;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8)).min(items.len());
    let queue = Mutex::new(items.iter_mut());
    let next = || queue.lock().unwrap().next();
    std::thread::scope(|scope| for _ in 0..threads { scope.spawn(|| while let Some(item) = next() { work(item) }); });
}

/// A word of a query, as `fold` writes it.
#[derive(Clone)]
struct Word { text: String }

/// The words of a query, the longest first. Of a pull request's address with more behind it, the address counts.
fn words(query: &str) -> Result<Vec<Word>, String> {
    static PULL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^https://github\.com/[\w.-]+/[\w.-]+/pull/\d+").unwrap());
    let folded = fold(query);
    let mut asked: Vec<&str> = folded.split_whitespace().map(|w| PULL.find(w).map_or(w, |m| m.as_str())).collect();
    asked.sort_unstable_by_key(|w| (std::cmp::Reverse(w.len()), *w));
    asked.dedup();
    asked.truncate(MOST_WORDS);
    asked.iter().map(|w| {
        if w.len() > 1000 { return Err(TOO_LONG.into()); }
        Ok(Word { text: (*w).into() })
    }).collect()
}
/// Those of the words that `has` names.
fn some(words: &[Word], has: u16) -> Vec<Word> { words.iter().enumerate().filter(|(i, _)| has & 1 << i != 0).map(|(_, w)| w.clone()).collect() }
fn joined(words: &[Word]) -> String { words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") }

/// Chats with a match, and whether older messages are still to be read.
type Scanned = (Vec<(String, Best)>, bool);

/// The newest message with every word in each chat. After them, unless it is only for one `project`, the chats that have every
/// word but not in one message: the newest message with the most of them. `until`: when to stop with what takes long, asked
/// once the chats in memory are looked through. None once it is not `wanted` any more.
fn scan(words: &[Word], project: Option<&str>, until: impl Fn() -> Instant, running: &[String], wanted: impl Fn() -> bool + Sync) -> Result<Option<Scanned>, String> {
    let root = store::folder()?;
    let mut kept = WORDS.lock().unwrap();
    if !wanted() { return Ok(None); }
    let mut known = kept.take().unwrap_or_default();
    // The user's own chats. Not a subagent's or a Harness run's, which no list of the app opens by itself,
    // and not what is in the bin, which the store does not have.
    let mut items: Vec<Item> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.parent.is_none() && c.harness_run.is_none() && project.is_none_or(|p| c.project == p))
        .map(|c| Item { id: c.id.clone(), titled: which(words, &fold(&c.title)), stamp: (c.updated, c.recall_archived), live: running.contains(&c.id), words: Words::default(), seen: Seen::default(), read: None, threes: vec![], holds: 0, done: false }).collect());
    items.sort_by_key(|i| std::cmp::Reverse(i.stamp.0));
    for item in &mut items { if let Some(words) = known.remove(&item.id) { item.words = words; } }
    // Of a search through all chats, what is left belongs to chats that are gone.
    if project.is_none() { known.clear(); }
    let room = AtomicUsize::new(ROOM.load(Ordering::Relaxed).saturating_sub(known.values().map(|w| w.older.size() + w.recent.size()).sum()));
    let (full, more) = (AtomicBool::new(false), AtomicBool::new(false));
    let query = joined(words);
    // Every chat's own messages first, so they are found at once; then the files of the older ones, and the chats
    // whose words have no room.
    each(&mut items, |item| {
        if !wanted() { return; }
        if item.knows(&query) { (item.seen, item.done) = (item.words.asked.as_ref().unwrap().3, true); }
        else if item.lacks(words) { item.done = true; }
        else if item.ready() || !full.load(Ordering::Relaxed) { item.recent(words); }
        else { return; }
        if !item.settle(&query, &room) { full.store(true, Ordering::Relaxed); }
    });
    let until = until();
    each(&mut items, |item| {
        let wanted = || wanted() && Instant::now() < until;
        if item.done { return; }
        if item.read.is_none() && wanted() { item.recent(words); }
        if item.read.is_some() && !item.done { item.older(words, &root, wanted); }
        if !item.done { more.store(true, Ordering::Relaxed); }
        item.settle(&query, &room);
    });
    let all = every(words);
    let (mut hits, mut spread) = (vec![], vec![]);
    for item in items.iter().filter(|i| i.done) {
        let Some(mut best) = item.seen.best else { continue };
        if best.time == 0 { best.time = item.stamp.0; }
        if best.words == all { hits.push((item.id.clone(), best)); }
        // A chat with every word in its title is found by that.
        else if project.is_none() && item.titled != all && item.seen.anywhere | item.titled == all { spread.push((item.id.clone(), best)); }
    }
    known.extend(items.into_iter().map(|i| (i.id, i.words)));
    *kept = Some(known);
    drop(kept);
    for found in [&mut hits, &mut spread] { found.sort_by_key(|(_, b): &(String, Best)| std::cmp::Reverse((b.time, b.message))); }
    hits.append(&mut spread);
    Ok(wanted().then(|| (hits, more.into_inner())))
}

/// The lines of one message of a chat, by its place in the whole chat.
fn lines_at(root: &Path, id: &str, message: usize) -> Vec<String> {
    let own = look(id, |c| message.checked_sub(c.recall_archived as usize).and_then(|i| c.messages.get(i)).map(lines)).flatten();
    own.or_else(|| recall::archived_in(root, id, message as u64).map(|m| lines(&m))).unwrap_or_default()
}

/// Where Gemini finds something in another chat of its project (recall.rs). `message`: None when only the title says it.
pub(super) struct Place { pub id: String, pub title: String, pub time: u64, pub message: Option<usize>, pub excerpt: String }

/// The chats of `project` but `except` with a message that has every word of `query`, or a title that has, the newest
/// first. True: older messages were left out for want of time.
pub(super) fn in_project(project: &str, except: &str, query: &str, limit: usize, until: Instant, scrub: impl Fn(&str) -> String) -> Result<(Vec<Place>, bool), String> {
    let words = words(query)?;
    if words.is_empty() { return Err("Supply a word to search for.".into()); }
    let running = super::active_chats(&*super::RUN.lock().unwrap());
    let (hits, more) = scan(&words, Some(project), || until, &running, || true)?.unwrap_or_default();
    let ticket = LATEST.load(Ordering::SeqCst);
    tauri::async_runtime::spawn(async move { tokio::time::sleep(KEEP).await; rest(ticket); });
    let mut titles: Vec<_> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.project == project && c.id != except && c.parent.is_none() && c.harness_run.is_none())
        .map(|c| (c.id.clone(), c.title.clone(), c.updated)).collect());
    for (_, title, _) in &mut titles { *title = scrub(title); }
    titles.sort_by_key(|(_, _, updated)| std::cmp::Reverse(*updated));
    let root = store::folder()?;
    let mut places = vec![];
    for (id, Best { message, time, .. }) in hits {
        let Some((_, title, _)) = titles.iter().find(|(chat, ..)| *chat == id) else { continue };
        if places.len() == limit { break; }
        // A clipped excerpt can lose the prefix that identifies a secret. Match only visible text.
        let safe = scrub(&lines_at(&root, &id, message).join("\n"));
        let plain = fold(&safe);
        if !words.iter().all(|w| plain.contains(&w.text)) { continue; }
        let lines: Vec<_> = safe.lines().map(str::to_owned).collect();
        let excerpt = excerpt(&lines, &words).into_iter().map(|(text, _)| text).collect();
        places.push(Place { title: title.clone(), id, time, message: Some(message), excerpt });
    }
    for (id, title, time) in titles {
        if places.len() == limit { break; }
        let plain = fold(&title);
        if places.iter().all(|p| p.id != id) && words.iter().all(|w| plain.contains(&w.text)) { places.push(Place { id, title, time, message: None, excerpt: String::new() }); }
    }
    Ok((places, more))
}

/// None: a newer search took its place. `running`: the chats with a reply that is being written.
fn find(query: &str, ticket: u64, read: Duration, running: &[String]) -> Result<Option<Found>, String> {
    let words = words(query)?;
    if words.is_empty() { return Ok(Some(Found { hits: vec![], more: false })); }
    let Some((hits, more)) = scan(&words, None, || Instant::now() + read, running, || LATEST.load(Ordering::SeqCst) == ticket)? else { return Ok(None) };
    let root = store::folder()?;
    // None: it was deleted while this ran.
    let mut found: Vec<Hit> = hits.into_iter().filter_map(|(id, best)| Some((store::chat_summary(&id)?, best))).take(MOST).map(|(chat, Best { message, time, words: has })|
        Hit { chat, message, time, excerpt: vec![], words: (has != every(&words)).then(|| joined(&some(&words, has))), has }).collect();
    each(&mut found, |hit| hit.excerpt = excerpt(&lines_at(&root, &hit.chat.id, hit.message), &some(&words, hit.has)));
    Ok(Some(Found { hits: found, more }))
}

/// The line that holds the most of the words, from shortly before the first of them.
fn excerpt(lines: &[String], words: &[Word]) -> Vec<(String, bool)> {
    let count = |line: &String| { let line = fold(line); words.iter().filter(|w| line.contains(&w.text)).count() };
    let Some(line) = lines.iter().rev().max_by_key(|l| count(l)) else { return vec![] };
    let letters: Vec<char> = line.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    // The plain line, and which letter each of its bytes stands for.
    let (mut folded, mut at) = (String::new(), vec![]);
    for (i, c) in letters.iter().enumerate() {
        if let Some(c) = plain(*c) { folded.push(c); at.resize(folded.len(), i); }
    }
    let mut marked = vec![false; letters.len()];
    for w in words {
        for (start, matched) in folded.match_indices(&w.text) {
            // An accent written on its own belongs to the match before it.
            let end = at.get(start + matched.len()).copied().unwrap_or(letters.len());
            marked[at[start]..end].fill(true);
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
        for words in ["ignored", "summary", "parserfails", ""] { assert!(ask(words).is_empty(), "{words}"); }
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
        let long = excerpt(&["first line".into(), format!("{}  needle\tin {}", "far away ".repeat(50), "hay ".repeat(200))], &words("needle").unwrap());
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
    fn a_chat_with_the_words_in_different_messages_comes_after_those_with_all_in_one() {
        let (data, p, _store) = bench();
        chat(&p, "whole", "the export has an invoice", reply("yes", 5));
        let id = chat(&p, "Invoice tool", "the export is slow", reply("and it writes json", 20));
        recall::archive(data.path(), &id, 0, &user("about leap days", 1)).unwrap();
        store::update_chat(&id, |c| { c.recall_archived = 1; Ok(()) }).unwrap();
        chat(&p, "part", "only json here", reply("nothing", 40));
        let found = |query: &str| ask_for(query, KEEP).hits.into_iter().map(|h| (h.chat.title, h.message, h.words)).collect::<Vec<_>>();
        let spread = |message: usize, words: &str| ("Invoice tool".to_owned(), message, Some(words.to_owned()));
        assert_eq!(found("invoice export"), [("whole".into(), 0, None), spread(1, "export")], "its title has the other word");
        assert_eq!(found("json export"), [spread(2, "json")], "the newest of the messages with the most of them");
        assert_eq!(found("JSON leap writes"), [spread(2, "writes json")], "older messages count too");
        assert_eq!(marked("json leap writes"), "and it [writes] [json]");
        for query in ["json nowhere", "invoice tool"] { assert_eq!(found(query), [], "{query}"); }
        assert!(ask_for("json leap", Duration::ZERO).hits.len() == 1);
        let (places, _) = in_project(&p, "", "json export", 8, Instant::now() + KEEP, str::to_owned).unwrap();
        assert!(places.is_empty(), "Gemini gets only messages that say it all");
    }

    #[test]
    fn a_chat_is_found_by_the_pull_request_it_worked_on() {
        let (_data, p, _store) = bench();
        let mut m = reply("Opened.", 2);
        m.tools = vec![json!({ "name": "exec_command", "args": { "cmd": "gh pr create" }, "ok": true, "pulls": [{ "repo": "acme/Shop", "number": 18 }] })];
        chat(&p, "a", "open one", m);
        for words in ["#18", "https://github.com/acme/shop/pull/18", "https://github.com/acme/shop/pull/18/files#diff-1"] { assert_eq!(ask(words), ["a 1"], "{words}"); }
        for words in ["#19", "https://github.com/acme/shop/pull/19"] { assert!(ask(words).is_empty(), "{words}"); }
    }

    #[test]
    fn squeezed_messages_are_cut_and_go_on_where_they_were_cut() {
        let long = "word ".repeat(PIECE / 12);
        let say = |said: &mut Said, i: usize| said.add(&[format!("{long} m{i}x")], Some(i as u64));
        let mut said = Said::default();
        for i in 0..10 { say(&mut said, i); }
        said.fit();
        assert!(said.pieces.len() > 2 && said.size() < PIECE, "{} pieces, {} bytes", said.pieces.len(), said.size());
        let at = |said: &Said, word: &str| {
            let mut seen = Seen::default();
            said.look(&words(word).unwrap(), 100, &mut seen);
            seen.best.map(|b| (b.message, b.time))
        };
        for i in 0..10 { assert_eq!(at(&said, &format!("m{i}x word")), Some((100 + i, i as u64))); }
        for n in [9, 7, 6, 5, 1] {
            said.keep(n);
            assert_eq!(said.count(), n);
            say(&mut said, 50);
            said.fit();
            assert_eq!((at(&said, "word"), at(&said, &format!("m{n}x")), at(&said, "m0x")), (Some((100 + n, 50)), None, Some((100, 0))), "{n}");
        }
        said.keep(0);
        said.fit();
        assert_eq!((said.count(), at(&said, "word")), (0, None));
    }

    /// Puts the room back, however the test ends.
    struct Room;
    impl Room { fn of(bytes: usize) -> Self { ROOM.store(bytes, Ordering::Relaxed); Self } }
    impl Drop for Room { fn drop(&mut self) { ROOM.store(48 << 20, Ordering::Relaxed); } }

    #[test]
    fn a_history_that_has_no_room_is_found_all_the_same() {
        let (data, p, _store) = bench();
        for n in 0..12u64 {
            let id = chat(&p, &format!("c{n}"), &format!("chat {n} says {}", "many words ".repeat(200)), reply(&format!("answer n{n}x"), 100 + n));
            for i in 0..20 { recall::archive(data.path(), &id, i, &user(&format!("old o{n}x{i}x"), i)).unwrap(); }
            store::update_chat(&id, |c| { c.recall_archived = 20; Ok(()) }).unwrap();
        }
        let held = || WORDS.lock().unwrap().as_ref().unwrap().values().map(|w| w.older.size() + w.recent.size()).sum::<usize>();
        let queries = ["answer", "says chat", "old", "o3x7x", "n5x", "o11x19x answer", "nowhere", "old o0x0x"];
        let all: Vec<_> = queries.iter().map(|q| ask(q)).collect();
        assert_eq!((all[0].len(), &all[3], &all[4], all[5].len()), (12, &vec!["c3 7".to_owned()], &vec!["c5 21".to_owned()], 1));
        let whole = held();
        for room in [0, whole / 3] {
            let _room = Room::of(room);
            *WORDS.lock().unwrap() = None;
            for (query, expected) in queries.iter().zip(&all) {
                assert_eq!(&ask(query), expected, "{query} with {room}");
                assert!(held() <= room, "{} of {room}", held());
            }
            // Which chats lack a word is known without their words.
            assert!(!ask_for("nowhere o3x7x", Duration::ZERO).more && ask_for("nowhere", Duration::ZERO).hits.is_empty());
            // With little time for each, the same search comes to an end, and what it saw does not start over.
            let (mut found, mut rounds) = (ask_for("old o7x", Duration::from_micros(300)), 1);
            while found.more { assert!(rounds < 5000); rounds += 1; found = ask_for("old o7x", Duration::from_micros(300)); }
            assert_eq!(found.hits.iter().map(|h| h.message).collect::<Vec<_>>(), [19]);
        }
        // A change is seen, room or not.
        let _room = Room::of(0);
        assert!(ask("brandnew").is_empty());
        store::start_turn(Some(&store::inspect_chats(|c, _| c[0].id.clone())), &[], None, &p, "", [user("brandnew", 500), reply("ok", 500)], None).unwrap();
        assert_eq!(ask("brandnew").len(), 1);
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
        // The memory of this process that is its own, where Linux says so.
        let own = || std::fs::read_to_string("/proc/self/status").ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("RssAnon:")?.trim().strip_suffix(" kB")?.parse::<usize>().ok())).unwrap_or(0) / 1024;
        let timed = |query: &str| {
            let (t, mut rounds) = (Instant::now(), 1);
            let mut found = ask_for(query, READ);
            let first = t.elapsed();
            while found.more { rounds += 1; found = ask_for(query, READ); }
            println!("{query}: {first:?}, all after {:?} in {rounds}, {} hits", t.elapsed(), found.hits.len());
        };
        let report = || {
            let (before, whole) = (own(), Instant::now());
            timed("w1eefrd1");
            let size: usize = WORDS.lock().unwrap().as_ref().unwrap().values().map(|w| w.older.size() + w.recent.size()).sum();
            println!("all read after {:?}: {} MB of words, the process {before} MB before and {} MB now", whole.elapsed(), size >> 20, own());
            for query in ["w", "w1", "w1ee", "src file3.rs", "w1eefrd1 w2", "nowhere at all", "rd1 rd2 rd3 zzz", "w1f rd3 w2a w31", "w1f rd3 zzz"] { timed(query); }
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
