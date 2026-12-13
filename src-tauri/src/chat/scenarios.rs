//! Turn-loop scenarios against the offline Gemini simulator (gemini/sim.rs, handoff task 6).
//!
//! Each test scripts what Gemini answers, runs a real turn through `start_turn` and `drive` (the
//! card-hop loop, the recovery loop, the reply save, snapshots, subagents) and checks the saved
//! reply and the number of requests Gemini got. How to add one: docs/development.md › Offline
//! Gemini scenarios.
#![allow(clippy::await_holding_lock)] // TEST_STORE is held across the turn, as in the other store tests.

use super::*;
use crate::gemini::sim::{self, Card, Downlink, Ev, Frame, Reply, Sim};

const CONV: &str = "5c0ffee0";
const REPLY: &str = "5e1f0001";

/// A project folder, a loaded store and the scenario locks, for one scenario.
struct Scene {
    app: AppHandle,
    project: String,
    root: std::path::PathBuf,
    _dir: crate::test_dir::TestDir,
    _store: std::sync::MutexGuard<'static, ()>,
    _runs: tokio::sync::MutexGuard<'static, ()>,
    _scenario: tokio::sync::MutexGuard<'static, ()>,
}

impl Scene {
    async fn new() -> Scene {
        let scenario = sim::SCENARIO.lock().await;
        let runs = super::tests::RUNS.lock().await;
        let store_lock = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *RUN.lock().unwrap() = [const { None }; PAGES];
        crate::binding::forget_owed();
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("notes.txt"), "first line\n").unwrap();
        let project = store::add_project(crate::browse::display_path(&root.canonicalize().unwrap())).id;
        Scene { app: sim::app(), project, root, _dir: dir, _store: store_lock, _runs: runs, _scenario: scenario }
    }

    fn turn(&self, chat: Option<&str>, text: &str, permission: Permission) -> NewTurn {
        NewTurn {
            chat: chat.map(str::to_owned), project: self.project.clone(), text: text.into(), files: vec![], media: vec![],
            mode: Some(sim::MODEL.into()), level: None, permission, worker: None, resend: None,
        }
    }

    /// Start a user turn on the main page (its reply id is `started.msg`).
    fn start(&self, chat: Option<&str>, text: &str, permission: Permission) -> Started {
        start_turn(&self.app, self.turn(chat, text, permission), Pick::User).unwrap()
    }

    /// Drive a started turn to its end in the background.
    fn spawn(&self, started: Started) -> tokio::task::JoinHandle<String> {
        let app = self.app.clone();
        tokio::spawn(async move {
            let id = started.chat.clone();
            drive(app, started, None).await;
            id
        })
    }

    /// Start a user turn on the main page and drive it to its end.
    async fn send(&self, chat: Option<&str>, text: &str, permission: Permission) -> store::Chat {
        let started = start_turn(&self.app, self.turn(chat, text, permission), Pick::User).unwrap();
        let id = started.chat.clone();
        drive(self.app.clone(), started, None).await;
        store::chat(&id).unwrap()
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        crate::connect::status(&self.app, "");
        *RUN.lock().unwrap() = [const { None }; PAGES];
    }
}

/// The reply's text, one line per block (paragraphs, list items, code).
fn reply_text(chat: &store::Chat) -> String {
    fn spans(v: &Value, out: &mut String) {
        match v {
            Value::Object(o) => {
                if let Some(s) = o.get("s").and_then(Value::as_str) { out.push_str(s); }
                if let Some(c) = o.get("c") { spans(c, out); }
            }
            Value::Array(items) => items.iter().for_each(|i| spans(i, out)),
            _ => {}
        }
    }
    let reply = chat.messages.last().unwrap();
    reply.blocks.as_array().unwrap().iter().map(|b| { let mut s = String::new(); spans(b, &mut s); s })
        .collect::<Vec<_>>().join("\n")
}

fn frame() -> Frame {
    Frame::of(CONV, REPLY)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_answer_takes_one_request() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![
        d.chunk(&[frame().thoughts("Reading the question.").model(sim::MODEL)]),
        d.chunk(&[frame().text("Hello")]),
        d.chunk(&[frame().text("Hello there.").title("Greeting").token("t1").done()]),
    ])]);
    let chat = scene.send(None, "Say hello", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 1, "one Gemini request for a plain answer");
    assert_eq!(reply_text(&chat), "Hello there.");
    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.error, None);
    assert_eq!(chat.url.as_deref(), Some(format!("/app/{CONV}").as_str()));
    assert!(sim.sends()[0].prompt.contains("Say hello"));
    assert_eq!(sim.sends()[0].tool_mentions, 1, "the turn names its connector");
    assert_eq!(chat.turn_choice, Some(json!({ "mode": sim::MODEL, "level": null })), "a manual snapshot reuses it");
    drop(scene);
}

fn entry_title(scene: &Scene, entry: usize) -> String {
    crate::server::title(&scene.app, entry)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_before_and_after_a_tool_call_shows_two_paragraphs() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![
        d.chunk(&[frame().model(sim::MODEL).text("Checking the file now.")]),
        d.chunk(&[frame().text("Checking the file now.").tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
        d.chunk(&[frame().text("Checking the file now.").tool(0, &title, 4)]),
        d.chunk(&[frame().text("Checking the file now.The file says first line.").token("t1").done()]),
    ])]);
    let chat = scene.send(None, "What does notes.txt say?", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 1, "a tool call inside one reply is still one request");
    let calls = sim.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].1.to_string().contains("first line"), "the read reached the project: {}", calls[0].1);
    assert_eq!(reply_text(&chat), "Checking the file now.\nThe file says first line.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

/// Seen live 2026-12-13: the frames after a call repeat it, so a frame ending on "AGENTS." got a
/// break ("AGENTS." / "md"), and two calls in a row carry the same connector title.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_new_tool_call_breaks_once_and_names_stay_whole() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let (first, second) = ("Reading the file now.", "Reading the file now.Reading it again.");
    let sim = Sim::install(vec![Reply::Stream(vec![
        d.chunk(&[frame().model(sim::MODEL).text(first)]),
        d.chunk(&[frame().text(first).tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
        d.chunk(&[frame().text(first).tool(0, &title, 4)]),
        d.chunk(&[frame().text(second).tool(0, &title, 4)]),
        d.chunk(&[frame().text(second).tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
        d.chunk(&[frame().text(&format!("{second}See AGENTS.")).tool(0, &title, 4)]),
        d.chunk(&[frame().text(&format!("{second}See AGENTS.md now.")).tool(0, &title, 4)]),
        // No call came here, so no break, even before a capital.
        d.chunk(&[frame().text(&format!("{second}See AGENTS.md now.Next")).token("t1").done()]),
    ])]);
    let chat = scene.send(None, "Read notes.txt twice", Permission::Auto).await;

    assert_eq!(sim.calls().len(), 2);
    assert_eq!(reply_text(&chat), "Reading the file now.\nReading it again.\nSee AGENTS.md now.Next");
}

const REPLY2: &str = "5e1f0002";
const CARD_OPTIONS: [&str; 3] = ["Don't allow", "Always allow", "Allow once"];

fn card(entry_title: &str, tool: &str, details: &str) -> Card {
    Card {
        entry_title: entry_title.into(),
        tool: tool.into(),
        details: details.into(),
        options: CARD_OPTIONS.iter().map(|o| o.to_string()).collect(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_card_is_answered_always_allow() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame()
            .model(sim::MODEL)
            .card(card(&title, "write file", "* path: new.txt\n* content: hello"))
            .token("t1")
            .done()])]),
        Reply::Stream(vec![
            d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 1)]),
            Ev::Call { entry: 0, tool: "write_file".into(), args: json!({ "path": "new.txt", "content": "hello" }) },
            d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 4)]),
            d2.chunk(&[Frame::of(CONV, REPLY2).text("I wrote new.txt.").token("t2").done()]),
        ]),
    ]);
    let chat = scene.send(None, "Write new.txt", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "the prompt and one card answer");
    assert_eq!(sends[1].prompt, "Always allow", "an ordinary tool's card stops asking");
    assert_eq!(sends[1].parent_response.as_deref(), Some(format!("r_{REPLY}").as_str()));
    assert_eq!(sends[1].tool_mentions, 0, "a card answer names no connector");
    assert_eq!(std::fs::read_to_string(scene.root.join("new.txt")).unwrap(), "hello");
    assert_eq!(reply_text(&chat), "I wrote new.txt.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_for_another_entry_is_declined() {
    let scene = Scene::new().await;
    let other = entry_title(&scene, 1);
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame()
            .model(sim::MODEL)
            .card(card(&other, "write file", "* path: new.txt\n* content: hello"))
            .token("t1")
            .done()])]),
        Reply::Stream(vec![d2.chunk(&[Frame::of(CONV, REPLY2).text("That was not allowed.").token("t2").done()])]),
    ]);
    let chat = scene.send(None, "Write new.txt", Permission::FullAccess).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].prompt, "Don't allow", "another page's entry is never allowed from this turn");
    assert!(sim.calls().is_empty());
    assert!(!scene.root.join("new.txt").exists());
    assert_eq!(reply_text(&chat), "That was not allowed.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_user_card_is_answered_allow_once_after_the_user_picks() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Ask me a colour", Permission::Auto);
    let key = format!("{}-1", started.msg);
    let questions = r#"[{"header":"Colour","question":"Which colour?","options":[{"label":"Red"},{"label":"Blue"}]}]"#;
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    sim.push(Reply::Stream(vec![d1.chunk(&[frame()
        .model(sim::MODEL)
        .card(card(&title, "ask user", &format!("* key: {key}\n* questions: {questions}")))
        .token("t1")
        .done()])]));
    sim.push(Reply::Stream(vec![
        d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "ask_user".into(), args: json!({ "key": key, "questions": questions }) },
        d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 4)]),
        d2.chunk(&[Frame::of(CONV, REPLY2).text("You picked Blue.").token("t2").done()]),
    ]));
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !interaction::has_open_request(&id) {
        assert!(Instant::now() < deadline, "the question card never opened");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(sim.sends().len(), 1, "no card answer before the user picks");
    interaction::answer_open_question(&id, vec![vec![1]]).unwrap();
    turn.await.unwrap();
    let chat = store::chat(&id).unwrap();

    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].prompt, "Allow once", "an interactive card is never Always allow");
    let calls = sim.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].1.to_string().contains("Blue"), "ask_user returned the pick: {}", calls[0].1);
    assert_eq!(reply_text(&chat), "You picked Blue.");
}

