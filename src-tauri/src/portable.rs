//! Export and import (Settings, Storage and privacy): everything of the user's in one JSON file, to keep or to take
//! to another computer.
//!
//! The file holds projects, chats with their messages and older messages, settings, schedules, global
//! instructions and memory. It never holds a Google sign-in, a token, a relay secret, the connection
//! file, permission rules or approvals, and no pictures, attachments or other files. It is written one
//! chat at a time.
//!
//! An import only adds. The file is not trusted: it is read with limits, one chat at a time, through the
//! same types as the app's own files, and `clean` keeps only the fields of a chat that are words. Ids from the file
//! name files here, so they must be ones the app could have made. A folder from the file is used only
//! after the checks of Add project, and one that was not chosen on this computer is kept as a name alone.
//! Nothing is written before the whole file was read and checked.
use crate::{agent_files::{self, Source}, agents, chat::recall, schedules, store::{self, Chat, Message, Project}};
use serde::{de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor}, Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell}, collections::{HashMap, HashSet}, fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write}, path::{Component, Path, PathBuf}, sync::Mutex,
};
use tauri::{AppHandle, Webview};

/// The file's format. A higher number is a file this version cannot read.
const FORMAT: u64 = 1;
const MAX_PROJECTS: usize = 500;
/// Messages a chat keeps itself (store.rs `trim_messages`); a file's chat never has more.
const MAX_MESSAGES: usize = 202;
/// Each older message is a file of its own (recall.rs).
const MAX_EARLIER: usize = 50_000;
/// Records of subagents that an import adds at most. An app keeps 200 (agents.rs).
const MAX_RECORDS: usize = 200;
/// Settings that say how the app behaves. Those that allow something (permission rules, the local bridge,
/// switching accounts) and those about this computer's setup stay out, in both directions.
const SETTINGS: [&str; 15] = [
    "subagents", "notifications", "keepAwake", "awakeAfter", "compactAt", "compactSnapshot",
    "updateCheck", "closeToTray", "notebooks", "wakeChats", "goOnAfterLimit", "ownCopies",
    "lookInChats", "suggestNotes", "answerStyle",
];

#[derive(Clone, Copy)]
struct Limits {
    file: u64,
    /// What one chat may weigh ([`Meter`]), and what all chats that are kept may weigh together.
    chat: u64,
    all: u64,
}
const LIMITS: Limits = Limits { file: 1 << 30, chat: 256 << 20, all: 2 << 30 };

const NOT_EXPORT: &str = "This is not a Progravity export.";
const NEWER: &str = "This file was made by a newer version of Progravity. Update Progravity on this computer, then import it.";
const DAMAGED: &str = "This file is damaged, so nothing was imported.";
const TOO_LARGE: &str = "This file is larger than Progravity can import, so nothing was imported.";
const CHAT_TOO_LARGE: &str = "A chat in this file is too large to import, so nothing was imported.";
const UNREADABLE: &str = "This file could not be read, so nothing was imported.";

// ---------- what the file holds ----------

#[derive(Clone, Serialize, Deserialize)]
struct SavedProject {
    id: String,
    name: String,
    path: String,
    #[serde(default = "yes")]
    instructions: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    memory: Option<String>,
}
fn yes() -> bool { true }

/// A chat without its subagents: the messages in it, and the older ones that left it (recall.rs).
#[derive(Serialize, Deserialize)]
struct SavedChat {
    chat: Chat,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier: Vec<Message>,
}

#[derive(Serialize, Deserialize)]
struct Group {
    main: SavedChat,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    subagents: Vec<SavedChat>,
    #[serde(default)]
    jobs: agents::Kept,
}

/// Everything but the chats.
#[derive(Default)]
struct Rest {
    app: String,
    at: u64,
    projects: Vec<SavedProject>,
    settings: Option<Value>,
    /// The window's own choices (theme, text size), which only the UI knows and checks.
    look: Option<Value>,
    schedules: Vec<Value>,
    instructions: Option<String>,
    memory: Option<String>,
}

// ---------- what of a chat leaves or enters ----------

/// Only what the chat says. Used in both directions: what an export leaves out, an import never takes.
fn clean(saved: SavedChat) -> Result<SavedChat, String> {
    if !store::valid_chat_id(&saved.chat.id) || saved.chat.messages.len() > MAX_MESSAGES { return Err(DAMAGED.into()); }
    if saved.earlier.len() > MAX_EARLIER { return Err(CHAT_TOO_LARGE.into()); }
    let mut chat = saved.chat.only_words();
    chat.messages = chat.messages.into_iter().map(clean_message).collect::<Result<_, _>>()?;
    let earlier: Vec<_> = saved.earlier.into_iter().map(clean_message).collect::<Result<_, _>>()?;
    chat.recall_archived = earlier.len() as u64;
    Ok(SavedChat { chat, earlier })
}

/// A field not named here stays out. The note about an account does: it holds the account's name.
fn clean_message(m: Message) -> Result<Message, String> {
    let known = match m.role.as_str() {
        "user" | "gemini" => m.blocks.is_array() || m.blocks.is_null(),
        "bang" => m.blocks.is_object(),
        _ => false,
    };
    if !known || m.id.len() > 64 || !m.id.bytes().all(|b| b.is_ascii_alphanumeric()) { return Err(DAMAGED.into()); }
    let mut m = Message {
        time: m.time, done: m.done, id: m.id, role: m.role, text: m.text, blocks: m.blocks, partial: m.partial, format: m.format, tools: m.tools,
        segments: m.segments, error: m.error, continued: m.continued, skills: m.skills, sources: m.sources, searched: m.searched, searches: m.searches,
        mode: m.mode, mentions: m.mentions, instructions: m.instructions, user_responses: m.user_responses, tokens: m.tokens,
        tokens_estimated: m.tokens_estimated, bang_context: m.bang_context, wake: m.wake, said: m.said, made: m.made, undone: m.undone,
        files: m.files.iter().filter_map(|f| Some(json!({ "name": f["name"].as_str()?, "size": f["size"].as_u64().unwrap_or(0), "image": f["image"] == true }))).collect(),
        ..Default::default()
    };
    without_pictures(&mut m.blocks);
    for step in &mut m.tools { clean_step(step)?; }
    // A note offered on another computer is no offer here.
    m.note_answer = m.suggested_note().map(|_| false);
    let steps = m.tools.len() as u64;
    let segments = m.segments.take().and_then(|mut s| Some((s.get_mut("answer")?.take(), std::mem::take(s.get_mut("work")?.as_array_mut()?))));
    m.segments = segments.and_then(|(mut answer, work)| {
        without_pictures(&mut answer);
        let work = work.into_iter().map(|mut part| {
            if let Some(blocks) = part.get_mut("blocks") { without_pictures(blocks); }
            let known = part["blocks"].is_array() || part["tool"].as_u64().is_some_and(|i| i < steps);
            known.then(|| if part["blocks"].is_array() { json!({ "blocks": part["blocks"] }) } else { json!({ "tool": part["tool"] }) })
        }).collect::<Option<Vec<_>>>()?;
        answer.is_array().then(|| json!({ "work": work, "answer": answer }))
    });
    Ok(m)
}

/// Previews and generated images are files of this computer. Each leaves a line in its place.
fn without_pictures(blocks: &mut Value) {
    for block in blocks.as_array_mut().into_iter().flatten() {
        if block["t"] == "img" { *block = json!({ "t": "p", "c": [{ "s": "[A picture that is not part of the export]", "i": true }] }); }
    }
}

fn clean_step(step: &mut Value) -> Result<(), String> {
    let step = step.as_object_mut().filter(|s| s.get("name").is_some_and(Value::is_string)).ok_or(DAMAGED)?;
    step.retain(|key, _| matches!(key.as_str(), "name" | "args" | "ok" | "summary" | "detail" | "ms" | "time" | "denialReason" | "created" | "saved"
        | "steered" | "read_paths" | "command_session" | "command_tail" | "command_stopped" | "command_stop_message" | "research"));
    if let Some(Value::Object(research)) = step.get_mut("research") {
        // An open one can be started or changed, so it comes as an ended one without its Google chat.
        research.retain(|key, _| matches!(key.as_str(), "id" | "state" | "path" | "question" | "files" | "plan" | "eta" | "changes" | "sources"));
        research.insert("told".into(), true.into());
        if !matches!(research.get("state").and_then(Value::as_str), Some("done" | "failed")) { research.insert("state".into(), "cancelled".into()); }
    } else {
        step.remove("research");
    }
    Ok(())
}

