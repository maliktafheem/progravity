//! Local history beyond the UI's rolling transcript, and bounded MCP retrieval.
use crate::store::{self, Chat, Message};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) const OUTPUT_CAP: usize = 64 * 1024;
const PAGE: usize = 8 * 1024;

fn folder(root: &Path, chat: &str) -> Option<PathBuf> {
    folder_in(&store::beside(root), chat)
}

fn folder_in(home: &Path, chat: &str) -> Option<PathBuf> {
    (chat.len() <= 64
        && !chat.is_empty()
        && chat.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then(|| home.join("recall").join(chat))
}

/// Open a file of a chat, also where it was kept before the chats had files of their own.
fn find(root: &Path, path: &Path) -> io::Result<fs::File> {
    open(path).or_else(|e| {
        let older = root.join(path.strip_prefix(store::beside(root)).map_err(io::Error::other)?);
        if e.kind() != io::ErrorKind::NotFound || older == path {
            return Err(e);
        }
        open(&older)
    })
}

fn output_path(root: &Path, chat: &str, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some(folder(root, chat)?.join(format!("command-{id}.txt")))
}

fn job_path(root: &Path, chat: &str, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(folder(root, chat)?.join(format!("agent-{id}.json")))
}

pub(crate) fn archive_job(root: &Path, job: &crate::agents::Job) -> Result<(), String> {
    if job.result.is_none() && job.error.is_none() {
        return Ok(());
    }
    let path = job_path(root, &job.parent, &job.id).ok_or("Invalid subagent record.")?;
    let bytes = serde_json::to_vec(&SavedJob::from(job))
        .map_err(|_| "Could not encode the subagent result.")?;
    write(&path, &bytes).map_err(|e| format!("Could not save the subagent result ({}).", e.kind()))
}

#[derive(Serialize, Deserialize)]
struct SavedJob {
    id: String,
    parent: String,
    handle: String,
    time: u64,
    text: String,
}

impl From<&crate::agents::Job> for SavedJob {
    fn from(job: &crate::agents::Job) -> Self {
        let mut text = job.brief.clone();
        for part in [job.result.as_deref(), job.error.as_deref()]
            .into_iter()
            .flatten()
        {
            text.push('\n');
            text.push_str(part);
        }
        Self {
            id: job.id.clone(),
            parent: job.parent.clone(),
            handle: job.handle.clone(),
            time: job.finished.unwrap_or(job.created),
            text,
        }
    }
}

impl SavedJob {
    fn item(self) -> Item {
        Item {
            id: format!("j{}", self.id),
            turn: None,
            time: Some(self.time),
            kind: "step",
            title: format!("Subagent {} result", self.handle),
            text: self.text,
        }
    }
}

fn archived_job(root: &Path, chat: &str, id: &str) -> Option<SavedJob> {
    let path = job_path(root, chat, id)?;
    let saved: SavedJob = serde_json::from_reader(io::BufReader::new(find(root, &path).ok()?)).ok()?;
    (saved.parent == chat && saved.id == id).then_some(saved)
}

pub(crate) fn save_output(chat: &str, id: &str, output: &str) -> Result<(), String> {
    if output.is_empty() {
        return Ok(());
    }
    store::with_recall_folder(chat, |root| {
        let path = output_path(root, chat, id).ok_or("Invalid command record.")?;
        write(&path, clip_output(output).as_bytes()).map_err(|e| e.kind().to_string())
    })
    .unwrap_or(Ok(()))
}

pub(crate) fn clip_output(output: &str) -> String {
    if output.len() <= OUTPUT_CAP {
        return output.into();
    }
    let head = output.floor_char_boundary(OUTPUT_CAP / 2 - 32);
    let tail = output.ceil_char_boundary(output.len() - (OUTPUT_CAP / 2 - 32));
    format!(
        "{}\n[... {} bytes omitted ...]\n{}",
        &output[..head],
        tail - head,
        &output[tail..]
    )
}

pub(super) fn output(root: &Path, chat: &str, event: &Value) -> Option<String> {
    output_by_id(root, chat, event["recall_output"].as_str()?)
}

pub(crate) fn output_by_id(root: &Path, chat: &str, id: &str) -> Option<String> {
    let path = output_path(root, chat, id)?;
    use std::io::Read;
    let mut bytes = Vec::new();
    find(root, &path)
        .ok()?
        .take(OUTPUT_CAP as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn check_directory(path: &Path, create: bool) -> io::Result<()> {
    if create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let meta = path.symlink_metadata()?;
    crate::tools::check_link(path, &meta)?;
    if !meta.is_dir() {
        return Err(io::Error::other("Not a recall directory."));
    }
    Ok(())
}

fn checked_parent(chat: &Path, create: bool) -> io::Result<PathBuf> {
    let recall = chat.parent().expect("recall directory");
    let home = recall.parent().expect("app-data directory");
    if home.file_name().is_some_and(|name| name == store::HISTORY) {
        check_directory(home, false)?;
    }
    check_directory(recall, create)?;
    check_directory(chat, create)?;
    // Construct the expected path from the app-data root, never from a followed chat link.
    Ok(home
        .canonicalize()?
        .join("recall")
        .join(chat.file_name().expect("chat id")))
}

fn open(path: &Path) -> io::Result<fs::File> {
    let checked = checked_parent(path.parent().expect("recall chat directory"), false)?
        .join(path.file_name().expect("recall file name"));
    let mut opts = fs::File::options();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    crate::tools::open_verified(&checked, &opts)
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = checked_parent(path.parent().expect("recall chat directory"), true)?;
    store::write_atomic(
        &parent.join(path.file_name().expect("recall file name")),
        bytes,
    )
}

/// The chat's durable watermark makes a write before a failed chats.json save invisible.
/// A retry writes the same numbered files before advancing the watermark.
pub(crate) fn archive(root: &Path, chat: &str, index: u64, msg: &Message) -> Result<(), String> {
    let path = folder(root, chat)
        .ok_or("Invalid chat record.")?
        .join(format!("{index}.json"));
    let bytes = serde_json::to_vec(&plain(msg)).map_err(|_| "Could not encode the recall record.")?;
    write(&path, &bytes).map_err(|e| format!("Could not save recall history ({}).", e.kind()))
}

/// A message as it is kept once it left the chat.
pub(crate) fn plain(msg: &Message) -> Message {
    let mut msg = msg.clone();
    msg.handoff = None;
    msg.receipt = None;
    msg.segments = None;
    msg.files.clear();
    msg.instructions.clear();
    for event in &mut msg.tools {
        match event["name"].as_str() {
            Some("edit_file" | "write_file") => {
                event["args"] = json!({ "path": event["args"]["path"] })
            }
            Some("write_stdin") => {
                event["args"] = json!({ "session_id": event["args"]["session_id"] })
            }
            _ => {}
        }
        if let Some(event) = event.as_object_mut() {
            event.remove("images");
        }
    }
    msg
}

pub(crate) fn archived(root: &Path, chat: &Chat, index: u64) -> Option<Message> {
    archived_in(root, &chat.id, index)
}

pub(super) fn archived_in(root: &Path, chat: &str, index: u64) -> Option<Message> {
    let file = find(root, &folder(root, chat)?.join(format!("{index}.json"))).ok()?;
    serde_json::from_reader(io::BufReader::new(file)).ok()
}

/// How many messages one [`chat_earlier`] page holds.
const EARLIER: u64 = 50;

/// Messages that left the chat at its limit, oldest first, for reading only: the page that ends before
/// message `before` (the newest one without it), and nothing before `after`. `from` is its first message.
#[tauri::command]
pub async fn chat_earlier(webview: tauri::Webview, chat: String, before: Option<u64>, after: Option<u64>) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || earlier(&chat, before, after))
        .await
        .map_err(|_| "The earlier messages could not be read.")?
}

fn earlier(chat: &str, before: Option<u64>, after: Option<u64>) -> Result<Value, String> {
    let chat = store::owner_chat(chat).ok_or("That chat no longer exists.")?;
    let root = store::with_recall_folder(&chat.id, Path::to_path_buf).ok_or("That chat no longer exists.")?;
    let end = before.unwrap_or(u64::MAX).min(chat.recall_archived);
    let start = after.unwrap_or(0).min(end);
    let mut from = end.saturating_sub(EARLIER).max(start);
    let read = |i| archived(&root, &chat, i).map(|m| (i, m));
    let mut found: Vec<_> = (from..end).filter_map(read).collect();
    // A reply comes with the message it answers.
    if from > start && found.first().is_some_and(|(_, m)| m.role == "gemini") {
        from -= 1;
        found.splice(0..0, read(from));
    }
    // `at`: where each stands in the chat, since one that cannot be read is missing.
    let (at, mut messages): (Vec<_>, Vec<_>) = found.into_iter().unzip();
    messages.iter_mut().for_each(crate::api::expose_message);
    Ok(json!({ "messages": messages, "from": from, "at": at }))
}

/// What an older version of the app kept for chat `from` of chats.json becomes chat `to`'s here: `count`
/// older messages, also where a save that failed left others under their numbers, and command outputs.
pub(crate) fn take_over(root: &Path, from: &str, to: &str, count: u64) -> Result<(), String> {
    let (from, to) = folder_in(root, from).zip(folder(root, to)).ok_or("Invalid chat record.")?;
    if check_directory(&from, false).is_err() || from == to {
        return Ok(());
    }
    for entry in fs::read_dir(&from).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let number = name.strip_suffix(".json").and_then(|n| n.parse::<u64>().ok());
        if !number.is_some_and(|n| n < count) && !name.starts_with("command-") { continue; }
        // One that cannot be read here could not be read there.
        let Ok(bytes) = bytes(&entry.path()) else { continue };
        write(&to.join(name), &bytes).map_err(|e| format!("Could not save recall history ({}).", e.kind()))?;
    }
    Ok(())
}