const GEMINI_ERROR: &str = "Sorry, something went wrong. Please try your request again.";
const NO_TOOLS: &str = "I can't access your local files.";

/// One whole answer in its own conversation.
fn answer(conversation: &str, text: &str) -> Reply {
    Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(conversation, REPLY)
        .model(sim::MODEL)
        .text(text)
        .token("t1")
        .done()])])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gemini_error_is_asked_again_once_in_a_fresh_chat() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, GEMINI_ERROR), answer("5c0ffee1", "Hello.")]);
    let chat = scene.send(None, "Say hello", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "one recovery request after Gemini's error answer");
    assert_eq!(sends[1].conversation, None, "a first message retries in a fresh Gemini chat");
    assert!(sends[1].prompt.contains("Say hello"));
    assert_eq!(sim.deleted(), vec![format!("c_{CONV}")], "the failed chat is deleted");
    assert_eq!(chat.url.as_deref(), Some("/app/5c0ffee1"));
    assert_eq!(reply_text(&chat), "Hello.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_gemini_error_stops_after_one_retry_with_a_note() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, GEMINI_ERROR), answer("5c0ffee1", GEMINI_ERROR), answer("5c0ffee2", "Hello.")]);
    let chat = scene.send(None, "Say hello", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 2, "an error answer gets one retry, never a burst");
    assert_eq!(sim.unused(), 1);
    let error = chat.messages.last().unwrap().error.clone().unwrap_or_default();
    assert!(error.starts_with("Gemini still returned an error after 1 recovery attempt."), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_tools_refusal_is_asked_again_twice() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![
        answer(CONV, NO_TOOLS),
        answer("5c0ffee1", NO_TOOLS),
        answer("5c0ffee2", "notes.txt says first line."),
    ]);
    let chat = scene.send(None, "What does notes.txt say?", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 3, "a refusal without tool calls gets two retries");
    let mut deleted = sim.deleted();
    deleted.sort();
    assert_eq!(deleted, vec![format!("c_{CONV}"), "c_5c0ffee1".to_string()]);
    assert_eq!(chat.url.as_deref(), Some("/app/5c0ffee2"));
    assert_eq!(reply_text(&chat), "notes.txt says first line.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_tools_refusal_in_an_ongoing_chat_asks_for_the_tools() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hi."), answer(CONV, NO_TOOLS), answer(CONV, "It says first line.")]);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "What does notes.txt say?", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 3);
    assert_eq!(sends[2].conversation.as_deref(), Some(format!("c_{CONV}").as_str()), "the follow-up stays in its chat");
    assert!(sends[2].prompt.contains("tools to answer my previous message."), "{}", sends[2].prompt);
    assert!(sim.deleted().is_empty(), "an ongoing chat is never deleted");
    assert_eq!(reply_text(&chat), "It says first line.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_usage_limit_answer_ends_the_turn_and_holds_the_queue() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "You've reached your usage limit. Limit resets at 5 PM.")]);
    let reset = store::now() + 60 * 60 * 1000;
    sim.set_usage(sim::usage(100, Some(reset)));
    let chat = scene.send(None, "Say hello", Permission::Auto).await;
    let (held, until) = (interaction::holding(), interaction::held_until());
    interaction::clear_hold(&scene.app);

    assert_eq!(sim.sends().len(), 1, "a usage limit is never retried on the same account");
    let error = chat.messages.last().unwrap().error.clone().unwrap_or_default();
    assert!(error.starts_with("Gemini usage limit: "), "{error}");
    assert!(held, "queued messages wait for the reset");
    assert_eq!(until, Some(reset), "the hold ends at the reset the usage read shows");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_mid_stream_closes_the_stream_and_keeps_the_partial_reply() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![
        d.chunk(&[frame().model(sim::MODEL).text("Partial answer")]),
        Ev::Hang,
    ])]);
    let started = scene.start(None, "Write a long answer", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sim.steps().iter().filter(|s| *s == "drain_stream").nth(2).is_some() {
        assert!(Instant::now() < deadline, "the stream never opened");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    let chat = store::chat(&id).unwrap();

    assert_eq!(sim.sends().len(), 1, "Stop sends nothing more");
    assert_eq!(sim.closed().len(), 1, "the open stream is closed");
    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.error.as_deref(), Some(STOPPED));
    assert_eq!(reply_text(&chat), "Partial answer");
    assert_eq!(chat.url.as_deref(), Some(format!("/app/{CONV}").as_str()), "a stopped reply keeps its chat");
}

/// A first turn that is due a context snapshot when it ends (`snapshot::reserve`).
fn start_due_for_snapshot(scene: &Scene) -> Started {
    crate::connect::status(&scene.app, "connected");
    let started = scene.start(None, "Say hello", Permission::Auto);
    store::update_chat_atomic(&started.chat, |c| {
        c.compact_notes = Some("Keep the plan".into());
        Ok(())
    })
    .unwrap();
    started
}