/// What makes two copies of a chat the same: each message as it is kept once it leaves the chat, so one
/// that has moved to the older messages since is still the same. The app may count its tokens again, and the
/// user may undo an edit.
fn prints(saved: &SavedChat) -> Vec<[u8; 32]> {
    saved.earlier.iter().chain(&saved.chat.messages).map(|m| {
        let m = Message { tokens: None, tokens_estimated: false, made: vec![], undone: Default::default(), knows: Default::default(), noticed: vec![], auto_check: None, note_answer: None, ..recall::plain(m) };
        Sha256::digest(json!(m).to_string()).into()
    }).collect()
}

/// A chat of this computer in the file's form, and how many of its older messages could not be read.
fn saved_chat(root: &Path, chat: Chat) -> Result<(SavedChat, u64), String> {
    let earlier: Vec<Message> = (0..chat.recall_archived).filter_map(|i| recall::archived(root, &chat, i)).collect();
    let missing = chat.recall_archived - earlier.len() as u64;
    Ok((clean(SavedChat { chat, earlier })?, missing))
}

// ---------- export ----------

#[derive(Serialize)]
pub struct Exported {
    path: String,
    bytes: u64,
    chats: usize,
    /// What could not be read and is missing in the file, in the user's words.
    notes: Vec<String>,
}

fn write_export(out: &mut impl Write, root: &Path, home: &Source, look: &Value, notes: &mut Vec<String>, chat_limit: u64) -> Result<usize, String> {
    let failed = |e: serde_json::Error| if e.is_io() { io::Error::from(e).kind().to_string() } else { "a chat could not be encoded".into() };
    let io = |e: io::Error| e.kind().to_string();
    let mut text = |what: &str, read: Result<Option<String>, String>| read.unwrap_or_else(|e| { notes.push(format!("{what} are not in the file: {e}")); None });
    let instructions = text("The global instructions", agent_files::instructions(home));
    let memory = text("The global memory notes", agent_files::memory::notes(home, None));
    let projects: Vec<_> = store::projects().into_iter().filter(|p| !p.plain).map(|p| SavedProject {
        memory: text(&format!("The memory notes of {}", p.name), agent_files::memory::notes(home, Some(&p.id))),
        id: p.id, name: p.name, path: p.path, instructions: p.instructions_enabled }).collect();
    let mut settings = json!(crate::api::settings());
    if let Some(settings) = settings.as_object_mut() { settings.retain(|key, _| SETTINGS.contains(&key.as_str())); }
    write!(out, "{{\"progravity_export\":{FORMAT}").map_err(io)?;
    for (key, value) in [("app", json!(env!("CARGO_PKG_VERSION"))), ("at", json!(store::now())), ("projects", json!(projects)), ("settings", settings),
        ("look", look.clone()), ("schedules", json!(schedules::portable())), ("instructions", json!(instructions)), ("memory", json!(memory))]
    {
        write!(out, ",\n\"{key}\":").map_err(io)?;
        serde_json::to_writer(&mut *out, &value).map_err(failed)?;
    }
    write!(out, ",\n\"chats\":[").map_err(io)?;
    let ids: Vec<String> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.parent.is_none() && c.harness_run.is_none()).map(|c| c.id.clone()).collect());
    let mut written = 0;
    // What is missing: chats, subagents' chats, and older messages.
    let (mut chats, mut subagents, mut messages) = (Missing::default(), Missing::default(), Missing::default());
    for id in ids {
        // One at a time: a chat deleted meanwhile is left out.
        let mut take = |id: &str, title: &str, missing: &mut Missing| -> Result<Option<SavedChat>, String> {
            let chat = match store::open_chat(id) {
                Ok(chat) => chat,
                Err(_) => { if store::chat_exists(id) { missing.add(1, title); } return Ok(None) }
            };
            let (saved, gone) = saved_chat(root, chat)?;
            if !fits(&saved, chat_limit) {
                notes.push(format!("The chat “{}” was too large to export.", saved.chat.title));
                return Ok(None);
            }
            messages.add(gone, title);
            Ok(Some(saved))
        };
        let title = store::chat_title(&id).unwrap_or_default();
        let Some(main) = take(&id, &title, &mut chats)? else { continue };
        let children: Vec<String> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.parent.as_ref() == Some(&id)).map(|c| c.id.clone()).collect());
        let subagents = children.iter().filter_map(|id| take(id, &title, &mut subagents).transpose()).collect::<Result<_, _>>()?;
        let group = Group { main, subagents, jobs: Default::default() };
        let ids = group.subagents.iter().map(|s| (s.chat.id.clone(), s.chat.id.clone())).collect();
        let group = Group { jobs: agents::kept(std::slice::from_ref(&id)).pop().map(|(_, jobs)| jobs.portable(&id, &id, &ids)).unwrap_or_default(), ..group };
        out.write_all(if written == 0 { b"\n" } else { b",\n" }).map_err(io)?;
        serde_json::to_writer(&mut *out, &group).map_err(failed)?;
        written += 1;
    }
    out.write_all(b"\n]}\n").map_err(io)?;
    notes.extend([chats.say("chat"), subagents.say("subagent's chat"), messages.say("older message")].into_iter().flatten());
    Ok(written)
}

/// Something of the history that an export could not read: how much, and in which chats.
#[derive(Default)]
struct Missing { n: u64, titles: Vec<String> }

impl Missing {
    fn add(&mut self, n: u64, title: &str) {
        self.n += n;
        if n > 0 && self.titles.last().is_none_or(|last| last != title) { self.titles.push(title.into()); }
    }

    fn say(&self, what: &str) -> Option<String> {
        let named: Vec<String> = self.titles.iter().take(3).map(|t| format!("\"{}\"", crate::chat::bin::short(t))).collect();
        let more = match self.titles.len() - named.len() { 0 => String::new(), n => format!(" and {n} more") };
        let chats = format!("{}{more}", named.join(", "));
        match self.n {
            0 => None,
            1 => Some(format!("1 {what} could not be read, so it is not in the file: {chats}.")),
            n => Some(format!("{n} {what}s could not be read, so they are not in the file: {chats}.")),
        }
    }
}

/// Write the export into `folder` under a name of its own: never over a file that is there, and under its
/// name only once it is whole.
fn export_to(folder: &Path, home: &Source, look: &Value) -> Result<Exported, String> {
    let root = store::folder()?;
    let folder = folder.canonicalize().map_err(|_| "This folder could not be opened.")?;
    if !folder.is_dir() { return Err("Choose a folder for the export.".into()); }
    if crate::tools::check_project_root(&folder).is_err() { return Err("Choose a folder outside the app's own: uninstalling can delete that one.".into()); }
    let stem = format!("Progravity export {}", agent_files::memory::local_date());
    let could_not = |e: String| format!("The export could not be written ({e}). Check free space and access to the folder, then try again.");
    let stage = folder.join(format!(".{stem}-{}.part", store::new_id()));
    let result = (|| {
        let file = File::create_new(&stage).map_err(|e| could_not(e.kind().to_string()))?;
        let mut out = BufWriter::with_capacity(1 << 20, file);
        let mut notes = vec![];
        let chats = write_export(&mut out, &root, home, look, &mut notes, LIMITS.chat).map_err(could_not)?;
        let file = out.into_inner().map_err(|e| could_not(e.error().kind().to_string()))?;
        file.sync_all().map_err(|e| could_not(e.kind().to_string()))?;
        let bytes = file.metadata().map_or(0, |m| m.len());
        // A backup must fit the same per-chat and total budgets on an empty installation.
        let mut remaining = LIMITS.all;
        read(&file, &LIMITS, |_, weight| {
            remaining = remaining.checked_sub(weight).ok_or(TOO_LARGE)?;
            Ok(())
        }).map_err(|e| format!("The export could not be saved because it could not be imported. {e}"))?;
        drop(file);
        for n in 1..100 {
            let path = folder.join(if n == 1 { format!("{stem}.json") } else { format!("{stem} ({n}).json") });
            match store::put_in_place(&stage, &path, true) {
                Ok(()) => return Ok(Exported { path: crate::browse::display_path(&path), bytes, chats, notes }),
                Err(_) if path.exists() => {}
                Err(e) => return Err(could_not(e.kind().to_string())),
            }
        }
        Err("This folder already has a hundred exports from today. Choose another one.".into())
    })();
    if result.is_err() { let _ = fs::remove_file(&stage); }
    result
}

