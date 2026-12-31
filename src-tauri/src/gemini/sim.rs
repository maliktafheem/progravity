//! Offline Gemini engine simulator, for tests only.
//!
//! The Rust side reaches Gemini only through `hollow.js` steps (`hollow::run_step`). In test
//! builds `run_step` and `hollow::open` ask this module first: while a [`Sim`] is installed, every
//! step is answered here from a script, so `hollow::run_turn_streaming_with_id` and everything above
//! it (`chat::turn_hollow` with its card hops, `drive_turn` with its recovery loop, snapshots and
//! subagents) runs unchanged, with no WebView2, no network and no Google account.
//!
//! Every downlink chunk is built by hand below in the shapes `gemini/protocol.rs` parses. Nothing
//! here comes from a captured frame: raw downlink frames carry location data and may never be
//! stored. Release builds never compile this file.
//!
//! A scenario lists one [`Reply`] per `start_turn` Gemini will get, in order. A reply is a list of
//! [`Ev`]: a chunk of frames, a tool call Gemini makes to our MCP server (sent through the entry's
//! real router with a valid access token, so binding and the mode gate decide it as they would
//! live), or a stream that never ends (for Stop). Each `start_turn` is counted: [`Sim::sends`] is
//! the request count a scenario pins, so a change that adds a hidden Gemini request fails a test.
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// The connector Gemini lists for each entry (`cYRIkd`), by entry index.
pub(crate) fn connector_id(entry: usize) -> String {
    format!("custom_mcp__5130{entry}")
}

/// The model the scripted catalog offers (`otAQ7b`).
pub(crate) const MODEL: &str = "4 Sim";
pub(crate) const MODEL_HEX: &str = "5150000000000001";

/// One event of a scripted downlink.
#[derive(Clone, Debug)]
pub(crate) enum Ev {
    /// One `drain_stream` answer: a WebChannel chunk of frames (see [`Frame`]).
    Chunk(String),
    /// Gemini calls a Progravity tool through the given entry before the next chunk.
    Call { entry: usize, tool: String, args: Value },
    /// Nothing more arrives and the stream stays open (until Stop closes it).
    Hang,
    /// Gemini takes this long before the next event (the page answers "no data yet").
    Wait(Duration),
    /// `drain_stream` throws an exception of this class (for example `TypeError` when the network
    /// drops); Rust sees only the class, as [`super::hollow::StepThrew`] says.
    Fail(String),
    /// Nothing more arrives until the scenario calls [`Sim::open`] with this name, so it can act
    /// at an exact point of the reply (steer, crash the page).
    Gate(&'static str),
    /// The subagent on this entry completes its plan, as its instructions ask (see [`Sim::forgets_plans`]).
    Plan(usize),
}

/// The downlink of one `start_turn`, or a refused start.
#[derive(Clone, Debug)]
pub(crate) enum Reply {
    Stream(Vec<Ev>),
    /// `start_turn` answers `{ ok: false, stage }` (for example a rejected uplink).
    Refuse(Value),
    /// `start_turn` never answers (the step ran into its time limit); whether the page had posted
    /// the prompt by then.
    NoAnswer { posted: bool },
    /// `start_turn` is still on its way, the prompt not posted, until its stream is closed.
    OnItsWay,
}

/// Where a network cut stops `hollow.js`'s uplink POSTs (task 31), as the page meets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    /// The `ofs=0` POST fails: `start_turn` throws (`NetworkError`) before the prompt leaves.
    BeforePrompt,
    /// The prompt's `ofs=1` POST fails: `start_turn` answers `ofs1_network`, so whether Gemini got
    /// the prompt is unknown. The attempt counts in [`Sim::sends`].
    OnPrompt,
}

/// What one scripted `start_turn` received.
#[derive(Clone, Debug)]
pub(crate) struct Send {
    pub prompt: String,
    pub conversation: Option<String>,
    pub parent_response: Option<String>,
    pub tool_mentions: usize,
    pub temporary: bool,
    /// The `fileRef`s the request carried (see [`Sim::uploads`]).
    pub attachments: Vec<String>,
    /// Their MIME types, in the same order.
    pub mimes: Vec<String>,
}

/// One file `hollow.js` uploaded, part by part.
#[derive(Clone, Debug)]
pub(crate) struct Upload {
    pub filename: String,
    pub bytes: Vec<u8>,
    pub file_ref: String,
    /// How many `upload_part` steps carried it.
    pub parts: usize,
}

