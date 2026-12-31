//! Zero-Angular hollow-origin WebView2 host (`https://gemini.google.com/app`).
//!
//! Loads a single hidden `gemini.google.com/app` document while stripping all 79 Gemini Angular/Wiz
//! JS bundles (20+ MB -> 0 MB), images, media, WASM, OneBar iframes, islands, feedback, and
//! telemetry. Preserves the genuine `/app` HTML, CSS, fonts, and `WIZ_global_data` so only the
//! 66 KB `www.google.com/js/bg/*.js` BotGuard VM runs in-page (~45 MB renderer), while all chats,
//! MCP tool turns, live looks, usage reads, and parallel subagents multiplex over `processSession`
//! with `TrySuspend` idle sleep and zero extra pages.
//!
//! Security invariant:
//! - Google cookies, WIZ tokens, `SAPISIDHASH` headers, and WebChannel session IDs
//!   (`gsessionid`, `SID`) stay strictly inside `hollow.js` and never cross IPC into Rust.
//! - Raw downlink frames carry the account's approximate location. They reach Rust only through
//!   `drain_stream`, to be parsed in memory below and dropped; they are NEVER stored, logged,
//!   written to disk or sent anywhere. Keep parse errors free of frame text (protocol.rs).
use super::protocol::{
    parse_cyrikd_connectors, parse_ot_aq7b_models, ConnectedApp, ConsentCard, ModelOption,
    WebChannelEvent, WebChannelParser, HOLLOW_HOST_URL,
};
use crate::binding::HollowCapture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const HOLLOW_LABEL: &str = "gemini_hollow";
const HOLLOW_SCRIPT: &str = include_str!("../hollow.js");
/// Only batchexecute RPCs audited not to echo session/WIZ tokens may return raw bodies to Rust.
pub const ALLOWED_BATCH_RPCS: &[&str] = &["otAQ7b", "cYRIkd"];
/// Only Gemini-generated image download URLs may be fetched via the hollow page's cookies.
pub const ALLOWED_MEDIA_PREFIXES: &[&str] = &[
    "https://lh3.googleusercontent.com/gg-dl/",
    "https://lh3.googleusercontent.com/gg/",
];
static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);
static OPEN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static ACTIVE_ACCOUNT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static LAST_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);
/// The steps at work in the page, by name.
static STEPS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
static HOLLOW_CRASHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_GENERATION: AtomicU64 = AtomicU64::new(1);
static HOLLOW_SCRIPT_INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_BOOTSTRAPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// Set before TrySuspend. A timeout or cancellation still needs a confirmed Resume.
static HOLLOW_SUSPENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_PRIMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_CRASH_NOTIFY: tokio::sync::Notify = tokio::sync::Notify::const_new();
static EXPERIMENT_BATCH_OFS01: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(debug_assertions)]
pub fn set_experiment_config(batch_ofs01: Option<bool>) -> Value {
    if let Some(v) = batch_ofs01 {
        EXPERIMENT_BATCH_OFS01.store(v, Ordering::Relaxed);
    }
    json!({
        "batchOfs01": EXPERIMENT_BATCH_OFS01.load(Ordering::Relaxed),
    })
}

struct StepGuard<'a>(&'a str);
impl<'a> StepGuard<'a> {
    fn enter(step: &'a str) -> Self {
        STEPS.lock().unwrap().push(step.into());
        if step != "ping" { touch_activity(); }
        Self(step)
    }
}
impl Drop for StepGuard<'_> {
    fn drop(&mut self) {
        let mut steps = STEPS.lock().unwrap();
        if let Some(i) = steps.iter().position(|s| s == self.0) { steps.swap_remove(i); }
        drop(steps);
        if self.0 != "ping" { touch_activity(); }
    }
}
/// What needs the page as it is: its steps at work and the replies being read.
fn at_work() -> Vec<String> {
    let mut all = STEPS.lock().unwrap().clone();
    all.extend((0..ACTIVE_STREAMS.load(Ordering::SeqCst)).map(|_| "reply".into()));
    all
}
type CachedList<T> = std::sync::Mutex<Option<(String, Instant, Vec<T>)>>;
const CACHE_TTL: Duration = Duration::from_secs(300);
static MODELS_CACHE: std::sync::LazyLock<CachedList<ModelOption>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));
static CONNECTORS_CACHE: std::sync::LazyLock<CachedList<ConnectedApp>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

/// Clear cached per-account hollow models and connectors (called on account switch or host close).
pub fn clear_caches() {
    *MODELS_CACHE.lock().unwrap() = None;
    *CONNECTORS_CACHE.lock().unwrap() = None;
    HOLLOW_BOOTSTRAPPED.store(false, Ordering::Release);
}

/// Active in-flight `run_stream` calls; prevents `sleep_if_idle`/`suspend_if_idle` from closing mid-turn.
static ACTIVE_STREAMS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Serializes concurrent `bootstrap_from` calls so parallel turns do not duplicate cold `/app` fetches.
static BOOTSTRAP_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());


pub fn next_stream_id() -> u64 {
    NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed)
}

/// The newest streams whose `start_turn` was handed to the page.
static STARTED: std::sync::Mutex<std::collections::VecDeque<String>> = std::sync::Mutex::new(std::collections::VecDeque::new());

/// A reply Google is writing now, as its Stop needs it.
#[derive(Clone, Default)]
struct Writing { stream: String, entry: Option<usize>, conversation: String, reply: String, routing: String }
static WRITING: std::sync::Mutex<Vec<Writing>> = std::sync::Mutex::new(Vec::new());
/// The replies that are being stopped at Google.
static ABORTING: std::sync::LazyLock<tokio::sync::watch::Sender<Vec<Writing>>> = std::sync::LazyLock::new(Default::default);
/// The conversations whose last reply Google has stopped. Such a conversation takes the next message, and Gemini still
/// knows the reply as far as it came, with or without a token (live 2026-12-27).
static STOPPED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Whether the chat at `path` (`/app/…`) goes on in its conversation though its last reply never came to an end. One
/// still being stopped counts: the next message waits for that.
pub fn stopped_at_google(path: &str) -> bool {
    STOPPED.lock().unwrap().iter().any(|c| is_at(c, path)) || ABORTING.borrow().iter().any(|w| is_at(&w.conversation, path))
}
fn is_at(conversation: &str, path: &str) -> bool { conversation.strip_prefix("c_").is_some_and(|c| path.strip_prefix("/app/") == Some(c)) }
#[cfg(test)]
pub(crate) fn forget_stopped() { STOPPED.lock().unwrap().clear(); QUITTING.store(false, Ordering::Relaxed); }
/// A page that crashed has to load again first, and a connection has to come back.
const ABORT_WITHIN: Duration = Duration::from_secs(20);