// ---------- reading ----------

/// Counts what is read against a budget, as what it will weigh in memory: every value costs far more than
/// its comma, so a small file of nothing but commas cannot fill the memory.
#[derive(Default)]
struct Cost { quoted: bool, escaped: bool, bytes: u64 }

impl Write for Cost {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for &b in buf {
            self.bytes += 1;
            if self.escaped { self.escaped = false; }
            else if self.quoted && b == b'\\' { self.escaped = true; }
            else if b == b'"' { self.quoted = !self.quoted; }
            else if !self.quoted && matches!(b, b',' | b'[' | b'{' | b':') { self.bytes += 63; }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

fn fits(chat: &SavedChat, limit: u64) -> bool {
    let mut cost = Cost::default();
    serde_json::to_writer(&mut cost, chat).is_ok() && cost.bytes <= limit
}

struct Meter<R> { inner: R, left: std::rc::Rc<Cell<u64>>, empty: std::rc::Rc<Cell<bool>>, cost: Cost }
impl<R: Read> Read for Meter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.cost.write_all(&buf[..n])?;
        let cost = std::mem::take(&mut self.cost.bytes);
        match self.left.get().checked_sub(cost) {
            Some(left) => { self.left.set(left); Ok(n) }
            None => { self.empty.set(true); Err(io::Error::other("too large")) }
        }
    }
}

/// Reads the file's one object. Each part gets the budget anew, and each chat goes to `chat` as soon as it
/// is read, with its weight.
struct Reader<'a> {
    chat: &'a mut dyn FnMut(Group, u64) -> Result<(), String>,
    refill: &'a dyn Fn(bool) -> u64,
    /// What went wrong, in the user's words.
    said: &'a RefCell<Option<String>>,
    /// The file said that it is an export.
    known: &'a Cell<bool>,
}

impl Reader<'_> {
    fn refuse<E: de::Error>(&self, text: &str) -> E {
        self.said.borrow_mut().get_or_insert_with(|| text.into());
        E::custom("refused")
    }
}

impl<'de> DeserializeSeed<'de> for &mut Reader<'_> {
    type Value = Rest;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Rest, D::Error> { d.deserialize_map(self) }
}

impl<'de> Visitor<'de> for &mut Reader<'_> {
    type Value = Rest;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("an export") }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Rest, A::Error> {
        let mut rest = Rest::default();
        if map.next_key::<String>().ok().flatten().as_deref() != Some("progravity_export") { return Err(self.refuse(NOT_EXPORT)); }
        match map.next_value::<Value>()?.as_u64() {
            Some(FORMAT) => {}
            Some(n) if n > FORMAT => return Err(self.refuse(NEWER)),
            _ => return Err(self.refuse(NOT_EXPORT)),
        }
        self.known.set(true);
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            (self.refill)(false);
            if !seen.insert(key.clone()) { return Err(self.refuse(DAMAGED)); }
            match key.as_str() {
                "app" => rest.app = map.next_value()?,
                "at" => rest.at = map.next_value()?,
                "projects" => rest.projects = map.next_value()?,
                "settings" => rest.settings = map.next_value()?,
                "look" => rest.look = map.next_value()?,
                "schedules" => rest.schedules = map.next_value()?,
                "instructions" => rest.instructions = map.next_value()?,
                "memory" => rest.memory = map.next_value()?,
                "chats" => map.next_value_seed(Chats(&mut *self))?,
                _ => { map.next_value::<IgnoredAny>()?; }
            }
        }
        Ok(rest)
    }
}

struct Chats<'a, 'b>(&'a mut Reader<'b>);
impl<'de> DeserializeSeed<'de> for Chats<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> { d.deserialize_seq(self) }
}
impl<'de> Visitor<'de> for Chats<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("a list of chats") }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        loop {
            (self.0.refill)(true);
            let group = seq.next_element::<Group>()?;
            let weight = (self.0.refill)(false);
            let Some(group) = group else { return Ok(()) };
            (self.0.chat)(group, weight).map_err(|e| self.0.refuse(&e))?;
        }
    }
}

/// Read the whole file and check every part of it. `chat` gets each chat once it is clean.
fn read(file: &File, limits: &Limits, mut chat: impl FnMut(Group, u64) -> Result<(), String>) -> Result<Rest, String> {
    use std::io::Seek;
    let mut file = file;
    if file.metadata().map_err(|_| UNREADABLE)?.len() > limits.file { return Err(TOO_LARGE.into()); }
    file.rewind().map_err(|_| UNREADABLE)?;
    let (left, empty) = (std::rc::Rc::new(Cell::new(limits.chat)), std::rc::Rc::new(Cell::new(false)));
    let (said, known, budget) = (RefCell::new(None), Cell::new(false), left.clone());
    let refill = |group: bool| {
        let left = budget.replace(if group { limits.all } else { limits.chat });
        if group { 0 } else { limits.all.saturating_sub(left) }
    };
    let mut take = |group: Group, weight| {
        if weight > limits.chat && std::iter::once(&group.main).chain(&group.subagents).any(|c| !fits(c, limits.chat)) {
            return Err(CHAT_TOO_LARGE.into());
        }
        let subagents = group.subagents.into_iter().map(clean).collect::<Result<_, _>>()?;
        chat(Group { main: clean(group.main)?, subagents, jobs: group.jobs }, weight)
    };
    let meter = Meter { cost: Cost::default(), inner: BufReader::with_capacity(1 << 20, file.take(limits.file)), left, empty: empty.clone() };
    let mut de = serde_json::Deserializer::from_reader(meter);
    let mut reader = Reader { chat: &mut take, refill: &refill, said: &said, known: &known };
    let rest = reader.deserialize(&mut de).and_then(|rest| de.end().map(|()| rest)).map_err(|e| {
        if let Some(said) = said.borrow_mut().take() { return said; }
        match e.classify() {
            _ if empty.get() => CHAT_TOO_LARGE.into(),
            serde_json::error::Category::Io => UNREADABLE.into(),
            _ if !known.get() => NOT_EXPORT.into(),
            _ => DAMAGED.to_string(),
        }
    })?;
    if rest.projects.len() > MAX_PROJECTS || rest.app.len() > 64 { return Err(DAMAGED.into()); }
    Ok(rest)
}

/// Open the chosen file, held against other writers while it is read twice.
fn open(path: &Path) -> Result<File, String> {
    const SHARE_READ: u32 = 1;
    path.canonicalize().map_err(|e| e.to_string()).and_then(|path| crate::tools::open_plain_file(&path, SHARE_READ))
        .map(|(file, _)| file).map_err(|_| "This file could not be opened.".into())
}

// ---------- import ----------

/// Whether a path from the file may be looked at: a plain folder on a drive of this computer. A network
/// path is never touched, since only asking for it already signs in there.
fn local_folder(path: &str) -> bool {
    let p = Path::new(path);
    if path.len() > 1024 || path.chars().any(char::is_control) || !p.is_absolute() || crate::tools::check_project_root(p).is_err() { return false; }
    let mut folders = 0;
    for part in p.components() {
        match part {
            Component::Prefix(prefix) => if !matches!(prefix.kind(), std::path::Prefix::Disk(_)) { return false; },
            Component::RootDir => {}
            Component::Normal(name) => { if cfg!(windows) && name.to_string_lossy().contains(':') { return false; } folders += 1; }
            Component::CurDir | Component::ParentDir => return false,
        }
    }
    folders > 0
}

/// The project here with this folder.
fn here(path: &str) -> Option<Project> {
    store::projects().into_iter().find(|p| !p.plain && p.path.eq_ignore_ascii_case(path))
}

/// Where a project of the file can work on this computer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Folder {
    /// A project here has it.
    Here,
    /// The folder is here, and can be a project's.
    Found,
    /// It is not here: the project says so until the user adds the right one.
    Missing,
    /// No project can have it, so its chats go under Chats.
    None,
}

/// What becomes of a project's folder in the file, unless the user chooses another one.
fn folder_of(path: &str) -> (Folder, String) {
    if here(path).is_some() { return (Folder::Here, path.into()); }
    if !local_folder(path) { return (Folder::None, path.into()); }
    match crate::api::project_folder(path) {
        Ok(path) if here(&path).is_some() => (Folder::Here, path),
        Ok(path) => (Folder::Found, path),
        Err(_) if Path::new(path).symlink_metadata().is_ok() => (Folder::None, path.into()),
        Err(_) => (Folder::Missing, path.into()),
    }
}