const SNAPSHOT_TEXT: &str = "<state_snapshot>\nGoal: say hello\n</state_snapshot>";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_due_chat_saves_a_snapshot_after_the_reply() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hello."), answer(CONV, SNAPSHOT_TEXT)]);
    let started = start_due_for_snapshot(&scene);
    let id = scene.spawn(started).await.unwrap();
    let chat = store::chat(&id).unwrap();

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "the reply and one snapshot prompt");
    assert!(sends[1].prompt.starts_with("Prepare a short state snapshot"));
    assert_eq!(sends[1].conversation.as_deref(), Some(format!("c_{CONV}").as_str()), "in the old conversation");
    assert_eq!(sends[1].tool_mentions, 0, "a snapshot names no connector");
    let snapshot = chat.compact_snapshot.clone().expect("the snapshot is saved");
    assert_eq!(snapshot.text, "Goal: say hello");
    assert_eq!(snapshot.url, format!("/app/{CONV}"));
    assert_eq!(reply_text(&chat), "Hello.", "the snapshot never changes the reply");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_queued_during_the_reply_skips_the_snapshot() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![
            d.chunk(&[frame().model(sim::MODEL).text("Hel")]),
            Ev::Wait(Duration::from_millis(400)),
            d.chunk(&[frame().text("Hello.").token("t1").done()]),
        ]),
        answer(CONV, SNAPSHOT_TEXT),
    ]);
    let started = start_due_for_snapshot(&scene);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    let deadline = Instant::now() + Duration::from_secs(10);
    while sim.sends().is_empty() {
        assert!(Instant::now() < deadline, "the reply never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    interaction::queue_message(turn_id, "And then?").unwrap();
    let chat = store::chat(&turn.await.unwrap()).unwrap();

    assert_eq!(sim.sends().len(), 1, "the queued message makes the handoff, so no snapshot prompt");
    assert!(chat.compact_snapshot.is_none());
    assert_eq!(chat.snapshot_attempted, None, "a skipped snapshot can still be tried later");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_queued_during_the_snapshot_cuts_it_off_after_the_grace() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hello."), Reply::Stream(vec![Ev::Hang])]);
    let started = start_due_for_snapshot(&scene);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    let deadline = Instant::now() + Duration::from_secs(10);
    let snapshot_turn = loop {
        let found = RUN.lock().unwrap().iter().flatten().find(|r| r.snapshot && r.sent.is_some()).map(|r| r.turn);
        if let Some(turn) = found { break turn; }
        assert!(Instant::now() < deadline, "the snapshot never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    interaction::queue_message(snapshot_turn, "And then?").unwrap();
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("the grace ends the snapshot").unwrap();
    let chat = store::chat(&id).unwrap();

    assert_eq!(sim.sends().len(), 2);
    assert!(sim.closed().iter().any(|s| s.starts_with("hs")), "the cut-off snapshot stream is closed: {:?}", sim.closed());
    assert!(chat.compact_snapshot.is_none());
    assert_eq!(chat.snapshot_attempted.as_deref(), Some(format!("/app/{CONV}").as_str()), "a sent snapshot is not tried again");
    assert_eq!(reply_text(&chat), "Hello.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_runs_on_its_own_worker_page() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = crate::server::test_relay(&state, 1);
    let worker_title = entry_title(&scene, 1);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        answer(CONV, "I'll ask a subagent."),
        Reply::Stream(vec![
            d.chunk(&[Frame::of("5c0ffee9", REPLY2).model(sim::MODEL).tool(1, &worker_title, 1)]),
            Ev::Call { entry: 1, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
            d.chunk(&[Frame::of("5c0ffee9", REPLY2).tool(1, &worker_title, 4)]),
            d.chunk(&[Frame::of("5c0ffee9", REPLY2).text("notes.txt says first line.").token("t9").done()]),
        ]),
    ]);
    let parent = scene.send(None, "Read notes.txt with a subagent", Permission::Auto).await;
    crate::connect::status(&scene.app, "connected");
    let job = agents::test_start(&scene.app, &parent.id, &scene.project, "Read notes.txt", Permission::Auto, sim::MODEL);
    let deadline = Instant::now() + Duration::from_secs(20);
    let done = loop {
        let j = agents::test_job(&job).unwrap();
        if j.finished.is_some() { break j; }
        assert!(Instant::now() < deadline, "the subagent never finished: {:?} {:?}", j.status, agents::test_waiting(&job));
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    agents::test_clear();

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "the parent's reply and the subagent's brief");
    assert!(sends[1].prompt.contains("you are a subagent") && sends[1].prompt.contains("Read notes.txt"), "{}", sends[1].prompt);
    assert_eq!(sends[1].tool_mentions, 1, "the subagent's page names its own connector");
    assert!(sim.calls()[0].1.to_string().contains("first line"), "{}", sim.calls()[0].1);
    assert_eq!(done.status, agents::Status::Done, "{:?}", done.error);
    assert!(done.result.as_deref().unwrap_or_default().contains("first line"));
    let child = store::chat(done.chat.as_deref().unwrap()).unwrap();
    assert_eq!(child.parent.as_deref(), Some(parent.id.as_str()));
    assert_eq!(child.last_page, Some(1), "the subagent's chat ran on the worker page");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_error_usage_limit_before_any_frame_is_not_retried() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![d.status_error(8, "RESOURCE_EXHAUSTED")]), answer(CONV, "Hello.")]);
    sim.set_usage(sim::usage(100, Some(store::now() + 60 * 60 * 1000)));
    let chat = scene.send(None, "Say hello", Permission::Auto).await;
    let held = interaction::holding();
    interaction::clear_hold(&scene.app);

    assert_eq!(sim.sends().len(), 1, "a usage limit is never retried on the same account");
    assert!(held, "queued messages wait for the reset");
    // The request went up and no conversation came back, so the receipt cannot tell whether
    // Gemini kept it: the reply reads as uncertain, not as the limit (noted in the task 6 PR).
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(receipt::UNCERTAIN));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_stream_saves_the_partial_reply_with_an_error() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![
        d.chunk(&[frame().model(sim::MODEL).text("Half an")]),
        Ev::Fail("the page dropped the stream".into()),
    ])]);
    let chat = scene.send(None, "Say hello", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 1, "a dropped stream is never sent again by itself");
    let reply = chat.messages.last().unwrap();
    assert!(reply.error.is_some());
    assert_eq!(chat.url.as_deref(), Some(format!("/app/{CONV}").as_str()), "the reply's chat is kept to check");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_request_saves_an_error_without_a_retry() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::Refuse(json!({ "ok": false, "stage": "uplink", "ofs0Status": 400 })), answer(CONV, "Hello.")]);
    let chat = scene.send(None, "Say hello", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 1);
    assert!(chat.messages.last().unwrap().error.is_some());
    assert_eq!(chat.url, None, "nothing reached Gemini");
}

fn delivery(chat: &store::Chat) -> receipt::Delivery {
    chat.messages.last().unwrap().receipt.as_ref().unwrap().delivery
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_follow_up_is_not_counted_as_delivered() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hi."), Reply::Refuse(json!({ "ok": false, "stage": "uplink", "ofs0Status": 400 }))]);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    assert_eq!(delivery(&first), receipt::Delivery::Delivered);
    let chat = scene.send(Some(&first.id), "And then?", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 2);
    // The chat's earlier conversation is no evidence for this attempt (repo review 2026-12-12).
    assert_eq!(delivery(&chat), receipt::Delivery::NotSent);
    assert_eq!(chat.url.as_deref(), Some(format!("/app/{CONV}").as_str()), "the old conversation stays the chat's");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_dropped_before_any_frame_is_uncertain_not_delivered() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hi."), Reply::Stream(vec![Ev::Fail("the page dropped the stream".into())])]);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "And then?", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 2);
    assert_eq!(delivery(&chat), receipt::Delivery::Uncertain, "the request went up and nothing came back");
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(receipt::UNCERTAIN));
}

// ---- Live checks as scenarios (handoff task 11, docs/testing.md) ----

/// Wait until `ok`, failing with `what` after ten seconds.
async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// No turn holds a page any more (a turn the queue started runs in the background).
fn idle() -> bool {
    RUN.lock().unwrap().iter().all(Option::is_none)
}

/// The queue runner `chat::init` starts, for one scenario, with the engine reading as connected.
struct QueueRunner(tokio::task::JoinHandle<()>);

impl QueueRunner {
    fn start(scene: &Scene) -> QueueRunner {
        crate::connect::status(&scene.app, "connected");
        QueueRunner(tokio::spawn(interaction::run_queue(scene.app.clone())))
    }
}

impl Drop for QueueRunner {
    fn drop(&mut self) {
        self.0.abort();
        interaction::TEST_RESET_MARGIN.store(interaction::RESET_MARGIN_MS, Ordering::Relaxed);
    }
}

fn queued(chat: &str) -> (Vec<String>, Vec<String>) {
    store::chat(chat).unwrap().input.queued_texts()
}

fn paused(chat: &str) -> Option<String> {
    store::chat(chat).unwrap().input.paused().map(str::to_owned)
}

/// One tool call as Gemini makes it: announced on the entry's connector, called, then reported.
/// Each call needs its own announcement, or binding cannot tie it to this turn.
fn tool_call(d: &mut Downlink, base: &Frame, entry: usize, title: &str, tool: &str, args: Value) -> Vec<Ev> {
    vec![
        d.chunk(&[base.clone().tool(entry, title, 1)]),
        Ev::Call { entry, tool: tool.into(), args },
        d.chunk(&[base.clone().tool(entry, title, 4)]),
    ]
}