/// Google goes on with a reply that nobody reads any more, and its tool calls then meet those of the next one
/// (live 2026-12-27: after Stop it wrote its reply to the end, after a crash of the page it called for 40 seconds).
/// So a reply that ends here before its end is stopped there too, if need be from a new page. The next message
/// through the same connector waits for that ([`aborted`]); Stop does not.
fn abort_reply(app: &AppHandle, stream_id: &str) {
    let Some(w) = ({
        let mut all = WRITING.lock().unwrap();
        all.iter().position(|w| w.stream == stream_id).map(|i| all.swap_remove(i))
    }) else { return };
    struct Listed(String);
    impl Drop for Listed { fn drop(&mut self) { ABORTING.send_modify(|all| all.retain(|w| w.stream != self.0)); } }
    ABORTING.send_modify(|all| all.push(w.clone()));
    let listed = Listed(w.stream.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _listed = listed;
        let asked = Instant::now();
        let args = json!({ "conversation": w.conversation, "reply": w.reply, "routing": w.routing });
        let (mut said, mut tries) = ("err=timeout".to_owned(), 0);
        let _ = tokio::time::timeout(ABORT_WITHIN, async {
            loop {
                tries += 1;
                let answer = run_step_with_refresh(&app, "abort_reply", args.clone()).await;
                match answer {
                    Ok(v) => {
                        said = format!("ok={} status={} error={}", v["ok"], v["status"], v["error"]);
                        if v["ok"] == true {
                            let mut stopped = STOPPED.lock().unwrap();
                            if !stopped.contains(&w.conversation) {
                                if stopped.len() >= 64 { stopped.remove(0); }
                                stopped.push(w.conversation.clone());
                            }
                            if let Some(entry) = w.entry { crate::binding::stopped(entry); }
                            return;
                        }
                        let status = v["status"].as_u64();
                        let refused = v["stage"].as_str().is_some_and(|s| s.starts_with("bad_"));
                        let transient = matches!(status, Some(0 | 408 | 429)) || status.is_some_and(|s| s >= 500);
                        if refused || !transient { return; }
                    }
                    Err(_) => said = "err=step".into(),
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }).await;
        append_hollow_log(&format!("abort {} {said} tries={tries} after_ms={}", w.stream, asked.elapsed().as_millis()));
    });
}

/// The app is about to end. Google closes a stopped reply like a finished one, and this one must stay interrupted.
pub(crate) static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app quits or leaves the account: whatever Google writes now would go on and call tools of an app that is gone,
/// or of its next start.
pub async fn stop_all(app: &AppHandle) {
    let streams: Vec<_> = WRITING.lock().unwrap().iter().map(|w| w.stream.clone()).collect();
    for stream in streams { abort_reply(app, &stream); }
    let _ = tokio::time::timeout(Duration::from_secs(6), ABORTING.subscribe().wait_for(Vec::is_empty)).await;
}

/// Wait until no reply that called tools through `entry`, and none of the conversation at `path`, is still being
/// stopped at Google. A subagent that goes on can have another entry than before (live 2026-12-27).
pub async fn aborted(entry: usize, path: Option<&str>) {
    let busy = |w: &Writing| w.entry == Some(entry) || path.is_some_and(|p| is_at(&w.conversation, p));
    let _ = ABORTING.subscribe().wait_for(|all| !all.iter().any(busy)).await;
}

/// Abort and remove an in-page stream, or a start still on its way (bounded to 2 s so Stop can
/// never hang), and stop its reply at Google. Returns whether the prompt was posted, or None when nobody can tell
/// (the page went away with it).
pub async fn close_stream(app: &AppHandle, stream_id: &str) -> Option<bool> {
    let posted = close_in_page(app, stream_id).await;
    abort_reply(app, stream_id);
    posted
}

async fn close_in_page(app: &AppHandle, stream_id: &str) -> Option<bool> {
    let closed = tokio::time::timeout(Duration::from_secs(2), run_step(app, "close_stream", json!({ "id": stream_id }))).await;
    if !STARTED.lock().unwrap().iter().any(|id| id == stream_id) { return Some(false); }
    closed.ok()?.ok()?["posted"].as_bool()
}

/// Gemini joins the short lines it writes between tool calls with no space ("Checking the file
/// now.The file says hi.", seen live 2026-12-12). `breaks` holds Gemini's text as it stood when
/// each tool call came; where a sentence ended there and new text follows straight on, show a
/// paragraph break. A break is skipped if Gemini has since rewritten that earlier text.
fn with_step_breaks(raw: &str, breaks: &[String]) -> String {
    let mut out = String::with_capacity(raw.len() + 2 * breaks.len());
    let mut at = 0;
    for before in breaks {
        let rest = raw.strip_prefix(before.as_str()).unwrap_or_default();
        let closed = before.trim_end_matches(['"', '\'', ')', '*', '_', '`', '”', '’']);
        let ends_sentence = closed.ends_with(['.', '!', '?', ':', '…']);
        // A lowercase letter straight after the dot is a name (`AGENTS.md`), and a digit is a
        // number only after a digit (`1.5`): "under `assignment/`.6 Python files" is two sentences
        // (live 2026-12-14, a subagent reply).
        let digit_before = closed.chars().rev().nth(1).is_some_and(|c| c.is_ascii_digit());
        let continues_word = rest.starts_with(|c: char| c.is_ascii_lowercase() || (c.is_ascii_digit() && digit_before));
        if before.len() <= at || !ends_sentence || continues_word || rest.is_empty() || rest.starts_with(char::is_whitespace) {
            continue;
        }
        out.push_str(&raw[at..before.len()]);
        out.push_str("\n\n");
        at = before.len();
    }
    out.push_str(&raw[at..]);
    out
}

/// Where a new tool call starts: Gemini's "calling" announcement (status 1), once per
/// (position, counter), as tool-call attribution counts it. Later frames repeat the call's details
/// with other statuses, and a break per frame split "AGENTS.md" wherever a frame ended on the dot
/// (Harness² notes, 2026-12-13). The announcement names the connector, not the tool, so two calls
/// in a row differ only in their position.
#[derive(Default)]
struct ToolsSeen(Vec<((u64, usize), u64)>);

impl ToolsSeen {
    fn new_call(&mut self, frame: &super::protocol::TurnFrame) -> bool {
        let Some(at) = frame.tool_announcement.as_ref().filter(|a| a.is_calling()).and(frame.counter) else {
            return false;
        };
        let key = (frame.position, at);
        let new = !self.0.contains(&key);
        if new {
            self.0.push(key);
        }
        new
    }
}

#[cfg(test)]
#[test]
fn lines_between_tool_calls_get_a_paragraph_break() {
    let b = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(with_step_breaks("Checking the file now.The file says hi.", &b(&["Checking the file now."])),
        "Checking the file now.\n\nThe file says hi.");
    assert_eq!(with_step_breaks("One.Two.Three.", &b(&["One.", "One.Two."])), "One.\n\nTwo.\n\nThree.");
    // Already spaced, cut mid-sentence, rewritten earlier text, or nothing after it: unchanged.
    for (raw, before) in [("Done.\n\nNext.", "Done."), ("Reading the fi le.", "Reading the fi"),
        ("Rewritten.More.", "Original."), ("All done.", "All done."), ("See AGENTS.md:32.", "See AGENTS."),
        ("Version 1.5 works.", "Version 1.")] {
        assert_eq!(with_step_breaks(raw, &b(&[before])), raw);
    }
    assert_eq!(with_step_breaks("Saw **a.txt**.Then b.", &b(&["Saw **a.txt**."])), "Saw **a.txt**.\n\nThen b.");
    // A number that starts the next sentence is not a decimal.
    assert_eq!(with_step_breaks("Counting under `assignment/`.6 Python files.", &b(&["Counting under `assignment/`."])),
        "Counting under `assignment/`.\n\n6 Python files.");
    assert_eq!(with_step_breaks("Waiting.2 done.", &b(&["Waiting."])), "Waiting.\n\n2 done.");
}

/// Append one non-secret diagnostic line to `~/.progravity/hollow.log` (rotated at 256 KiB).
pub(crate) fn append_hollow_log(line: &str) {
    // The simulator's turns must not land in the user's own log: `cargo test` wrote 694 of them
    // into ~/.progravity/hollow.log, among the real turns a problem report is read from (2026-12-14).
    if cfg!(test) { return; }
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _writer = WRITER.lock().unwrap();
    let Ok(dir) = crate::store::data_dir() else { return; };
    if dir.symlink_metadata().and_then(|m| crate::tools::check_link(&dir, &m)).is_err() { return; }
    let path = dir.join("hollow.log");
    if let Ok(meta) = path.symlink_metadata() {
        if crate::tools::check_link(&path, &meta).is_err() || !meta.is_file() { return; }
        if meta.len() > 256 * 1024 {
            let rotated = dir.join("hollow.log.1");
            if rotated.symlink_metadata().is_ok_and(|m| crate::tools::check_link(&rotated, &m).is_err() || !m.is_file()) {
                return;
            }
            let _ = std::fs::rename(&path, rotated);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(f, "{} {line}", crate::store::now());
    }
}

fn touch_activity() {
    LAST_ACTIVITY_MS.store(crate::store::now(), Ordering::Relaxed);
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowTurnRequest {
    pub prompt: String,
    #[serde(default)]
    pub model_hex_id: String,
    #[serde(default)]
    pub mode: u32,
    #[serde(default)]
    pub think: u32,
    #[serde(default)]
    pub auth_user: u32,
    #[serde(default)]
    pub locale: Option<String>,
    /// Repeated `assistant.lamda.ToolMention` entries: `[["custom_mcp__<id>", "Progravity"]]`.
    #[serde(default)]
    pub tool_mentions: Vec<[String; 2]>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub continuation_token: Option<String>,
    #[serde(default)]
    pub parent_response_id: Option<String>,
    #[serde(default)]
    pub turn_index: u32,
    /// When true, sets field 46 (`inner[45] = 1`) so Gemini keeps the turn out of chat history.
    #[serde(default)]
    pub temporary: bool,
    /// Uploaded `/contrib_service/ttl_1d/<id>` attachments to include in `inner[0][3]`.
    #[serde(default)]
    pub attachments: Vec<HollowAttachment>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// How long the reply may take to start, where that is shorter than a pause in it may last. Not for the
    /// request after a card, where Gemini waits for the tool.
    #[serde(default)]
    pub first_secs: Option<u64>,
    /// How long Google may stay quiet once it has taken the message and before the model shows itself.
    #[serde(default)]
    pub quiet_secs: Option<u64>,
    #[serde(default)]
    pub batch_ofs01: Option<bool>,
    /// Gemini web's media tools: Video 1 landscape or 2 portrait, 3 Create music, 4 a Deep
    /// Research plan and 5 its Start research turn, 0 off (`hollow.js` `buildOfs0Payload`).
    #[serde(default)]
    pub media_tool: u8,
}

/// Reference to a file uploaded via `push.clients6.google.com/upload/` inside `hollow.js`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowAttachment {
    pub file_ref: String,
    pub mime: String,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
}

/// The file kind Gemini's page sends with an attachment (field 2 of the file reference), as its
/// own code picks it (read from the page 2026-12-21, `_.zD`/`_.Pld`): code and markup by extension
/// first, then a table by type, then by the type's family. Sending 1 (image) for every file made
/// Gemini fail on text and code files ("I encountered an error") or never answer; with the page's
/// numbers .txt, .py, .csv, .md, .json, .docx and .pdf were all read (live, 2026-12-21).
pub(crate) fn file_kind(mime: &str, filename: &str) -> u8 {
    // Gemini's list of code and markup extensions, verbatim; BUILD and makefile count by name.
    const CODE: &str = "asm asset bib boo c c++ cc ccc clang-format class cls coffee conf config cpp cql cs csh css cu cuh curl cxx d dart el erl es ets flake8 gitignore go gv h h++ hh hpp hrl hs htc htm html hxx in ini ipynb jad java js json json5 jsx jtd kt ktm lhs local lsp ltx lua m manifest map md meta metal mjs mm mo n3 p pas patch php pie pl pm po properties ps1 py r rb rmd rs s sample sass sc scala scm scss sgm sgml sh shaclc shex shtml si sl sos spo sql sty swift symbols t tag tcl tk tm toml tr ts tsx ttl types uri uris vue wgsl wml wmls xml yaml yml zone zsh";
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let ext = match name.rfind('.') { Some(i) if i > 0 => name[i + 1..].to_lowercase(), _ => String::new() };
    if name == "BUILD" || name == "makefile" || (!ext.is_empty() && CODE.split(' ').any(|e| e == ext)) { return 16; }
    // The page's table, for the types mime_for_attachment sends that differ from their family.
    match mime {
        "application/pdf" => 11,
        "application/msword" | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.template" => 10,
        "application/vnd.ms-excel" | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => 7,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => 12,
        "application/json" => 5,
        "application/rtf" => 3,
        m if m.starts_with("text/") => 3,
        m if m.starts_with("image/") => 1,
        m if m.starts_with("audio/") => 4,
        m if m.starts_with("video/") => 2,
        _ => 0,
    }
}

#[cfg(test)]
#[test]
fn file_kinds_match_what_geminis_page_sends() {
    // Captured from Gemini's own page on 2026-12-21.
    for (mime, name, kind) in [("text/plain", "note.txt", 3), ("text/plain", "a.py", 16), ("text/csv", "b.csv", 3),
        ("text/plain", "c.md", 16), ("application/json", "d.json", 16),
        ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", "e.docx", 10),
        ("application/pdf", "f.pdf", 11), ("image/png", "g.png", 1)] {
        assert_eq!(file_kind(mime, name), kind, "{name}");
    }
    assert_eq!(file_kind("video/mp4", "clip.mp4"), 2);
    assert_eq!(file_kind("audio/mpeg", "song.mp3"), 4);
    assert_eq!(file_kind("text/plain", r"C:\dir.v2\makefile"), 16);
    assert_eq!(file_kind("text/plain", ".env"), 3);
    assert_eq!(file_kind("application/octet-stream", "blob.bin"), 0);
}

/// Result of downloading an allowlisted Gemini-generated media URL inside `hollow.js`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowMedia {
    pub ok: bool,
    pub status: u16,
    pub mime: String,
    pub bytes: usize,
    pub base64: String,
}

/// Incremental non-secret progress update emitted during a streaming hollow turn.
#[derive(Clone, Debug, Default)]
pub struct HollowProgress {
    pub reconnecting: Option<bool>,
    pub text: Option<String>,
    pub thoughts: Option<String>,
    pub generated_images: Vec<String>,
    pub conversation_id: Option<String>,
    pub reply_id: Option<String>,
    pub model_name: Option<String>,
    pub chat_title: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowTurnResult {
    #[serde(skip)]
    pub(crate) history: Option<SavedReply>,
    /// Parsed answer before display-only paragraph breaks, for an interrupted hop.
    #[serde(skip)]
    pub(crate) partial: Option<String>,
    pub ok: bool,
    pub stopped: bool,
    /// Gemini marked the reply complete, so no call it announced can still come.
    pub done: bool,
    /// True once `ofs=1` was accepted (HTTP 200) or any downlink frame arrived (delivery evidence).
    pub uplink_sent: bool,
    pub text: String,
    pub thoughts: String,
    pub generated_images: Vec<String>,
    /// What Gemini's own Google Search gave the answer: cited pages, claims, the pages it found
    /// (protocol.rs `web_findings`).
    pub web: super::protocol::WebFindings,
    pub conversation_id: Option<String>,
    pub reply_id: Option<String>,
    pub continuation_token: Option<String>,
    pub consent_card: Option<ConsentCard>,
    pub model_name: Option<String>,
    pub chat_title: Option<String>,
    pub linked_connectors: Vec<String>,
    pub tool_calls: Vec<(String, String, i64)>,
    /// Gemini applied one of the account's own skills (Customize › Skills) in this turn: its own
    /// `expand_skills` call came in some frame (live 2026-12-19).
    pub skills: bool,
    pub announced_entries: Vec<usize>,
    pub status_error: Option<String>,
    pub usage_limit: Option<String>,
    pub elapsed_ms: u64,
}

/// Result returned by the debug bridge hollow look.
#[cfg(debug_assertions)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowLookResult {
    pub ok: bool,
    pub text: String,
    pub model_name: Option<String>,
    pub status_error: Option<String>,
    pub usage_limit: Option<String>,
    pub elapsed_ms: u64,
}

/// Open (or reuse) the hidden 50-byte hollow-origin WebView2 host window for the active account.
/// Automatically closes and reopens the host if the active Google account changed.
pub async fn open(app: &AppHandle) -> Result<(), String> {
    #[cfg(test)]
    if super::sim::active() {
        return Ok(());
    }
    // A read after a reply can outlive its test. A window it asks for then would never come, because no test runs the
    // window loop, and it would hold a worker of the runtime that all tests share.
    #[cfg(test)]
    if true { return Err("No Gemini simulator is installed.".into()); }
    let _guard = OPEN_LOCK.lock().await;
    let account_id = crate::accounts::active_id(app);
    let crashed = HOLLOW_CRASHED.swap(false, Ordering::SeqCst);
    if app.get_webview_window(HOLLOW_LABEL).is_some() {
        let same_account = !crashed
            && ACTIVE_ACCOUNT
                .lock()
                .unwrap()
                .as_deref()
                == Some(account_id.as_str());
        if same_account {
            wake_if_suspended(app).await?;
            touch_activity();
            return Ok(());
        }
        clear_caches();
        *ACTIVE_ACCOUNT.lock().unwrap() = None;
        HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
        HOLLOW_PRIMED.store(false, Ordering::SeqCst);
        if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
            let _ = super::destroy_window(&w).await;
        }
    }
    let profile = crate::accounts::profile(app);
    let initial: tauri::Url = "about:blank".parse().expect("blank URL");
    let builder = WebviewWindowBuilder::new(app, HOLLOW_LABEL, WebviewUrl::External(initial))
        .title("Progravity — Hollow Host")
        .inner_size(1000.0, 800.0)
        .visible(false)
        .skip_taskbar(true)
        .additional_browser_args(super::browser_args())
        .data_directory(crate::store::data_dir()?);
    let builder = match profile {
        Some(id) => builder.profile_identifier(id),
        None => builder,
    };
    let w = builder.build().map_err(host_failed)?;
    if let Some(id) = profile {
        if let Err(e) = super::verify_profile(&w, id).await {
            let _ = super::destroy_window(&w).await;
            return Err(e);
        }
    }
    let generation = HOLLOW_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    #[cfg(windows)]
    {
        let crash_app = app.clone();
        if let Err(e) = super::recovery::watch_process(&w, move |kind| match host_failure(kind.0) {
            HostFailure::Harmless => {}
            HostFailure::Hang => { tauri::async_runtime::spawn(check_hang(crash_app.clone(), generation)); }
            HostFailure::Gone => host_lost(&crash_app, generation),
        }) {
            let _ = super::destroy_window(&w).await;
            return Err(host_failed(e));
        }
    }
    #[cfg(windows)]
    // Keep WebView2's compositor and requestAnimationFrame active while the HWND stays hidden,
    // matching how gemini.rs drives active hidden pages.
    let _ = w.with_webview(|wv| unsafe {
        let _ = wv.controller().SetIsVisible(true);
    });
    #[cfg(windows)]
    {
        if let Err(e) = w.with_webview(install_asset_stripper) {
            let _ = super::destroy_window(&w).await;
            return Err(host_failed(e));
        }
    }
    HOLLOW_SCRIPT_INSTALLED.store(false, Ordering::SeqCst);
    HOLLOW_BOOTSTRAPPED.store(false, Ordering::SeqCst);
    let target: tauri::Url = HOLLOW_HOST_URL.parse().expect("hollow host URL");
    if let Err(e) = w.navigate(target) {
        let _ = super::destroy_window(&w).await;
        return Err(host_failed(e));
    }
    let loaded = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(loaded) = run_step(app, "ping", json!({})).await.ok().and_then(|v| page_loaded(&v)) { break loaded; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or(Err(SLOW_LOAD));
    if let Err(said) = loaded {
        append_hollow_log(if said == SLOW_LOAD { "host load_timeout" } else { "host offline" });
        let _ = super::destroy_window(&w).await;
        return Err(said.into());
    }
    HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
    HOLLOW_PRIMED.store(false, Ordering::SeqCst);
    *ACTIVE_ACCOUNT.lock().unwrap() = Some(account_id);
    touch_activity();
    Ok(())
}

/// What a "process failed" notice of the hidden page's WebView2 means for it.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum HostFailure { Harmless, Hang, Gone }

/// By `COREWEBVIEW2_PROCESS_FAILED_KIND`: the browser (0) or the page's own renderer (1) exited, or
/// the renderer stopped answering (2). WebView2 replaces every other process by itself: a frame's
/// renderer, the GPU process after a driver reset, a utility process.
#[cfg(any(windows, test))]
fn host_failure(kind: i32) -> HostFailure {
    match kind {
        0 | 1 => HostFailure::Gone,
        2 => HostFailure::Hang,
        _ => HostFailure::Harmless,
    }
}

#[cfg(test)]
#[test]
fn only_a_browser_or_page_renderer_exit_ends_the_host() {
    let of = |kinds: &[i32]| kinds.iter().map(|k| host_failure(*k)).collect::<Vec<_>>();
    assert_eq!(of(&[0, 1, 2]), [HostFailure::Gone, HostFailure::Gone, HostFailure::Hang]);
    assert!(of(&[3, 4, 5, 6, 7, 8, 9, 42]).iter().all(|f| *f == HostFailure::Harmless));
}

/// Ends every step under way and closes the host, so the next one opens a clean page.
/// Guarded by `generation` so a stale crash callback never closes a freshly rebuilt host.
#[cfg(windows)]
fn host_lost(app: &AppHandle, generation: u64) {
    if HOLLOW_GENERATION.load(Ordering::SeqCst) != generation {
        return;
    }
    HOLLOW_CRASHED.store(true, Ordering::SeqCst);
    HOLLOW_CRASH_NOTIFY.notify_waiters();
    crate::log::add("hollow: page process failed; closing hollow host for clean recovery".into());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = close_if_generation(&app, generation).await;
    });
}

/// A renderer that stopped answering gets the same 30 s as Gemini's own page (recovery.rs) to come
/// back. A page that closes meanwhile answers with an error, which is not a hang.
#[cfg(windows)]
async fn check_hang(app: AppHandle, generation: u64) {
    static CHECKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if CHECKING.swap(true, Ordering::SeqCst) { return; }
    let answer = super::cdp_in(&app, HOLLOW_LABEL, "Runtime.evaluate".into(), json!({ "expression": "1" }));
    let hung = tokio::time::timeout(Duration::from_secs(30), answer).await.is_err();
    CHECKING.store(false, Ordering::SeqCst);
    crate::log::add(format!("hollow: page stopped answering, {}", if hung { "still silent after 30 s" } else { "answered again" }));
    if hung { host_lost(&app, generation); }
}

const OFFLINE: &str = "There is no connection to Gemini. Check your internet connection, then press Try again.";
const SLOW_LOAD: &str = "Gemini did not load within 30 seconds. Check your internet connection, then press Try again.";

/// What `ping` says about the page being opened: loaded, the browser's own error page in its place
/// (no connection, so waiting longer is no use), or still loading.
fn page_loaded(ping: &Value) -> Option<Result<(), &'static str>> {
    if ping["offline"] == true { return Some(Err(OFFLINE)); }
    (ping["ok"] == true && ping["pathname"] == "/app").then_some(Ok(()))
}

/// Windows or WebView2 could not make the hidden page.
fn host_failed(e: impl std::fmt::Display) -> String {
    crate::log::add(format!("engine: hidden page: {e}"));
    "Gemini's page could not start. Try again. If it stays, restart Progravity.".into()
}

#[cfg(test)]
#[test]
fn the_browsers_error_page_ends_the_wait_for_gemini() {
    assert_eq!(page_loaded(&json!({ "ok": true, "pathname": "blank", "offline": false })), None);
    assert_eq!(page_loaded(&json!({ "ok": true, "pathname": "/", "offline": true })), Some(Err(OFFLINE)));
    assert_eq!(page_loaded(&json!({ "ok": true, "pathname": "/app", "offline": false })), Some(Ok(())));
}

/// Suspend the hidden hollow host (`SetIsVisible(false)` + `TrySuspend`) when idle for
/// `suspend_secs` so RAM drops while keeping the trusted BotGuard VM warm in place.
pub async fn suspend_if_idle(app: &AppHandle, suspend_secs: u64) -> Result<bool, String> {
    if app.get_webview_window(HOLLOW_LABEL).is_none() || HOLLOW_SUSPENDED.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let idle_ms = suspend_secs.saturating_mul(1000);
    if !at_work().is_empty() { return Ok(false); }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    let Ok(ping) = run_step(app, "ping", json!({})).await else {
        return Ok(false);
    };
    if ping.get("streams").and_then(Value::as_u64) != Some(0) {
        return Ok(false);
    }
    let _guard = OPEN_LOCK.lock().await;
    if HOLLOW_SUSPENDED.load(Ordering::SeqCst) || !at_work().is_empty() { return Ok(false); }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
        if suspend_host(&w).await { return Ok(true); }
        wake_if_suspended(app).await?;
    }
    Ok(false)
}

#[cfg(windows)]
async fn suspend_host(w: &tauri::WebviewWindow) -> bool {
    HOLLOW_SUSPENDED.store(true, Ordering::SeqCst);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = w.with_webview(move |wv| {
        use webview2_com::{Microsoft::Web::WebView2::Win32::ICoreWebView2_3, TrySuspendCompletedHandler};
        use windows::core::Interface;
        let _ = (|| -> windows::core::Result<()> {
            unsafe {
                let ctrl = wv.controller();
                ctrl.SetIsVisible(false)?;
                let core3 = ctrl.CoreWebView2()?.cast::<ICoreWebView2_3>()?;
                let tx = std::sync::Mutex::new(Some(tx));
                let handler = TrySuspendCompletedHandler::create(Box::new(move |err, suspended| {
                    if let Some(tx) = tx.lock().unwrap().take() {
                        let _ = tx.send(err.is_ok() && suspended);
                    }
                    Ok(())
                }));
                core3.TrySuspend(&handler)
            }
        })();
    });
    matches!(tokio::time::timeout(Duration::from_secs(3), rx).await, Ok(Ok(true)))
}