/// What a file holds, compared with what is here (the dialog before an import).
#[derive(Serialize)]
pub struct Check {
    app: String,
    at: u64,
    /// Chats to add, and those already here.
    new: usize,
    same: usize,
    projects: Vec<CheckedProject>,
    settings: bool,
    schedules: usize,
    instructions: bool,
    memory: bool,
}

#[derive(Serialize)]
struct CheckedProject { id: String, name: String, path: String, folder: Folder, chats: usize }

/// The user's answers in that dialog.
#[derive(Default, Deserialize)]
pub struct Choices {
    /// By the project's id in the file: a folder to use instead of the one in it.
    folders: HashMap<String, String>,
    settings: bool,
    schedules: bool,
    instructions: bool,
}

#[derive(Debug, Serialize)]
pub struct Imported {
    chats: usize,
    same: usize,
    projects: usize,
    schedules: usize,
    look: Option<Value>,
    /// What came out differently, in the user's words.
    notes: Vec<String>,
}

/// A chat of the file that is not here: its place in the file, and the ids it and its subagents get here.
struct New { at: usize, project: String, weight: u64, ids: HashMap<String, String> }

/// Compare the file with the history: a chat that is here with every message of it stays as it is, and
/// one with other messages is added under a new id.
fn compare(file: &File, limits: &Limits) -> Result<(Rest, Vec<New>, usize), String> {
    let root = store::folder()?;
    let (mut new, mut same, mut at) = (Vec::new(), 0, 0);
    // Windows takes two names that differ only in case for one file.
    let mut taken: HashSet<String> = store::inspect_chats(|chats, _| chats.iter().map(|c| c.id.to_ascii_lowercase()).chain(crate::chat::bin::ids().iter().map(|id| id.to_ascii_lowercase())).collect());
    let rest = read(file, limits, |group, weight| {
        at += 1;
        let chat = &group.main.chat;
        if store::chat_kept(&chat.id) {
            // Also a copy that got a new id when this file was imported before.
            let like: Vec<String> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.parent.is_none() && (c.id == chat.id || c.title == chat.title)).map(|c| c.id.clone()).collect());
            let mine = prints(&group.main);
            for like in like.iter().filter_map(|id| store::chat(id)) {
                if prints(&saved_chat(&root, like)?.0).starts_with(&mine) { same += 1; return Ok(()); }
            }
        }
        let mut ids = HashMap::new();
        for chat in std::iter::once(&group.main).chain(&group.subagents).map(|s| &s.chat) {
            let mut id = chat.id.clone();
            while store::chat_kept(&id) || !taken.insert(id.to_ascii_lowercase()) { id = store::new_id(); }
            if ids.insert(chat.id.clone(), id).is_some() { return Err(DAMAGED.into()); }
        }
        new.push(New { at, project: chat.project.clone(), weight, ids });
        Ok(())
    })?;
    let ids: HashSet<&str> = rest.projects.iter().map(|p| p.id.as_str()).chain([store::PLAIN]).collect();
    if ids.len() != rest.projects.len() + 1 { return Err(DAMAGED.into()); }
    if new.iter().map(|n| n.weight).sum::<u64>() > limits.all { return Err(TOO_LARGE.into()); }
    Ok((rest, new, same))
}

fn target<'a>(to: &'a HashMap<String, String>, project: &str) -> &'a str { to.get(project).map_or(store::PLAIN, String::as_str) }

/// Where each project of the file goes: one that is here, or a new one to add with the chats.
fn projects(rest: &Rest, choices: &Choices, notes: &mut Vec<String>) -> Result<(HashMap<String, String>, Vec<Project>), String> {
    let mut to = HashMap::new();
    let mut add: Vec<Project> = vec![];
    for p in &rest.projects {
        let path = match choices.folders.get(&p.id) {
            Some(folder) => crate::api::project_folder(folder).map_err(|e| format!("{}: {e}", name(&p.name)))?,
            None => match folder_of(&p.path) {
                (Folder::None, _) => {
                    notes.push(format!("{} has a folder that cannot be used here, so its chats are under Chats.", name(&p.name)));
                    continue;
                }
                (_, path) => path,
            },
        };
        let known = here(&path).or_else(|| add.iter().find(|a| a.path.eq_ignore_ascii_case(&path)).cloned());
        let project = known.unwrap_or_else(|| {
            add.push(Project { name: name(&p.name), instructions_enabled: p.instructions, ..Project::new(store::new_id(), path) });
            add[add.len() - 1].clone()
        });
        to.insert(p.id.clone(), project.id);
    }
    Ok((to, add))
}

fn check(path: &Path, limits: &Limits) -> Result<Check, String> {
    let (rest, new, same) = compare(&open(path)?, limits)?;
    let mut chats = HashMap::<_, usize>::new();
    for n in &new { *chats.entry(n.project.clone()).or_default() += 1; }
    let line = |s: &str| s.chars().filter(|c| !c.is_control()).take(1024).collect::<String>();
    Ok(Check {
        app: line(&rest.app), at: rest.at, new: new.len(), same,
        projects: rest.projects.iter().map(|p| CheckedProject { id: p.id.clone(), name: name(&p.name), path: line(&p.path),
            folder: folder_of(&p.path).0, chats: chats.get(&p.id).copied().unwrap_or(0) }).collect(),
        settings: rest.settings.is_some(), schedules: rest.schedules.len(), instructions: rest.instructions.is_some_and(|t| !t.trim().is_empty()),
        memory: rest.memory.iter().chain(rest.projects.iter().filter_map(|p| p.memory.as_ref())).any(|t| !t.trim().is_empty()),
    })
}

fn name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    if name.trim().is_empty() { "Imported project".into() } else { name }
}

/// Chats on their way in: the older messages they already have on disk are not a deleted chat's.
static COMING: Mutex<Vec<String>> = Mutex::new(Vec::new());
pub(crate) fn coming(id: &str) -> bool { COMING.lock().unwrap().iter().any(|c| c == id) }
struct Coming;
impl Drop for Coming { fn drop(&mut self) { COMING.lock().unwrap().clear(); } }

/// Add the file's chats and projects, and then what the user ticked. Until the chats are saved nothing is
/// changed that a failure does not take back.
fn import(path: &Path, home: &Source, choices: &Choices, account: &str, limits: &Limits, apply: impl FnOnce(&Value) -> Result<(), String>) -> Result<Imported, String> {
    let root = store::folder()?;
    let file = open(path)?;
    let (rest, new, same) = compare(&file, limits)?;
    let mut notes = vec![];
    let (to, add) = projects(&rest, choices, &mut notes)?;
    let new: HashMap<usize, New> = new.into_iter().map(|n| (n.at, n)).collect();
    let new_projects = add.len();
    let coming = Coming;
    *COMING.lock().unwrap() = new.values().flat_map(|n| n.ids.values()).cloned().collect();
    let (mut chats, mut jobs, mut records, mut at) = (Vec::<Chat>::new(), Vec::new(), 0, 0);
    let added = read(&file, limits, |group, _| {
        at += 1;
        let Some(new) = new.get(&at) else { return Ok(()) };
        let old = group.main.chat.id.clone();
        let project = target(&to, &group.main.chat.project);
        let parent = new.ids.get(&old).ok_or(DAMAGED)?;
        for (i, saved) in std::iter::once(group.main).chain(group.subagents).enumerate() {
            let mut chat = saved.chat;
            chat.id = new.ids.get(&chat.id).ok_or(DAMAGED)?.clone();
            chat.parent = (i > 0).then(|| parent.clone());
            chat.account_id = account.into();
            chat.moved_to(project);
            chat.leave_gemini(store::Detached::Import);
            recall::remove(&root, &chat.id);
            for (i, message) in saved.earlier.iter().enumerate() { recall::archive(&root, &chat.id, i as u64, message)?; }
            chats.push(chat);
        }
        // The oldest records make room as anywhere (agents.rs), and a list of them fills no memory here.
        let kept = group.jobs.portable(&old, parent, &new.ids);
        records += kept.len();
        if records <= MAX_RECORDS { jobs.push((parent.clone(), project.to_owned(), kept)); }
        Ok(())
    }).and_then(|_| {
        for (parent, project, kept) in &jobs { agents::put_back(parent, project, kept); }
        store::add_chats(add, std::mem::take(&mut chats))
    });
    if let Err(e) = added {
        for id in new.values().flat_map(|n| n.ids.values()) { recall::remove(&root, id); }
        agents::forget(|job| jobs.iter().any(|(parent, ..)| *parent == job.parent));
        return Err(if [DAMAGED, UNREADABLE].contains(&e.as_str()) { "This file changed while it was read, so nothing was imported.".into() } else { e });
    }
    drop(coming);
    let mut look = None;
    if choices.settings {
        if let Some(Err(e)) = rest.settings.as_ref().map(apply) { notes.push(format!("The settings were not imported: {e}")); }
        look = rest.look;
    }
    let (all, mut schedules) = (rest.schedules.len(), 0);
    if choices.schedules && all > 0 {
        match schedules::import(rest.schedules, |project| if project == store::PLAIN { Some(store::PLAIN) } else { to.get(project).map(String::as_str) }) {
            Ok(n) => {
                schedules = n;
                if n < all { notes.push(format!("{} of {all} schedules were left out: they are here already, or cannot run here.", all - n)); }
            }
            Err(e) => notes.push(format!("The schedules were not imported: {e}")),
        }
    }
    if choices.instructions {
        if let Some(text) = &rest.instructions {
            match agent_files::add_instructions(home, text) {
                Ok(true) => {}
                Ok(false) => notes.push("The global instructions were left out: you have your own here.".into()),
                Err(e) => notes.push(format!("The global instructions were not imported: {e}")),
            }
        }
        let own = rest.projects.iter().filter_map(|p| Some((format!("The memory notes of {}", name(&p.name)), Some(to.get(&p.id)?.as_str()), p.memory.as_ref()?)));
        let global = rest.memory.iter().map(|text| ("The global memory notes".to_owned(), None, text));
        for (what, project, text) in global.chain(own) {
            if let Err(e) = agent_files::memory::add_notes(home, project, text) { notes.push(format!("{what} were not imported: {e}")); }
        }
    }
    crate::log::add(format!("portable: imported {} chats, {same} were here", new.len()));
    Ok(Imported { chats: new.len(), same, projects: new_projects, schedules, look, notes })
}