fn bytes(path: &Path) -> io::Result<Vec<u8>> {
    use io::Read;
    let mut bytes = vec![];
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Copy one kept file to a new one. The copy is no second name: [`open`] refuses a file that has two, and
/// one like that is copied as an empty file, which nothing can be read from either.
pub(crate) fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    use io::Write;
    let bytes = match bytes(from) {
        Err(e) if e.kind() == io::ErrorKind::Other => vec![],
        bytes => bytes?,
    };
    let mut file = fs::File::create_new(to)?;
    file.write_all(&bytes).and_then(|()| file.sync_all())
}

pub(crate) fn remove(root: &Path, chat: &str) {
    let folders = [folder(root, chat), folder_in(root, chat)];
    for path in folders.into_iter().flatten() {
        if let Err(e) = checked_parent(&path, false).and_then(fs::remove_dir_all) {
            if e.kind() != io::ErrorKind::NotFound {
                crate::log::add(format!("recall: cleanup failed ({})", e.kind()));
            }
        }
    }
}

/// Only where this version keeps them: what stands beside chats.json is the older version's.
fn sweep_at(root: &Path, exists: impl Fn(&str) -> bool) {
    let directory = store::beside(root).join("recall");
    if check_directory(&directory, false).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(id) = name.to_str().filter(|id| !exists(id)) {
            remove(root, id);
        }
    }
}