// OPEN_LOCK serializes suspend, resume and destruction. Never clear the flag on a failed wake.
async fn wake_if_suspended(app: &AppHandle) -> Result<(), String> {
    if !HOLLOW_SUSPENDED.load(Ordering::SeqCst) { return Ok(()); }
    #[cfg(windows)]
    {
        let failed = "Gemini's page could not wake up. Try again. If it stays, restart Progravity.";
        let w = app.get_webview_window(HOLLOW_LABEL).ok_or(failed)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        w.with_webview(move |wv| {
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
            use windows::core::Interface;
            let resumed = (|| -> windows::core::Result<()> {
                unsafe {
                    let ctrl = wv.controller();
                    ctrl.CoreWebView2()?.cast::<ICoreWebView2_3>()?.Resume()?;
                    ctrl.SetIsVisible(true)
                }
            })();
            let _ = tx.send(resumed.is_ok());
        }).map_err(|_| failed)?;
        if !matches!(tokio::time::timeout(Duration::from_secs(3), rx).await, Ok(Ok(true))) {
            append_hollow_log("host resume_failed");
            return Err(failed.into());
        }
    }
    #[cfg(not(windows))]
    let _ = app;
    HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
    Ok(())
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn a_failed_resume_still_requires_a_wake() {
    let _scene = super::sim::SCENARIO.lock().await;
    let app = super::sim::app(); // no host window
    HOLLOW_SUSPENDED.store(true, Ordering::SeqCst);
    let result = wake_if_suspended(&app).await;
    assert!(HOLLOW_SUSPENDED.swap(false, Ordering::SeqCst));
    assert!(result.is_err());
}

/// Destroy the hollow host window cleanly.
pub async fn close(app: &AppHandle) -> Result<bool, String> {
    let _guard = OPEN_LOCK.lock().await;
    close_locked(app).await
}

#[cfg(windows)]
async fn close_if_generation(app: &AppHandle, generation: u64) -> Result<bool, String> {
    let _guard = OPEN_LOCK.lock().await;
    if HOLLOW_GENERATION.load(Ordering::SeqCst) != generation {
        return Ok(false);
    }
    close_locked(app).await
}

async fn close_locked(app: &AppHandle) -> Result<bool, String> {
    HOLLOW_GENERATION.fetch_add(1, Ordering::SeqCst);
    clear_caches();
    *ACTIVE_ACCOUNT.lock().unwrap() = None;
    HOLLOW_CRASHED.store(false, Ordering::SeqCst);
    HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
    HOLLOW_PRIMED.store(false, Ordering::SeqCst);
    HOLLOW_SCRIPT_INSTALLED.store(false, Ordering::SeqCst);
    HOLLOW_BOOTSTRAPPED.store(false, Ordering::SeqCst);
    let Some(w) = app.get_webview_window(HOLLOW_LABEL) else {
        return Ok(false);
    };
    super::destroy_window(&w).await?;
    Ok(true)
}

/// The error for an account that never opened Gemini: its one-time welcome, terms or age page
/// stands in front of every signed-in request (bootstrap's `setupNeeded`).
pub const SETUP_NEEDED: &str = "This Google account has not used Gemini yet.";

/// True when a bootstrap result says Gemini's first-use steps are still pending.
fn setup_needed(boot: &Value) -> bool {
    boot.get("setupNeeded").and_then(Value::as_bool) == Some(true)
}

/// True for the error that [`SETUP_NEEDED`] stands for.
pub fn is_setup_needed(error: &str) -> bool {
    error == SETUP_NEEDED
}

/// The first problem a fresh bootstrap shows for signed-in work.
fn bootstrap_problem(boot: &Value) -> Option<String> {
    if boot.get("redirectedToSignIn").and_then(Value::as_bool) == Some(true) {
        return Some("Google sign-in is needed. Show the Gemini window from Settings and sign in there, then try again.".into());
    }
    if setup_needed(boot) {
        return Some(SETUP_NEEDED.into());
    }
    if boot.get("hasApiKey").and_then(Value::as_bool) != Some(true) {
        return Some(step_failed("bootstrap no_api_key", boot, NOT_READY));
    }
    if boot.get("hasServerToken").and_then(Value::as_bool) != Some(true) {
        return Some(step_failed("bootstrap no_server_token", boot, NOT_READY));
    }
    None
}

const NOT_READY: &str = "Gemini's page did not load completely.";

/// What a person reads when a page step failed: what could not be done, and what to do. The
/// step's result itself never goes into a message: it could hold whatever Google sent. Its stage
/// and numbers go to hollow.log.
pub(crate) fn step_failed(step: &str, res: &Value, could_not: &str) -> String {
    let stage = res["stage"].as_str()
        .filter(|s| s.len() <= 48 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')).unwrap_or("-");
    let status = res["status"].as_u64().unwrap_or(0);
    append_hollow_log(&format!("step {step} failed stage={stage} status={status} error={}", res["error"].as_i64().unwrap_or(0)));
    let next = match status {
        400 | 401 | 403 => "Try again. If it stays, show the Gemini window from Settings and sign in there.",
        429 => "Google is getting too many requests right now. Wait a minute, then try again.",
        500..=599 => "Google's server had a problem. Try again in a moment.",
        _ => "Try again in a moment.",
    };
    format!("{could_not} {next}")
}

#[cfg(test)]
#[test]
fn a_failed_step_never_quotes_what_google_sent() {
    for (res, next) in [
        (json!({ "ok": false, "status": 400, "body": "xsrf SAPISID=secret", "stage": "SAPISID=secret" }), "sign in"),
        (json!({ "ok": false, "status": 503, "stage": "upload_part", "error": "SAPISID=secret" }), "server had a problem"),
        (json!({ "ok": false, "status": 429 }), "Wait a minute"),
        (json!("SAPISID=secret"), "in a moment"),
    ] {
        let said = step_failed("models", &res, "Gemini's models could not be read.");
        assert!(said.starts_with("Gemini's models could not be read. ") && said.contains(next) && said.ends_with('.'), "{said}");
        assert!(!said.contains(['{', '_', '=']), "{said}");
    }
}

/// Combined sign-in and first-use setup state from a single `bootstrap` call so cold start never
/// runs two back-to-back bootstraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInState {
    SignedOut,
    SetupNeeded,
    Ready,
}

fn sign_in_state_from_boot(boot: &Value) -> SignInState {
    let redirected = boot
        .get("redirectedToSignIn")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_sapisid = boot
        .get("hasSapisid")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_api_key = boot
        .get("hasApiKey")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if redirected || !has_sapisid || !has_api_key {
        SignInState::SignedOut
    } else if setup_needed(boot) {
        SignInState::SetupNeeded
    } else {
        SignInState::Ready
    }
}

/// Check sign-in and Gemini first-use setup readiness in a single `bootstrap` round-trip.
pub async fn sign_in_state(app: &AppHandle) -> Result<SignInState, String> {
    let boot = bootstrap(app).await?;
    let status = boot.get("status").and_then(Value::as_u64).unwrap_or(200);
    if status >= 500 || status == 429 || status == 0 {
        return Err(step_failed("bootstrap", &boot, "Could not reach Gemini."));
    }
    Ok(sign_in_state_from_boot(&boot))
}

/// Whether Gemini can serve this signed-in account now: `Ok(false)` while its first-use steps
/// are pending. Used to keep the sign-in window open until those steps are done.
pub async fn gemini_ready(app: &AppHandle) -> Result<bool, String> {
    Ok(!setup_needed(&bootstrap(app).await?))
}

#[cfg(test)]
#[test]
fn a_bootstrap_with_gemini_setup_pending_maps_to_the_setup_error() {
    let ready = json!({ "hasSapisid": true, "hasApiKey": true, "hasServerToken": true, "setupNeeded": false });
    assert_eq!(bootstrap_problem(&ready), None);
    assert_eq!(sign_in_state_from_boot(&ready), SignInState::Ready);
    let pending = json!({ "hasSapisid": true, "hasApiKey": true, "hasServerToken": false, "setupNeeded": true });
    let problem = bootstrap_problem(&pending).unwrap();
    assert!(is_setup_needed(&problem), "{problem}");
    assert_eq!(sign_in_state_from_boot(&pending), SignInState::SetupNeeded);
    // Older host scripts send no flag: not a setup problem.
    assert!(!setup_needed(&json!({ "hasApiKey": true, "hasServerToken": true })));
    // Sent to sign-in wins: that is a sign-in problem, whatever the other flags say.
    let signed_out = json!({ "redirectedToSignIn": true, "setupNeeded": true });
    let problem = bootstrap_problem(&signed_out).unwrap();
    assert!(!is_setup_needed(&problem));
    assert!(problem.contains("sign-in"), "{problem}");
    assert!(!is_setup_needed(&bootstrap_problem(&json!({})).unwrap()));
    assert_eq!(sign_in_state_from_boot(&signed_out), SignInState::SignedOut);
}

/// Check whether the active Google account is signed in via the hollow host without opening
/// Gemini's full Angular page. Returns `Ok(false)` if redirected to sign-in or missing `SAPISID`.
#[cfg(debug_assertions)]
pub async fn check_signed_in(app: &AppHandle) -> Result<bool, String> {
    Ok(sign_in_state(app).await? != SignInState::SignedOut)
}

/// Close the hollow host to reclaim RAM when idle for at least `idle_secs` and no streams are open.
/// The next hollow call wakes and re-bootstraps the host transparently.
pub async fn sleep_if_idle(app: &AppHandle, idle_secs: u64) -> Result<bool, String> {
    if app.get_webview_window(HOLLOW_LABEL).is_none() {
        return Ok(false);
    }
    let idle_ms = idle_secs.saturating_mul(1000);
    if !at_work().is_empty() { return Ok(false); }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    // A suspended host was only suspended with 0 open streams; skip pinging it so we never
    // send 87 KB of JS into a suspended renderer.
    if !HOLLOW_SUSPENDED.load(Ordering::SeqCst) {
        let ping = run_step(app, "ping", json!({})).await?;
        if ping.get("streams").and_then(Value::as_u64) != Some(0) {
            return Ok(false);
        }
    }
    // Re-check activity & in-flight steps/streams inside OPEN_LOCK so a concurrent turn cannot hit a closed window.
    let _guard = OPEN_LOCK.lock().await;
    if !at_work().is_empty() { return Ok(false); }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    close_locked(app).await
}

/// A chat's move into its notebook takes Google 1 to 7 seconds.
const PAGE_FREE_WITHIN: Duration = Duration::from_secs(10);

/// Loads the page anew before a message goes out once more. The caller knows that no other reply uses it, so only
/// upkeep can (a chat's move into its notebook, a look at the usage), and that ends by itself. A stream still open in
/// the page has no reader then, and does not keep it.
pub async fn renew(app: &AppHandle) -> Result<(), String> {
    let left = free(at_work, PAGE_FREE_WITHIN).await;
    if !left.is_empty() {
        append_hollow_log(&format!("recovery host retained by={}", left.join(",")));
        return Ok(());
    }
    let _guard = OPEN_LOCK.lock().await;
    // A step enters before it takes this lock, so one that came just now is seen here.
    let left = at_work();
    if left.is_empty() && close_locked(app).await? { append_hollow_log("recovery host refreshed"); }
    else { append_hollow_log(&format!("recovery host retained by={}", left.join(","))); }
    Ok(())
}

/// Waits until nothing is at work, and returns what still is after `within`.
async fn free(at_work: impl Fn() -> Vec<String>, within: Duration) -> Vec<String> {
    let until = tokio::time::Instant::now() + within;
    loop {
        let left = at_work();
        if left.is_empty() || tokio::time::Instant::now() >= until { return left; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_page_waits_for_upkeep_but_not_for_ever() {
    let started = tokio::time::Instant::now();
    let moving = || if started.elapsed() < Duration::from_secs(7) { vec!["move_to_notebook".to_owned()] } else { vec![] };
    assert!(free(moving, PAGE_FREE_WITHIN).await.is_empty(), "a move that ends does not keep the page");
    assert!(started.elapsed() < Duration::from_secs(8));
    let hung = || vec!["move_to_notebook".to_owned()];
    assert_eq!(free(hung, PAGE_FREE_WITHIN).await, ["move_to_notebook"], "the log names what kept it");
    assert!(started.elapsed() < Duration::from_secs(18));
}

/// Run a temporary one-shot hollow live look (`view_media` / `screenshot`): upload the media
/// bytes in-page and ask Gemini in an unbound stream (no MCP tools, no persisted chat).
#[cfg(debug_assertions)] // Used by the debug bridge hollow_look action.
pub async fn look(
    app: &AppHandle,
    filename: &str,
    mime: &str,
    bytes: &[u8],
    prompt: &str,
    mode_label: Option<&str>,
    level_label: Option<&str>,
) -> Result<HollowLookResult, String> {
    let catalog = models(app).await?;
    let (model_hex_id, mode, think) = if mode_label.is_some() {
        super::protocol::resolve_model_choice(&catalog, mode_label, level_label)?
    } else {
        super::protocol::look_model_choice(&catalog)?
    };
    let attachment = upload_bytes(app, filename, mime, bytes).await?;
    let req = HollowTurnRequest {
        prompt: prompt.to_string(),
        model_hex_id,
        mode,
        think,
        temporary: true,
        attachments: vec![attachment],
        timeout_secs: Some(90),
        ..Default::default()
    };
    let res = run_turn(app, req, Some(false)).await?;
    Ok(HollowLookResult {
        ok: res.ok,
        text: res.text,
        model_name: res.model_name,
        status_error: res.status_error,
        usage_limit: res.usage_limit,
        elapsed_ms: res.elapsed_ms,
    })
}

/// The page went away while a step ran, or just before it.
const HOST_LOST: &str = "Gemini's page stopped working and was restarted. Press Try again.";

/// Evaluate a step in `hollow.js` inside the hollow host window.
pub async fn run_step(app: &AppHandle, step: &str, args: Value) -> Result<Value, String> {
    // Tests only: the offline Gemini simulator answers every step (gemini/sim.rs).
    #[cfg(test)]
    if super::sim::active() {
        return super::sim::step(app, step, &args).await;
    }
    let _step_guard = StepGuard::enter(step);
    if step != "ping" {
        let _guard = OPEN_LOCK.lock().await;
        wake_if_suspended(app).await?;
    }
    // Reuse the installed in-page dispatcher (window.__pgHollow.run / drainWait) so we never
    // re-transmit and re-compile 87 KB of hollow.js on every CDP step.
    let using_cached_run = step != "drain_stream" && HOLLOW_SCRIPT_INSTALLED.load(Ordering::Acquire);
    let make_expr = |cached: bool| -> String {
        if step == "drain_stream" {
            let wait_ms = args["waitMs"].as_u64().unwrap_or(0);
            if wait_ms > 0 {
                format!("window.__pgHollow.drainWait ? window.__pgHollow.drainWait({}, {wait_ms}) : window.__pgHollow.drain({})", args["id"], args["id"])
            } else {
                format!("window.__pgHollow.drain({})", args["id"])
            }
        } else if cached {
            format!("(window.__pgHollow && window.__pgHollow.run) ? window.__pgHollow.run({}, {}) : ({{ __pgNeedsInstall: true }})", json!(step), args)
        } else {
            format!("({HOLLOW_SCRIPT})({}, {})", json!(step), args)
        }
    };
    let idempotent = !matches!(
        step,
        "start_turn" | "create_notebook" | "upload_part" | "delete_failed_chat"
            | "delete_notebook" | "move_to_notebook" | "finish_turn"
    );
    let mut cached = using_cached_run;
    let mut v = loop {
        let crash_wait = HOLLOW_CRASH_NOTIFY.notified();
        tokio::pin!(crash_wait);
        crash_wait.as_mut().enable();
        if HOLLOW_CRASHED.load(Ordering::SeqCst) {
            return Err(HOST_LOST.into());
        }
        let eval_params = json!({
            "expression": make_expr(cached),
            "awaitPromise": true,
            "returnByValue": true,
        });
        let cdp = async {
            if idempotent {
                super::cdp_in(app, HOLLOW_LABEL, "Runtime.evaluate".into(), eval_params).await
            } else {
                super::cdp_in_no_retry(app, HOLLOW_LABEL, "Runtime.evaluate".into(), eval_params).await
            }
        };
        let v = tokio::select! {
            biased;
            _ = crash_wait => return Err(HOST_LOST.into()),
            res = cdp => res.map_err(|e| {
                if e == super::NO_ANSWER { return e; }
                if step != "ping" { append_hollow_log(&format!("step {step} lost {}", e.chars().take(120).collect::<String>())); }
                HOST_LOST.into()
            })?,
        };
        if cached && v.pointer("/result/value/__pgNeedsInstall").and_then(Value::as_bool) == Some(true) {
            HOLLOW_SCRIPT_INSTALLED.store(false, Ordering::Release);
            HOLLOW_BOOTSTRAPPED.store(false, Ordering::Release);
            cached = false;
            continue;
        }
        if !cached && step != "drain_stream" && v.get("exceptionDetails").is_none() {
            HOLLOW_SCRIPT_INSTALLED.store(true, Ordering::Release);
        }
        break v;
    };
    if let Some(ex) = v.get("exceptionDetails") {
        let threw = StepThrew::from_exception(step, ex);
        append_hollow_log(&format!("step {} threw {}", threw.step, threw.kind));
        return Err(threw.to_string());
    }
    let mut value = v.pointer_mut("/result/value").map(Value::take).unwrap_or(Value::Null);
    integral_numbers(&mut value);
    Ok(value)
}

/// A `hollow.js` step that threw, as Rust may see it: the step and the exception's class, never
/// the exception's text or `exceptionDetails.text`. That text can quote what the page failed on (a
/// `JSON.parse` error quotes the page's text, a fetch error its URL), so it could one day hold a
/// token (security review 2026-12-13, "Free-text errors from the page").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StepThrew {
    step: String,
    kind: &'static str,
}

impl StepThrew {
    /// The exception classes the message may name; any other class reads as `exception`.
    /// `NetworkError` is hollow.js's own: a fetch that got no answer at all.
    const KINDS: [&'static str; 8] =
        ["Error", "TypeError", "SyntaxError", "RangeError", "ReferenceError", "DOMException", "AbortError", "NetworkError"];

    pub(crate) fn new(step: &str, class: &str) -> Self {
        // Step names are Rust's own literals; the filter keeps the message short and plain anyway.
        let step = if !step.is_empty() && step.len() <= 32 && step.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            step.to_owned()
        } else {
            "step".to_owned()
        };
        let kind = Self::KINDS.iter().find(|k| **k == class).copied().unwrap_or("exception");
        Self { step, kind }
    }

    /// From a CDP `exceptionDetails`, reading only `exception.className`.
    pub(crate) fn from_exception(step: &str, details: &Value) -> Self {
        Self::new(step, details.pointer("/exception/className").and_then(Value::as_str).unwrap_or(""))
    }
}

impl std::fmt::Display for StepThrew {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.kind == "NetworkError" {
            return f.write_str(&page_error_text("fetch_failed"));
        }
        f.write_str(&page_error_text("unexpected"))
    }
}

#[cfg(test)]
#[test]
fn a_turn_of_changed_frames_gets_a_typed_reason_and_a_gemini_error_stays() {
    use super::protocol::{CHANGED_SHAPE_REASON, CUT_FRAME_REASON};
    let timeout = no_content_reason(Duration::from_secs(60));
    // Nothing usable and frames in a shape the parser does not know: the shape is the reason,
    // also in place of "no content in time" (the frames did come, in another shape).
    assert_eq!(changed_shape_reason(None, true, 3, false), Some(CHANGED_SHAPE_REASON));
    assert_eq!(changed_shape_reason(Some(&timeout), true, 1, false), Some(CHANGED_SHAPE_REASON));
    // Gemini's own error is more specific and stays.
    assert_eq!(changed_shape_reason(Some("8: RESOURCE_EXHAUSTED"), true, 3, true), None);
    // Something usable came: unknown frames alone are no reason (the log counts them).
    assert_eq!(changed_shape_reason(None, false, 3, false), None);
    // A stream that stopped inside a frame before Gemini marked the reply done.
    assert_eq!(changed_shape_reason(None, false, 0, true), Some(CUT_FRAME_REASON));
    assert_eq!(changed_shape_reason(Some(&timeout), true, 0, true), None, "the timeout says more");
    assert_eq!(changed_shape_reason(None, true, 0, false), None);
}

#[cfg(test)]
#[test]
fn a_thrown_step_keeps_its_name_and_class_and_drops_the_page_text() {
    let details = json!({
        "text": "Uncaught (in promise) SAPISID=secret",
        "exception": {
            "className": "SyntaxError",
            "description": "SyntaxError: Unexpected token 'S', \"SAPISID=secret; __Secure-3PSID=x\" is not valid JSON\n    at https://push.clients6.google.com/upload/?upload_id=abc",
        },
    });
    let threw = StepThrew::from_exception("drain_stream", &details);
    assert_eq!((threw.step.as_str(), threw.kind), ("drain_stream", "SyntaxError"));
    let e = threw.to_string();
    assert_eq!(e, page_error_text("unexpected"), "the step and class go to hollow.log only");
    for secret in ["SAPISID", "secret", "__Secure", "upload_id", "push.clients6"] {
        assert!(!e.contains(secret), "{secret} leaked into {e}");
    }
    // An unknown or page-chosen class and a missing exception both read as `exception`.
    let odd = json!({ "exception": { "className": "SAPISID=secret" }, "text": "SAPISID=secret" });
    assert_eq!(StepThrew::from_exception("start_turn", &odd).kind, "exception");
    assert_eq!(StepThrew::from_exception("bootstrap", &json!({ "text": "x" })).kind, "exception");
    assert_eq!(StepThrew::new("a b\nSAPISID", "TypeError").step, "step");
    // A fetch that got no answer reads as a dropped connection, in plain words.
    assert_eq!(StepThrew::new("start_turn", "NetworkError").to_string(), page_error_text("fetch_failed"));
}

/// JavaScript has one number type, and DevTools hands numbers beyond 32 bits to Rust as doubles,
/// so `as_u64` found no value in any timestamp hollow.js returned. Gemini's reset times looked
/// missing, and a Harness² run at its usage guard re-read usage every minute instead of waiting
/// for the reset (seen 2026-12-12 at 93 % and 2026-12-13 at 98 %). Whole numbers become integers.
fn integral_numbers(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => {
            const SAFE: f64 = 9_007_199_254_740_991.0; // Number.MAX_SAFE_INTEGER
            if let Some(f) = n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() <= SAFE) {
                *v = if f >= 0.0 { Value::from(f as u64) } else { Value::from(f as i64) };
            }
        }
        Value::Array(items) => items.iter_mut().for_each(integral_numbers),
        Value::Object(map) => map.values_mut().for_each(integral_numbers),
        _ => {}
    }
}