/// The text of a refused call's MCP result.
fn refusal(result: &Value) -> String {
    assert_eq!(result["result"]["isError"], true, "the call was refused: {result}");
    result["result"]["structuredContent"]["error"].as_str().unwrap_or_default().to_owned()
}

/// A reply in `conversation` that waits at gate `gate` before its first frame, then ends with `text`.
fn gated(conversation: &str, reply: &str, gate: &'static str, text: &str) -> Reply {
    let mut d = Downlink::new();
    Reply::Stream(vec![
        d.chunk(&[Frame::of(conversation, reply).model(sim::MODEL).text("Working")]),
        Ev::Gate(gate),
        d.chunk(&[Frame::of(conversation, reply).text(text).token("t1").done()]),
    ])
}

/// Live check "Try again": the UI sends the same text again as a follow-up. In a chat that has
/// a finished reply it stays in that Gemini chat and costs exactly one more request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn try_again_after_a_dropped_reply_asks_once_more_in_the_same_chat() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        answer(CONV, "Hi."),
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("Failed to fetch".into())]),
        answer(CONV, "Hello there."),
    ]);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    let dropped = scene.send(Some(&first.id), "Say hello", Permission::Auto).await;
    assert!(dropped.messages.last().unwrap().error.is_some());
    let chat = scene.send(Some(&first.id), "Say hello", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 3, "Try again is one request, never a burst");
    assert_eq!(sends[2].conversation.as_deref(), Some(format!("c_{CONV}").as_str()), "it stays in the reply's chat");
    assert!(sends[2].prompt.contains("Say hello"));
    assert!(sim.deleted().is_empty(), "an ongoing chat is never deleted");
    assert_eq!(chat.messages.len(), 6, "both attempts stay in the history");
    assert_eq!(reply_text(&chat), "Hello there.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

/// Try again after the chat's first reply dropped: no continuation token was saved, so the
/// message goes to a new Gemini chat with a handoff (`handoff::prepare_legacy_hollow`). Pinned
/// as it is today; the task 11 PR notes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn try_again_after_a_dropped_first_reply_hands_off_to_a_new_chat() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("Failed to fetch".into())]),
        answer("5c0ffee1", "Hello there."),
    ]);
    let first = scene.send(None, "Say hello", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "Say hello", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "one more request");
    assert_eq!(sends[1].conversation, None);
    let user = &chat.messages[chat.messages.len() - 2];
    assert_eq!(user.handoff.as_ref().map(|h| h.reason), Some(handoff::Reason::Auto));
    assert_eq!(chat.url.as_deref(), Some("/app/5c0ffee1"));
    assert_eq!(reply_text(&chat), "Hello there.");
}

/// The delivery card's Send again on an uncertain follow-up resends that exact message once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_again_on_an_uncertain_follow_up_resends_it_once() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![
        answer(CONV, "Hi."),
        Reply::Stream(vec![Ev::Fail("the page dropped the stream".into())]),
        answer(CONV, "Then this."),
    ]);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    let uncertain = scene.send(Some(&first.id), "And then?", Permission::Auto).await;
    assert_eq!(delivery(&uncertain), receipt::Delivery::Uncertain);
    let reply = uncertain.messages.last().unwrap().id.clone();
    let mut turn = scene.turn(Some(&first.id), "And then?", Permission::Auto);
    turn.resend = Some(reply.clone());
    let started = start_turn(&scene.app, turn, Pick::User).unwrap();
    let id = started.chat.clone();
    drive(scene.app.clone(), started, None).await;
    let chat = store::chat(&id).unwrap();

    let sends = sim.sends();
    assert_eq!(sends.len(), 3, "one resend");
    assert!(sends[2].prompt.contains("And then?"), "{}", sends[2].prompt);
    let last = chat.messages.last().unwrap();
    assert_eq!(last.receipt.as_ref().unwrap().resend_of.as_deref(), Some(reply.as_str()));
    assert_eq!(delivery(&chat), receipt::Delivery::Delivered);
    assert_eq!(reply_text(&chat), "Then this.");
}

/// Live check: steering a running turn. The message goes up with the next tool result, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steering_reaches_gemini_with_the_next_tool_result() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![
        d.chunk(&[frame().model(sim::MODEL).text("Reading.")]),
        Ev::Gate("steer"),
        d.chunk(&[frame().text("Reading.").tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
        d.chunk(&[frame().text("Reading.").tool(0, &title, 4)]),
        d.chunk(&[frame().text("Reading.It has one line.").token("t1").done()]),
    ])]);
    let started = scene.start(None, "Read notes.txt", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("steer")).await;
    interaction::steer_message(turn_id, "Also count the lines").unwrap();
    assert_eq!(queued(&id).1, ["Also count the lines"], "waiting for the next tool result");
    sim.open("steer");
    turn.await.unwrap();
    let chat = store::chat(&id).unwrap();

    assert_eq!(sim.sends().len(), 1, "steering adds no request");
    let result = sim.calls()[0].1.to_string();
    assert!(result.contains("userSteering") && result.contains("Also count the lines"), "{result}");
    let tools = &chat.messages.last().unwrap().tools;
    assert_eq!(tools[0]["steered"][0]["text"], "Also count the lines", "the trace shows where it went");
    assert_eq!(queued(&id), (vec![], vec![]), "delivered once, not queued again");
}

/// Steering that found no tool call before the reply ended waits as the next message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steering_with_no_tool_call_left_becomes_the_next_message() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![gated(CONV, REPLY, "steer", "Done.")]);
    let started = scene.start(None, "Say done", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("steer")).await;
    interaction::steer_message(turn_id, "Then say more").unwrap();
    sim.open("steer");
    turn.await.unwrap();

    assert_eq!(sim.sends().len(), 1);
    assert_eq!(queued(&id), (vec!["Then say more".to_string()], vec![]), "it goes as the next message");
    assert_eq!(paused(&id), None, "a finished turn does not pause it");
}

/// Live check: `update_plan` shows the checklist; a malformed plan is marked failed in the trace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_plan_records_the_checklist_and_marks_a_bad_plan() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let good = json!({ "plan": [{ "step": "Read notes.txt", "status": "completed" }, { "step": "Answer", "status": "in_progress" }] });
    let bad = json!({ "plan": [{ "step": "Read notes.txt", "status": "someday" }] });
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, "update_plan", good));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "update_plan", bad));
    events.push(d.chunk(&[frame().text("Planned.").token("t1").done()]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    let chat = scene.send(None, "Plan it", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 1);
    let calls = sim.calls();
    assert!(calls[0].1.to_string().contains("\\\"completed\\\":1"), "{}", calls[0].1);
    assert!(refusal(&calls[1].1).contains("status"), "the plan's own check refuses it: {}", calls[1].1);
    let tools = &chat.messages.last().unwrap().tools;
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["ok"], true);
    assert_eq!(tools[0]["args"]["plan"][1]["status"], "in_progress", "the card reads the saved plan");
    assert_eq!(tools[1]["ok"], false, "a bad plan never reaches the checklist");
}

/// The card Gemini shows before `exit_plan_mode`, for this turn's reply.
fn plan_card(scene: &Scene, started: &Started, steps: &[&str]) -> (String, Card) {
    let key = format!("{}-1", started.msg);
    let plan = serde_json::to_string(steps).unwrap();
    (key.clone(), card(&entry_title(scene, 0), "exit plan mode", &format!("* key: {key}\n* plan: {plan}")))
}

const PLAN: [&str; 2] = ["Write plan.txt", "Report back"];

/// The second reply of a plan turn: Gemini claims its card, then tries a write.
fn after_plan(scene: &Scene, key: &str) -> Reply {
    let title = entry_title(scene, 0);
    let (mut d, base) = (Downlink::new(), Frame::of(CONV, REPLY2));
    let mut events = tool_call(&mut d, &base, 0, &title, "exit_plan_mode", json!({ "key": key, "plan": PLAN }));
    events.extend(tool_call(&mut d, &base, 0, &title, "write_file", json!({ "path": "plan.txt", "content": "planned" })));
    events.push(d.chunk(&[base.text("Next step.").token("t2").done()]));
    Reply::Stream(events)
}