#[derive(Default)]
struct State {
    command: Option<(String, std::path::PathBuf, u32)>,
    replies: VecDeque<Reply>,
    streams: HashMap<String, VecDeque<Ev>>,
    sends: Vec<Send>,
    calls: Vec<(String, Value)>,
    steps: Vec<String>,
    deleted: Vec<String>,
    /// The account's notebooks as (id, name), and each `move_to_notebook` as (conversation, notebook).
    notebooks: Vec<(String, String)>,
    moves: Vec<(String, String)>,
    closed: Vec<String>,
    /// The replies stopped at Google (`abort_reply`), and how many of the next asks find no connection.
    aborted: Vec<Value>,
    aborts_failing: usize,
    aborts_refused: bool,
    /// Streams whose prompt left the page (`close_stream` says so).
    posted: std::collections::HashSet<String>,
    usage: Option<Value>,
    /// Scripted answers of the next `batchexecute` reads, as (RPC, answer), before the usual ones.
    rpcs: VecDeque<(&'static str, Value)>,
    research_start: Option<String>,
    saved_answer: Option<String>,
    saved_chars: usize,
    uploads: Vec<Upload>,
    /// The next answers of `fetch_video` (an error is the step failing), then "missing".
    videos: VecDeque<Result<Value, String>>,
    /// The next answers of `upload_part` in place of taking the part.
    parts_failing: VecDeque<Result<Value, String>>,
    /// Uploads under way, by upload ID: the file name and the bytes so far, until the last part
    /// or `upload_abort`.
    parts: HashMap<String, (String, Vec<u8>)>,
    open: Vec<&'static str>,
    /// Gates that `drain` has actually reached (after all prior events including `Ev::Call` finished).
    at_gate: HashMap<String, &'static str>,
    /// Subagents end their replies without completing a plan, as one that ran out of steps does.
    planless: bool,
    /// While set, uplink POSTs fail as this cut says, and `finish_turn` (`ofs=2`) throws.
    cut: Option<Cut>,
    /// The entries each `warm_tools` step named, and how many of the next ones Google leaves unread.
    warmed: Vec<Vec<usize>>,
    unread: usize,
}

static SIM: Mutex<Option<State>> = Mutex::new(None);
/// Serializes scenarios: the run slots, the store and the engine caches are process-wide.
pub(crate) static SCENARIO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// An installed simulator. Dropping it uninstalls it.
pub(crate) struct Sim;

// Only current-thread scenarios opt in. Other tests and real I/O keep wall time.
thread_local! {
    static CLOCK: std::cell::Cell<Option<(tokio::time::Instant, u64)>> = const { std::cell::Cell::new(None) };
}
pub(crate) fn virtual_now() -> Option<u64> {
    CLOCK.get().map(|(start, epoch)| epoch + start.elapsed().as_millis() as u64)
}

/// A background command with a known end, without an OS process on the paused clock.
pub(crate) fn command(owner: &str, project: &std::path::Path, cmd: &str) -> Value {
    let n = cmd.strip_prefix("echo night-").unwrap().parse::<u32>().unwrap();
    with(|s| assert!(s.command.replace((owner.into(), project.into(), n)).is_none()));
    json!({"running":true, "session_id":n, "background":"Runs in the background."})
}

fn command_ended(owner: &str, project: &std::path::Path, n: u32) {
    let news = crate::chat::wake::News { text: format!("Command {n} finished."), ..Default::default() };
    let mut config = crate::chat::interaction::Config::default();
    config.permission = Some(crate::chat::Permission::FullAccess);
    let after = tokio::time::Instant::now() + Duration::from_secs(3);
    crate::shell::tell_after(owner, project, &format!("night-{n}"), format!("Command {n} ended [command-night-{n}]\nExit code 0."), Some(news), config, Some(after));
}

impl Sim {
    pub(crate) fn pause_wall_time(&self) {
        CLOCK.set(Some((tokio::time::Instant::now(), crate::store::now())));
    }
    pub(crate) fn install(replies: Vec<Reply>) -> Sim {
        super::hollow::clear_caches();
        super::hollow::forget_stopped();
        // A thread that a finished test left behind may have failed in here. That is not this test's.
        SIM.clear_poison();
        *SIM.lock().unwrap() = Some(State { replies: replies.into(), ..Default::default() });
        Sim
    }
    /// Queue more Gemini replies (for example the next user turn).
    /// Usually a subagent's scripted reply that says nothing of a plan completes one before its last chunk. From now on
    /// it ends as it is written.
    pub(crate) fn forgets_plans(&self) { with(|s| s.planless = true); }