/// Settings out of a file over the ones here, but only the ones an export holds.
fn merged(settings: &Value) -> Result<crate::api::Settings, String> {
    let mut now = json!(crate::api::settings());
    for key in SETTINGS {
        if let Some(value) = settings.get(key) { now[key] = value.clone(); }
    }
    serde_json::from_value(now).map_err(|_| "they cannot be read".into())
}

// ---------- commands ----------

/// One export or import at a time.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Write everything of the user's into one file in the folder they chose. `look`: the window's own choices.
#[tauri::command]
pub async fn export_save(webview: Webview, folder: String, look: Value) -> Result<Exported, String> {
    crate::attach::main_only(&webview)?;
    let _busy = BUSY.lock().await;
    if look.to_string().len() > 4096 { return Err("The window's settings are too long to export.".into()); }
    tauri::async_runtime::spawn_blocking(move || export_to(Path::new(&folder), &Source::global()?, &look)).await.map_err(|e| e.to_string())?
}

/// Read a file the user picked and say what is in it. Changes nothing.
#[tauri::command]
pub async fn import_check(webview: Webview, path: String) -> Result<Check, String> {
    crate::attach::main_only(&webview)?;
    let _busy = BUSY.lock().await;
    tauri::async_runtime::spawn_blocking(move || check(Path::new(&path), &LIMITS)).await.map_err(|e| e.to_string())?
}