/// Live check: the plan card's Approve. The card is answered once, the plan call returns the
/// approval and the turn goes on in the chosen mode, so the write that follows runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approving_the_plan_card_switches_mode_and_lets_the_turn_write() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Plan and write plan.txt", Permission::Plan);
    let (key, plan) = plan_card(&scene, &started, &PLAN);
    sim.push(Reply::Stream(vec![Downlink::new().chunk(&[frame().model(sim::MODEL).card(plan).token("t1").done()])]));
    sim.push(after_plan(&scene, &key));
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the plan card opened", || interaction::has_open_request(&id)).await;
    assert_eq!(sim.sends().len(), 1, "no card answer before the user decides");
    interaction::decide_open_plan(&id, Some(Permission::Auto), None).unwrap();
    turn.await.unwrap();

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "the prompt and one card answer");
    assert_eq!(sends[1].prompt, "Allow once");
    let calls = sim.calls();
    assert!(calls[0].1.to_string().contains("approved"), "{}", calls[0].1);
    assert_ne!(calls[1].1["result"]["isError"], true, "{}", calls[1].1);
    assert_eq!(std::fs::read_to_string(scene.root.join("plan.txt")).unwrap(), "planned");
    assert!(!interaction::has_open_request(&id));
}

/// Live check: the plan card's Keep planning. The turn stays in Plan mode and the write is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keep_planning_returns_the_feedback_and_refuses_the_write() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Plan and write plan.txt", Permission::Plan);
    let (key, plan) = plan_card(&scene, &started, &PLAN);
    sim.push(Reply::Stream(vec![Downlink::new().chunk(&[frame().model(sim::MODEL).card(plan).token("t1").done()])]));
    sim.push(after_plan(&scene, &key));
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the plan card opened", || interaction::has_open_request(&id)).await;
    interaction::decide_open_plan(&id, None, Some("Name the file draft.txt".into())).unwrap();
    turn.await.unwrap();

    assert_eq!(sim.sends().len(), 2);
    let calls = sim.calls();
    let result = calls[0].1.to_string();
    assert!(result.contains("keep_planning") && result.contains("draft.txt"), "{result}");
    assert!(refusal(&calls[1].1).contains("Plan"), "Plan mode still refuses writes: {}", calls[1].1);
    assert!(!scene.root.join("plan.txt").exists());
}

/// Live check: `step_for_you`. The turn waits for Done, then the call returns it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_for_you_waits_for_done_and_returns_it() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Install the packages", Permission::Auto);
    let key = format!("{}-1", started.msg);
    let step = r#"``{"command":"npm install","workdir":".","expected_files":[]}``"#;
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    sim.push(Reply::Stream(vec![d1.chunk(&[frame()
        .model(sim::MODEL)
        .card(card(&title, "step for you", &format!("* key: {key}\n* step: {step}")))
        .token("t1")
        .done()])]));
    sim.push(Reply::Stream(vec![
        d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "step_for_you".into(), args: json!({ "key": key, "step": step }) },
        d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 4)]),
        d2.chunk(&[Frame::of(CONV, REPLY2).text("Thanks, installed.").token("t2").done()]),
    ]));
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the step card opened", || interaction::has_open_request(&id)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sim.sends().len(), 1, "the turn waits for the user");
    interaction::decide_open_step(&id, true).unwrap();
    let chat = store::chat(&turn.await.unwrap()).unwrap();

    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].prompt, "Allow once");
    assert!(sim.calls()[0].1.to_string().contains("done"), "{}", sim.calls()[0].1);
    assert_eq!(reply_text(&chat), "Thanks, installed.");
}

const LIMIT_TEXT: &str = "You've reached your usage limit. Limit resets at 5 PM.";

/// A first turn that hits the usage limit with a message queued behind it.
async fn limit_with_a_queued_message(scene: &Scene, sim: &Sim, reset: u64) -> String {
    sim.set_usage(sim::usage(100, Some(reset)));
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("queue")).await;
    interaction::queue_message(turn_id, "And then?").unwrap();
    sim.open("queue");
    turn.await.unwrap();
    id
}

/// Live check: usage limit with messages queued. The queue holds, and about a minute after
/// Gemini's reset (shortened here) the message goes, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_held_at_the_usage_limit_goes_after_the_reset() {
    let scene = Scene::new().await;
    interaction::TEST_RESET_MARGIN.store(300, Ordering::Relaxed);
    let runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![gated(CONV, REPLY, "queue", LIMIT_TEXT), answer(CONV, "Then this.")]);
    let reset = store::now() + 1_500;
    let id = limit_with_a_queued_message(&scene, &sim, reset).await;
    assert!(interaction::holding());
    assert_eq!(interaction::held_until(), Some(reset));
    assert_eq!(paused(&id), None, "a hold is not a pause");
    sim.set_usage(sim::usage(20, None));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(sim.sends().len(), 1, "nothing goes during the hold");
    until("the held message went", || sim.sends().len() == 2).await;
    let sent_at = store::now();
    until("its turn ended", || idle() && store::chat(&id).unwrap().messages.len() == 4).await;
    drop(runner);
    let chat = store::chat(&id).unwrap();

    assert!(sent_at >= reset + 300, "not before the reset and its margin");
    let sends = sim.sends();
    assert!(sends[1].prompt.contains("And then?"), "{}", sends[1].prompt);
    // The limit reply saved no continuation token, so the held message opens a new Gemini chat
    // with a handoff, as after any failed first reply (noted in the task 11 PR).
    assert_eq!(sends[1].conversation, None);
    assert!(chat.messages[2].handoff.is_some());
    assert!(!interaction::holding());
    assert_eq!(queued(&id), (vec![], vec![]));
    assert_eq!(reply_text(&chat), "Then this.");
}

/// Live check: a restart during the hold. The hold lives in memory only, so after the restart
/// the queue is paused and nothing goes by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_during_the_hold_pauses_the_queue() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![gated(CONV, REPLY, "queue", LIMIT_TEXT), answer(CONV, "Then this.")]);
    let id = limit_with_a_queued_message(&scene, &sim, store::now() + 60 * 60 * 1000).await;
    assert!(interaction::holding());
    // The restart: memory is gone and the store loads again from disk.
    interaction::clear_hold(&scene.app);
    store::load(scene._dir.path().join("chats.json")).unwrap();
    let runner = QueueRunner::start(&scene);
    interaction::wake_queue();
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(runner);

    assert_eq!(sim.sends().len(), 1, "a restart never sends a held message by itself");
    assert_eq!(queued(&id).0, ["And then?"]);
    assert!(paused(&id).is_some_and(|p| p.contains("restarted")), "{:?}", paused(&id));
}

/// A reply that read a file and then waits at gate `quit`: its steps are on disk, so a quit
/// there leaves a reply that was sent and cut off. (A reply cut off before its first tool call
/// is still pending on disk and gets the delivery card instead, store.rs › cut_off_reply.)
fn cut_off(scene: &Scene, text: &str) -> Reply {
    let title = entry_title(scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL).text("Reading.")])];
    events.extend(tool_call(&mut d, &frame().text("Reading."), 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.push(Ev::Gate("quit"));
    events.push(d.chunk(&[frame().text(text).token("t1").done()]));
    Reply::Stream(events)
}

/// Quit mid-reply: the chats file as it was on disk while Gemini was still answering.
async fn quit_mid_reply(scene: &Scene, sim: &Sim) -> (String, std::path::PathBuf) {
    let started = scene.start(None, "Write a long answer", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("quit")).await;
    let saved = scene._dir.path().join("quit.json");
    std::fs::copy(scene._dir.path().join("chats.json"), &saved).unwrap();
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    (id, saved)
}

fn listed_interrupted() -> Vec<String> {
    store::chat_list().iter().filter(|c| c["interrupted"] == true).map(|c| c["id"].as_str().unwrap().to_owned()).collect()
}

/// Live check: the interrupted-chats card after a quit mid-reply, and its Resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quit_mid_reply_is_listed_and_resume_continues_in_its_chat() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![cut_off(&scene, "Never seen."), answer("5c0ffee1", "Picking up where I stopped.")]);
    let (id, saved) = quit_mid_reply(&scene, &sim).await;
    store::load(saved).unwrap();
    assert_eq!(listed_interrupted(), std::slice::from_ref(&id), "the start-up card lists the cut-off chat");
    let chat = scene.send(Some(&id), "Continue where you stopped.", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "Resume is one request");
    // The quit came before the chat's address was saved (it is saved when a reply ends), so
    // Resume opens a new Gemini chat. It carries the history: before task 11 it carried nothing.
    assert_eq!(sends[1].conversation, None);
    assert!(sends[1].prompt.contains("Continue where you stopped."));
    assert!(sends[1].prompt.contains("Write a long answer"), "the new chat learns what was asked");
    assert_eq!(chat.messages[2].handoff.as_ref().map(|h| h.reason), Some(handoff::Reason::Auto));
    assert!(listed_interrupted().is_empty());
    assert_eq!(reply_text(&chat), "Picking up where I stopped.");
}