pub(crate) fn sweep() {
    if let Ok(root) = store::data_dir() {
        sweep_at(&root, store::leavings_kept);
    }
}

struct Item {
    id: String,
    turn: Option<u64>,
    time: Option<u64>,
    kind: &'static str,
    title: String,
    text: String,
}

impl Item {
    fn metadata(&self) -> Value {
        json!({ "id": self.id, "turn": self.turn, "time": self.time, "kind": self.kind,
            "title": excerpt(&self.title, 240), })
    }
}

fn excerpt(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes.min(text.len()))]
}

fn items(root: &Path, chat: &Chat, index: u64, msg: &Message) -> Vec<Item> {
    let item = |suffix: &str, kind, title: String, text: String, time| Item {
        id: format!("m{index}{suffix}"),
        turn: (msg.role != "bang").then_some(index / 2 + 1),
        time,
        kind,
        title,
        text,
    };
    let mut result = vec![];
    if msg.role == "bang" {
        let output = msg.blocks["output"].as_str().unwrap_or("");
        result.push(item("", "command", "Local shell command".into(),
            format!("> {}\n{output}", msg.text), msg.time));
    } else if msg.role == "user" {
        result.push(item(
            "",
            "user",
            if msg.wake.is_empty() { "User message" } else { "Background work ended" }.into(),
            msg.text.clone(),
            msg.time,
        ));
    } else if msg.role == "gemini" {
        let reply = if msg.text.is_empty() {
            crate::tokens::reply_text(&msg.blocks)
        } else {
            msg.text.clone()
        };
        if !reply.is_empty() {
            result.push(item("", "reply", "Gemini reply".into(), reply, msg.time));
        }
    }
    for (i, event) in msg.tools.iter().enumerate() {
        let name = event["name"].as_str().unwrap_or("");
        let args = &event["args"];
        let arg = |key: &str| args[key].as_str().unwrap_or("");
        let detail = event["detail"].as_str().unwrap_or("");
        let summary = event["summary"].as_str().unwrap_or("");
        let (kind, label, body) = match name {
            "exec_command" | "run_action" | "write_stdin" => {
                let label = match name {
                    "exec_command" => arg("cmd").to_string(),
                    "run_action" => format!("Project action {}", arg("name")),
                    _ => format!("Shell session {}", args["session_id"]),
                };
                let text = output(root, &chat.id, event).unwrap_or_else(|| {
                    let tail = event["command_tail"].as_str().unwrap_or("");
                    if tail.is_empty() {
                        detail.into()
                    } else {
                        format!("{detail}\n{tail}")
                    }
                });
                ("command", label, text)
            }
            "write_file" | "edit_file" => {
                // Only hunk locations and changed lines from the trace's diff.
                let changes = detail
                    .lines()
                    .skip(2)
                    .filter(|line| line.starts_with(['+', '-', '@']))
                    .collect::<Vec<_>>()
                    .join("\n");
                ("edit", arg("path").into(), changes)
            }
            "update_plan" | "exit_plan_mode" => {
                ("plan", name.into(), format!("{}\n{detail}", args["plan"]))
            }
            "ask_user" => ("question", name.into(), format!("{args}\n{detail}")),
            "step_for_you" => ("step", name.into(), format!("{args}\n{detail}")),
            "read_file" | "read_many_files" | "glob" | "grep_search" | "list_files"
            | "view_media" => {
                let paths = event["read_paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n");
                ("step", format!("{name} {}", arg("path")), paths)
            }
            "recall" | "" => continue,
            _ => ("step", name.into(), detail.into()),
        };
        let time = event["time"].as_u64().or(msg.time);
        result.push(item(
            &format!(".t{i}"),
            kind,
            label,
            format!("{summary}\n{body}"),
            time,
        ));
        for (j, steer) in event["steered"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(text) = steer["text"].as_str() {
                result.push(item(
                    &format!(".t{i}s{j}"),
                    "user",
                    "User steering".into(),
                    text.into(),
                    time,
                ));
            }
        }
    }
    for (i, response) in msg.user_responses.iter().enumerate() {
        result.push(item(
            &format!(".a{i}"),
            "question",
            "User response".into(),
            response.to_string(),
            msg.time,
        ));
    }
    result
}