/// Import it with the user's choices.
#[tauri::command]
pub async fn import_run(app: AppHandle, webview: Webview, path: String, choices: Choices) -> Result<Imported, String> {
    crate::attach::main_only(&webview)?;
    let _busy = BUSY.lock().await;
    let _work = crate::update::project_work()?;
    let account = crate::accounts::active_id(&app);
    tauri::async_runtime::spawn_blocking(move || {
        import(&PathBuf::from(path), &Source::global()?, &choices, &account, &LIMITS, |settings| crate::api::settings_set(app, merged(settings)?))
    }).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{store::TEST_STORE, test_dir::{test_dir, TestDir}};

    struct Bench { data: TestDir, folder: TestDir, _store: std::sync::MutexGuard<'static, ()> }

    fn bench() -> Bench {
        let store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let b = Bench { data: test_dir(), folder: test_dir(), _store: store };
        b.open(b.data.path());
        b
    }

    impl Bench {
        fn open(&self, data: &Path) {
            agents::forget(|_| true);
            store::load(data.join("chats.json")).unwrap();
            schedules::load(data.join("schedules.json")).unwrap();
        }
        /// Another computer: an empty data folder.
        fn elsewhere(&self) -> TestDir {
            let data = test_dir();
            self.open(data.path());
            data
        }
        /// A file the user picked, with this text.
        fn file(&self, text: &str) -> PathBuf {
            let path = self.folder.path().join("picked.json");
            fs::write(&path, text).unwrap();
            path
        }
    }

    fn home(dir: &TestDir) -> Source { Source::project(dir.path()) }
    fn message(role: &str, text: &str) -> Message { Message { role: role.into(), id: if role == "gemini" { store::new_id() } else { String::new() }, text: text.into(), done: Some(2), ..Default::default() } }
    fn chat(project: &str, title: &str, parent: Option<&str>) -> String {
        store::start_turn(None, &[], parent, project, title, [message("user", &format!("ask {title}")), message("gemini", &format!("answer {title}"))], None).unwrap()
    }
    fn exported(b: &Bench, home: &Source) -> PathBuf {
        let done = export_to(b.folder.path(), home, &json!({ "theme": "dark" })).unwrap();
        assert_eq!(done.notes, Vec::<String>::new());
        PathBuf::from(done.path)
    }
    fn run(path: &Path, home: &Source, choices: &Choices) -> Result<Imported, String> { import(path, home, choices, "here", &LIMITS, |_| Ok(())) }
    fn add(path: &Path) -> Result<Imported, String> { run(path, &Source::project(path.parent().unwrap()), &Choices::default()) }
    fn all() -> Vec<Chat> {
        store::inspect_chats(|chats, _| chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>()).iter().filter_map(|id| store::chat(id)).collect()
    }
    fn titled(title: &str) -> Chat { all().into_iter().find(|c| c.title == title).unwrap_or_else(|| panic!("{title}")) }
    fn texts(chat: &Chat) -> Vec<String> { chat.messages.iter().map(|m| m.text.clone()).collect() }
    /// A small export by hand, with one chat.
    fn with_chat(chat: Value) -> String { json!({ "progravity_export": 1 }).to_string().replace('}', &format!(",\"chats\":[{chat}]}}")) }
    fn small(id: &str) -> Value {
        json!({ "main": { "chat": { "id": id, "project": "p", "title": "Small", "url": null, "updated": 5, "messages": [{ "role": "user", "text": "hello" }] } } })
    }

    #[test]
    fn an_export_brings_everything_to_an_empty_history_and_no_secret_with_it() {
        let b = bench();
        let (work, home_here) = (test_dir(), test_dir());
        let project = store::add_project(work.path().display().to_string()).id;
        store::edit_for_test(|projects, _| {
            let p = projects.iter_mut().find(|p| p.id == project).unwrap();
            p.permission_rules = serde_json::from_value(json!([{ "id": "r", "kind": "command", "pattern": "RULE-SECRET", "effect": "allow" }])).unwrap();
            p.approved_configs.insert("hooks.json".into(), "HASH-SECRET".into());
        });
        let long = chat(&project, "long", None);
        let child = chat(&project, "child", Some(&long));
        chat(store::PLAIN, "plain", None);
        for (i, text) in ["first of all", "an old answer"].iter().enumerate() {
            recall::archive(b.data.path(), &long, i as u64, &message(["user", "gemini"][i], text)).unwrap();
        }
        store::update_chat(&long, |c| {
            c.recall_archived = 2;
            c.url = Some("/app/URL-SECRET".into());
            c.previous_urls = vec!["/app/OLD-SECRET".into()];
            c.hollow_token = Some("TOKEN-SECRET".into());
            c.account_id = "ACCOUNT-SECRET".into();
            c.pinned = true;
            c.input.queue_for_test("QUEUE-SECRET");
            let m = &mut c.messages[1];
            m.account_note = Some("Went on with MAIL-SECRET".into());
            (m.made, m.undone) = (vec!["new.rs".into()], [("a.rs".to_owned(), "0".to_owned())].into());
            m.files = vec![json!({ "name": "notes.txt", "size": 3, "image": false, "path": "PATH-SECRET" })];
            m.blocks = json!([{ "t": "p", "c": [{ "s": "Here it is" }] }, { "t": "img", "id": "IMG-SECRET", "alt": "" }]);
            m.tools = vec![json!({ "name": "read_file", "args": { "path": "a.rs" }, "ok": true, "summary": "Read a.rs", "requestId": "REQUEST-SECRET", "images": ["IMG-SECRET"], "recall_output": "x" })];
            m.segments = Some(json!({ "work": [{ "tool": 0 }], "answer": [{ "t": "img", "id": "IMG-SECRET" }] }));
            Ok(())
        }).unwrap();
        agents::put_back(&long, &project, &serde_json::from_value(json!({ "next": 2, "jobs": [{ "id": "job1", "handle": "agent-1", "parent": long, "project": project,
            "brief": "look", "permission": "auto", "mode": null, "level": null, "status": "done", "chat": child, "result": "found", "created": 1 }] })).unwrap());
        schedules::import(vec![json!({ "project": project, "name": "Nightly", "prompt": "Check it", "permission": "ask", "cadence": { "type": "daily", "hour": 2, "minute": 0 } })], |_| Some(&project)).unwrap();
        let home = home(&home_here);
        agent_files::add_instructions(&home, "Be brief.").unwrap();
        agent_files::memory::add_notes(&home, None, "- likes tea").unwrap();
        agent_files::memory::add_notes(&home, Some(&project), "- uses cargo").unwrap();

        let path = exported(&b, &home);
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("SECRET"), "{}", &text[text.find("SECRET").unwrap().saturating_sub(80)..][..100]);
        assert!(serde_json::from_str::<Value>(&text).unwrap()["chats"].as_array().unwrap().len() == 2);

        let (data, there) = (b.elsewhere(), test_dir());
        let home = Source::project(there.path());
        let before = check(&path, &LIMITS).unwrap();
        assert_eq!((before.new, before.same, before.projects.len(), before.schedules), (2, 0, 1, 1));
        assert_eq!((before.projects[0].folder, before.projects[0].chats), (Folder::Found, 1));
        assert!(all().is_empty() && store::projects().len() == 1, "looking changes nothing");
        let mut settings = None;
        let done = import(&path, &home, &Choices { settings: true, schedules: true, instructions: true, ..Default::default() }, "here", &LIMITS,
            |s| { settings = Some(s.clone()); Ok(()) }).unwrap();
        assert_eq!((done.chats, done.projects, done.schedules, done.notes.len()), (2, 1, 1, 0), "{:?}", done.notes);
        assert_eq!(done.look, Some(json!({ "theme": "dark" })));
        let settings = settings.unwrap();
        assert!(settings["keepAwake"].is_boolean() && settings["permissionRules"].is_null() && settings["localBridgeEnabled"].is_null());

        // The same after a restart.
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::projects().into_iter().find(|p| !p.plain).unwrap();
        assert_eq!(project.path, work.path().display().to_string());
        assert!(project.permission_rules.is_empty() && project.approved_configs.is_empty());
        let long_here = titled("long");
        assert_eq!((long_here.id.as_str(), long_here.project.as_str(), long_here.account_id.as_str()), (long.as_str(), project.id.as_str(), "here"));
        assert!(long_here.pinned && long_here.url.is_none() && long_here.detached == Some(store::Detached::Import) && !long_here.input.has_queue());
        assert_eq!(texts(&long_here), ["ask long", "answer long"]);
        assert_eq!((0..2).map(|i| recall::archived(data.path(), &long_here, i).unwrap().text).collect::<Vec<_>>(), ["first of all", "an old answer"]);
        assert_eq!(long_here.messages[1].tools[0]["summary"], "Read a.rs");
        assert_eq!((long_here.messages[1].made.len(), long_here.messages[1].undone.len()), (1, 1), "an undone edit is not said to be there");
        let found = crate::chat::search::places;
        assert_eq!((found("first all"), found("a.rs")), (vec![(long.clone(), 0)], vec![(long.clone(), 3)]), "search finds what came in");
        assert_eq!(titled("child").parent.as_deref(), Some(long.as_str()));
        assert_eq!(titled("plain").project, store::PLAIN);
        assert!(store::plain_folder(data.path(), &titled("plain").id).is_dir());
        let (_, jobs) = agents::kept(std::slice::from_ref(&long)).pop().unwrap();
        let jobs = json!(jobs);
        assert_eq!((&jobs["jobs"][0]["chat"], &jobs["jobs"][0]["permission"], &jobs["jobs"][0]["result"]), (&json!(child), &json!("plan"), &json!("found")));
        assert_eq!(agent_files::instructions(&home).unwrap().unwrap().trim(), "Be brief.");
        assert_eq!(agent_files::memory::notes(&home, Some(&project.id)).unwrap().unwrap().trim(), "- uses cargo");
        let schedules = json!(schedules::portable());
        assert_eq!((&schedules[0]["name"], &schedules[0]["project"]), (&json!("Nightly"), &json!(project.id)));
        assert!(fs::read_to_string(data.path().join("schedules.json")).unwrap().contains("\"enabled\":false"));

        // Once more: everything is here.
        let again = run(&path, &home, &Choices { schedules: true, instructions: true, ..Default::default() }).unwrap();
        assert_eq!((again.chats, again.same, again.projects, again.schedules), (0, 2, 0, 0));
        assert_eq!(agent_files::memory::notes(&home, None).unwrap().unwrap().trim(), "- likes tea");
    }

    #[test]
    fn an_import_into_a_used_history_only_adds() {
        let b = bench();
        let project = store::add_project(test_dir().path().display().to_string()).id;
        let (kept, went_on, changed) = (chat(&project, "kept", None), chat(&project, "went on", None), chat(&project, "changed", None));
        let path = exported(&b, &home(&b.folder));
        store::start_turn(Some(&went_on), &[], None, &project, "", [message("user", "more"), message("gemini", "yes")], None).unwrap();
        store::update_chat(&changed, |c| { c.messages[1].text = "another answer".into(); Ok(()) }).unwrap();
        let before: Vec<_> = all().iter().map(|c| json!(c)).collect();

        let done = add(&path).unwrap();
        assert_eq!((done.chats, done.same, done.projects), (1, 2, 0), "one that went on here has the file's part");
        let after = all();
        assert_eq!(after.iter().filter(|c| [&kept, &went_on, &changed].contains(&&c.id)).map(|c| json!(c)).collect::<Vec<_>>(), before, "none here was touched");
        let copy = after.iter().find(|c| ![&kept, &went_on, &changed].contains(&&c.id)).unwrap();
        assert_eq!((texts(copy)[1].as_str(), copy.title.as_str(), copy.project.as_str()), ("answer changed", "changed", project.as_str()));
        assert_eq!(add(&path).unwrap().same, 3, "the copy is known the next time");

        // One in the bin comes again under a new id, and the bin keeps its own.
        store::bin_chat(&kept).unwrap();
        assert_eq!(add(&path).unwrap().chats, 1);
        assert!(titled("kept").id != kept && crate::chat::bin::holds(&kept));
    }

    #[test]
    fn a_file_that_is_damaged_huge_or_hostile_changes_nothing() {
        let b = bench();
        chat(store::PLAIN, "mine", None);
        let files = |dir: &Path| {
            let mut found = vec![];
            let mut dirs = vec![dir.to_owned()];
            while let Some(dir) = dirs.pop() {
                for e in fs::read_dir(dir).unwrap().flatten() { if e.path().is_dir() { dirs.push(e.path()); } found.push((e.path(), fs::read(e.path()).unwrap_or_default())); }
            }
            found.sort();
            found
        };
        let before = files(b.data.path());
        let edit = |change: &dyn Fn(&mut Value)| { let mut v = small("abcdefghijkl"); change(&mut v); with_chat(v) };
        let good = with_chat(small("abcdefghijkl"));
        check(&b.file(&good), &LIMITS).unwrap();
        for segments in [json!([]), json!({"answer": [], "work": [1]})] {
            let malformed = edit(&|v| v["main"]["chat"]["messages"][0]["segments"] = segments.clone());
            check(&b.file(&malformed), &LIMITS).unwrap();
        }
        let named = |id: &str| with_chat(small(id));
        let cases: Vec<(&str, String, &str)> = vec![
            ("empty", String::new(), NOT_EXPORT),
            ("no JSON", "PK\u{3}\u{4}".into(), NOT_EXPORT),
            ("another list", "[]".into(), NOT_EXPORT),
            ("another object", r#"{"projects":[],"chats":[]}"#.into(), NOT_EXPORT),
            ("a version that is no number", r#"{"progravity_export":"1"}"#.into(), NOT_EXPORT),
            ("a newer version", r#"{"progravity_export":2,"chats":{}}"#.into(), NEWER),
            ("cut off", good[..good.len() - 9].into(), DAMAGED),
            ("more after the end", format!("{good}{{}}"), DAMAGED),
            ("chats twice", good.replacen("\"chats\"", "\"chats\":[],\"chats\"", 1), DAMAGED),
            ("deep nesting", edit(&|v| v["main"]["chat"]["messages"][0]["blocks"] = json!(["DEEP"])).replace("\"DEEP\"", &format!("{}{}", "[".repeat(5000), "]".repeat(5000))), DAMAGED),
            ("a path as id", named("../../evil12"), DAMAGED),
            ("a Windows path as id", named(r"..\..\evil12"), DAMAGED),
            ("an id with a stream", named("abcdefgh:ijk"), DAMAGED),
            ("an id that is too short", named("CON"), DAMAGED),
            ("a path as a message's id", edit(&|v| v["main"]["chat"]["messages"][0]["id"] = json!("../x")), DAMAGED),
            ("an unknown role", edit(&|v| v["main"]["chat"]["messages"][0]["role"] = json!("system")), DAMAGED),
            ("a step without a name", edit(&|v| v["main"]["chat"]["messages"][0]["tools"] = json!([{ "ok": true }])), DAMAGED),
            ("blocks that are none", edit(&|v| v["main"]["chat"]["messages"][0]["blocks"] = json!("text")), DAMAGED),
            ("a number as text", edit(&|v| v["main"]["chat"]["messages"][0]["text"] = json!(5)), DAMAGED),
            ("a subagent with its parent's id", edit(&|v| v["subagents"] = json!([v["main"]])), DAMAGED),
            ("too many messages", edit(&|v| v["main"]["chat"]["messages"] = json!(vec![json!({ "role": "user" }); MAX_MESSAGES + 1])), DAMAGED),
            ("a project in the place of Chats", good.replace("\"chats\":", r#""projects":[{"id":"chats","name":"x","path":"/x"}],"chats":"#), DAMAGED),
            ("a project twice", good.replace("\"chats\":", r#""projects":[{"id":"p","name":"x","path":"/x"},{"id":"p","name":"y","path":"/y"}],"chats":"#), DAMAGED),
        ];
        for (what, text, error) in cases {
            let path = b.file(&text);
            assert_eq!(check(&path, &LIMITS).map(|_| ()).unwrap_err(), error, "{what}");
            assert_eq!(add(&path).unwrap_err(), error, "{what}");
        }
        let limits = Limits { file: 20_000, chat: 5_000, all: 6_000 };
        let sized = |text: &str| check(&b.file(text), &limits).map(|_| ()).unwrap_err();
        check(&b.file(&good), &limits).unwrap();
        check(&b.file(&edit(&|v| v["main"]["chat"]["messages"][0]["text"] = json!(",[:{".repeat(200)))), &limits).unwrap();
        assert_eq!(sized(&edit(&|v| v["main"]["chat"]["messages"][0]["text"] = json!("x".repeat(30_000)))), TOO_LARGE);
        assert_eq!(sized(&edit(&|v| v["main"]["chat"]["messages"][0]["text"] = json!("x".repeat(6_000)))), CHAT_TOO_LARGE);
        assert_eq!(sized(&edit(&|v| v["main"]["chat"]["messages"][0]["blocks"] = json!(vec![0; 200]))), CHAT_TOO_LARGE, "400 bytes that would be many values");
        let several = (0..8).map(|i| small(&format!("abcdefghijk{i}")).to_string()).collect::<Vec<_>>().join(",");
        assert_eq!(sized(&good.replace(&small("abcdefghijkl").to_string(), &several)), TOO_LARGE, "together they are more than one import holds");
        assert_eq!(check(&b.folder.path().join("gone.json"), &LIMITS).map(|_| ()).unwrap_err(), "This file could not be opened.");
        assert_eq!(files(b.data.path()), before);
        assert_eq!(all().len(), 1);
    }

    #[test]
    fn a_chat_out_of_a_file_brings_no_conversation_work_or_place_of_its_own() {
        let b = bench();
        let mut v = small("abcdefghijkl");
        v["main"]["chat"].as_object_mut().unwrap().extend(json!({ "url": "/app/theirs", "previous_urls": ["/app/other"], "hollow_token": "t", "account_id": "x",
            "worktree": { "root": "/", "path": "/etc", "branch": "b", "base": "c" }, "harness_run": "run", "agent_context": ["x"], "last_page": 3, "recall_archived": 99,
            "notebook": { "id": "n", "url": "/app/theirs" }, "updated": u64::MAX, "title": "Two\nlines" }).as_object().unwrap().clone());
        v["main"]["chat"]["messages"] = json!([{ "role": "user", "text": "hello", "handoff": { "tokens": 1, "previous": "/app/theirs", "preamble_tokens": 1, "reason": "auto", "preamble": "x" } },
            { "role": "gemini", "id": "m1", "tools": [{ "name": "deep_research", "ok": true, "research": { "id": "r", "state": "plan", "conversation": "/app/theirs", "token": "t" } }] }]);
        add(&b.file(&with_chat(v))).unwrap();
        let c = all().pop().unwrap();
        assert!(c.url.is_none() && c.previous_urls.is_empty() && c.hollow_token.is_none() && c.worktree.is_none() && c.harness_run.is_none() && c.notebook.is_none());
        assert_eq!((c.project.as_str(), c.account_id.as_str(), c.recall_archived, c.title.as_str()), (store::PLAIN, "here", 0, "Twolines"));
        assert!(c.updated <= store::now() && c.messages[0].handoff.is_none());
        assert_eq!(c.messages[1].tools[0]["research"], json!({ "id": "r", "state": "cancelled", "told": true }));
    }

    #[test]
    fn a_projects_folder_is_a_plain_local_one_or_only_a_name() {
        let b = bench();
        let good = test_dir();
        let bad: &[&str] = if cfg!(windows) { &["", "work", r"\\server\share\x", r"\\?\UNC\server\share\x", r"\\.\pipe\x", r"C:\a\..\..\x", r"C:\", r"C:work", r"C:\a:b", "C:\\a\nb", r"C:\Users\me\.progravity\x"] }
            else { &["", "work", "/a/../b", "/", "/a\nb", "/home/me/.progravity/x"] };
        for path in bad { assert!(!local_folder(path), "{path}"); }
        assert!(local_folder(&good.path().display().to_string()));
        let missing = good.path().join("not here").display().to_string();
        let projects: Vec<_> = [bad[1], &missing, &good.path().display().to_string()].iter().enumerate()
            .map(|(i, path)| json!({ "id": format!("p{i}"), "name": format!("Project {i}"), "path": path })).collect();
        let chats: Vec<_> = (0..3).map(|i| { let mut v = small(&format!("abcdefghijk{i}")); v["main"]["chat"]["project"] = json!(format!("p{i}")); v["main"]["chat"]["title"] = json!(format!("c{i}")); v }).collect();
        let path = b.file(&json!({ "progravity_export": 1 }).to_string().replace('}', &format!(",\"projects\":{},\"chats\":{}}}", json!(projects), json!(chats))));

        let shown: Vec<_> = check(&path, &LIMITS).unwrap().projects.iter().map(|p| p.folder).collect();
        assert_eq!(shown, [Folder::None, Folder::Missing, Folder::Found]);
        // The user's own choice goes through the checks of Add project.
        let wide = Choices { folders: HashMap::from([("p1".into(), "/".into())]), ..Default::default() };
        assert!(run(&path, &home(&good), &wide).unwrap_err().starts_with("Project 1: Choose a project folder, not a whole drive"));
        assert!(all().is_empty() && store::projects().len() == 1);

        let chosen = test_dir();
        let choices = Choices { folders: HashMap::from([("p2".into(), chosen.path().display().to_string())]), ..Default::default() };
        let done = run(&path, &home(&good), &choices).unwrap();
        assert_eq!((done.projects, done.notes.len()), (2, 1));
        let path_of = |title: &str| store::project(&titled(title).project).unwrap().path;
        assert_eq!(titled("c0").project, store::PLAIN);
        assert_eq!((path_of("c1"), path_of("c2")), (missing.clone(), chosen.path().display().to_string()));
        assert!(!Path::new(&missing).exists(), "a folder that is missing is not made");
    }

    #[test]
    fn a_long_history_takes_all_of_a_file() {
        let b = bench();
        let project = store::add_project(test_dir().path().display().to_string()).id;
        chat(&project, "mine", None);
        store::edit_for_test(|_, chats| for i in 1..320 { let mut c = chats[0].clone(); c.id = format!("filler{i:06}"); chats.push(c); });
        let own: Vec<_> = all().iter().map(|c| c.id.clone()).collect();
        let group = |n: u64| { let mut v = small(&format!("abcdefghijk{n}")); v["main"]["chat"]["title"] = json!(format!("c{n}")); v };
        let path = b.file(&json!({ "progravity_export": 1 }).to_string().replace('}', &format!(",\"chats\":{}}}", json!([group(1), group(3), group(2), group(4)]))));
        assert_eq!(add(&path).unwrap().chats, 4);
        let now = all();
        assert_eq!(now.len(), 324);
        assert!(own.iter().all(|id| now.iter().any(|c| c.id == *id)));
    }

    #[test]
    fn an_import_that_cannot_write_takes_everything_back() {
        let b = bench();
        let mut v = small("abcdefghijkl");
        v["main"]["earlier"] = json!([{ "role": "user", "text": "old" }]);
        let path = b.file(&with_chat(v));
        let recalled = store::beside(b.data.path()).join("recall");
        fs::write(&recalled, "in the way").unwrap();
        assert!(add(&path).unwrap_err().starts_with("Could not save recall history"));
        assert!(all().is_empty() && !coming("abcdefghijkl"));
        fs::remove_file(&recalled).unwrap();
        assert_eq!(add(&path).unwrap().chats, 1);
        assert_eq!(recall::archived(b.data.path(), &titled("Small"), 0).unwrap().text, "old");
    }

    #[test]
    fn an_export_never_replaces_a_file_and_leaves_no_half_one() {
        let b = bench();
        chat(store::PLAIN, "mine", None);
        let (first, second) = (exported(&b, &home(&b.folder)), exported(&b, &home(&b.folder)));
        assert_ne!(first, second);
        assert!(second.file_name().unwrap().to_str().unwrap().ends_with(" (2).json"));
        assert_eq!(fs::read_dir(b.folder.path()).unwrap().count(), 2);
        assert!(export_to(&b.folder.path().join("gone"), &home(&b.folder), &json!({})).is_err());
    }

    #[test]
    fn a_heavy_chat_does_not_prevent_export_of_the_rest() {
        let b = bench();
        let id = chat(store::PLAIN,"heavy",None);
        chat(store::PLAIN,"light",None);
        store::update_chat(&id, |c| { c.messages[0].text = "x".repeat(20_000); Ok(()) }).unwrap();
        let (mut bytes,mut notes) = (vec![],vec![]);
        assert_eq!(write_export(&mut bytes,b.data.path(),&home(&b.folder),&json!({}),&mut notes,10_000).unwrap(),1);
        assert!(notes.iter().any(|n| n.contains("heavy")));
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["chats"][0]["main"]["chat"]["title"], "light");
    }

    #[test]
    fn an_export_says_which_chats_are_missing() {
        if !store::one_file_each() { return; } // chats.json has no file of one chat that could be damaged
        let b = bench();
        let project = store::add_project(test_dir().path().display().to_string()).id;
        let (one, two) = (chat(&project, "one", None), chat(&project, "two", None));
        store::update_chat(&two, |_| Ok(())).unwrap();
        for name in [format!("{two}.json"), format!("{two}.json.last-good")] { fs::write(b.data.path().join("history/chats").join(name), "{damaged").unwrap(); }
        store::load(b.data.path().join("chats.json")).unwrap();
        assert!(store::chat_summary(&two).unwrap().unread_file.is_some() && store::chat_exists(&one));
        let done = export_to(b.folder.path(), &home(&b.folder), &json!({})).unwrap();
        assert_eq!(done.chats, 1);
        assert!(!done.notes.is_empty(), "\"two\" is not in the file, and nobody says so");
    }

    #[test]
    fn an_export_says_which_older_messages_are_missing() {
        let b = bench();
        let one = chat(store::PLAIN, "one", None);
        for i in 0..3 { recall::archive(b.data.path(), &one, i, &message("user", &format!("older {i}"))).unwrap(); }
        store::update_chat(&one, |c| { c.recall_archived = 3; Ok(()) }).unwrap();
        fs::write(store::beside(b.data.path()).join("recall").join(&one).join("1.json"), "").unwrap();
        let done = export_to(b.folder.path(), &home(&b.folder), &json!({})).unwrap();
        assert!(!done.notes.is_empty(), "a message is not in the file, and nobody says so");
    }

    /// Windows takes `AbCd….json` and `abcd….json` for one file. So an id that is taken in another case gets a new one.
    #[test]
    fn an_import_gives_no_two_chats_one_file_on_windows() {
        let b = bench();
        store::start_turn(None, &[], None, store::PLAIN, "mine", Default::default(), None).unwrap();
        let mine = titled("mine").id;
        let other: String = mine.chars().map(|c| if c.is_ascii_lowercase() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect();
        add(&b.file(&with_chat(small(&other)))).unwrap();
        let ids: Vec<String> = all().iter().map(|c| c.id.to_ascii_lowercase()).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "the imported chat is written over the user's own, and its older messages go");
    }

    /// The window's thread asks the store on every focus: an import must not keep it waiting.
    #[test]
    fn an_import_does_not_hold_the_store_for_long() {
        if !store::one_file_each() { return; } // chats.json is written whole, with the store held
        let b = bench();
        store::add_project(b.folder.path().display().to_string());
        let text = "x".repeat(40_000);
        let groups: Vec<_> = (0..300).map(|n| { let mut v = small(&format!("abcdefgh{n:04}")); v["main"]["chat"]["messages"][0]["text"] = json!(text); v }).collect();
        let path = b.file(&json!({ "progravity_export": 1 }).to_string().replace('}', &format!(",\"chats\":{}}}", json!(groups))));
        let done = std::sync::atomic::AtomicBool::new(false);
        let (longest, whole) = std::thread::scope(|s| {
            let watch = s.spawn(|| {
                let mut longest = std::time::Duration::ZERO;
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let at = std::time::Instant::now();
                    store::is_unread("nobody");
                    longest = longest.max(at.elapsed());
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                longest
            });
            let at = std::time::Instant::now();
            assert_eq!(add(&path).unwrap().chats, 300);
            let whole = at.elapsed();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            (watch.join().unwrap(), whole)
        });
        // Measured against the import itself, so a slow or busy computer changes nothing.
        assert!(longest < whole / 2, "{longest:?} of {whole:?}");
    }

    #[test]
    fn every_setting_is_classified_as_portable_or_excluded() {
        const EXCLUDED: [&str; 16] = [
            "hardwareAcceleration", "autoSwitchAccount", "awayAnswers", "trayNoteShown", "privacyAccepted",
            "connectionChosen", "permissionRules", "localBridgeEnabled", "localBridgeAllowFullAccess", "localBridgeAskHere",
            "harnessWindow", "harnessWeekly", "harnessModel", "harnessLevel",
            "askAnywhere", "askShortcut",
        ];
        let sample = crate::api::Settings {
            awake_after: Some(15),
            answer_style: Some("concise".into()),
            permission_rules: vec![crate::permissions::PermissionRule {
                id: "r1".into(),
                kind: crate::permissions::RuleKind::Command,
                pattern: "echo".into(),
                effect: crate::permissions::RuleEffect::Allow,
            }],
            ..Default::default()
        };
        let obj = json!(sample);
        let keys: HashSet<&str> = obj.as_object().unwrap().keys().map(String::as_str).collect();
        let portable: HashSet<&str> = SETTINGS.into_iter().collect();
        let excluded: HashSet<&str> = EXCLUDED.into_iter().collect();
        assert!(portable.is_disjoint(&excluded), "a setting cannot be both portable and excluded");
        let missing: Vec<_> = keys.iter().copied().filter(|k| !portable.contains(k) && !excluded.contains(k)).collect();
        assert!(missing.is_empty(), "classify new Settings fields in portable.rs: {missing:?}");
        for k in portable.union(&excluded) {
            assert!(keys.contains(k), "stale setting name in portable.rs: {k}");
        }
    }
}