#[cfg(test)]
#[test]
fn whole_numbers_from_javascript_read_as_integers() {
    let mut v: Value = serde_json::from_str(r#"{"current":{"used":98,"reset_at":1797114362404.0},"x":[-3.0,0.5,1e300]}"#).unwrap();
    integral_numbers(&mut v);
    assert_eq!(v["current"]["reset_at"].as_u64(), Some(1_797_114_362_404));
    assert_eq!(v["x"][0].as_i64(), Some(-3));
    assert_eq!(v["x"][1].as_f64(), Some(0.5), "fractions stay");
    assert!(v["x"][2].as_u64().is_none(), "beyond the safe range stays a double");
}

/// Prime a newly loaded hollow host with one brief suspend/resume visibility cycle so BotGuard
/// receives a real `visibilitychange` transition before the very first cold-start turn.
async fn prime_host_once(app: &AppHandle) -> Result<(), String> {
    let _guard = OPEN_LOCK.lock().await;
    if HOLLOW_PRIMED.load(Ordering::SeqCst) { return Ok(()); }
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
        suspend_host(&w).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        wake_if_suspended(app).await?;
    }
    #[cfg(not(windows))]
    let _ = app;
    HOLLOW_PRIMED.store(true, Ordering::SeqCst);
    Ok(())
}

/// Fetch `GET /app` as plain text inside the hollow origin and store `WIZ_global_data`
/// tokens strictly in-page. Returns ONLY non-secret booleans and `buildLabel` to Rust.
pub async fn bootstrap(app: &AppHandle) -> Result<Value, String> {
    bootstrap_from(app, false).await
}

/// True for a result that says Google refused the page's tokens, or that it has none.
fn needs_fresh_tokens(res: &Value) -> bool {
    res["ok"] != true
        && (matches!(res["stage"].as_str(), Some("bootstrap_required" | "server_token_missing"))
            || matches!(res["status"].as_u64(), Some(400 | 401 | 403)))
}

/// Ensure bootstrapped, run a step, and if Google refused the page's tokens, re-bootstrap fresh once and retry.
async fn run_step_with_refresh(app: &AppHandle, step: &str, args: Value) -> Result<Value, String> {
    ensure_bootstrapped(app).await?;
    let res = run_step(app, step, args.clone()).await?;
    if !needs_fresh_tokens(&res) {
        return Ok(res);
    }
    let boot = bootstrap_from(app, true).await?;
    if let Some(problem) = bootstrap_problem(&boot) {
        return Err(problem);
    }
    run_step(app, step, args).await
}

/// `fresh`: Google refused the tokens in use, so they are read from a new `/app`, never from the
/// document they came from.
async fn bootstrap_from(app: &AppHandle, fresh: bool) -> Result<Value, String> {
    let _boot_lock = BOOTSTRAP_LOCK.lock().await;
    if fresh {
        HOLLOW_BOOTSTRAPPED.store(false, Ordering::Release);
    }
    open(app).await?;
    let res = run_step(app, "bootstrap", json!({ "fresh": fresh })).await?;
    if bootstrap_problem(&res).is_none() {
        HOLLOW_BOOTSTRAPPED.store(true, Ordering::Release);
    }
    if res.get("bgReady").and_then(Value::as_bool) == Some(true) {
        prime_host_once(app).await?;
    }
    Ok(res)
}

/// Run an allowlisted same-origin `batchexecute` RPC strictly in-page (XSRF `at` and `f.sid` never leave JS).
pub async fn batchexecute(
    app: &AppHandle,
    rpc_id: &str,
    payload: Value,
    source_path: Option<&str>,
    locale: Option<&str>,
) -> Result<Value, String> {
    if !ALLOWED_BATCH_RPCS.contains(&rpc_id) {
        return Err(format!("batchexecute RPC '{rpc_id}' is not in ALLOWED_BATCH_RPCS"));
    }
    open(app).await?;
    if cfg!(test) || !HOLLOW_BOOTSTRAPPED.load(Ordering::Acquire) {
        let ping = run_step(app, "ping", json!({})).await?;
        if ping.get("bootstrapped").and_then(Value::as_bool) != Some(true) {
            let boot = bootstrap(app).await?;
            if setup_needed(&boot) { return Err(SETUP_NEEDED.into()); }
        } else {
            HOLLOW_BOOTSTRAPPED.store(true, Ordering::Release);
        }
    }
    let args = json!({
        "rpcId": rpc_id,
        "payload": payload,
        "sourcePath": source_path.unwrap_or("/app"),
        "locale": locale.unwrap_or("en-GB"),
    });
    let res = run_step(app, "batchexecute", args.clone()).await?;
    if !needs_fresh_tokens(&res) { return Ok(res); }
    if setup_needed(&bootstrap_from(app, true).await?) { return Err(SETUP_NEEDED.into()); }
    run_step(app, "batchexecute", args).await
}

/// The signed-in account's models and thinking levels via `otAQ7b`, with Google's own
/// per-model access flag. A reply answered on another model changes nothing here: live
/// 2026-12-14, Gemini answered a one-word reply with 4 Hydrogen High on an account that has
/// 4 Neon, and marking 4 Neon unavailable then stopped every later message.
async fn fetch_catalog(app: &AppHandle, account: &str) -> Result<Vec<ModelOption>, String> {
    let res = batchexecute(app, "otAQ7b", json!([]), None, None).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(step_failed("models", &res, "Gemini's models could not be read."));
    }
    let body = res.get("body").and_then(Value::as_str).unwrap_or("");
    let parsed = parse_ot_aq7b_models(body)
        .map_err(|why| step_failed(&format!("models unreadable {why}"), &Value::Null, "Gemini's models could not be read."))?;
    *MODELS_CACHE.lock().unwrap() = Some((account.to_string(), Instant::now(), parsed.clone()));
    Ok(parsed)
}

pub async fn models_fresh(app: &AppHandle) -> Result<Vec<ModelOption>, String> {
    fetch_catalog(app, &crate::accounts::active_id(app)).await
}

pub async fn models(app: &AppHandle) -> Result<Vec<ModelOption>, String> {
    let account = crate::accounts::active_id(app);
    if let Some((acc, at, cached)) = MODELS_CACHE.lock().unwrap().clone() {
        if acc == account && at.elapsed() < CACHE_TTL {
            return Ok(cached);
        }
    }
    fetch_catalog(app, &account).await
}

/// Fetch the signed-in account's model menu formatted for the UI model picker (`{ "modes": [...] }`),
/// strongest first (Gemini's own list reversed, `protocol::sort_models`), unavailable models greyed out.
pub async fn models_menu(app: &AppHandle, selected_label: Option<&str>) -> Result<Value, String> {
    let options = models_fresh(app).await?;
    Ok(super::protocol::models_menu(&options, selected_label))
}

/// Discover the signed-in account's connected custom MCP apps (`custom_mcp__<id>`) via `cYRIkd`.
pub async fn connectors(app: &AppHandle, locale: Option<&str>) -> Result<Vec<ConnectedApp>, String> {
    let loc = locale.unwrap_or("en-GB");
    let res = batchexecute(app, "cYRIkd", json!([loc]), None, Some(loc)).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(step_failed("connectors", &res, "Gemini's list of connected apps could not be read."));
    }
    let body = res.get("body").and_then(Value::as_str).unwrap_or("");
    let parsed = parse_cyrikd_connectors(body)
        .map_err(|why| step_failed(&format!("connectors unreadable {why}"), &Value::Null, "Gemini's list of connected apps could not be read."))?;
    let account = crate::accounts::active_id(app);
    *CONNECTORS_CACHE.lock().unwrap() = Some((account, Instant::now(), parsed.clone()));
    Ok(parsed)
}

/// Whether Gemini's list, as last read, has an app with this ID.
pub fn lists(connector_id: &str) -> bool {
    CONNECTORS_CACHE.lock().unwrap().as_ref().is_some_and(|(_, _, apps)| apps.iter().any(|a| a.connector_id == connector_id))
}

fn cached_apps(app: &AppHandle) -> Option<Vec<ConnectedApp>> {
    let (account, at, apps) = CONNECTORS_CACHE.lock().unwrap().clone()?;
    (account == crate::accounts::active_id(app) && at.elapsed() < CACHE_TTL).then_some(apps)
}

async fn connected_apps(app: &AppHandle) -> Result<Vec<ConnectedApp>, String> {
    match cached_apps(app) {
        Some(apps) => Ok(apps),
        None => connectors(app, None).await,
    }
}

/// Resolve a connected custom MCP app's `[connector_id, title]` pair by exact title via `cYRIkd`,
/// using the per-account cache and refreshing once if the title is missing.
pub async fn resolve_connector(app: &AppHandle, title: &str) -> Result<[String; 2], String> {
    if let Some(found) = cached_apps(app).and_then(|apps| apps.into_iter().find(|a| a.title == title)) {
        return Ok([found.connector_id, found.title]);
    }
    let apps = connectors(app, None).await?;
    let found = apps
        .into_iter()
        .find(|a| a.title == title)
        .ok_or_else(|| link_again(app, title))?;
    Ok([found.connector_id, found.title])
}

/// Gemini's list was read and our app is not in it: it was removed or disconnected in Gemini, and
/// a removed app never calls, so no refused token can start the repair. Starts the same repair a
/// refused token does, and says so.
fn link_again(app: &AppHandle, title: &str) -> String {
    let state = app.state::<crate::server::Shared>();
    let g = state.lock().unwrap();
    // An entry still being linked for the first time needs no repair on top.
    let linked = |i: &usize| {
        let entry = g.saved.entry(*i);
        entry.title(*i) == title && entry.relay.as_ref().is_none_or(|r| r.linked.is_some())
    };
    if let Some(i) = (0..g.live.len()).find(linked) {
        append_hollow_log(&format!("link e{} missing_in_gemini", i + 1));
        g.live[i].repair.send_if_modified(|pending| !std::mem::replace(pending, true));
    }
    "Gemini no longer lists Progravity's app, so Progravity is linking it again. That takes about a minute. Then press Try again.".into()
}

/// Delete every chat in the active Gemini account, to empty a test account from here. Developer
/// mode only (`api::gemini_chats_delete_all`). Lists ids in
/// pages of up to 100 (pinned and not) and deletes them one by one; returns how many went.
pub async fn delete_all_chats(app: &AppHandle) -> Result<usize, String> {
    ensure_bootstrapped(app).await?;
    let mut deleted = 0;
    // ponytail: a cap, not a loop that trusts the list to shrink; 50 pages is 5,000 chats.
    for _ in 0..50 {
        let res = run_step_with_refresh(app, "list_chat_ids", json!({})).await?;
        if res["ok"].as_bool() != Some(true) {
            return Err(step_failed("list_chats", &res, "Gemini's chat list could not be read."));
        }
        let ids: Vec<String> = res["ids"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        if ids.is_empty() { return Ok(deleted); }
        let before = deleted;
        for id in ids {
            if delete_failed_attempt(app, &format!("/app/{}", id.trim_start_matches("c_"))).await.is_ok() { deleted += 1; }
        }
        if deleted == before { return Err(format!("Gemini refused to delete its remaining chats ({deleted} deleted).")); }
    }
    Ok(deleted)
}

/// Delete a failed attempt Progravity made, a video's own chat, or every
/// chat in developer mode (`delete_all_chats`). See [`delete_conversation`].
pub async fn delete_failed_attempt(app: &AppHandle, path: &str) -> Result<(), String> {
    delete_conversation(app, path).await?;
    crate::log::add(format!("deleted failed attempt {path}"));
    Ok(())
}

/// Delete one conversation in the active account (`GzXR5e` with `["c_<hex>"]`): one of the callers
/// above, or a chat the user deleted in Progravity (notebooks.rs). Never call on
/// another of the user's chats. A conversation the account does not have answers the same as a
/// deleted one.
pub async fn delete_conversation(app: &AppHandle, path: &str) -> Result<(), String> {
    let hex = path
        .strip_prefix("/app/")
        .filter(|h| crate::binding::channel::is_hex_id(h))
        .ok_or_else(|| format!("invalid conversation path '{path}'"))?;
    let cid = format!("c_{hex}");
    let res = run_step_with_refresh(app, "delete_failed_chat", json!({ "conversationId": cid })).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(step_failed("delete_chat", &res, "Gemini did not delete the chat."));
    }
    Ok(())
}