/// Live check: Keep paused on the interrupted-chats card survives a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keep_paused_on_a_quit_mid_reply_survives_a_restart() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![cut_off(&scene, "Never seen.")]);
    let (id, saved) = quit_mid_reply(&scene, &sim).await;
    store::load(saved.clone()).unwrap();
    assert_eq!(listed_interrupted(), std::slice::from_ref(&id));
    store::organize_chat(&id, |c| c.keep_paused()).unwrap();
    store::load(saved).unwrap();

    assert!(listed_interrupted().is_empty(), "not listed again after the restart");
    assert_eq!(sim.sends().len(), 1, "Keep paused sends nothing");
}

/// Live check: the context handoff at the threshold. The next message opens a new Gemini chat
/// with the handoff, `recall` still reads the earlier part, and the ring counts from the handoff.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_past_the_threshold_hands_off_to_a_new_conversation() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        answer(CONV, "Noted: marmalade."),
        answer("5c0ffee1", "Still here."),
        Reply::Stream(vec![
            d.chunk(&[Frame::of("5c0ffee1", REPLY2).model(sim::MODEL).tool(0, &title, 1)]),
            Ev::Call { entry: 0, tool: "recall".into(), args: json!({ "query": "marmalade" }) },
            d.chunk(&[Frame::of("5c0ffee1", REPLY2).tool(0, &title, 4)]),
            d.chunk(&[Frame::of("5c0ffee1", REPLY2).text("The word was marmalade.").token("t3").done()]),
        ]),
    ]);
    let first = scene.send(None, "Remember the word marmalade", Permission::Auto).await;
    store::update_chat_atomic(&first.id, |c| {
        c.messages.last_mut().unwrap().tokens = Some(450_000);
        Ok(())
    })
    .unwrap();
    let before = crate::tokens::chat(store::context_share(&first.id).unwrap().0, false);
    assert!(before["tokens"].as_u64().unwrap() > 400_000);
    let second = scene.send(Some(&first.id), "Carry on", Permission::Auto).await;
    let third = scene.send(Some(&first.id), "Which word was it?", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 3, "a handoff adds no request of its own");
    assert_eq!(sends[1].conversation, None, "the handoff opens a new Gemini chat");
    assert!(sends[1].prompt.contains("Carry on"));
    assert!(sends[1].prompt.contains("marmalade"), "the handoff carries the earlier goal");
    let handoff = second.messages[second.messages.len() - 2].handoff.clone().expect("the message records its handoff");
    assert_eq!(handoff.reason, handoff::Reason::Auto);
    assert_eq!(handoff.previous.as_deref(), Some(format!("/app/{CONV}").as_str()));
    assert_eq!(second.url.as_deref(), Some("/app/5c0ffee1"));
    assert_eq!(sends[2].conversation.as_deref(), Some("c_5c0ffee1"), "later messages stay in the new chat");
    assert!(sim.calls()[0].1.to_string().contains("marmalade"), "recall reads before the handoff: {}", sim.calls()[0].1);
    assert_eq!(reply_text(&third), "The word was marmalade.");
    let ring = crate::tokens::chat(store::context_share(&first.id).unwrap().0, false);
    assert!(ring["tokens"].as_u64().unwrap() < 100_000, "the ring counts from the handoff: {ring}");
    assert_eq!(ring["window"], before["window"]);
}

/// Live check: an account switch while messages wait. The queued message never goes on the
/// other account; switching back and resuming sends it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_queued_on_another_account_waits_for_a_switch_back() {
    let scene = Scene::new().await;
    let runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![gated(CONV, REPLY, "queue", "Hello."), answer(CONV, "Then this.")]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("queue")).await;
    interaction::queue_message(turn_id, "And then?").unwrap();
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let original = std::mem::replace(&mut state.lock().unwrap().saved.account.id, "other-account".into());
    sim.open("queue");
    turn.await.unwrap();
    until("the queue paused", || paused(&id).is_some()).await;
    let reason = paused(&id).unwrap();
    assert_eq!(sim.sends().len(), 1, "nothing goes on the other account");
    state.lock().unwrap().saved.account.id = original;
    store::resume_queue(None).unwrap();
    interaction::wake_queue();
    until("the message went after the switch back", || sim.sends().len() == 2).await;
    until("its turn ended", || idle() && store::chat(&id).unwrap().messages.len() == 4).await;
    drop(runner);

    assert!(reason.contains("Switch back to the Google account"), "{reason}");
    assert!(sim.sends()[1].prompt.contains("And then?"));
    assert_eq!(sim.sends().len(), 2, "sent once");
}

/// Live check: network loss mid-stream with a message queued. The partial reply is kept with an
/// error, the queue pauses, and nothing is sent twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_loss_mid_stream_pauses_the_queue_without_a_resend() {
    let scene = Scene::new().await;
    let runner = QueueRunner::start(&scene);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Gate("drop"), Ev::Fail("Failed to fetch".into())]),
        answer(CONV, "Then this."),
    ]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("drop")).await;
    interaction::queue_message(turn_id, "And then?").unwrap();
    sim.open("drop");
    turn.await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(runner);
    let chat = store::chat(&id).unwrap();

    assert_eq!(sim.sends().len(), 1, "no resend and no queued send");
    assert!(chat.messages.last().unwrap().error.is_some());
    assert_eq!(reply_text(&chat), "Half an");
    assert_eq!(queued(&id).0, ["And then?"]);
    assert!(paused(&id).is_some(), "the queue waits for the user");
}

/// Live check: the hollow host crashes mid-stream. Recovery interrupts the page's turn, the reply
/// says so, and the queued message waits: nothing is sent twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hollow_host_crash_mid_stream_interrupts_once() {
    let scene = Scene::new().await;
    let runner = QueueRunner::start(&scene);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![
            d.chunk(&[frame().model(sim::MODEL).text("Half an")]),
            Ev::Gate("crash"),
            Ev::Fail("Gemini's hollow host crashed and was reset; retry when ready.".into()),
        ]),
        answer(CONV, "Then this."),
    ]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("crash")).await;
    interaction::queue_message(turn_id, "And then?").unwrap();
    // What gemini/recovery.rs does when the page's process fails.
    interrupt_page(Page::MAIN);
    sim.open("crash");
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("the crash ends the turn").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(runner);
    let chat = store::chat(&id).unwrap();

    assert_eq!(sim.sends().len(), 1, "no resend after a crash");
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(gemini::PAGE_FAILED));
    assert_eq!(queued(&id).0, ["And then?"]);
    assert_eq!(paused(&id).as_deref(), Some(gemini::PAGE_FAILED));
}