    pub(crate) fn push(&self, reply: Reply) {
        with(|s| s.replies.push_back(reply));
    }
    /// What the usage read answers from now on (`hollow.js` `fetch_usage`, see [`usage`]).
    pub(crate) fn set_usage(&self, usage: Value) {
        with(|s| s.usage = Some(usage));
    }
    /// The next read of `rpc` (`batchexecute`) answers this instead of the scripted list.
    pub(crate) fn answer_rpc(&self, rpc: &'static str, answer: Value) {
        with(|s| s.rpcs.push_back((rpc, answer)));
    }
    /// What the next reads of a video's or a track's chat answer.
    pub(crate) fn videos(&self, answers: impl IntoIterator<Item = Result<Value, String>>) {
        with(|s| s.videos = answers.into_iter().collect());
    }
    /// The next `upload_part` steps fail like this, one each.
    pub(crate) fn fail_parts(&self, answers: impl IntoIterator<Item = Result<Value, String>>) {
        with(|s| s.parts_failing = answers.into_iter().collect());
    }
    pub(crate) fn set_research_start(&self, reply: &str) {
        with(|s| s.research_start = Some(reply.into()));
    }
    pub(crate) fn set_saved_answer(&self, text: &str) {
        with(|s| s.saved_answer = Some(text.into()));
    }
    pub(crate) fn saved_progress(&self, chars: usize) {
        with(|s| s.saved_chars = chars);
    }
    /// Every `start_turn` Gemini received, oldest first: the scenario's request count.
    pub(crate) fn sends(&self) -> Vec<Send> {
        with(|s| s.sends.clone())
    }
    /// Tool calls Gemini made, with each call's MCP result.
    pub(crate) fn calls(&self) -> Vec<(String, Value)> {
        with(|s| s.calls.clone())
    }
    /// Every `hollow.js` step the engine asked for, in order.
    pub(crate) fn steps(&self) -> Vec<String> {
        with(|s| s.steps.clone())
    }
    /// Conversations deleted with `delete_failed_chat`, or as a user would on Gemini's page.
    pub(crate) fn deleted(&self) -> Vec<String> {
        with(|s| s.deleted.clone())
    }
    pub(crate) fn delete_on_page(&self, conversation: &str) {
        with(|s| s.deleted.push(conversation.into()));
    }
    /// The account's notebooks as (id, name), oldest first.
    pub(crate) fn notebooks(&self) -> Vec<(String, String)> {
        with(|s| s.notebooks.clone())
    }
    /// Delete a notebook as a user would on Gemini's page.
    pub(crate) fn drop_notebook(&self, id: &str) {
        with(|s| s.notebooks.retain(|(n, _)| n != id));
    }
    /// Conversations moved into a notebook, as (conversation, notebook), oldest first.
    pub(crate) fn moves(&self) -> Vec<(String, String)> {
        with(|s| s.moves.clone())
    }
    /// Streams the engine closed.
    pub(crate) fn closed(&self) -> Vec<String> {
        with(|s| s.closed.clone())
    }
    /// What each `abort_reply` that got through named, oldest first.
    pub(crate) fn aborted(&self) -> Vec<Value> {
        with(|s| s.aborted.clone())
    }
    /// Google stops no reply from now on.
    pub(crate) fn refuse_aborts(&self) {
        with(|s| s.aborts_refused = true);
    }
    pub(crate) fn fail_aborts(&self, n: usize) {
        with(|s| s.aborts_failing = n);
    }
    /// Files uploaded, oldest first.
    pub(crate) fn uploads(&self) -> Vec<Upload> {
        with(|s| s.uploads.clone())
    }
    /// Let a stream waiting at [`Ev::Gate`] `name` go on.
    pub(crate) fn open(&self, name: &'static str) {
        with(|s| s.open.push(name));
    }
    /// Whether some stream reached [`Ev::Gate`] `name` and waits there.
    pub(crate) fn waiting_at(&self, name: &'static str) -> bool {
        with(|s| !s.open.contains(&name) && s.at_gate.values().any(|&g| g == name))
    }
    /// The entries whose tool lists the engine had Google read, one list per request.
    pub(crate) fn warmed(&self) -> Vec<Vec<usize>> {
        with(|s| s.warmed.clone())
    }
    /// Google does not read the lists of the next `n` such requests.
    pub(crate) fn leave_unread(&self, n: usize) {
        with(|s| s.unread = n);
    }
    /// Cut the network for uplink POSTs (`None`: it is back).
    pub(crate) fn cut_uplinks(&self, cut: Option<Cut>) {
        with(|s| s.cut = cut);
    }
    /// Streams the page holds open now (`hollow.js` `streams`, which `ping` reports).
    pub(crate) fn open_streams(&self) -> usize {
        with(|s| s.streams.len())
    }
    /// Replies not yet asked for (a scenario that ends with some left sent fewer requests).
    pub(crate) fn unused(&self) -> usize {
        with(|s| s.replies.len())
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        CLOCK.set(None);
        *SIM.lock().unwrap() = None;
        super::hollow::clear_caches();
    }
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(SIM.lock().unwrap().as_mut().expect("no Gemini simulator installed"))
}

pub(crate) fn active() -> bool {
    SIM.lock().unwrap().is_some()
}

/// Answer one `hollow.js` step from the script.
pub(crate) async fn step(app: &AppHandle, step: &str, args: &Value) -> Result<Value, String> {
    with(|s| s.steps.push(step.to_string()));
    match step {
        "ping" => Ok(json!({ "bootstrapped": true, "streams": with(|s| s.streams.len()) })),
        "bootstrap" => Ok(json!({ "bgReady": false, "hasApiKey": true, "hasServerToken": true })),
        "batchexecute" => Ok(match args["rpcId"].as_str() {
            Some(rpc) if with(|s| s.rpcs.front().is_some_and(|(next, _)| *next == rpc)) => with(|s| s.rpcs.pop_front().unwrap().1),
            Some("otAQ7b") => json!({ "ok": true, "body": models_body() }),
            Some("cYRIkd") => json!({ "ok": true, "body": connectors_body(app) }),
            other => json!({ "ok": false, "error": format!("unscripted RPC {other:?}") }),
        }),
        "fetch_usage" => Ok(with(|s| s.usage.clone()).unwrap_or_else(|| usage(10, None))),
        "fetch_video" => with(|s| s.videos.pop_front()).unwrap_or_else(|| Ok(json!({ "ok": true, "state": "missing" }))),
        "saved_answer" => Ok(with(|s| match &s.saved_answer {
            Some(text) => json!({ "state": "answered", "text": text }),
            None => json!({ "state": "unfinished", "chars": s.saved_chars }),
        })),
        "fetch_research_start" => Ok(with(|s| match &s.research_start {
            Some(reply) => json!({ "ok": true, "state": "running", "replyId": reply }),
            None => json!({ "ok": true, "state": "plan" }),
        })),
        "start_turn" => {
            let id = args["id"].as_str().unwrap_or_default().to_string();
            if with(|s| s.cut) == Some(Cut::BeforePrompt) {
                return Err(super::hollow::StepThrew::new("start_turn", "NetworkError").to_string());
            }
            let answer = with(|s| {
                s.sends.push(Send {
                    prompt: args["prompt"].as_str().unwrap_or_default().into(),
                    conversation: args["conversationId"].as_str().map(str::to_owned),
                    parent_response: args["parentResponseId"].as_str().map(str::to_owned),
                    tool_mentions: args["toolMentions"].as_array().map_or(0, Vec::len),
                    temporary: args["temporary"] == true,
                    attachments: args["attachments"].as_array().into_iter().flatten()
                        .filter_map(|a| a["fileRef"].as_str().or_else(|| a["file_ref"].as_str()).map(str::to_owned)).collect(),
                    mimes: args["attachments"].as_array().into_iter().flatten()
                        .filter_map(|a| a["mime"].as_str().map(str::to_owned)).collect(),
                });
                if s.cut == Some(Cut::OnPrompt) {
                    // The page's `finally` releases the stream it opened; no reply is used.
                    return Ok(json!({ "ok": false, "stage": "ofs1_network", "status": 0, "error": "fetch_failed", "ofs1Attempted": true }));
                }
                match s.replies.pop_front() {
                    Some(Reply::Stream(mut events)) => {
                        let mentions = |e| args["toolMentions"].as_array().is_some_and(|pairs| pairs.iter().any(|p| p[0] == connector_id(e)));
                        let entry = (0..crate::server::MAX_ENTRIES).find(|&e| mentions(e));
                        if let Some(entry) = entry.filter(|_| !s.planless && args["prompt"].as_str().is_some_and(|p| p.contains("you are a subagent"))
                            && matches!(events.last(), Some(Ev::Chunk(_))) && !events.iter().any(|e| matches!(e, Ev::Call { tool, .. } if tool == "update_plan"))) {
                            events.insert(events.len() - 1, Ev::Plan(entry));
                        }
                        s.posted.insert(id.clone());
                        s.streams.insert(id, events.into());
                        Ok(json!({ "ok": true, "stage": "ok", "ofs0Status": 200, "ofs1Status": 200 }))
                    }
                    Some(Reply::Refuse(answer)) => Ok(answer),
                    Some(Reply::NoAnswer { posted }) => {
                        if posted { s.posted.insert(id); }
                        Err(super::NO_ANSWER.into())
                    }
                    Some(Reply::OnItsWay) => Ok(Value::Null),
                    None => Err(format!("the scenario has no Gemini reply for request {}", s.sends.len())),
                }
            });
            if !matches!(answer, Ok(Value::Null)) { return answer; }
            while !with(|s| s.closed.iter().any(|closed| closed == args["id"].as_str().unwrap_or_default())) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(super::NO_ANSWER.into())
        }
        "warm_tools" => {
            let mentions = |e| args["toolMentions"].as_array().is_some_and(|pairs| pairs.iter().any(|p| p[0] == connector_id(e)));
            let named: Vec<usize> = (0..crate::server::MAX_ENTRIES).filter(|&e| mentions(e)).collect();
            let reads = with(|s| {
                s.warmed.push(named.clone());
                let reads = s.unread == 0;
                s.unread = s.unread.saturating_sub(1);
                reads
            });
            for entry in named.into_iter().filter(|_| reads) { rpc(app, entry, "tools/list", json!({})).await; }
            // As the page: the request stays open until it is closed or its time is over.
            let over = tokio::time::Instant::now() + Duration::from_millis(args["holdMs"].as_u64().unwrap_or(0));
            while tokio::time::Instant::now() < over && !with(|s| s.closed.iter().any(|closed| args["id"] == closed.as_str())) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok(json!({ "ok": true, "status": 200 }))
        }
        "drain_stream" => drain(app, args["id"].as_str().unwrap_or_default()).await,
        "finish_turn" => match with(|s| s.cut) {
            Some(_) => Err(super::hollow::StepThrew::new("finish_turn", "NetworkError").to_string()),
            None => Ok(json!({ "ok": true })),
        },
        "close_stream" => {
            with(|s| {
                let id = args["id"].as_str().unwrap_or_default().to_string();
                s.streams.remove(&id);
                s.at_gate.remove(&id);
                let posted = s.posted.contains(&id);
                s.closed.push(id);
                Ok(json!({ "ok": true, "posted": posted }))
            })
        }
        "abort_reply" => Ok(with(|s| {
            if s.aborts_failing > 0 { s.aborts_failing -= 1; return json!({ "ok": false, "status": 0, "error": "fetch_failed" }); }
            s.aborted.push(args.clone());
            if s.aborts_refused { return json!({ "ok": false, "status": 200, "error": 5 }); }
            json!({ "ok": true, "status": 200, "error": null })
        })),
        "upload_part" if with(|s| !s.parts_failing.is_empty()) => with(|s| s.parts_failing.pop_front().unwrap()),
        "upload_part" => {
            // Checks the parts as `hollow.js` does: in order, every part but the last full-size,
            // the sizes adding up to the file's size.
            use base64::Engine as _;
            let part = base64::engine::general_purpose::STANDARD.decode(args["base64"].as_str().unwrap_or_default())
                .map_err(|e| e.to_string())?;
            let id = args["uploadId"].as_str().unwrap_or_default().to_string();
            let index = args["index"].as_u64().unwrap_or(u64::MAX) as usize;
            let total = args["total"].as_u64().unwrap_or(0) as usize;
            let size = args["size"].as_u64().unwrap_or(0) as usize;
            let full = super::hollow::UPLOAD_PART_BYTES;
            let last = index + 1 == total;
            assert_eq!(part.len(), if last { size - index * full } else { full }, "part {index} of {total}");
            with(|s| {
                if index == 0 {
                    s.parts.insert(id.clone(), (args["filename"].as_str().unwrap_or_default().into(), Vec::new()));
                }
                let entry = s.parts.get_mut(&id).expect("part 0 opens the upload");
                assert_eq!(entry.1.len(), index * full, "parts arrive in order");
                entry.1.extend(part);
                if !last {
                    return Ok(json!({ "ok": true, "received": index + 1 }));
                }
                let (filename, bytes) = s.parts.remove(&id).unwrap();
                let file_ref = format!("/contrib_service/ttl_1d/sim{}", s.uploads.len() + 1);
                s.uploads.push(Upload { filename, bytes, file_ref: file_ref.clone(), parts: total });
                Ok(json!({ "ok": true, "fileRef": file_ref, "bytes": size }))
            })
        }
        "upload_abort" => {
            with(|s| s.parts.remove(args["uploadId"].as_str().unwrap_or_default()));
            Ok(json!({ "ok": true }))
        }
        "delete_failed_chat" => {
            with(|s| s.deleted.push(args["conversationId"].as_str().unwrap_or_default().into()));
            Ok(json!({ "ok": true }))
        }
        "notebook_exists" => Ok(json!({ "ok": true,
            "exists": with(|s| s.notebooks.iter().any(|(id, _)| args["notebookId"] == id.as_str())) })),
        "notebook_matches" => Ok(with(|s| {
            let before = args["before"].as_array();
            let mut ids: Vec<_> = s.notebooks.iter().filter(|(id, name)| args["name"] == *name
                && !before.is_some_and(|old| old.iter().any(|v| v == id))).map(|(id, _)| id).collect();
            if before.is_some() && (ids.len() != 1 || s.moves.iter().any(|(_, nb)| nb == ids[0])) { ids.clear(); }
            json!({ "ok": true, "ids": ids })
        })),
        "create_notebook" => Ok(with(|s| {
            // Never an id a deleted notebook had: the step count only grows.
            let id = format!("00000000-0000-4000-8000-{:012}", s.steps.len());
            s.notebooks.push((id.clone(), args["name"].as_str().unwrap_or_default().into()));
            json!({ "ok": true, "id": id })
        })),
        "delete_notebook" => Ok(with(|s| {
            let nb = args["notebookId"].as_str().unwrap_or_default();
            // As Gemini: a notebook already gone gets the outage error.
            if !s.notebooks.iter().any(|(id, _)| id == nb) { return json!({ "ok": false, "stage": "delete_failed", "status": 200, "error": 13 }); }
            s.notebooks.retain(|(id, _)| id != nb);
            json!({ "ok": true })
        })),
        "move_to_notebook" => Ok(with(|s| {
            let (cid, nb) = (args["conversationId"].as_str().unwrap_or_default(), args["notebookId"].as_str().unwrap_or_default());
            // As Gemini: a deleted conversation is "not found", a move into a missing notebook fails (Gemini
            // files the chat under the missing id all the same; the app's next move takes it out).
            if s.deleted.iter().any(|d| d == cid) { return json!({ "ok": false, "stage": "conversation_gone", "status": 200 }); }
            if !s.notebooks.iter().any(|(id, _)| id == nb) { return json!({ "ok": false, "stage": "move_failed", "status": 200, "error": 13 }); }
            s.moves.push((cid.into(), nb.into()));
            json!({ "ok": true })
        })),
        other => Err(format!("the Gemini simulator has no step '{other}'")),
    }
}

async fn drain(app: &AppHandle, id: &str) -> Result<Value, String> {
    loop {
        let next = with(|s| match s.streams.get_mut(id) {
            None => Some(None),
            Some(events) => match events.front() {
                Some(Ev::Hang) => None,
                Some(Ev::Gate(name)) if !s.open.contains(name) => {
                    s.at_gate.insert(id.to_owned(), name);
                    None
                }
                Some(Ev::Gate(_)) => {
                    s.at_gate.remove(id);
                    events.pop_front();
                    Some(Some(Ev::Wait(Duration::ZERO)))
                }
                _ => Some(events.pop_front()),
            },
        });
        match next {
            // The stream was closed (Stop): the page reports it missing.
            Some(None) if !with(|s| s.streams.contains_key(id)) => return Ok(json!({ "missing": true })),
            Some(None) => {
                // As `hollow.js`: a stream that is done is dropped from the page's streams.
                with(|s| {
                    s.streams.remove(id);
                    s.at_gate.remove(id);
                });
                return Ok(json!({ "done": true }));
            }
            Some(Some(Ev::Chunk(data))) => return Ok(json!({ "data": data })),
            Some(Some(Ev::Fail(class))) => return Err(super::hollow::StepThrew::new("drain_stream", &class).to_string()),
            Some(Some(Ev::Call { entry, tool, args })) => {
                let result = call(app, entry, &tool, args.clone()).await;
                if let Some((owner, project, n)) = with(|s| s.command.take()) { command_ended(&owner, &project, n); }
                with(|s| s.calls.push((tool, result)));
            }
            Some(Some(Ev::Plan(entry))) => crate::chat::test_complete_plan(entry),
            Some(Some(Ev::Wait(time))) => {
                tokio::time::sleep(time).await;
                return Ok(json!({ "data": "" }));
            }
            Some(Some(Ev::Hang | Ev::Gate(_))) => unreachable!(),
            // Hang or a closed gate: answer "no data yet", as the page does while it waits.
            None => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                return Ok(json!({ "data": "" }));
            }
        }
    }
}