/// Delete one of the active account's notebooks, with the chats in it (`Nwkn9`), when its project is
/// removed in Progravity.
pub async fn delete_notebook(app: &AppHandle, notebook: &str) -> Result<bool, String> {
    let res = run_step_with_refresh(app, "delete_notebook", json!({ "notebookId": notebook })).await?;
    if res["ok"].as_bool() != Some(true) {
        return Err(step_failed("delete_notebook", &res, "Gemini did not delete the notebook."));
    }
    Ok(res["occupied"] != true)
}

/// Look up an owned id, including when the user renamed the notebook.
pub async fn notebook_exists(app: &AppHandle, id: &str) -> Result<bool, String> {
    let res = run_step_with_refresh(app, "notebook_exists", json!({ "notebookId": id })).await?;
    res["exists"].as_bool().ok_or_else(|| "Gemini's notebooks could not be read.".into())
}

/// Exact matches before creation, or the one new empty match after an interrupted creation.
pub async fn notebook_matches(app: &AppHandle, name: &str, before: Option<&[String]>) -> Result<Vec<String>, String> {
    let res = run_step_with_refresh(app, "notebook_matches", json!({ "name": name, "before": before })).await?;
    serde_json::from_value(res["ids"].clone()).map_err(|_| "Gemini's matching notebooks could not be read.".into())
}

/// Make a notebook named `name` in the active account (`oMH3Zd`); its id.
pub async fn create_notebook(app: &AppHandle, name: &str) -> Result<String, String> {
    let res = run_step_with_refresh(app, "create_notebook", json!({ "name": name })).await?;
    match res["id"].as_str() {
        Some(id) if res["ok"].as_bool() == Some(true) => Ok(id.to_string()),
        _ => Err(step_failed("create_notebook", &res, "Gemini did not make the notebook.")),
    }
}

/// Put the conversation at `path` (`/app/<hex>`) into a notebook of the active account (`MUAZcd`).
/// `Ok(false)`: Gemini has no such conversation (deleted on its page).
pub async fn move_to_notebook(app: &AppHandle, path: &str, notebook: &str) -> Result<bool, String> {
    let hex = path.strip_prefix("/app/").filter(|h| crate::binding::channel::is_hex_id(h))
        .ok_or_else(|| format!("invalid conversation path '{path}'"))?;
    let res = run_step_with_refresh(app, "move_to_notebook", json!({ "conversationId": format!("c_{hex}"), "notebookId": notebook })).await?;
    match (res["ok"].as_bool(), res["stage"].as_str()) {
        (Some(true), _) => Ok(true),
        (_, Some("conversation_gone")) => Ok(false),
        _ => Err(step_failed("move_to_notebook", &res, "Gemini did not move the chat to its notebook.")),
    }
}

/// Read the active account's usage limits (`current` 5-hourly and `weekly` pools) via the
/// narrow GraphQL `fetch_usage` allowlist entry in `hollow.js`.
/// Initialize BotGuard-alone in the hollow host and return non-secret status metadata
/// (`ok`, `ready`, `tokenLen`, `hasBangPrefix`, `stage`, `elapsedMs`).
#[cfg(debug_assertions)]
pub async fn botguard_status(app: &AppHandle) -> Result<Value, String> {
    ensure_bootstrapped(app).await?;
    run_step(app, "botguard_status", json!({})).await
}

pub async fn usage(app: &AppHandle) -> Result<Value, String> {
    open(app).await?;
    let res = run_step(app, "fetch_usage", json!({})).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(step_failed("usage", &res, "Gemini's usage could not be read."));
    }
    Ok(json!({
        "current": res["current"],
        "weekly": res["weekly"],
    }))
}

/// Ensure the hollow host is open and bootstrapped with fresh in-page WIZ tokens.
async fn ensure_bootstrapped(app: &AppHandle) -> Result<(), String> {
    open(app).await?;
    if !cfg!(test) && HOLLOW_BOOTSTRAPPED.load(Ordering::Acquire) {
        return Ok(());
    }
    let ping = run_step(app, "ping", json!({})).await?;
    if ping.get("bootstrapped").and_then(Value::as_bool) != Some(true) {
        let boot = bootstrap(app).await?;
        if let Some(problem) = bootstrap_problem(&boot) { return Err(problem); }
    } else {
        HOLLOW_BOOTSTRAPPED.store(true, Ordering::Release);
    }
    Ok(())
}

/// The bytes of every `upload_part` step but a file's last: a file goes to Google in parts this
/// size, read from disk one at a time, and the page sends each part on as it arrives. So neither
/// Rust nor the page holds more than one part, however large the file (a project video can be
/// 2 GB). Live 2026-12-14: holding a 269 MB video whole and sending it in one request took the
/// app to 2.8 GB. `hollow.js` refuses any other part size.
pub(crate) const UPLOAD_PART_BYTES: usize = 4 * 1024 * 1024;

/// How many parts a file of `size` bytes takes: all full-size but the last. Zero for an empty file.
pub(crate) fn upload_part_count(size: u64) -> u64 {
    size.div_ceil(UPLOAD_PART_BYTES as u64)
}