pub(crate) fn call(
    owner: &str,
    project: &Path,
    args: &Value,
    deadline: std::time::Instant,
) -> Result<Value, String> {
    let chat = store::chat(owner).ok_or("The current chat is gone.")?;
    let root =
        store::with_recall_folder(owner, Path::to_path_buf).ok_or("The current chat is gone.")?;
    let jobs = crate::agents::recall_results(owner);
    retrieve(
        &root,
        &chat,
        jobs,
        args,
        crate::shell::history_scrubber(project),
        deadline,
    )
}

fn retrieve(
    root: &Path,
    chat: &Chat,
    jobs: Vec<crate::agents::Job>,
    args: &Value,
    scrub: impl Fn(&str) -> String,
    deadline: std::time::Instant,
) -> Result<Value, String> {
    let fields = args.as_object().ok_or("Supply a query or item id.")?;
    let jobs: Vec<_> = jobs
        .iter()
        .filter(|job| job.parent == chat.id)
        .map(SavedJob::from)
        .collect();
    let goal = || {
        chat.goal.as_ref().map(|text| Item {
            id: "goal".into(),
            turn: Some(1),
            time: None,
            kind: "user",
            title: "Original goal".into(),
            text: text.clone(),
        })
    };
    if let Some(id) = args["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 100)
    {
        if fields
            .keys()
            .any(|k| !matches!(k.as_str(), "id" | "offset"))
        {
            return Err("Use only id and optional offset to read an item.".into());
        }
        let offset = fields
            .get("offset")
            .map_or(Some(0), Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("offset must be a non-negative byte offset.")?;
        let item = if id == "goal" {
            goal()
        } else if let Some(output_id) = id.strip_prefix("command-") {
            output_by_id(root, &chat.id, output_id).map(|text| Item {
                id: id.into(),
                turn: None,
                time: None,
                kind: "command",
                title: "Command output".into(),
                text,
            })
        } else if let Some(index) = id
            .strip_prefix('m')
            .and_then(|s| s.split('.').next()?.parse::<u64>().ok())
        {
            let msg = if index < chat.recall_archived {
                archived(root, chat, index)
            } else {
                chat.messages
                    .get((index - chat.recall_archived) as usize)
                    .cloned()
            };
            msg.and_then(|m| {
                items(root, chat, index, &m)
                    .into_iter()
                    .find(|item| item.id == id)
            })
        } else {
            id.strip_prefix('j')
                .and_then(|id| {
                    jobs.into_iter()
                        .find(|job| job.id == id)
                        .or_else(|| archived_job(root, &chat.id, id))
                })
                .map(SavedJob::item)
        }
        .ok_or("No such item in this chat.")?;
        let body = scrub(&item.text);
        if offset > body.len() || !body.is_char_boundary(offset) {
            return Err("Use a next_offset returned for this item.".into());
        }
        let end = body.floor_char_boundary((offset + PAGE).min(body.len()));
        let mut response = item.metadata();
        response["title"] = json!(excerpt(&scrub(&item.title), 240));
        response["text"] = json!(&body[offset..end]);
        response["next_offset"] = json!((end < body.len()).then_some(end));
        return Ok(response);
    }
    let query = args["query"]
        .as_str()
        .filter(|q| !q.trim().is_empty() && q.len() <= 256)
        .ok_or("Supply a query of 1–256 bytes or an item id.")?
        .to_lowercase();
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "query" | "limit"))
    {
        return Err("Use only query and optional limit to search.".into());
    }
    let limit = fields
        .get("limit")
        .map_or(Some(8), Value::as_u64)
        .filter(|n| (1..=20).contains(n))
        .ok_or("limit must be between 1 and 20.")? as usize;
    let mut matches = Vec::new();
    let consider = |item: Item| {
        let title = scrub(&item.title);
        let text = scrub(&item.text);
        let haystack = format!("{title}\n{text}").to_lowercase();
        if !query.split_whitespace().all(|term| haystack.contains(term)) {
            return None;
        }
        let mut metadata = item.metadata();
        metadata["title"] = json!(excerpt(&title, 240));
        // Locate the match using the original lines so Unicode case folding cannot shift offsets.
        let term = query.split_whitespace().next().unwrap_or_default();
        let sample = text
            .lines()
            .find(|line| line.to_lowercase().contains(term))
            .unwrap_or(&text);
        metadata["excerpt"] = json!(excerpt(sample.trim(), 320));
        Some(metadata)
    };
    let current: std::collections::HashSet<_> = jobs.iter().map(|job| job.id.clone()).collect();
    matches.extend(
        jobs.into_iter()
            .map(SavedJob::item)
            .filter_map(&consider)
            .take(limit),
    );
    // Newest first across Gemini segments. The chat's own sequence is the only input to lookup.
    let mut found = matches.len();
    for index in (0..chat.recall_archived + chat.messages.len() as u64).rev() {
        if found >= limit {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err(
                "Recall took too long. Search for a more recent detail or request a known item id."
                    .into(),
            );
        }
        let msg = if index < chat.recall_archived {
            archived(root, chat, index)
        } else {
            chat.messages
                .get((index - chat.recall_archived) as usize)
                .cloned()
        };
        if let Some(msg) = msg {
            matches.extend(
                items(root, chat, index, &msg)
                    .into_iter()
                    .rev()
                    .filter_map(&consider)
                    .take(limit - found),
            );
        }
        found = matches.len();
    }
    if matches.len() < limit && chat.recall_archived == 0 {
        matches.extend(goal().and_then(consider));
    }
    if matches.len() < limit {
        let mut seen = std::collections::HashSet::new();
        let folders = [folder(root, &chat.id), folder_in(root, &chat.id)];
        for dir in folders.into_iter().flatten().filter_map(|p| checked_parent(&p, false).ok()) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                if matches.len() >= limit {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("Recall took too long.".into());
                }
                let name = entry.file_name();
                if !seen.insert(name.clone()) { continue; }
                let id = name
                    .to_str()
                    .and_then(|n| n.strip_prefix("agent-")?.strip_suffix(".json"));
                matches.extend(
                    id.filter(|id| !current.contains(*id))
                        .and_then(|id| archived_job(root, &chat.id, id))
                        .map(SavedJob::item)
                        .and_then(&consider),
                );
            }
        }
    }
    Ok(json!({ "items": matches }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn chat(id: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "project": "p", "title": "test", "url": "/app/new", "updated": 0,
            "messages": [], "previous_urls": ["/app/old"],
        }))
        .unwrap()
    }

    #[test]
    fn search_reads_prior_segments_and_pages_a_single_chat() {
        let root = std::env::temp_dir().join(format!("progravity-recall-{}", store::new_id()));
        fs::create_dir(&root).unwrap();
        let path = output_path(&root, "first", "run1").unwrap();
        let log = format!("Greeting from hello\n{}\nlast needle", "☃".repeat(PAGE));
        write(&path, log.as_bytes()).unwrap();
        let event = json!({"name":"run_action","args":{"name":"hello"},"summary":"exit 0","recall_output":"run1","time":123});
        let edit = json!({"name":"edit_file","args":{"path":"example.txt","old_string":"never saved"},
            "summary":"+1 −1","detail":"--- example.txt\n+++ example.txt\n@@ -1 +1 @@\n-obsolete\n+changed\n unchanged context"});
        let old = Message {
            role: "gemini".into(),
            tools: vec![event, edit],
            ..Default::default()
        };
        archive(&root, "first", 1, &old).unwrap();
        let mut first = chat("first");
        first.recall_archived = 2;
        let second = chat("second");
        let job = |id: &str| {
            serde_json::from_value(json!({
                "id": id, "handle":"agent-1", "parent":id, "project":"p", "brief":"investigate",
                "permission":"plan", "status":"done", "result":"agent needle", "created":99,
            }))
            .unwrap()
        };
        let lookup = |chat, args| {
            retrieve(
                &root,
                chat,
                vec![job("first"), job("second")],
                &args,
                str::to_owned,
                Instant::now() + Duration::from_secs(5),
            )
        };
        let results = lookup(&first, json!({"query":"HELLO needle"})).unwrap();
        assert_eq!(results["items"].as_array().unwrap().len(), 1);
        assert_eq!(results["items"][0]["id"], "m1.t0");
        assert_eq!(results["items"][0]["turn"], 1);
        assert_eq!(results["items"][0]["time"], 123);
        let id = "m1.t0";
        let mut offset = 0;
        let mut all = String::new();
        loop {
            let page = lookup(&first, json!({"id":id,"offset":offset})).unwrap();
            let text = page["text"].as_str().unwrap();
            assert!(text.len() <= PAGE);
            all.push_str(text);
            let Some(next) = page["next_offset"].as_u64() else {
                break;
            };
            assert!(next > offset);
            offset = next;
        }
        assert_eq!(all, format!("exit 0\n{log}"));
        let edit = lookup(&first, json!({"id":"m1.t1"})).unwrap();
        let diff = edit["text"].as_str().unwrap();
        assert!(diff.contains("+changed") && diff.contains("-obsolete"));
        assert!(!diff.contains("unchanged context") && !diff.contains("never saved"));
        assert!(lookup(&first, json!({"id":id,"offset":u64::MAX})).is_err());
        assert!(lookup(&first, json!({"query":"hello","limit":21})).is_err());
        assert_eq!(
            lookup(&second, json!({"query":"hello"})).unwrap()["items"],
            json!([])
        );
        assert!(lookup(&second, json!({"id":id})).is_err());
        assert!(lookup(&first, json!({"id":"jsecond"})).is_err());
        assert_eq!(
            lookup(&first, json!({"query":"agent needle","limit":1})).unwrap()["items"][0]["id"],
            "jfirst"
        );
        archive_job(&root, &job("first")).unwrap();
        let archived = retrieve(
            &root,
            &first,
            vec![],
            &json!({"query":"agent needle"}),
            str::to_owned,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(archived["items"][0]["id"], "jfirst");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn earlier_messages_come_back_in_pages_and_only_the_users_own() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let project = store::add_project(dir.path().display().to_string()).id;
        let id = store::start_turn(None, &[], None, &project, "Long", Default::default(), None).unwrap();
        store::update_chat_atomic(&id, |c| {
            c.messages = (0..200).map(|i| Message { role: if i % 2 == 0 { "user" } else { "gemini" }.into(), text: format!("m{i}"), ..Default::default() }).collect();
            c.messages[199].blocks = json!([{ "t": "p", "c": [{ "s": "old block" }] }]);
            Ok(())
        }).unwrap();
        assert_eq!(earlier(&id, None, None).unwrap(), json!({ "messages": [], "from": 0, "at": [] }));
        // Every new turn moves the oldest one out.
        for _ in 0..101 {
            let reply = Message { role: "gemini".into(), ..Default::default() };
            store::start_turn(Some(&id), &[], None, &project, "", [Message { role: "user".into(), ..Default::default() }, reply], None).unwrap();
        }
        let texts = |page: &Value| page["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap_or("").to_owned()).collect::<Vec<_>>();
        let page = |before: Option<u64>| earlier(&id, before, None).unwrap();
        let last = page(None);
        assert_eq!(last["from"], 152);
        assert_eq!((texts(&last)[0].as_str(), texts(&last)[47].as_str(), last["messages"].as_array().unwrap().len()), ("m152", "m199", 50));
        // An odd place would start with a reply: its message comes along.
        let odd = page(Some(103));
        assert_eq!((odd["from"].clone(), texts(&odd)[0].as_str(), texts(&odd).last().unwrap().as_str()), (json!(52), "m52", "m102"));
        assert_eq!((page(Some(30))["from"].clone(), texts(&page(Some(30))).len()), (json!(0), 30));
        // Only what is new since a page that ended there.
        assert_eq!(texts(&earlier(&id, Some(160), Some(157)).unwrap()), ["m157", "m158", "m159"]);
        // One that cannot be read is missing, and each of the others says where it stands.
        fs::remove_file(folder(dir.path(), &id).unwrap().join("158.json")).unwrap();
        let rest = earlier(&id, Some(160), Some(157)).unwrap();
        assert_eq!((texts(&rest), rest["at"].clone()), (vec!["m157".to_owned(), "m159".to_owned()], json!([157, 159])));
        let last = page(None);
        // Never past the chat's own mark, and never another kind of chat.
        assert_eq!(page(Some(9_999)), last);
        assert!(earlier("missing", None, None).is_err());
        store::update_chat_atomic(&id, |c| { c.harness_run = Some("run".into()); Ok(()) }).unwrap();
        assert!(earlier(&id, None, None).is_err());
    }

    #[test]
    fn sweep_and_delete_keep_other_chats() {
        let root = std::env::temp_dir().join(format!("progravity-recall-{}", store::new_id()));
        fs::create_dir(&root).unwrap();
        let live = output_path(&root, "live", "cmd").unwrap();
        let orphan = output_path(&root, "orphan", "cmd").unwrap();
        write(&live, b"hello").unwrap();
        write(&orphan, b"old").unwrap();
        let link = live.with_file_name("command-link.txt");
        fs::hard_link(&orphan, &link).unwrap();
        assert!(open(&link).is_err());
        fs::remove_file(link).unwrap();
        sweep_at(&root, |id| id == "live");
        assert!(live.is_file());
        assert!(!orphan.exists());
        assert!(output_path(&root, "..", "cmd").is_none());
        assert!(output_path(&root, "live", "../cmd").is_none());
        remove(&root, "live");
        assert!(!live.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