/// Make the MCP request Gemini would make, through the entry's real router.
async fn call(app: &AppHandle, entry: usize, tool: &str, args: Value) -> Value {
    rpc(app, entry, "tools/call", json!({ "name": tool, "arguments": args })).await
}

async fn rpc(app: &AppHandle, entry: usize, method: &str, params: Value) -> Value {
    use tower::ServiceExt;
    let state = app.state::<crate::server::Shared>().inner().clone();
    let token = crate::server::test_access(&state, entry);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = crate::server::router(state, entry).oneshot(request).await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 4 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// A `fetch_usage` answer whose five-hour pool is `used` percent full, resetting at `reset_at` (ms).
pub(crate) fn usage(used: u64, reset_at: Option<u64>) -> Value {
    json!({ "ok": true, "status": 200,
        "current": { "used": used, "resets": "", "reset_at": reset_at },
        "weekly": { "used": 5, "resets": "", "reset_at": null } })
}

fn models_body() -> String {
    let inner = json!([
        1, null, null, null, null, null, null, null, null, null, null, null, null, null, null,
        [[MODEL_HEX, "Sim", MODEL, [], 2, null, [], false, "", 1, "Sim", "Simulated", MODEL,
          null, null, false, "", 3, null, MODEL]],
        null, null, null, null, null, null, null,
        ["sim_policy", [[["", 3], [[1, "Low", "Fast"], [2, "High", "Thorough"]]]]]
    ]);
    format!(")]}}'\n\n{}\n", json!([["wrb.fr", "otAQ7b", inner.to_string(), null, null, null, "generic"]]))
}

fn connectors_body(app: &AppHandle) -> String {
    let count = app.state::<crate::server::Shared>().lock().unwrap().live.len();
    let apps: Vec<Value> = (0..count)
        .map(|i| {
            let title = crate::server::title(app, i);
            json!([[connector_id(i), title], title, "", null, ""])
        })
        .collect();
    let inner = json!([apps, []]).to_string();
    format!(")]}}'\n\n{}\n", json!([["wrb.fr", "cYRIkd", inner, null, null, null, "generic"]]))
}

/// One synthetic `processSession` content frame (`detail = response[3][3]`, protocol.rs).
#[derive(Clone, Debug, Default)]
pub(crate) struct Frame {
    /// Conversation and reply ids, hex without their `c_` / `r_` prefixes.
    pub conversation: Option<String>,
    pub reply: Option<String>,
    pub text: Option<String>,
    pub thoughts: Option<String>,
    pub done: bool,
    /// `(entry title, status)` of a tool announcement for that entry's connector.
    pub tool: Option<(usize, String, i64)>,
    pub card: Option<Card>,
    pub title: Option<String>,
    pub token: Option<String>,
    pub model: Option<String>,
}

/// What `abort_reply` needs besides the ids.
pub(crate) const ROUTING: &str = "routing-token";

/// Gemini's consent card (`remy-confirmation-card-v2`).
#[derive(Clone, Debug)]
pub(crate) struct Card {
    pub entry_title: String,
    /// The tool's name as Gemini shows it, with spaces (`write file`), or a whole sentence that
    /// starts with "Let Gemini use" for Gemini's other card wordings.
    pub tool: String,
    pub details: String,
    pub options: Vec<String>,
}

impl Frame {
    /// A frame of the reply `reply` in conversation `conversation`.
    pub(crate) fn of(conversation: &str, reply: &str) -> Frame {
        Frame { conversation: Some(conversation.into()), reply: Some(reply.into()), ..Default::default() }
    }
    pub(crate) fn text(mut self, text: &str) -> Frame { self.text = Some(text.into()); self }
    pub(crate) fn thoughts(mut self, thoughts: &str) -> Frame { self.thoughts = Some(thoughts.into()); self }
    pub(crate) fn done(mut self) -> Frame { self.done = true; self }
    pub(crate) fn title(mut self, title: &str) -> Frame { self.title = Some(title.into()); self }
    pub(crate) fn token(mut self, token: &str) -> Frame { self.token = Some(token.into()); self }
    pub(crate) fn model(mut self, model: &str) -> Frame { self.model = Some(model.into()); self }
    /// Status 1 announces a call, status 4 reports its result came back (protocol.rs).
    pub(crate) fn tool(mut self, entry: usize, title: &str, status: i64) -> Frame {
        self.tool = Some((entry, title.into(), status));
        self
    }
    pub(crate) fn card(mut self, card: Card) -> Frame { self.card = Some(card); self }

    fn payload(&self, counter: u64) -> Value {
        let mut detail: Vec<Value> = vec![Value::Null; 43];
        let reply = self.reply.as_ref().map(|r| format!("r_{r}"));
        detail[1] = json!([self.conversation.as_ref().map(|c| format!("c_{c}")), reply]);
        let mut cand: Vec<Value> = vec![Value::Null; 38];
        // Gemini's candidate id (`rc_…`, hex); protocol.rs uses it to tell a moved candidate.
        cand[0] = json!(format!("rc_{:016x}", counter));
        if let Some(t) = &self.text { cand[1] = json!([t]); }
        if let Some(t) = &self.thoughts { cand[37] = json!([[t]]); }
        if let Some(card) = &self.card {
            let mut slot: Vec<Value> = vec![Value::Null; 12];
            slot[1] = json!(card.entry_title);
            slot[2] = json!(if card.tool.starts_with("Let Gemini use") { card.tool.clone() } else { format!("Allow **{}** to run?", card.tool) });
            for (i, option) in card.options.iter().take(3).enumerate() {
                slot[6 + i] = json!([[option]]);
            }
            slot[11] = json!([[null, null, card.details]]);
            let mut s12: Vec<Value> = vec![Value::Null; 35];
            s12[34] = json!([[[format!("{}0", super::protocol::ACTION_CARD_PREFIX)], slot]]);
            cand[12] = Value::Array(s12);
        }
        if self.text.is_some() || self.thoughts.is_some() || self.card.is_some() {
            detail[4] = json!([cand]);
        }
        if let Some((entry, title, status)) = &self.tool {
            let marker = "Connecting to {tool_logo_placeholder} {tool_name_placeholder}";
            detail[6] = json!([null, [connector_id(*entry), [null, null, title, null, null, marker], status]]);
        }
        if let Some(t) = &self.title { detail[10] = json!([t]); }
        if self.reply.is_some() { detail[20] = json!([ROUTING]); }
        if let Some(t) = &self.token { detail[25] = json!(t); }
        if let Some(m) = &self.model { detail[42] = json!(m); }
        let first = json!([if self.done { 1 } else { 0 }, [reply], null, [null, null, null, detail]]);
        json!([[null, [counter, null, null, null, null, null, [first]]]])
    }
}

/// Builds the WebChannel chunks of one stream with increasing sequence numbers and counters.
pub(crate) struct Downlink {
    seq: u64,
    counter: u64,
}

impl Downlink {
    pub(crate) fn new() -> Downlink { Downlink { seq: 1, counter: 1 } }

    /// One chunk holding these frames (`<len>\n[[seq, payload], ...]`).
    pub(crate) fn chunk(&mut self, frames: &[Frame]) -> Ev {
        let items: Vec<Value> = frames
            .iter()
            .map(|f| {
                let item = json!([self.seq, f.payload(self.counter)]);
                self.seq += 1;
                self.counter += 1;
                item
            })
            .collect();
        let body = Value::Array(items).to_string();
        Ev::Chunk(format!("{}\n{body}", body.len()))
    }

    /// A WebChannel status error (`{"__sm__": {"status": [[[code, message]]]}}`).
    pub(crate) fn status_error(&mut self, code: i64, message: &str) -> Ev {
        let body = json!([[self.seq, { "__sm__": { "status": [[[code, message]]] } }]]).to_string();
        self.seq += 1;
        Ev::Chunk(format!("{}\n{body}", body.len()))
    }
}

/// The app every scenario runs in: a real Tauri app that is built but never run, with the state the
/// turn path reads. Built once per test process (the event loop can be created once).
pub(crate) fn app() -> AppHandle {
    static APP: OnceLock<AppHandle> = OnceLock::new();
    APP.get_or_init(|| {
        // Two Cargo test processes must never replace each other's connection while issuing a grant.
        let path = std::path::PathBuf::from(crate::test_dir::home()).join("sim-app");
        std::fs::create_dir_all(&path).unwrap();
        let conn = crate::server::load(path.join("connection.json")).expect("test connection.json");
        let app = tauri::Builder::default()
            .any_thread()
            .manage(crate::startup::Startup::new(crate::store::now()))
            .manage(conn)
            .build(tauri::generate_context!())
            .expect("the scenario app (on Linux, run the tests with a display, e.g. xvfb-run)");
        let handle = app.handle().clone();
        // Never run or dropped: dropping the App would end its runtime.
        std::mem::forget(app);
        handle
    })
    .clone()
}