/// A new upload ID, made in Rust so that two uploads never share parts in the page.
fn new_upload_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut random = [0u8; 8];
    let _ = getrandom::fill(&mut random);
    format!("up{:016x}{:x}", u64::from_le_bytes(random), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Parts between garbage collections in the page during an upload (16 MiB).
const UPLOAD_GC_EVERY: u64 = 4;

/// Why an upload stopped before its last part: `should_stop` said so.
pub(crate) const UPLOAD_STOPPED: &str = "The upload was stopped.";

/// The page keeps this many uploads (`hollow.js` `UPLOAD_MAX_PENDING`). The next one waits for a place.
static UPLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// How often one part is sent again after a dropped connection, a busy server or a step that ran out
/// of time: with 1, 2, 4, 8 and 8 s between them, about as long as a reply waits for the network.
const UPLOAD_RETRIES: u32 = 5;

/// Sends the file to Google part by part through the page, from the start of `src`. A part that got
/// no clear answer goes on from where Google has it. A part the page refuses, a stop, or any other
/// error on the way drops the page's record of the upload.
async fn upload_once<R: std::io::Read + std::io::Seek>(
    app: &AppHandle,
    filename: &str,
    size: u64,
    src: &mut R,
    on_progress: &mut impl FnMut(u64),
    should_stop: &impl Fn() -> bool,
) -> Result<Value, String> {
    use base64::Engine as _;
    let upload_id = new_upload_id();
    let total = upload_part_count(size);
    let sent: Result<Value, String> = async {
        src.seek(std::io::SeekFrom::Start(0)).map_err(|e| format!("Could not read the file: {e}"))?;
        let mut part = vec![0u8; UPLOAD_PART_BYTES];
        for index in 0..total {
            if should_stop() {
                return Err(UPLOAD_STOPPED.into());
            }
            let len = (size - index * UPLOAD_PART_BYTES as u64).min(UPLOAD_PART_BYTES as u64) as usize;
            src.read_exact(&mut part[..len]).map_err(|e| format!("Could not read the file: {e}"))?;
            let chunk_vec = part[..len].to_vec();
            let encoded = tokio::task::spawn_blocking(move || {
                base64::engine::general_purpose::STANDARD.encode(&chunk_vec)
            })
            .await
            .map_err(|_| "Could not encode the upload part.".to_string())?;
            let mut args = json!({
                "uploadId": upload_id,
                "index": index,
                "total": total,
                "size": size,
                "base64": encoded,
            });
            if index == 0 {
                args["filename"] = json!(filename);
            }
            let send = async {
                let mut tries = 0;
                loop {
                    let res = run_step(app, "upload_part", args.clone()).await;
                    let again = match &res { Ok(v) => v["retry"] == true, Err(e) => e == super::NO_ANSWER };
                    if !again || tries == UPLOAD_RETRIES { return res; }
                    append_hollow_log(&format!("upload part {index} of {total} again, status={}", res.map_or(0, |v| v["status"].as_u64().unwrap_or(0))));
                    tokio::time::sleep(Duration::from_secs(1 << tries.min(3))).await;
                    tries += 1;
                    args["resume"] = json!(true);
                }
            };
            // Stop also interrupts a stalled handshake or part. The cleanup below aborts its fetch.
            let res = tokio::select! {
                result = send => result?,
                _ = async {
                    while !should_stop() { tokio::time::sleep(Duration::from_millis(100)).await; }
                } => return Err(UPLOAD_STOPPED.into()),
            };
            if res.get("ok").and_then(Value::as_bool) != Some(true) || index + 1 == total {
                return Ok(res);
            }
            on_progress((index + 1) * UPLOAD_PART_BYTES as u64);
            // Each step leaves about 10 MB of strings in the page (the base64 text and its
            // decoding) that V8 frees only near its 1 GB limit: 630 MB after 50 parts of a 269 MB
            // video (live 2026-12-14). A collection every few parts keeps the page near its size.
            if (index + 1) % UPLOAD_GC_EVERY == 0 {
                let _ = super::cdp_in(app, HOLLOW_LABEL, "HeapProfiler.collectGarbage".into(), json!({})).await;
            }
        }
        unreachable!("an upload has at least one part")
    }
    .await;
    if !matches!(sent, Ok(ref v) if v.get("ok").and_then(Value::as_bool) == Some(true)) {
        let _ = run_step(app, "upload_abort", json!({ "uploadId": upload_id })).await;
    }
    sent
}

#[cfg(test)]
#[test]
fn a_file_goes_in_full_parts_and_one_short_last_part() {
    let p = UPLOAD_PART_BYTES as u64;
    assert_eq!(upload_part_count(0), 0, "an empty file has no parts (upload_from refuses it first)");
    assert_eq!(upload_part_count(1), 1);
    assert_eq!(upload_part_count(p), 1, "an exact multiple has no empty last part");
    assert_eq!(upload_part_count(3 * p), 3);
    assert_eq!(upload_part_count(2 * p + 5), 3, "the last part is short");
    let (a, b) = (new_upload_id(), new_upload_id());
    assert_ne!(a, b);
    assert!(a.len() <= 64 && a.bytes().all(|c| c.is_ascii_alphanumeric()), "the page accepts the ID: {a}");
}

/// Upload bytes already in memory. Only the debug bridge and the debug experiment use it now:
/// every release path streams from disk (`upload_from`).
#[cfg(debug_assertions)]
pub async fn upload_bytes(
    app: &AppHandle,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<HollowAttachment, String> {
    upload_from(app, filename, mime, bytes.len() as u64, &mut std::io::Cursor::new(bytes), |_| {}, || false).await
}

/// Upload `size` bytes read from `src` (a file attached to a message), reporting the bytes sent
/// after each part and checking `should_stop` before each one ([`UPLOAD_STOPPED`]).
pub async fn upload_from<R: std::io::Read + std::io::Seek>(
    app: &AppHandle,
    filename: &str,
    mime: &str,
    size: u64,
    src: &mut R,
    mut on_progress: impl FnMut(u64),
    should_stop: impl Fn() -> bool,
) -> Result<HollowAttachment, String> {
    if size == 0 {
        return Err("An empty file cannot be sent to Gemini. Remove it, then send again.".into());
    }
    if upload_part_count(size) > UPLOAD_MAX_PARTS {
        return Err("The file is too large for Gemini. Remove it, then send again.".into());
    }
    let filename = filename.replace(['\r', '\n'], "_");
    let _place = tokio::select! {
        place = UPLOADS.acquire() => place,
        _ = async {
            while !should_stop() { tokio::time::sleep(Duration::from_millis(100)).await; }
        } => return Err(UPLOAD_STOPPED.into()),
    };
    ensure_bootstrapped(app).await?;
    let mut res = upload_once(app, &filename, size, src, &mut on_progress, &should_stop).await?;
    let upload_status = res.get("status").and_then(Value::as_u64).unwrap_or(0);
    let needs_reboot = res.get("stage").and_then(Value::as_str) == Some("bootstrap_required")
        || matches!(upload_status, 401 | 403);
    if res.get("ok").and_then(Value::as_bool) != Some(true) && needs_reboot {
        bootstrap_from(app, true).await?;
        // The page dropped the upload when the first try ended, so it starts again under a new ID.
        res = upload_once(app, &filename, size, src, &mut on_progress, &should_stop).await?;
    }
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(step_failed("upload", &res, "The file could not be uploaded to Gemini."));
    }
    let file_ref = res
        .get("fileRef")
        .and_then(Value::as_str)
        .filter(|r| r.starts_with("/contrib_service/"))
        .ok_or_else(|| step_failed("upload no_reference", &res, "The file could not be uploaded to Gemini."))?
        .to_string();
    Ok(HollowAttachment { file_ref, mime: mime.to_string(), filename, uuid: None })
}

/// `hollow.js` `UPLOAD_MAX_PARTS`: 4 GiB, above the 2 GB video limit.
const UPLOAD_MAX_PARTS: u64 = 1024;

/// Fetch an allowlisted Gemini-generated image (`https://lh3.googleusercontent.com/gg-dl/...`)
/// strictly inside `hollow.js` so Google cookies never leave the page.
pub async fn fetch_media(app: &AppHandle, url: &str) -> Result<HollowMedia, String> {
    if !ALLOWED_MEDIA_PREFIXES.iter().any(|p| url.starts_with(p)) {
        return Err("That address is not an image Gemini made.".into());
    }
    open(app).await?;
    let res = run_step(app, "fetch_media", json!({ "url": url })).await?;
    let ok = res.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let status = res.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
    if !ok {
        return Err(step_failed("fetch_media", &res, "The generated image could not be downloaded."));
    }
    Ok(HollowMedia {
        ok,
        status,
        mime: res.get("mime").and_then(Value::as_str).unwrap_or("").to_string(),
        bytes: res.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize,
        base64: res.get("base64").and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

/// Where a generated video stands, from the conversation as Gemini web reads it.
pub enum VideoState {
    Working,
    /// The chat has no turn for the video (yet).
    Missing,
    Ready(Vec<u8>),
    /// It is made, but the page cannot fetch it (over 100 MB, or at an unknown address).
    Unfetchable,
    /// Gemini's reason, such as "You're out of videos for now".
    Stopped(String),
}

/// Read conversation `conversation_id` and, once reply `reply_id`'s video is ready, download it
/// inside `hollow.js` (its signed link never leaves the page).
pub async fn fetch_video(app: &AppHandle, conversation_id: &str, reply_id: Option<&str>, skip_reply_id: Option<&str>) -> Result<VideoState, String> {
    use base64::Engine as _;
    ensure_bootstrapped(app).await?;
    let args = json!({ "conversationId": conversation_id, "replyId": reply_id.unwrap_or(""), "skipReplyId": skip_reply_id.unwrap_or("") });
    let mut res = run_step(app, "fetch_video", args.clone()).await?;
    if res["stage"] != "download_failed" && needs_fresh_tokens(&res) {
        bootstrap_from(app, true).await?;
        res = run_step(app, "fetch_video", args).await?;
    }
    if matches!(res["stage"].as_str(), Some("too_large" | "url_not_allowed")) {
        step_failed("fetch_video", &res, "");
        return Ok(VideoState::Unfetchable);
    }
    let state = res["state"].as_str().unwrap_or("");
    // Counts and flags only (`hollow.js`): how the read looked, for the log.
    append_hollow_log(&format!("video: read {} {} {}", if state.is_empty() { res["stage"].as_str().unwrap_or("?") } else { state },
        res["status"], res["shape"]));
    if res["ok"].as_bool() != Some(true) {
        return Err(step_failed("fetch_video", &res, "What Gemini made could not be read."));
    }
    Ok(match state {
        "ready" => VideoState::Ready(base64::engine::general_purpose::STANDARD.decode(res["base64"].as_str().unwrap_or("").as_bytes())
            .map_err(|_| "The generated media could not be read.")?),
        "chunked" => {
            let download_id = res["downloadId"].as_str().ok_or("The generated media could not be read.")?;
            let expected = res["bytes"].as_u64().unwrap_or(0) as usize;
            let mut out = Vec::with_capacity(expected.min(100 * 1024 * 1024));
            loop {
                let part = run_step(app, "fetch_video_part", json!({ "downloadId": download_id })).await?;
                if part["ok"].as_bool() != Some(true) {
                    return Err(step_failed("fetch_video_part", &part, "What Gemini made could not be read."));
                }
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(part["base64"].as_str().unwrap_or("").as_bytes())
                    .map_err(|_| "The generated media could not be read.")?;
                out.extend_from_slice(&decoded);
                if part["done"].as_bool() == Some(true) || out.len() > 100 * 1024 * 1024 {
                    break;
                }
            }
            VideoState::Ready(out)
        }
        "stopped" => VideoState::Stopped(res["reason"].as_str().unwrap_or("").to_string()),
        "missing" => VideoState::Missing,
        _ => VideoState::Working,
    })
}

/// Only a read that found the plan as the latest turn permits another Start.
pub async fn research_start_reply(app: &AppHandle, conversation: &str, plan: &str) -> Result<Option<String>, String> {
    let res = run_step_with_refresh(app, "fetch_research_start", json!({ "conversationId": conversation, "replyId": plan })).await?;
    match (res["state"].as_str(), res["replyId"].as_str()) {
        (Some("plan"), _) => Ok(None),
        (Some("running"), Some(id)) => Ok(Some(id.into())),
        _ => Err("Gemini did not confirm whether the research started.".into()),
    }
}

/// Where a Deep Research run stands, from its chat as Gemini web reads it.
pub enum ResearchState {
    /// The chat has no turn with that reply (yet).
    Missing,
    /// Gemini's current step ("Researching websites...") and how many sites it has read.
    Working { progress: String, sites: u64 },
    /// The report as Markdown with "[cite: N]" marks, and each mark's source (number, URL, title).
    Ready { markdown: String, sources: Vec<(u64, String, String)> },
    /// Gemini's reason, if it gave one.
    Stopped(String),
}

/// Read conversation `conversation_id` for reply `reply_id`'s Deep Research run (`hollow.js`).
pub async fn fetch_research(app: &AppHandle, conversation_id: &str, reply_id: &str) -> Result<ResearchState, String> {
    let res = run_step_with_refresh(app, "fetch_research", json!({ "conversationId": conversation_id, "replyId": reply_id })).await?;
    let state = res["state"].as_str().unwrap_or("");
    // Counts and flags only, for the log.
    append_hollow_log(&format!("research: read {} {} {} {}", if state.is_empty() { res["stage"].as_str().unwrap_or("?") } else { state },
        res["status"], res["shape"], res["sites"]));
    if res["ok"].as_bool() != Some(true) {
        return Err(step_failed("fetch_research", &res, "Gemini's research could not be read."));
    }
    let text = |k: &str| res[k].as_str().unwrap_or("").to_string();
    Ok(match state {
        "ready" => ResearchState::Ready {
            markdown: text("markdown"),
            sources: res["sources"].as_array().into_iter().flatten().filter_map(|s| Some((
                s[0].as_u64()?, s[1].as_str()?.to_string(), s[2].as_str().unwrap_or("").to_string(),
            ))).collect(),
        },
        "stopped" => ResearchState::Stopped(text("reason")),
        "missing" => ResearchState::Missing,
        _ => ResearchState::Working { progress: text("progress"), sites: res["sites"].as_u64().unwrap_or(0) },
    })
}

/// Run one standalone `processSession` turn with its own isolated `HollowCapture` slot.
#[cfg(debug_assertions)] // Used by the debug bridge hollow_turn and hollow_look actions.
pub async fn run_turn(
    app: &AppHandle,
    req: HollowTurnRequest,
    bind_page: Option<bool>,
) -> Result<HollowTurnResult, String> {
    let bind_enabled = bind_page.unwrap_or(!req.tool_mentions.is_empty());
    let started = Instant::now();
    let owned_capture = if bind_enabled {
        let sid = next_stream_id();
        let entry = req.tool_mentions.first().and_then(|pair| crate::server::entry_titled(app, &pair[1]));
        let cap = HollowCapture::open(sid, entry);
        let path = req
            .conversation_id
            .as_deref()
            .and_then(|c| c.strip_prefix("c_").or(Some(c)))
            .map(|hex| format!("/app/{hex}"));
        cap.begin(started, path.as_deref());
        Some((cap, started))
    } else {
        None
    };
    let res = run_turn_streaming(app, req, owned_capture, |_| {}, || false).await;
    if let Some((cap, _)) = owned_capture {
        cap.close(res.as_ref().is_ok_and(|r| r.done));
    }
    res
}

/// Run one `processSession` uplink/downlink round on an optional caller-owned `HollowCapture`,
/// invoking `on_progress` as reply text/thoughts/metadata stream in and aborting cleanly via
/// `close_stream` if `should_stop()` returns true.
pub(crate) async fn run_turn_streaming(
    app: &AppHandle,
    req: HollowTurnRequest,
    capture: Option<(HollowCapture, Instant)>,
    on_progress: impl FnMut(&HollowProgress),
    should_stop: impl Fn() -> bool,
) -> Result<HollowTurnResult, String> {
    let stream_id = format!("h{}", next_stream_id());
    run_turn_streaming_with_id(app, &stream_id, req, capture, on_progress, should_stop).await
}

pub(crate) async fn run_turn_streaming_with_id(
    app: &AppHandle,
    stream_id: &str,
    req: HollowTurnRequest,
    capture: Option<(HollowCapture, Instant)>,
    on_progress: impl FnMut(&HollowProgress),
    should_stop: impl Fn() -> bool,
) -> Result<HollowTurnResult, String> {
    run_stream(app, stream_id, req, capture, on_progress, || (!should_stop()).then(TurnActivity::default)).await
}

#[derive(Default)]
pub(crate) struct TurnActivity {
    pub steps: usize,
    pub busy: bool,
    pub check_history: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum SavedReply {
    Answer(String),
    Unfinished(u64),
    Card,
    Unsupported,
    Missing,
}

/// Only a final, matching answer can replace a reply. Never attach an earlier
/// permission card's answer to the hop that followed it.
pub(crate) async fn saved_reply(
    app: &AppHandle, cid: &str, rid: Option<&str>, original: Option<&str>, partial: &str,
) -> SavedReply {
    let read = run_step_with_refresh(app, "saved_answer", json!({
        "conversationId": cid, "replyId": rid, "turnPrompt": original,
    }));
    let answer = tokio::time::timeout(Duration::from_secs(8), read).await.ok().and_then(Result::ok);
    let state = answer.as_ref().and_then(|a| a["state"].as_str()).filter(|s| matches!(*s,
        "answered" | "card" | "unsupported" | "missing" | "unfinished" | "unavailable")).unwrap_or("unknown");
    append_hollow_log(&format!("recovery history={state} reply_id={}", rid.is_some()));
    let Some(a) = answer.as_ref() else { return SavedReply::Missing };
    match state {
        "answered" => match a["text"].as_str() {
            Some(text) if !text.trim().is_empty() => {
                let clean = super::blocks::strip_citation_markers(text);
                let partial_clean = super::blocks::strip_citation_markers(partial);
                if clean.starts_with(partial_clean.trim_end()) || text.starts_with(partial.trim_end()) {
                    SavedReply::Answer(clean)
                } else {
                    SavedReply::Unsupported
                }
            }
            _ => SavedReply::Unsupported,
        },
        "unfinished" => SavedReply::Unfinished(a["chars"].as_u64().unwrap_or(0)),
        "card" => SavedReply::Card,
        "unsupported" => SavedReply::Unsupported,
        _ => SavedReply::Missing,
    }
}

/// Google keeps a tool list for exactly five minutes and leaves it unread when asked before that: all 25 requests of
/// 2026-12-27 fit, up to 298 seconds none was read, from 304 on every one.
const TOOLS_KEPT: Duration = Duration::from_secs(300);
/// A list this old may run out while the message is on its way, so the message waits for the five minutes to be over.
const TOOLS_ENDING: Duration = Duration::from_secs(295);
/// Google reads all lists within 10 seconds of being asked, once 12.6 (157 readings of 2026-12-28 to 30).
const TOOLS_READ_WITHIN: Duration = Duration::from_secs(15);
/// A message 1.6 seconds after a reading still met the old list, one after 3 seconds never (live 2026-12-27).
const TOOLS_SETTLE: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(3) };

pub fn tools_stale(app: &AppHandle) -> bool {
    !app.state::<crate::server::Shared>().lock().unwrap().stale_tools(TOOLS_ENDING).is_empty()
}

/// Has Google read the tool lists that it would otherwise read again when the next message arrives. A message that
/// meets such a reading starts 9 seconds later, and one in ten never gets a reply. Gemini's own page does the same:
/// while its user types, it opens a request with an empty query, which asks Gemini nothing.
///
/// The entry's own server sees each reading, so nothing here is guessed. A list is read only when its server saw it:
/// an entry whose connection dropped meanwhile was never read, and Google then had no tools of it for the message
/// (live 2026-12-30, Gemini claimed a tool-call limit). Returns those entries, so the message can wait for them.
pub async fn freshen_tools(app: &AppHandle, model: (&str, u32, u32)) -> Result<Vec<usize>, String> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let state = app.state::<crate::server::Shared>().inner().clone();
    let mut unread: Vec<usize> = vec![];
    // Another entry can connect while Google reads (29 of 87 readings in the log of 2026-12-29 and 30), and a list that
    // Google left unread is asked for once more.
    for _ in 0..3 {
        let left = state.lock().unwrap().tools_left(TOOLS_ENDING, TOOLS_KEPT);
        if !left.is_zero() { tokio::time::sleep(left).await; }
        let mut stale = state.lock().unwrap().stale_tools(TOOLS_KEPT);
        if stale.is_empty() { break; }
        ensure_bootstrapped(app).await?;
        let titles: Vec<String> = stale.iter().map(|&i| crate::server::title(app, i)).collect();
        let named: Vec<[String; 2]> = connected_apps(app).await?.into_iter()
            .filter(|a| titles.contains(&a.title)).map(|a| [a.connector_id, a.title]).collect();
        // A saved connector can have disappeared from Gemini since the last turn.
        stale.retain(|&i| named.iter().any(|pair| pair[1] == crate::server::title(app, i)));
        if stale.is_empty() { break; }
        let Some(read) = read_tools(app, &state, &stale, named, model).await else { break };
        if !read.dropped.is_empty() { return Ok(read.dropped); }
        // Google does not read a list that it still keeps. That fits one whose last reading nobody knows, and one left
        // unread twice: a message must not wait for ever.
        let mut inner = state.lock().unwrap();
        for i in read.unread {
            if unread.contains(&i) || !inner.tools_read_known(i) { inner.tools_read(i, TOOLS_SETTLE); } else { unread.push(i); }
        }
    }
    let last = state.lock().unwrap().tools_last_read();
    if let Some(left) = last.and_then(|age| TOOLS_SETTLE.checked_sub(age)) { tokio::time::sleep(left).await; }
    Ok(vec![])
}

/// Gemini names another app for the entry than the one its calls came through. If our server sees Google read the tools
/// through it, it is ours all the same. Otherwise Progravity on another computer has linked itself in our place, and
/// the message would reach that one. Nothing is linked again by itself: both would take it from each other in turn.
pub async fn check_connector(app: &AppHandle, entry: usize, pair: &[String; 2], model: (&str, u32, u32)) -> Result<(), String> {
    let state = app.state::<crate::server::Shared>().inner().clone();
    let Some(read) = read_tools(app, &state, &[entry], vec![pair.clone()], model).await else { return Ok(()) };
    if !read.dropped.is_empty() { return Ok(()); }
    if read.unread.is_empty() { state.lock().unwrap().own_connector(entry, &pair[0]); return Ok(()); }
    append_hollow_log(&format!("link e{} elsewhere", entry + 1));
    state.lock().unwrap().live[entry].elsewhere = true;
    let _ = tauri::Emitter::emit(app, "relay-info", crate::relay::current(app));
    Err("Progravity on another computer uses this Google account now, so Gemini’s tools lead there. To use it here, press Link again in Progravity’s Settings, Connection. That disconnects the other one.".into())
}

/// Entries whose list Google did not read: away meanwhile, or connected all the time.
struct Unread { dropped: Vec<usize>, unread: Vec<usize> }

/// One empty request that has Google read the lists of `stale`. None when Google did not take it.
async fn read_tools(
    app: &AppHandle, state: &crate::server::Shared, stale: &[usize], named: Vec<[String; 2]>, (hex, mode, think): (&str, u32, u32),
) -> Option<Unread> {
    let dropped = std::sync::Mutex::new(Vec::new());
    let id = format!("w{}", next_stream_id());
    let asked = Instant::now();
    let ask = run_step_with_refresh(app, "warm_tools", json!({ "id": id, "modelHexId": hex, "mode": mode, "think": think,
        "toolMentions": named, "holdMs": TOOLS_READ_WITHIN.as_millis() as u64 }));
    let left = || {
        let state = state.lock().unwrap();
        let mut dropped = dropped.lock().unwrap();
        let unread: Vec<usize> = stale.iter().copied().filter(|&i| !state.tools_read_within(i, asked.elapsed())).collect();
        for &i in &unread { if !state.connected(i) && !dropped.contains(&i) { dropped.push(i); } }
        unread
    };
    let read = async { while !left().is_empty() { tokio::time::sleep(Duration::from_millis(50)).await; } };
    let (said, taken) = tokio::select! {
        biased;
        () = read => ("read".to_owned(), true),
        res = ask => match res {
            Ok(v) if v["ok"] == true => (format!("unread status_{} {}", v["status"], v["stage"].as_str().unwrap_or("-")), true),
            Ok(v) => (format!("failed status_{} {}", v["status"], v["stage"].as_str().unwrap_or("-")), false),
            Err(_) => ("no_answer".into(), false),
        },
    };
    close_stream(app, &id).await;
    let mut unread = left();
    let mut dropped = std::mem::take(&mut *dropped.lock().unwrap());
    dropped.retain(|i| unread.contains(i));
    unread.retain(|i| !dropped.contains(i));
    let names = |entries: &[usize]| entries.iter().map(|i| format!("e{}", i + 1)).collect::<Vec<_>>().join(",");
    let away = if dropped.is_empty() { String::new() } else { format!(" dropped={}", names(&dropped)) };
    append_hollow_log(&format!("tools {} {said}{away} after_ms={}", names(stale), asked.elapsed().as_millis()));
    (taken || !dropped.is_empty()).then_some(Unread { dropped, unread })
}

pub(crate) async fn run_stream(
    app: &AppHandle,
    stream_id: &str,
    req: HollowTurnRequest,
    capture: Option<(HollowCapture, Instant)>,
    mut on_progress: impl FnMut(&HollowProgress),
    activity: impl Fn() -> Option<TurnActivity>,
) -> Result<HollowTurnResult, String> {
    struct ActiveStream;
    impl Drop for ActiveStream {
        fn drop(&mut self) { ACTIVE_STREAMS.fetch_sub(1, Ordering::SeqCst); }
    }
    ACTIVE_STREAMS.fetch_add(1, Ordering::SeqCst);
    let _active_stream = ActiveStream;
    ensure_bootstrapped(app).await?;
    let entry = req.tool_mentions.first().and_then(|pair| crate::server::entry_titled(app, &pair[1]));
    let state = app.state::<crate::server::Shared>();
    let (titles, before, transport) = {
        let g = state.lock().unwrap();
        ((0..g.live.len()).map(|i| g.saved.entry(i).title(i)).collect::<Vec<_>>(), g.traffic(), g.transport_summary(None))
    };
    let request = format!("mode={} think={} follow={} continuation={} parent={} index={} mentions={} attachments={}",
        req.mode, req.think, req.conversation_id.is_some(), req.continuation_token.is_some(), req.parent_response_id.is_some(),
        req.turn_index, req.tool_mentions.len(), req.attachments.len());

    let started = Instant::now();
    let start_args = json!({
        "id": stream_id,
        "managedReader": true,
        "modelHexId": req.model_hex_id,
        "mode": req.mode,
        "think": req.think,
        "authUser": req.auth_user,
        "prompt": req.prompt,
        "locale": req.locale.unwrap_or_else(|| "en-GB".into()),
        "toolMentions": req.tool_mentions,
        "conversationId": req.conversation_id,
        "continuationToken": req.continuation_token,
        "parentResponseId": req.parent_response_id,
        "turnIndex": req.turn_index,
        "temporary": req.temporary,
        "mediaTool": req.media_tool,
        "attachments": req.attachments.iter().map(|a| {
            let mut v = json!(a);
            v["kind"] = json!(file_kind(&a.mime, &a.filename));
            v
        }).collect::<Vec<_>>(),
        "batchOfs01": req.batch_ofs01.unwrap_or_else(|| EXPERIMENT_BATCH_OFS01.load(Ordering::Relaxed)),
    });
    {
        let mut started = STARTED.lock().unwrap();
        started.push_back(stream_id.to_owned());
        if started.len() > 64 { started.pop_front(); }
    }
    let mut start_res = run_step(app, "start_turn", start_args.clone()).await;
    if let Ok(ref v) = start_res {
        if needs_fresh_tokens(v) {
            let boot = bootstrap_from(app, true).await?;
            if let Some(problem) = bootstrap_problem(&boot) {
                return Err(problem);
            }
            start_res = run_step(app, "start_turn", start_args).await;
        }
    }

    if let Ok(ref v) = start_res {
        let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let stage = v.get("stage").and_then(Value::as_str).unwrap_or("ok");
        let ofs0 = v.get("ofs0Status").and_then(Value::as_u64).unwrap_or(0);
        let ofs1 = v.get("ofs1Status").and_then(Value::as_u64).unwrap_or(0);
        let bg_ok = v.get("bgOk").and_then(Value::as_bool).unwrap_or(false);
        let bg_stage = v.get("bgStage").and_then(Value::as_str).unwrap_or("-");
        append_hollow_log(&format!(
            "start {stream_id} ok={ok} stage={stage} ofs0={ofs0} ofs1={ofs1} bg_ok={bg_ok} bg_stage={bg_stage} {request}{transport}"
        ));
        if v.get("bgOk").and_then(Value::as_bool) == Some(false) {
            crate::log::add(format!("hollow: botguard unavailable on {stream_id} ({bg_stage})"));
        }
    } else {
        append_hollow_log(&format!("start {stream_id} err=step {request}{transport}"));
    }
    // A cancelled future still records the traffic seen before cancellation.
    struct EndLine<'a> {
        id: &'a str,
        started: Instant,
        state: &'a crate::server::Shared,
        before: Vec<crate::server::Traffic>,
        written: bool,
    }
    impl EndLine<'_> {
        fn write(&mut self, fields: &str) {
            let traffic = self.state.lock().unwrap().transport_summary(Some(&self.before));
            append_hollow_log(&format!("end {} {fields} elapsed={}ms{traffic}", self.id, self.started.elapsed().as_millis()));
            self.written = true;
        }
    }
    impl Drop for EndLine<'_> {
        fn drop(&mut self) {
            if !self.written { self.write("cancelled"); }
        }
    }
    let mut end_line = EndLine { id: stream_id, started, state: &state, before, written: false };
    if !matches!(&start_res, Ok(v) if v["ok"] == true) { end_line.write("start_failed"); }
    match start_res {
        Ok(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {}
        // The prompt was posted and got no clear answer (a dropped connection or a server error):
        // `uplink_sent` makes receipt.rs record Delivery::Uncertain rather than NotSent.
        Ok(v)
            if v.get("ofs1Attempted").and_then(Value::as_bool) == Some(true)
                && !matches!(v.get("ofs1Status").and_then(Value::as_u64), Some(400..=499)) =>
        {
            return Ok(uncertain_send(started));
        }
        Ok(v) => return Err(step_failed("start_turn", &v, "Gemini did not take the message.")),
        // The step gave no answer. Closing the stream stops a prompt that has not gone out yet and
        // says whether it had. A page that is gone or was replaced cannot say, so then the send stays
        // uncertain.
        Err(e) => {
            let posted = close_stream(app, stream_id).await.unwrap_or(true);
            append_hollow_log(&format!("start {stream_id} no_answer posted={posted}"));
            return if posted { Ok(uncertain_send(started)) } else { Err(e) };
        }
    }

    let mut parser = WebChannelParser::new();
    let mut text = String::new();
    let mut thoughts = String::new();
    let mut generated_images = Vec::new();
    let mut web = super::protocol::WebFindings::default();
    let mut conversation_id = None;
    let mut reply_id = None;
    let mut continuation_token = None;
    let mut routing = None;
    let mut consent_card = None;
    let mut model_name = None;
    let mut chat_title = None;
    let mut linked_connectors = Vec::new();
    let mut tool_calls = Vec::new();
    let mut skills = false;
    let mut announced_entries = Vec::new();
    let mut status_error = None;
    // The page's own error code (`hollow.js` `errCode`, `http_<status>`), kept for hollow.log; the
    // person reads `page_error_text` instead.
    let mut page_error: Option<String> = None;
    // Gemini's own status as it sent it, which may be a usage limit.
    let mut status: Option<String> = None;
    let mut finished_sent = false;
    let mut done_at: Option<tokio::time::Instant> = None;
    let finish_grace = Duration::from_secs(5);
    let mut ended = false;
    let mut stopped = false;
    let mut first_text_ms: Option<u64> = None;
    let mut text_updates: u32 = 0;
    // Gemini's own text, and that text as it stood each time a tool call came (see `with_step_breaks`).
    let mut raw_text = String::new();
    let mut step_breaks: Vec<String> = Vec::new();
    let mut tools_seen = ToolsSeen::default();
    let mut last_announcement = None;
    // A healthy first reply can take over a minute. Metadata and keepalives never extend that first deadline.
    let idle_limit = Duration::from_secs(req.timeout_secs.unwrap_or(180).clamp(15, 600));
    let first_limit = req.first_secs.filter(|_| req.parent_response_id.is_none())
        .map_or(idle_limit, |s| Duration::from_secs(s.clamp(15, 600)).min(idle_limit));
    let begun = tokio::time::Instant::now();
    let mut content_deadline = begun + first_limit;
    let quiet_limit = req.quiet_secs.map(Duration::from_secs).filter(|q| *q < first_limit);
    let mut thinks = false;
    let mut saw_content = false;
    let mut first_content_ms: Option<u64> = None;
    let mut total_bytes: usize = 0;
    // When the first chunks came and how long they were: a silent reply says where it stopped.
    let mut chunks: Vec<String> = Vec::new();
    let mut polls = 0;
    let mut poll_errors = 0;
    let mut reconnecting = false;
    // Frames whose shape this parser does not recognise (task 30): the count, and how many each
    // check caught (`protocol::unrecognised_why`, fixed codes only).
    let mut unrecognised: u32 = 0;
    let mut unrecognised_why: Vec<(&'static str, u32)> = Vec::new();
    let note_why = |why: &mut Vec<(&'static str, u32)>| {
        let code = super::protocol::unrecognised_why();
        match why.iter_mut().find(|(c, _)| *c == code) {
            Some((_, n)) => *n += 1,
            None => why.push((code, 1)),
        }
    };
    let mut stream_done = false;
    let mut prior_steps = None;
    let mut was_busy = false;
    let mut history = None;
    let mut saved_chars = 0;
    let mut checked_deadline = None;

    loop {
        let Some(work) = activity() else {
            stopped = true;
            break;
        };
        // The local tool and the reply stream run independently. Keep the original
        // stream while an admitted call runs, then give Gemini time to use its result.
        let advanced = prior_steps.replace(work.steps).is_some_and(|n| work.steps > n);
        if advanced || work.busy || was_busy {
            content_deadline = tokio::time::Instant::now() + idle_limit;
            saw_content = true;
        }
        was_busy = work.busy;
        let drain_started = Instant::now();
        let drain = run_step(app, "drain_stream", json!({ "id": stream_id, "waitMs": 250 }));
        let drain_result = if let Some(done) = done_at {
            // A stalled page must not delay an already completed reply past the grace period.
            let Ok(result) = tokio::time::timeout_at(done + finish_grace, drain).await else { break };
            result
        } else {
            // Keep this exact pending drain. Dropping and replacing it can lose
            // the frame the page removed from the queue during the history read.
            tokio::pin!(drain);
            loop {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(content_deadline) => {},
                    result = &mut drain => break result,
                }
                if work.check_history && checked_deadline != Some(content_deadline)
                    && consent_card.is_none() && generated_images.is_empty()
                {
                    checked_deadline = Some(content_deadline);
                    if let (Some(cid), Some(rid)) = (conversation_id.as_deref(), reply_id.as_deref()) {
                        if Some(rid) != req.parent_response_id.as_deref() {
                            let saved = saved_reply(app, cid, Some(rid), None, &raw_text).await;
                            if let SavedReply::Unfinished(chars) = saved {
                                if chars > saved_chars.max(raw_text.encode_utf16().count() as u64) {
                                    saved_chars = chars;
                                    saw_content = true;
                                    content_deadline = tokio::time::Instant::now() + idle_limit;
                                    append_hollow_log("recovery saved progress, keeping stream");
                                    continue;
                                }
                            }
                            // Give a frame that arrived during the lookup precedence.
                            // Metadata alone must not trigger another history lookup.
                            tokio::select! {
                                biased;
                                result = &mut drain => {
                                    if result.as_ref().is_ok_and(|v| v["data"].as_str().is_some_and(|s| !s.is_empty())) {
                                        history = Some(saved);
                                        break result;
                                    }
                                },
                                _ = std::future::ready(()) => {}
                            }
                            history = Some(saved);
                        }
                    }
                }
                break Err(if saw_content {
                    format!("Gemini wrote nothing more for {} minutes, so this reply is incomplete. Check its steps, then press Continue.", idle_limit.as_secs().div_ceil(60))
                } else { no_content_reason(begun.elapsed()) });
            }
        };
        let drained = match drain_result {
            Ok(v) => v,
            Err(e) => {
                // ofs=1 already succeeded: never discard uplink_sent or observed conversation_id!
                status_error = Some(e);
                break;
            }
        };
        while QUITTING.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(50)).await; }
        polls = drained["polls"].as_u64().unwrap_or(polls);
        poll_errors = drained["pollErrors"].as_u64().unwrap_or(poll_errors);
        let retrying = drained["reconnecting"] == true && drained["done"] != true;
        if retrying != reconnecting {
            reconnecting = retrying;
            on_progress(&HollowProgress { reconnecting: Some(retrying), ..Default::default() });
        }
        if let Some(chunk) = drained.get("data").and_then(Value::as_str) {
            if !chunk.is_empty() {
                total_bytes += chunk.len();
                if chunks.len() < 12 { chunks.push(format!("{}:{}", started.elapsed().as_millis(), chunk.len())); }
                let mut data = false;
                if let Err(e) = parser.feed(chunk.as_bytes(), |ev| match ev {
                    WebChannelEvent::Ack => {}
                    WebChannelEvent::Unrecognised => {
                        unrecognised += 1;
                        note_why(&mut unrecognised_why);
                    }
                    WebChannelEvent::End => {
                        ended = true;
                    }
                    WebChannelEvent::StatusError { code, message } => {
                        status = Some(format!("{code}: {message}"));
                        status_error = Some(gemini_error_text(code));
                        page_error = Some(format!("status_{code}"));
                        ended = true;
                    }
                    WebChannelEvent::Content(frame) => {
                        data = true;
                        thinks |= frame.thoughts.as_ref().is_some_and(|s| !s.trim().is_empty());
                        if frame.unrecognised {
                            unrecognised += 1;
                            note_why(&mut unrecognised_why);
                        }
                        // A reconnected poll can replay the last cumulative answer. Only
                        // changed payloads count, even if the frame counter advances.
                        // A late thinking update alone must not buy another four minutes
                        // before the first chat action. Keep the normal idle budget once
                        // work has started, on consent hops and for non-chat streams.
                        let thinking_counts = saw_content || capture.is_none() || req.parent_response_id.is_some();
                        let fresh = frame.text.as_ref().is_some_and(|s| !s.trim().is_empty() && s != &raw_text)
                            || (thinking_counts && frame.thoughts.as_ref().is_some_and(|s| !s.trim().is_empty() && s != &thoughts))
                            || (!frame.generated_images.is_empty() && frame.generated_images != generated_images)
                            || (!frame.tool_calls.is_empty() && frame.tool_calls != tool_calls)
                            || (frame.consent_card.is_some() && frame.consent_card != consent_card)
                            || (frame.tool_announcement.is_some() && frame.tool_announcement != last_announcement);
                        if fresh && frame.has_turn_content() {
                            history = None;
                            if !saw_content {
                                first_content_ms = Some(started.elapsed().as_millis() as u64);
                            }
                            // Acknowledgements and metadata must not keep a stalled worker alive.
                            content_deadline = tokio::time::Instant::now() + idle_limit;
                            saw_content = true;
                        }
                        #[cfg(debug_assertions)]
                        if crate::binding::probing() && (frame.tool_announcement.is_some() || !frame.tool_calls.is_empty()) {
                            crate::log::add(crate::binding::probe_frame(&frame, &titles));
                        }
                        if let Some((cap, sent)) = capture {
                            if let Some(rec) = frame.to_binding_record(&titles) {
                                if let Some(entry) = rec.entry {
                                    announced_entries.push(entry);
                                }
                                cap.record(sent, Instant::now(), rec);
                            }
                        }
                        if frame.routing.is_some() { routing.clone_from(&frame.routing); }
                        let new_call = tools_seen.new_call(&frame);
                        if frame.tool_announcement.is_some() { last_announcement = frame.tool_announcement; }
                        let mut progress = HollowProgress::default();
                        let mut changed = false;
                        if let Some(c) = frame.conversation {
                            let full = format!("c_{c}");
                            if conversation_id.as_deref() != Some(full.as_str()) {
                                history = None;
                                conversation_id = Some(full.clone());
                                progress.conversation_id = Some(full);
                                changed = true;
                            }
                        }
                        if let Some(r) = frame.reply {
                            let full = format!("r_{r}");
                            if reply_id.as_deref() != Some(full.as_str()) {
                                history = None;
                                reply_id = Some(full.clone());
                                progress.reply_id = Some(full);
                                changed = true;
                            }
                        }
                        if new_call
                            && !raw_text.is_empty()
                            && step_breaks.last().map(String::len) != Some(raw_text.len())
                        {
                            step_breaks.push(raw_text.clone());
                        }
                        if let Some(t) = frame.text.map(|raw| {
                            let shown = with_step_breaks(&raw, &step_breaks);
                            raw_text = raw;
                            shown
                        }) {
                            if t != text {
                                if first_text_ms.is_none() && !t.is_empty() {
                                    first_text_ms = Some(started.elapsed().as_millis() as u64);
                                }
                                text_updates += 1;
                                text = t.clone();
                                progress.text = Some(t);
                                changed = true;
                            }
                        }
                        if let Some(th) = frame.thoughts {
                            if th != thoughts {
                                thoughts = th.clone();
                                progress.thoughts = Some(th);
                                changed = true;
                            }
                        }
                        if !frame.web.is_empty() {
                            web = frame.web.clone();
                        }
                        if !frame.generated_images.is_empty() {
                            generated_images = frame.generated_images.clone();
                            progress.generated_images = frame.generated_images;
                            changed = true;
                        }
                        if let Some(card) = frame.consent_card {
                            consent_card = Some(card);
                        }
                        if let Some(m) = frame.model_name {
                            if model_name.as_deref() != Some(m.as_str()) {
                                model_name = Some(m.clone());
                                progress.model_name = Some(m);
                                changed = true;
                            }
                        }
                        if let Some(ct) = frame.chat_title {
                            if chat_title.as_deref() != Some(ct.as_str()) {
                                chat_title = Some(ct.clone());
                                progress.chat_title = Some(ct);
                                changed = true;
                            }
                        }
                        if let Some(tok) = frame.continuation_token {
                            continuation_token = Some(tok);
                        }
                        if !frame.linked_connectors.is_empty() {
                            linked_connectors = frame.linked_connectors;
                        }
                        if !frame.tool_calls.is_empty() {
                            skills |= frame.tool_calls.iter().any(|(_, name, _)| name == "expand_skills");
                            tool_calls = frame.tool_calls;
                        }
                        if frame.done && done_at.is_none() {
                            done_at = Some(tokio::time::Instant::now());
                            progress.done = true;
                            changed = true;
                        }
                        if changed {
                            on_progress(&progress);
                        }
                    }
                }) {
                    let code = if e.contains("2 MiB") { "frame_too_large" } else { "bad_frame" };
                    status_error = Some(page_error_text(code));
                    page_error = Some(code.into());
                    ended = true;
                }
                if data && !saw_content {
                    // Once the model thinks, the reply is on its way, and only the length of a pause counts. Frames
                    // about the reply alone stay under half a kilobyte.
                    thinks |= chunk.len() > 1000;
                    if thinks {
                        content_deadline = begun + idle_limit;
                    } else if let Some(quiet) = quiet_limit.filter(|_| reply_id.is_some()) {
                        content_deadline = (begun + first_limit).min(tokio::time::Instant::now() + quiet);
                    }
                }
            }
        }
        // From here on Google writes it, until its end or an error of its own. One that waits for the answer to a
        // card, or only started a media tool, has to live on.
        {
            let mut all = WRITING.lock().unwrap();
            all.retain(|w| w.stream != stream_id);
            let writes = status.is_none() && done_at.is_none() && consent_card.is_none() && req.media_tool == 0;
            if let (true, Some(c), Some(r), Some(to)) = (writes, &conversation_id, &reply_id, &routing) {
                STOPPED.lock().unwrap().retain(|s| s != c);
                all.push(Writing { stream: stream_id.into(), entry, conversation: c.clone(), reply: r.clone(), routing: to.clone() });
            }
        }
        if let Some(done) = done_at.filter(|_| !finished_sent && !ended) {
            finished_sent = true;
            let finish = run_step(app, "finish_turn", json!({ "id": stream_id }));
            let _ = tokio::time::timeout_at(done + finish_grace, finish).await;
        }
        if let Some(err) = drained.get("error").and_then(Value::as_str) {
            if status_error.is_none() {
                status_error = Some(page_error_text(err));
                page_error = Some(err.to_string());
            }
            ended = true;
        }
        if drained.get("done").and_then(Value::as_bool) == Some(true)
            || drained.get("missing").and_then(Value::as_bool) == Some(true)
        {
            stream_done = true;
            ended = true;
        }
        if ended {
            break;
        }
        if done_at.is_some_and(|t| t.elapsed() >= finish_grace) {
            break;
        }
        // In-page drainWait already waits up to 250 ms and wakes in <1 ms when frames arrive.
        // Only sleep briefly if a non-waiting drain (e.g. simulator) returned empty immediately.
        let got_data = drained.get("data").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        if !got_data && drain_started.elapsed() < Duration::from_millis(50) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    if !stream_done || done_at.is_none() {
        close_stream(app, stream_id).await;
    }
    touch_activity();
    if !stopped {
        let nothing_usable = text.trim().is_empty()
            && thoughts.trim().is_empty()
            && generated_images.is_empty()
            && consent_card.is_none()
            && tool_calls.is_empty();
        if let Some(reason) = changed_shape_reason(
            status_error.as_deref(),
            nothing_usable,
            unrecognised,
            stream_done && done_at.is_none() && parser.is_incomplete(),
        ) {
            status_error = Some(reason.to_string());
        }
        // A media tool's reply is only its start; whether that worked, its chat says.
        if status_error.is_none() && done_at.is_none() && consent_card.is_none() && req.media_tool == 0 && !text.trim().is_empty() {
            status_error = Some(super::protocol::ENDED_EARLY_REASON.into());
        }
    }
    let why = unrecognised_why.iter().map(|(c, n)| format!("{c}:{n}")).collect::<Vec<_>>().join(",");
    let err = match status_error.as_deref() {
        None if crate::chat::gemini_failed(&super::blocks::markdown_to_blocks(&text)) => "gemini_error",
        None => "none",
        Some(e) if e.starts_with(NO_CONTENT) => "no_content",
        Some(e) if e.starts_with("Gemini wrote nothing more for ") => "stalled",
        Some(super::protocol::CHANGED_SHAPE_REASON) => "changed_shape",
        Some(super::protocol::CUT_FRAME_REASON) => "cut_frame",
        Some(super::protocol::ENDED_EARLY_REASON) => "ended_early",
        Some(_) if page_error.is_some() => "page",
        Some(_) => "stream",
    };
    let summary = format!(
        "stopped={stopped} done={} ended={ended} card={} err={err} page_err={} unrecognised={unrecognised} why={why} bytes={total_bytes} polls={polls} poll_errors={poll_errors} first_content_ms={first_content_ms:?} first_text_ms={first_text_ms:?} text_updates={text_updates} chars={} conv={} rx={}",
        done_at.is_some(), consent_card.is_some(), page_error.as_deref().unwrap_or("-"), text.len(), conversation_id.is_some(), chunks.join(",")
    );
    end_line.write(&summary);
    crate::log::add(format!("hollow: end {stream_id} {summary}"));
    let usage_limit = super::protocol::detect_usage_limit(status.as_deref(), &text);
    // A reply with text or steps offers Continue, an empty one Try again.
    if !text.trim().is_empty() || !tool_calls.is_empty() || !announced_entries.is_empty() {
        status_error = status_error.map(|said| said.replace("ress Try again", "ress Continue"));
    }

    // A later missing history row cannot undo evidence that Gemini began writing.
    if saved_chars > 0 && matches!(history, None | Some(SavedReply::Missing | SavedReply::Unfinished(0))) {
        history = Some(SavedReply::Unfinished(saved_chars));
    }
    Ok(HollowTurnResult {
        partial: (done_at.is_none() && !raw_text.is_empty()).then_some(raw_text),
        history,
        ok: !stopped && status_error.is_none() && usage_limit.is_none() && (done_at.is_some() || !text.is_empty()),
        stopped,
        done: !stopped && done_at.is_some(),
        uplink_sent: true,
        text,
        thoughts,
        generated_images,
        web,
        conversation_id,
        reply_id,
        continuation_token,
        consent_card,
        model_name,
        chat_title,
        linked_connectors,
        tool_calls,
        skills,
        announced_entries,
        status_error,
        usage_limit,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// A start whose prompt may or may not have reached Gemini.
fn uncertain_send(started: Instant) -> HollowTurnResult {
    HollowTurnResult {
        uplink_sent: true,
        status_error: Some(UNCERTAIN_SEND.into()),
        elapsed_ms: started.elapsed().as_millis() as u64,
        ..Default::default()
    }
}

/// How `no_content_reason` starts, for the log and for a better reason that replaces it.
const NO_CONTENT: &str = "Gemini did not answer within ";

fn no_content_reason(waited: Duration) -> String {
    let waited = match waited.as_secs() { s @ 0..120 => format!("{s} seconds"), s => format!("{} minutes", s.div_ceil(60)) };
    format!("{NO_CONTENT}{waited}. Press Try again.")
}

/// The same after the last of `times` tries (chat.rs `AGAIN`).
pub(crate) fn still_silent(reason: &str, times: usize) -> String {
    let Some((limit, _)) = reason.split_once(". ").filter(|_| reason.starts_with(NO_CONTENT)) else { return reason.into() };
    format!("{limit}. Progravity asked {times} times. Your chat is safe. Press Try again in a few minutes. If that does not help, /compact goes on in a new conversation.")
}

pub(crate) const UNFINISHED: &str = "Gemini saved an unfinished reply. Check the conversation and recorded steps before continuing.";

/// The reply ended before Gemini was done, through no fault of what was asked: it can go on from what is on record.
pub(crate) fn broke_off(reason: &str) -> bool {
    // A reply with text or steps names the other button.
    let said = reason.replace("ress Continue", "ress Try again");
    reply_timed_out(&said) || said.starts_with(GEMINI_TROUBLE) || said.starts_with(SERVER_TROUBLE)
        || [UNFINISHED, HOST_LOST, OFFLINE, SLOW_LOAD, super::protocol::ENDED_EARLY_REASON, super::protocol::CUT_FRAME_REASON].contains(&said.as_str())
        || ["fetch_failed", "timeout", "bad_frame"].iter().any(|code| said == page_error_text(code))
}
/// The app stopped reading a reply that Google may still be writing.
pub(crate) fn left_unread(reason: &str) -> bool {
    broke_off(reason) && !reason.starts_with(GEMINI_TROUBLE) && !reason.starts_with(SERVER_TROUBLE)
}
/// How the errors on Google's side that pass by themselves start.
const GEMINI_TROUBLE: &str = "Gemini had a problem on its side";
const SERVER_TROUBLE: &str = "Gemini's server had a problem";

pub(crate) fn reply_timed_out(reason: &str) -> bool {
    reason.starts_with(NO_CONTENT) || reason.starts_with("Gemini wrote nothing more for ")
        || reason.starts_with("Gemini sent no reply content within ")
        || reason.starts_with("Gemini sent no further reply content for ")
}

/// What a turn that ended on one of the page's error codes tells the person. The code itself
/// goes to hollow.log (`page_err=`); live 2026-12-14, Wi-Fi off mid-reply showed "fetch_failed".
pub(crate) fn page_error_text(code: &str) -> String {
    match code {
        "fetch_failed" => "The connection to Gemini dropped. Check your internet connection, then press Try again.".into(),
        "timeout" | "aborted" => "Gemini stopped answering partway. Press Try again.".into(),
        "bad_frame" => "Part of Gemini's reply could not be read. Press Try again.".into(),
        "frame_too_large" => "Gemini sent a reply part too large to read (over 2 MiB). Press Try again.".into(),
        _ => match code.strip_prefix("http_").and_then(|n| n.parse::<u16>().ok()) {
            Some(429) => "Gemini is getting too many requests right now. Wait a minute, then press Try again.".into(),
            Some(n @ 500..=599) => format!("{SERVER_TROUBLE} (error {n}). Press Try again in a moment."),
            Some(n) => format!("Gemini refused the reply (error {n}). Press Try again."),
            None => "Gemini's page hit an unexpected error. Press Try again.".into(),
        },
    }
}

/// What a turn that Gemini ended with a status of its own tells the person. The code tells
/// support more than Google's text ("Internal error encountered.") tells anyone.
fn gemini_error_text(code: i64) -> String {
    match code {
        7 | 16 | 401 | 403 => "Google no longer accepts this sign-in. Show the Gemini window from Settings and sign in there, then press Try again.".into(),
        8 | 429 => "Gemini is getting too many requests right now. Wait a minute, then press Try again.".into(),
        1 | 2 | 4 | 10 | 13..=15 | 500..=599 => format!("{GEMINI_TROUBLE} (error {code}). Press Try again in a moment."),
        _ => format!("Gemini refused the message (error {code}). Press Try again."),
    }
}

/// A turn whose message may or may not have reached Gemini: the connection dropped while it was
/// sent. Shown instead of the page's raw result.
pub(crate) const UNCERTAIN_SEND: &str =
    "The connection dropped while your message was being sent, so Gemini may not have it. Press Try again.";

#[cfg(test)]
#[test]
fn page_error_codes_read_as_plain_words() {
    assert!(page_error_text("fetch_failed").starts_with("The connection to Gemini dropped"));
    assert!(page_error_text("http_503").contains("error 503"));
    assert!(page_error_text("http_429").contains("too many requests"));
    assert!(page_error_text("http_403").contains("error 403"));
    assert_eq!(page_error_text("timeout"), page_error_text("aborted"));
    assert!(page_error_text("frame_too_large").contains("too large"));
    let codes = ["fetch_failed", "http_500", "http_404", "timeout", "unexpected", "something_new", "frame_too_large", "bad_frame"];
    let said = codes.map(page_error_text).into_iter().chain([2, 3, 7, 8, 13, 404].map(gemini_error_text));
    for text in said.chain([HOST_LOST, OFFLINE, SLOW_LOAD, UNCERTAIN_SEND, NOT_READY, super::NO_ANSWER].map(String::from)) {
        assert!(text.ends_with('.') && !text.contains(['_', '{']), "{text}");
    }
}

/// Every sentence this file can hand to a person: no name of our own machinery, no code.
#[cfg(test)]
#[test]
fn engine_failures_name_nothing_of_the_engine() {
    let source = include_str!("hollow.rs");
    let sentences: Vec<&str> = source.lines().filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(|l| l.split('"').skip(1).step_by(2))
        .filter(|s| s.starts_with(|c: char| c.is_ascii_uppercase()) && s.ends_with(['.', ':']) && s.contains(' ')).collect();
    assert!(sentences.len() > 40, "{}", sentences.len());
    for s in sentences {
        let low = s.to_lowercase();
        for word in ["hollow", "webview", "rpc", "otaq7b", "cyrikd", "http ", "_"] {
            assert!(!low.contains(word), "{word}: {s}");
        }
    }
}

/// The typed reason for a turn whose reply came in changed shapes (task 30), if it needs one:
/// - the stream stopped partway through a frame before Gemini marked the reply done, or
/// - nothing usable was read, frames were seen in a shape the parser does not recognise, and the
///   turn has no more specific reason than "no content in time" (a Gemini status error stays).
fn changed_shape_reason(
    current: Option<&str>,
    nothing_usable: bool,
    unrecognised: u32,
    cut_mid_frame: bool,
) -> Option<&'static str> {
    let replaceable = current.is_none_or(|e| e.starts_with(NO_CONTENT));
    if !replaceable {
        return None;
    }
    if nothing_usable && unrecognised > 0 {
        return Some(super::protocol::CHANGED_SHAPE_REASON);
    }
    if cut_mid_frame && current.is_none() {
        return Some(super::protocol::CUT_FRAME_REASON);
    }
    None
}

/// The hollow page's requests the app answers with an empty 204 (besides images and media):
/// all Angular/Wiz UI JS bundles (20+ MB), OneBar, islands, feedback, WASM and telemetry. Kept:
/// the real `/app` HTML, CSS, fonts, the 66 KB `www.google.com/js/bg/*.js` BotGuard VM, and every
/// fetch (`processSession`, `batchexecute`, uploads, `Waa/Create`).
fn strips(uri: &str) -> bool {
    uri.contains("/boq-gemini-web-uiserver/_/js/")
        || uri.starts_with("https://ogs.google.com/")
        || uri.starts_with("https://play.google.com/log")
        || uri.starts_with("https://www.googletagmanager.com/")
        || uri.starts_with("https://www.gstatic.com/feedback/")
        || uri.starts_with("https://www.gstatic.com/bg3/boq-bard-web/islands/")
        || uri.starts_with("https://www.gstatic.com/og/")
        || uri.starts_with("https://apis.google.com/")
        || uri.contains(".wasm")
}

/// WebView2 request filters for exactly the URLs [`strips`] answers. Only matching requests are
/// handed to the app: a filter for every request made WebView2 hold each request body for the
/// app, and a 269 MB upload stalled there and froze every other request of the app, its own
/// commands included (live 2026-12-14).
const STRIP_FILTERS: [&str; 9] = [
    "*/boq-gemini-web-uiserver/_/js/*",
    "https://ogs.google.com/*",
    "https://play.google.com/log*",
    "https://www.googletagmanager.com/*",
    "https://www.gstatic.com/feedback/*",
    "https://www.gstatic.com/bg3/boq-bard-web/islands/*",
    "https://www.gstatic.com/og/*",
    "https://apis.google.com/*",
    "*.wasm*",
];

#[cfg(test)]
#[test]
fn the_filters_hand_the_app_exactly_the_requests_it_strips() {
    // WebView2's filter syntax: `*` matches any run of characters, `?` one character.
    fn glob(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, _) => s.is_empty(),
            (Some(b'*'), _) => glob(&p[1..], s) || (!s.is_empty() && glob(p, &s[1..])),
            (Some(c), Some(d)) if *c == b'?' || c == d => glob(&p[1..], &s[1..]),
            _ => false,
        }
    }
    let filtered = |u: &str| STRIP_FILTERS.iter().any(|f| glob(f.as_bytes(), u.as_bytes()));
    for u in [
        "https://www.gstatic.com/_/mss/boq-gemini-web-uiserver/_/js/k=x/m=_b,_tp/rt=j",
        "https://gemini.google.com/_/mss/boq-gemini-web-uiserver/_/js/k=a",
        "https://ogs.google.com/u/0/widget/app",
        "https://play.google.com/log?format=json&hasfast=true",
        "https://www.googletagmanager.com/gtag/js?id=G",
        "https://www.gstatic.com/feedback/js/help/prod/service/lazy.min.js",
        "https://www.gstatic.com/bg3/boq-bard-web/islands/x.js",
        "https://www.gstatic.com/og/_/js/k=og.qtm.en_US",
        "https://apis.google.com/js/api.js",
        "https://www.gstatic.com/x/y.wasm",
        "https://www.gstatic.com/x/y.wasm?v=2",
    ] {
        assert!(strips(u) && filtered(u), "{u} is stripped and filtered");
    }
    for u in [
        "https://push.clients6.google.com/upload/",
        "https://push.clients6.google.com/upload/?upload_id=abc&upload_protocol=resumable",
        "https://gemini.google.com/_/BardChatUi/data/batchexecute?rpcids=cYRIkd",
        "https://gemini.google.com/app",
        "https://www.google.com/js/bg/abc.js",
        "https://www.gstatic.com/_/mss/boq-bard-web/_/ss/k=x.css",
        "https://fonts.gstatic.com/s/googlesans/v58/a.woff2",
    ] {
        assert!(!strips(u) && !filtered(u), "{u} is neither stripped nor filtered");
    }
}