/// Live check: "Review my changes" is a Plan-mode turn over the diff: reads run, edits are refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_turn_reads_but_cannot_edit() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "edit_file",
        json!({ "path": "notes.txt", "old_string": "first line", "new_string": "fixed line" })));
    events.push(d.chunk(&[frame().text("One finding: notes.txt has one line.").token("t1").done()]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    let prompt = "Review my uncommitted changes.\n\n```diff\n+first line\n```";
    let chat = scene.send(None, prompt, Permission::Plan).await;

    assert_eq!(sim.sends().len(), 1);
    let calls = sim.calls();
    assert!(calls[0].1.to_string().contains("first line"), "{}", calls[0].1);
    assert!(refusal(&calls[1].1).contains("Plan"), "a review never edits: {}", calls[1].1);
    assert_eq!(std::fs::read_to_string(scene.root.join("notes.txt")).unwrap(), "first line\n");
    assert_eq!(reply_text(&chat), "One finding: notes.txt has one line.");
}

/// Live check: an image attachment goes through the upload step and rides on the request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_attachment_is_uploaded_and_sent_with_the_message() {
    let scene = Scene::new().await;
    // Inside target/ (not TEMP), so it goes with the build.
    attach::init(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-sim-attachments"));
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\x0f\0\0\x01\x01\0\x05\x18\xd8N\0\0\0\0IEND\xaeB`\x82";
    std::fs::write(scene.root.join("shot.png"), PNG).unwrap();
    let root = scene.root.canonicalize().unwrap();
    let image = attach::media(&root, root.join("shot.png")).unwrap();
    let sim = Sim::install(vec![answer(CONV, "A single pixel.")]);
    let mut turn = scene.turn(None, "What is in this picture?", Permission::Auto);
    turn.media = vec![image];
    let started = start_turn(&scene.app, turn, Pick::User).unwrap();
    let id = started.chat.clone();
    drive(scene.app.clone(), started, None).await;
    let chat = store::chat(&id).unwrap();

    let uploads = sim.uploads();
    assert_eq!(uploads.len(), 1, "one upload step");
    assert_eq!((uploads[0].filename.as_str(), uploads[0].mime.as_str()), ("shot.png", "image/png"));
    assert_eq!(uploads[0].bytes, PNG, "the file's own bytes");
    let sends = sim.sends();
    assert_eq!(sends.len(), 1, "the upload is not a Gemini request");
    assert_eq!(sends[0].attachments, [uploads[0].file_ref.clone()], "the request carries the upload");
    assert_eq!(chat.messages[0].files.len(), 1, "the message records its file");
    assert_eq!(reply_text(&chat), "A single pixel.");
}

// ---- R12 release smoke as scenarios (handoff task 12, docs/release.md § 5) ----

/// The ids of the approvals waiting on the main page.
fn asks() -> Vec<u64> {
    let main = RUN.lock().unwrap()[0].as_ref().map_or(vec![], |r| r.asks.iter().map(|a| a.id).collect::<Vec<_>>());
    let hollow = HOLLOW_RUNS.lock().unwrap().values().flat_map(|r| r.asks.iter().map(|a| a.id)).collect::<Vec<_>>();
    main.into_iter().chain(hollow).collect()
}

/// A reply that asks for one call and then answers `text` (the call waits for its approval).
fn asks_for(scene: &Scene, tool: &str, args: Value, text: &str) -> Reply {
    let title = entry_title(scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, tool, args));
    events.push(d.chunk(&[frame().text(text).token("t1").done()]));
    Reply::Stream(events)
}

/// R12 "Late call": Stop while Gemini is still preparing a call, then a new turn in the same
/// chat. The stopped turn's call arrives during the new turn and is refused without an approval.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_call_from_a_stopped_turn_is_refused_in_the_next_turn() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let late = json!({ "path": "late.txt", "content": "from the stopped turn" });
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame().model(sim::MODEL).text("Writing.").tool(0, &title, 1)]), Ev::Hang]),
        Reply::Stream(vec![
            d2.chunk(&[Frame::of(CONV, REPLY2).model(sim::MODEL)]),
            Ev::Call { entry: 0, tool: "write_file".into(), args: late },
            d2.chunk(&[Frame::of(CONV, REPLY2).text("Nothing was written.").token("t2").done()]),
        ]),
    ]);
    let started = scene.start(None, "Write late.txt", Permission::Ask);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the call was announced", || sim.steps().iter().filter(|s| *s == "drain_stream").count() > 2).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    let chat = scene.send(Some(&id), "What happened?", Permission::Ask).await;

    let calls = sim.calls();
    assert_eq!(calls.len(), 1);
    assert!(refusal(&calls[0].1).contains("may still arrive"), "{}", calls[0].1);
    assert!(asks().is_empty(), "the late call never asked");
    assert!(!scene.root.join("late.txt").exists(), "the stopped turn's call never ran");
    assert_eq!(chat.messages[1].error.as_deref(), Some(STOPPED));
    assert_eq!(reply_text(&chat), "Nothing was written.");
    crate::binding::forget_owed();
}

/// R12 "Denied approval": the file stays and Gemini is told the user said no.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_denied_approval_leaves_the_file_and_tells_gemini() {
    let scene = Scene::new().await;
    std::fs::write(scene.root.join("throwaway.txt"), "keep me\n").unwrap();
    let sim = Sim::install(vec![asks_for(&scene, "write_file",
        json!({ "path": "throwaway.txt", "content": "" }), "You said no, so it stays.")]);
    let started = scene.start(None, "Empty the file throwaway.txt", Permission::Ask);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the approval card is up", || !asks().is_empty()).await;
    approve(asks()[0], false, None);
    turn.await.unwrap();
    let chat = store::chat(&id).unwrap();

    assert_eq!(refusal(&sim.calls()[0].1), denial_message(None));
    assert_eq!(std::fs::read_to_string(scene.root.join("throwaway.txt")).unwrap(), "keep me\n");
    let trace = Value::from(chat.messages.last().unwrap().tools.clone()).to_string();
    assert!(trace.contains("denied"), "the chat shows the denial: {trace}");
    assert_eq!(reply_text(&chat), "You said no, so it stays.");
    assert!(asks().is_empty());
}

/// R12 "Cancelled approval": Stop while the card waits closes it; the file stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_while_an_approval_waits_closes_it_and_runs_nothing() {
    let scene = Scene::new().await;
    std::fs::write(scene.root.join("throwaway.txt"), "keep me\n").unwrap();
    let sim = Sim::install(vec![asks_for(&scene, "write_file",
        json!({ "path": "throwaway.txt", "content": "" }), "Never seen.")]);
    let started = scene.start(None, "Empty the file throwaway.txt", Permission::Ask);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the approval card is up", || !asks().is_empty()).await;
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    let chat = store::chat(&id).unwrap();

    assert!(asks().is_empty(), "the card closed");
    // Stop closes the stream, so Gemini's side of the call may end before its answer comes.
    assert!(sim.calls().iter().all(|(_, result)| refusal(result) == STOPPED), "{:?}", sim.calls());
    assert_eq!(std::fs::read_to_string(scene.root.join("throwaway.txt")).unwrap(), "keep me\n");
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(STOPPED), "the turn shows as stopped");
    assert_eq!(sim.sends().len(), 1);
}

/// R12 "Restart with a queued turn": quit while a turn runs with a second message queued. After
/// the restart the message is still there, the queue is paused, and it goes once after Resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_queued_before_a_restart_waits_for_resume() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![cut_off(&scene, "Never seen."), answer("5c0ffee1", "Here is the second answer.")]);
    let started = scene.start(None, "Write a long answer", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("quit")).await;
    interaction::queue_message(turn_id, "And a second thing").unwrap();
    let saved = scene._dir.path().join("quit.json");
    std::fs::copy(scene._dir.path().join("chats.json"), &saved).unwrap();
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    // The restart: memory is gone and the store loads the file as it was at the quit.
    interaction::clear_hold(&scene.app);
    store::load(saved).unwrap();
    let runner = QueueRunner::start(&scene);
    interaction::wake_queue();
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert_eq!(sim.sends().len(), 1, "nothing goes by itself after a restart");
    assert_eq!(queued(&id).0, ["And a second thing"], "the queued message is still there");
    assert!(paused(&id).is_some_and(|p| p.contains("restarted")), "{:?}", paused(&id));
    store::resume_queue(None).unwrap();
    interaction::wake_queue();
    until("the queued message went", || sim.sends().len() == 2).await;
    until("its turn ended", idle).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(runner);

    assert_eq!(sim.sends().len(), 2, "sent once");
    assert!(sim.sends()[1].prompt.contains("And a second thing"));
    assert_eq!(queued(&id), (vec![], vec![]));
    assert_eq!(reply_text(&store::chat(&id).unwrap()), "Here is the second answer.");
}

/// R12 "Undo with an outside save": Gemini edits a file, the user saves the same file in an
/// editor, then presses Undo. Undo refuses and the file keeps the user's text; only the
/// explicit force (the UI's "Undo anyway") puts the original back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_after_an_outside_save_refuses_and_keeps_the_users_text() {
    let scene = Scene::new().await;
    let _sim = Sim::install(vec![asks_for(&scene, "edit_file",
        json!({ "path": "notes.txt", "old_string": "first line", "new_string": "Gemini's line" }), "Edited.")]);
    let chat = scene.send(None, "Change the first line", Permission::Auto).await;
    let path = scene.root.join("notes.txt");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "Gemini's line\n");
    std::fs::write(&path, "the user's line\n").unwrap();
    let reply = chat.messages.last().unwrap().id.clone();

    let files = crate::tools::checkpoints::undo_edits(chat.id.clone(), reply.clone(), false).await.unwrap();
    assert_eq!(files.iter().map(|f| f.status).collect::<Vec<_>>(), ["conflict"], "Undo refuses");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "the user's line\n", "the file keeps the user's text");
    let files = crate::tools::checkpoints::undo_edits(chat.id.clone(), reply, true).await.unwrap();
    assert_eq!(files.iter().map(|f| f.status).collect::<Vec<_>>(), ["restored"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "first line\n");
}

/// A long command with a mark of its own, and whether any of its processes still runs.
/// Windows runs `ping` under PowerShell in a Job Object; elsewhere `sleep` runs in its own
/// process group with a second `sleep` as a child, so the whole tree must end.
#[cfg(windows)]
const LONG_COMMAND: &str = "ping -n 60 127.0.0.61";
#[cfg(not(windows))]
const LONG_COMMAND: &str = "sleep 61.123 & sleep 61.123; wait";

#[cfg(windows)]
fn long_command_running() -> bool {
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "@(Get-CimInstance Win32_Process -Filter \"Name='PING.EXE'\" | Where-Object { $_.CommandLine -like '*127.0.0.61*' }).Count"])
        .output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim() != "0"
}

#[cfg(not(windows))]
fn long_command_running() -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|p| {
        std::fs::read(p.path().join("cmdline")).is_ok_and(|c| c == b"sleep\061.123\0")
    })
}

/// R12 "Stop with a command running": Stop ends the command's whole process tree, and its
/// completion is reported once, in the next turn, and never again. On Windows this is the Job
/// Object check from the runbook (`Get-Process ping` shows nothing); Claude runs it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_with_a_command_running_ends_its_process_tree_and_reports_once() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, "exec_command", json!({ "cmd": LONG_COMMAND, "yield_ms": 1000 })));
    events.push(Ev::Hang);
    let sim = Sim::install(vec![
        Reply::Stream(events),
        Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(CONV, REPLY2).text("It was stopped.").token("t2").done()])]),
        Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(CONV, "5e1f0003").text("Nothing else.").token("t3").done()])]),
    ]);
    let started = scene.start(None, "Run the long command", Permission::FullAccess);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the command yielded while running", || !sim.calls().is_empty()).await;
    assert!(sim.calls()[0].1.to_string().contains("session_id"), "still running: {}", sim.calls()[0].1);
    assert!(long_command_running(), "the command started");
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    until("no process of the command is left", || !long_command_running()).await;
    // The command's record ends a moment after its processes (the output is drained first).
    until("the command's record ended", || !crate::shell::running_for(&id)).await;

    scene.send(Some(&id), "What happened?", Permission::FullAccess).await;
    scene.send(Some(&id), "Anything else?", Permission::FullAccess).await;
    let sends = sim.sends();
    assert_eq!(sends.len(), 3);
    assert_eq!(sends[1].prompt.matches("ended [command-").count(), 1, "reported once: {}", sends[1].prompt);
    assert!(!sends[2].prompt.contains("ended [command-"), "and never again: {}", sends[2].prompt);
    assert_eq!(store::chat(&id).unwrap().messages[1].error.as_deref(), Some(STOPPED));
}

// Usage study #9 (plan v1.0.1 task 23): what repeated reads and successive edits cost in whole
// Gemini requests. Tool calls inside one reply are not requests; only a card hop is.

/// One reply that makes `calls` (each a tool call frame pair), then says `done`.
fn calls_then(title: &str, calls: &[(&str, Value)], done: &str) -> Reply {
    let mut d = Downlink::new();
    let f = || Frame::of(CONV, REPLY2);
    let mut events = Vec::new();
    for (tool, args) in calls {
        events.push(d.chunk(&[f().model(sim::MODEL).tool(0, title, 1)]));
        events.push(Ev::Call { entry: 0, tool: (*tool).into(), args: args.clone() });
        events.push(d.chunk(&[f().tool(0, title, 4)]));
    }
    events.push(d.chunk(&[f().text(done).token("t2").done()]));
    Reply::Stream(events)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_9_three_ranged_reads_of_one_file_are_one_request_like_one_read() {
    for ranged in [true, false] {
        let scene = Scene::new().await;
        std::fs::write(scene.root.join("notes.txt"), "one\ntwo\nthree\n").unwrap();
        let title = entry_title(&scene, 0);
        let reads: Vec<(&str, Value)> = if ranged {
            (1..=3).map(|n| ("read_file", json!({ "path": "notes.txt", "start_line": n, "end_line": n }))).collect()
        } else {
            vec![("read_file", json!({ "path": "notes.txt" }))]
        };
        // Reads come without a card, so the reply streams straight from the prompt.
        let mut reply = calls_then(&title, &reads, "It lists three numbers.");
        if let Reply::Stream(events) = &mut reply {
            events.insert(0, Downlink::new().chunk(&[frame().model(sim::MODEL).text("Reading.")]));
        }
        let sim = Sim::install(vec![reply]);
        let chat = scene.send(None, "What is in notes.txt?", Permission::Auto).await;

        assert_eq!(sim.sends().len(), 1, "ranged: {ranged}: reads never add a request");
        assert_eq!(sim.calls().len(), reads.len(), "ranged: {ranged}");
        assert_eq!(chat.messages.last().unwrap().error, None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_9_successive_edits_cost_the_same_requests_as_one_ordered_edit() {
    let edits = [("first", "1st"), ("line", "row"), ("row", "line two")];
    for ordered in [false, true] {
        let scene = Scene::new().await;
        let title = entry_title(&scene, 0);
        let calls: Vec<(&str, Value)> = if ordered {
            let batch: Vec<_> = edits.iter().map(|(old, new)| json!({ "old_string": old, "new_string": new })).collect();
            vec![("edit_file", json!({ "path": "notes.txt", "edits": batch }))]
        } else {
            edits.iter().map(|(old, new)| ("edit_file", json!({ "path": "notes.txt", "old_string": old, "new_string": new }))).collect()
        };
        // A fresh link: the first write tool shows one card, answered Always allow.
        let sim = Sim::install(vec![
            Reply::Stream(vec![Downlink::new().chunk(&[frame()
                .model(sim::MODEL)
                .card(card(&title, "edit file", "* path: notes.txt\n* old_string: first\n* new_string: 1st"))
                .token("t1")
                .done()])]),
            calls_then(&title, &calls, "I edited notes.txt."),
        ]);
        let chat = scene.send(None, "Edit notes.txt", Permission::Auto).await;

        let sends = sim.sends();
        assert_eq!(sends.len(), 2, "ordered: {ordered}: the prompt and one card answer, however many edits");
        assert_eq!(sends[1].prompt, "Always allow");
        assert_eq!(sim.calls().len(), calls.len(), "ordered: {ordered}");
        assert_eq!(std::fs::read_to_string(scene.root.join("notes.txt")).unwrap(), "1st line two\n", "ordered: {ordered}");
        assert_eq!(chat.messages.last().unwrap().error, None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_9_each_distinct_write_tool_on_a_fresh_link_costs_one_card_request() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let card_reply = |tool: &str, details: &str, reply: &str| {
        Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(CONV, reply)
            .model(sim::MODEL)
            .card(card(&title, tool, details))
            .token("t1")
            .done()])])
    };
    let sim = Sim::install(vec![
        card_reply("write file", "* path: new.txt\n* content: hello", REPLY),
        card_reply("edit file", "* path: notes.txt\n* old_string: first\n* new_string: 1st", REPLY2),
        calls_then(&title, &[
            ("write_file", json!({ "path": "new.txt", "content": "hello" })),
            ("edit_file", json!({ "path": "notes.txt", "old_string": "first", "new_string": "1st" })),
        ], "Done."),
    ]);
    let chat = scene.send(None, "Write new.txt and edit notes.txt", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 3, "the prompt and one card answer per distinct write tool");
    assert!(sends[1..].iter().all(|s| s.prompt == "Always allow"));
    assert_eq!(chat.messages.last().unwrap().error, None);
}