/// Allow `<video>` cookie-priming requests to Gemini's signed download host
/// (`https://<sub.>.usercontent.google.com/download?...`) while still stripping all other media.
#[cfg(any(windows, test))]
fn allow_media_uri(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix("https://") else { return false; };
    let Some((host, path)) = rest.split_once('/') else { return false; };
    let Some(sub) = host.strip_suffix(".usercontent.google.com") else { return false; };
    !sub.is_empty()
        && sub.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && path.starts_with("download?")
}

#[cfg(test)]
#[test]
fn asset_stripper_allows_video_download_cookie_priming() {
    assert!(allow_media_uri("https://contribution.usercontent.google.com/download?c=1&filename=v.mp4"));
    assert!(!allow_media_uri("https://gemini.google.com/media/intro.mp4"));
    assert!(!allow_media_uri("https://evil.com/contribution.usercontent.google.com/download?x=1"));
    assert!(!allow_media_uri("http://contribution.usercontent.google.com/download?x=1"));
    assert!(!allow_media_uri("https://a.b.usercontent.google.com/download?x=1"));
    assert!(!allow_media_uri("https://contribution.usercontent.google.com/other?x=1"));
}

#[cfg(windows)]
fn install_asset_stripper(wv: tauri::webview::PlatformWebview) {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA,
        },
        WebResourceRequestedEventHandler,
    };
    use windows::core::{w, PWSTR};
    let env = wv.environment();
    let run = || -> windows::core::Result<()> {
        unsafe {
            let core = wv.controller().CoreWebView2()?;
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE)?;
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA)?;
            for filter in STRIP_FILTERS {
                core.AddWebResourceRequestedFilter(&windows::core::HSTRING::from(filter), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            }
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;
                // Drop images & non-download media (matches gemini.rs drop_images; preserves CSS/fonts
                // for BotGuard layout/canvas checks and <video> cookie-priming on usercontent.google.com/download).
                if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE {
                    let response = env.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?;
                    return args.SetResponse(&response);
                }
                let req = args.Request()?;
                let mut uri = PWSTR::null();
                req.Uri(&mut uri)?;
                let uri_str = webview2_com::take_pwstr(uri);
                if (ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA && !allow_media_uri(&uri_str))
                    || strips(&uri_str)
                {
                    let response = env.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?;
                    return args.SetResponse(&response);
                }
                Ok(())
            }));
            core.add_WebResourceRequested(&handler, &mut 0)
        }
    };
    if let Err(e) = run() {
        crate::log::add(format!("engine: hollow asset stripper: {e}"));
    }
}

#[cfg(test)]
mod tests;
