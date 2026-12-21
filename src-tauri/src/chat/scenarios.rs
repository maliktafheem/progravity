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
            mode: Some(sim::MODEL.into()), level: None, permission, worker: None, confirmed_media: None, resend: None,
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

#[tokio::test(start_paused = true)]
async fn a_slow_first_reply_gets_the_chat_budget_but_metadata_cannot_extend_it() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut slow = Downlink::new();
    let mut silent = Downlink::new();
    let mut stalled = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![
            slow.chunk(&[frame()]),
            Ev::Wait(Duration::from_secs(140)),
            slow.chunk(&[frame().tool(0, &title, 1)]),
            Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
            slow.chunk(&[frame().tool(0, &title, 4)]),
            slow.chunk(&[frame().text("Ready.").token("t1").done()]),
        ]),
        Reply::Stream(vec![
            silent.chunk(&[frame()]),
            Ev::Wait(Duration::from_secs(200)),
            silent.chunk(&[frame()]),
            Ev::Wait(Duration::from_secs(50)),
            silent.chunk(&[frame().text("Too late.").done()]),
        ]),
        Reply::Stream(vec![
            stalled.chunk(&[frame().text("Partial")]),
            Ev::Wait(Duration::from_secs(200)),
            stalled.chunk(&[frame(), frame().text("Partial")]),
            Ev::Wait(Duration::from_secs(50)),
            stalled.chunk(&[frame().text("Too late.").done()]),
        ]),
    ]);
    let chat = scene.send(None, "First", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Ready.");
    assert_eq!(sim.calls().len(), 1);
    assert!(sim.calls()[0].1.to_string().contains("first line"));
    let chat = scene.send(Some(&chat.id), "Second", Permission::Auto).await;
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some("Gemini sent no reply content within 240 s."));
    let partial = scene.send(None, "Third", Permission::Auto).await;
    assert!(partial.messages.last().unwrap().error.as_deref().unwrap().contains("incomplete"));
    assert_eq!(reply_text(&partial), "Partial");
    assert_eq!(sim.sends().len(), 3);
    assert_eq!(sim.open_streams(), 0);
}

#[tokio::test(start_paused = true)]
async fn completed_reply_does_not_wait_for_a_stalled_final_drain() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::Stream(vec![
        Downlink::new().chunk(&[frame().text("Done.").done()]),
        Ev::Wait(Duration::from_secs(30)),
        Ev::Fail("late".into()),
    ])]);
    let chat = scene.send(None, "First", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Done.");
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert_eq!(sim.open_streams(), 0);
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
    // The line before the call folds into the work trace; the answer stands alone.
    let segments = serde_json::to_value(&chat.messages.last().unwrap().segments).unwrap();
    assert_eq!(segments["work"][0]["blocks"][0]["c"][0]["s"], "Checking the file now.", "{segments}");
    assert_eq!(segments["work"][1], json!({ "tool": 0 }), "{segments}");
    assert_eq!(segments["answer"][0]["c"][0]["s"], "The file says first line.", "{segments}");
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

/// Gemini may send a call's card to another Progravity entry (live 2026-12-15, generate_video).
/// "Don't allow" made it give up, so the card is allowed once: the call then reaches that entry,
/// which refuses it without running it and names this chat's connector.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_for_another_entry_lets_that_entry_refuse_the_call() {
    let scene = Scene::new().await;
    let (own, other) = (entry_title(&scene, 0), entry_title(&scene, 1));
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame()
            .model(sim::MODEL)
            .card(card(&other, "write file", "* path: new.txt\n* content: hello"))
            .token("t1")
            .done()])]),
        Reply::Stream(vec![
            Ev::Call { entry: 1, tool: "write_file".into(), args: json!({ "path": "new.txt", "content": "hello" }) },
            d2.chunk(&[Frame::of(CONV, REPLY2).text("That was refused.").token("t2").done()]),
        ]),
    ]);
    let chat = scene.send(None, "Write new.txt", Permission::FullAccess).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].prompt, "Allow once", "never Always allow for another entry");
    let calls = sim.calls();
    assert_eq!(calls.len(), 1);
    let refusal = calls[0].1.to_string();
    assert!(refusal.contains("refused") && refusal.contains(&own), "{refusal}");
    assert!(!scene.root.join("new.txt").exists(), "nothing ran through the other entry");
    assert_eq!(reply_text(&chat), "That was refused.");
}

/// The same for a question (live 2026-12-15: Gemini sent an ask_user card to "Progravity 4", was
/// refused there, and asked again through this chat's connector). No question opens for the
/// other entry's card, and the refusal names this chat's connector.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_user_card_for_another_entry_tells_gemini_this_chats_connector() {
    // Without an announcement the call is refused as nobody's; announced in this chat's stream
    // (as live) it is tied to this turn, which opened no question for it.
    for announced in [false, true] {
        ask_user_card_for_another_entry(announced).await;
    }
}

async fn ask_user_card_for_another_entry(announced: bool) {
    let scene = Scene::new().await;
    let (own, other) = (entry_title(&scene, 0), entry_title(&scene, 1));
    let started = scene.start(None, "Ask me a colour", Permission::Auto);
    let key = format!("{}-1", started.msg);
    let questions = r#"[{"header":"Colour","question":"Which colour?","options":[{"label":"Red"},{"label":"Blue"}]}]"#;
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame()
            .model(sim::MODEL)
            .card(card(&other, "ask user", &format!("* key: {key}\n* questions: {questions}")))
            .token("t1")
            .done()])]),
        Reply::Stream(
            announced.then(|| d2.chunk(&[Frame::of(CONV, REPLY2).tool(1, &other, 1)])).into_iter()
                .chain([
                    Ev::Call { entry: 1, tool: "ask_user".into(), args: json!({ "key": key, "questions": questions }) },
                    d2.chunk(&[Frame::of(CONV, REPLY2).text("That was refused.").token("t2").done()]),
                ])
                .collect(),
        ),
    ]);
    let id = started.chat.clone();
    scene.spawn(started).await.unwrap();

    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].prompt, "Allow once", "never Always allow for another entry");
    let calls = sim.calls();
    assert_eq!(calls.len(), 1);
    let refusal = calls[0].1.to_string();
    assert!(refusal.contains(&own) && refusal.contains(&other), "announced {announced}: {refusal}");
    assert!(!interaction::has_open_request(&id), "no question was opened for the other entry's card");
}

/// Every wording Gemini uses for the tool opens the question: bold name, quoted name
/// (docs/gemini-ui.md) and title. Live 2026-12-15, one card was read as an ordinary tool, answered
/// at once, and the question never showed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_user_card_is_answered_allow_once_after_the_user_picks() {
    for label in ["ask user", "Let Gemini use \"ask user\" from Progravity", "Let Gemini use **Ask the user**?"] {
        ask_user_card_answered_after_the_pick(label).await;
    }
}

async fn ask_user_card_answered_after_the_pick(label: &str) {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Ask me a colour", Permission::Auto);
    let key = format!("{}-1", started.msg);
    let questions = r#"[{"header":"Colour","question":"Which colour?","options":[{"label":"Red"},{"label":"Blue"}]}]"#;
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    sim.push(Reply::Stream(vec![d1.chunk(&[frame()
        .model(sim::MODEL)
        .card(card(&title, label, &format!("* key: {key}\n* questions: {questions}")))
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
        assert!(Instant::now() < deadline, "the question card never opened for {label}");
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

/// Seen live 2026-12-14 twice: Gemini answered a reply (a one-word answer, a step after a Wi-Fi
/// cut) with 4 Hydrogen High on an account that has 4 Neon. The app used to mark 4 Neon
/// unavailable for the session, so the reply's own retry and every later message failed with
/// "Model '4 Neon' is not available on this account". A reply's model changes nothing now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_on_another_model_blocks_neither_its_retry_nor_the_next_message() {
    let scene = Scene::new().await;
    let other = |conversation: &str, text: &str| Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(conversation, REPLY)
        .model("4 Other")
        .text(text)
        .token("t1")
        .done()])]);
    let sim = Sim::install(vec![
        other(CONV, NO_TOOLS),
        answer("5c0ffee1", "notes.txt says first line."),
        answer("5c0ffee1", "Still first line."),
    ]);
    let chat = scene.send(None, "What does notes.txt say?", Permission::Auto).await;

    assert_eq!(sim.sends().len(), 2, "the retry was sent");
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert_eq!(reply_text(&chat), "notes.txt says first line.");

    let next = scene.send(Some(&chat.id), "And now?", Permission::Auto).await;
    assert_eq!(sim.sends().len(), 3, "the next message goes to Gemini");
    assert_eq!(next.messages.last().unwrap().error, None);
    assert_eq!(reply_text(&next), "Still first line.");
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

/// Notes take about a minute on a long chat (56 s live, 2026-12-14). A message queued meanwhile
/// waits for them: cutting them off spent the paid prompt and saved nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_queued_during_the_snapshot_waits_for_the_notes() {
    let scene = Scene::new().await;
    let Reply::Stream(mut notes) = answer(CONV, SNAPSHOT_TEXT) else { unreachable!() };
    notes.insert(0, Ev::Gate("notes"));
    let sim = Sim::install(vec![answer(CONV, "Hello."), Reply::Stream(notes)]);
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
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(RUN.lock().unwrap().iter().flatten().any(|r| r.snapshot), "the queued message does not cut the notes off");
    sim.open("notes");
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("the notes finish").unwrap();
    let chat = store::chat(&id).unwrap();

    assert_eq!(sim.sends().len(), 2);
    assert_eq!(chat.compact_snapshot.as_ref().map(|s| s.text.as_str()), Some("Goal: say hello"), "the notes are saved for the handoff");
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
            d.chunk(&[Frame::of("5c0ffee9", REPLY2).text("I could not read because this session started with zero remaining tool calls.").token("t9").done()]),
        ]),
        answer("5c0ffee9", "notes.txt says first line."),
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
    assert_eq!(sends.len(), 3, "the worker recovers in its own conversation");
    assert!(sends[2].prompt.contains("first line"));
    assert_eq!(sim.calls().len(), 1, "recovery reuses the read result");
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
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("TypeError".into())]),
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
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("TypeError".into())]),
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

#[tokio::test]
async fn a_profile_change_excludes_model_and_post_turn_usage_reads() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    let change = crate::accounts::PROFILE_OPERATION.write().await;
    read_usage_hollow(&scene.app).await;
    assert!(read_models_hollow(&scene.app, false).await.is_err());
    assert!(sim.steps().is_empty());
    drop(change);
    read_usage_hollow(&scene.app).await;
    assert!(sim.steps().iter().any(|s| s == "fetch_usage"));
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
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Gate("drop"), Ev::Fail("TypeError".into())]),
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
    assert_eq!(uploads[0].filename, "shot.png");
    assert_eq!(sim.sends()[0].mimes, ["image/png"], "the request names the file's type");
    assert_eq!(uploads[0].bytes, PNG, "the file's own bytes");
    assert_eq!(uploads[0].parts, 1, "a small file is one part");
    let sends = sim.sends();
    assert_eq!(sends.len(), 1, "the upload is not a Gemini request");
    assert_eq!(sends[0].attachments, [uploads[0].file_ref.clone()], "the request carries the upload");
    assert_eq!(chat.messages[0].files.len(), 1, "the message records its file");
    assert_eq!(reply_text(&chat), "A single pixel.");
}

/// A large attachment goes to Google in parts of 4 MiB, in order, read from disk one at a time,
/// and arrives whole as one upload (security review 2026-12-13, "Large attachments through
/// `Runtime.evaluate`"; live 2026-12-14, a 269 MB video held whole took the app to 2.8 GB).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_attachment_goes_to_the_page_in_parts_and_arrives_whole() {
    let scene = Scene::new().await;
    attach::init(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-sim-attachments"));
    let part = crate::gemini::hollow::UPLOAD_PART_BYTES;
    let mut pdf = b"%PDF-1.7\n".to_vec();
    pdf.extend((0..2 * part + 1000).map(|i| (i % 251) as u8));
    std::fs::write(scene.root.join("report.pdf"), &pdf).unwrap();
    let root = scene.root.canonicalize().unwrap();
    let file = attach::media(&root, root.join("report.pdf")).unwrap();
    let sim = Sim::install(vec![answer(CONV, "It is a report.")]);
    let mut turn = scene.turn(None, "Summarise the report.", Permission::Auto);
    turn.media = vec![file];
    let started = start_turn(&scene.app, turn, Pick::User).unwrap();
    drive(scene.app.clone(), started, None).await;

    let uploads = sim.uploads();
    assert_eq!(uploads.len(), 1, "one upload");
    assert_eq!(uploads[0].parts, 3, "two full parts and a short last one");
    assert!(uploads[0].bytes == pdf, "the parts join into the file's own bytes, in order");
    let steps = sim.steps();
    assert_eq!(steps.iter().filter(|s| *s == "upload_part").count(), 3);
    assert!(!steps.iter().any(|s| s == "upload_abort"), "nothing to free after a good upload");
    assert_eq!(sim.sends().len(), 1, "the upload is not a Gemini request");
    assert_eq!(sim.sends()[0].attachments, [uploads[0].file_ref.clone()]);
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

// Task 30: Gemini's frames in changed shapes. Each scenario sends a well-formed first frame (the
// conversation and reply ids, as Gemini sends them first), then the reply in one changed shape,
// then closes the stream. The turn ends at once with a typed reason, never as an empty reply.

/// One chunk holding `frame` with `change` applied to it. `change` gets the frame's `detail`
/// (`response[3][3]`, protocol.rs); the candidate is `detail[4][0]`.
fn changed(d: &mut Downlink, frame: Frame, change: impl Fn(&mut Value)) -> Ev {
    let Ev::Chunk(chunk) = d.chunk(&[frame]) else { unreachable!() };
    let (_, json) = chunk.split_once('\n').unwrap();
    let mut items: Value = serde_json::from_str(json).unwrap();
    change(&mut items[0][1][0][1][6][0][3][3]);
    let json = items.to_string();
    Ev::Chunk(format!("{}\n{json}", json.len()))
}

/// A turn whose reply comes in a changed shape; it must end within the time limit.
async fn changed_turn(scene: &Scene, chunks: impl FnOnce(&mut Downlink) -> Vec<Ev>) -> (store::Chat, Sim) {
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(chunks(&mut d));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    let chat = tokio::time::timeout(Duration::from_secs(30), scene.send(None, "Say hello", Permission::Auto))
        .await
        .expect("a reply in a changed shape ends the turn within the time limit");
    (chat, sim)
}

fn assert_changed_shape(chat: &store::Chat, sim: &Sim, reason: &str) {
    assert_eq!(sim.sends().len(), 1, "a reply in a changed shape is never sent again by itself");
    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.error.as_deref(), Some(reason));
    assert!(!reply.error.as_deref().unwrap_or_default().contains("Hello"), "no frame text in the reason");
    assert_eq!(chat.url.as_deref(), Some(format!("/app/{CONV}").as_str()), "the reply's chat is kept to check");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_with_a_field_removed_ends_with_the_changed_shape_reason() {
    let scene = Scene::new().await;
    // One slot before the candidate is gone, so the candidate sits one slot early.
    let (chat, sim) = changed_turn(&scene, |d| vec![changed(d, frame().text("Hello.").done(), |detail| {
        detail.as_array_mut().unwrap().remove(2);
    })]).await;
    assert_changed_shape(&chat, &sim, crate::gemini::protocol::CHANGED_SHAPE_REASON);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_with_a_field_of_another_type_ends_with_the_changed_shape_reason() {
    let scene = Scene::new().await;
    // The text comes as a bare string where it has always been a list of strings.
    let (chat, sim) = changed_turn(&scene, |d| vec![changed(d, frame().text("Hello.").done(), |detail| detail[4][0][1] = json!("Hello."))]).await;
    assert_changed_shape(&chat, &sim, crate::gemini::protocol::CHANGED_SHAPE_REASON);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_with_an_array_shortened_ends_with_the_changed_shape_reason() {
    let scene = Scene::new().await;
    // The candidate keeps only its id.
    let (chat, sim) = changed_turn(&scene, |d| vec![changed(d, frame().text("Hello.").done(), |detail| {
        detail[4][0].as_array_mut().unwrap().truncate(1);
    })]).await;
    assert_changed_shape(&chat, &sim, crate::gemini::protocol::CHANGED_SHAPE_REASON);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_with_reordered_entries_ends_with_the_changed_shape_reason() {
    let scene = Scene::new().await;
    let (chat, sim) = changed_turn(&scene, |d| vec![changed(d, frame().text("Hello.").done(), |detail| {
        detail[4][0].as_array_mut().unwrap().reverse();
    })]).await;
    assert_changed_shape(&chat, &sim, crate::gemini::protocol::CHANGED_SHAPE_REASON);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_with_extra_fields_is_read_as_before() {
    let scene = Scene::new().await;
    let (chat, sim) = changed_turn(&scene, |d| vec![changed(d, frame().text("Hello.").token("t1").done(), |detail| {
        detail.as_array_mut().unwrap().extend([json!("extra"), json!([1, { "x": null }])]);
        detail[4][0].as_array_mut().unwrap().push(json!({ "new": true }));
    })]).await;
    assert_eq!(sim.sends().len(), 1);
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert_eq!(reply_text(&chat), "Hello.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_cut_partway_through_a_frame_ends_with_the_cut_reason() {
    let scene = Scene::new().await;
    let (chat, sim) = changed_turn(&scene, |d| {
        let first = d.chunk(&[frame().text("Hello, this is the start")]);
        let Ev::Chunk(last) = d.chunk(&[frame().text("Hello, this is the start and the end.").done()]) else { unreachable!() };
        vec![first, Ev::Chunk(last[..last.len() / 2].to_string())]
    })
    .await;
    assert_changed_shape(&chat, &sim, crate::gemini::protocol::CUT_FRAME_REASON);
    assert_eq!(reply_text(&chat), "Hello, this is the start", "the part that came is kept with the reason");
}

// ---- Task 31: failed uplinks and the stream count ----

/// What a turn holds while it runs and must give back when it ends: the page's open streams
/// (`hollow.js` `streams`), the run slots, the hollow run maps, and the watch subscriptions on
/// recovery and on each page's idle timer.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    page_streams: usize,
    run_slots: usize,
    hollow_runs: usize,
    in_flight: usize,
    page_slots: usize,
    recovery_listeners: usize,
    idle_listeners: [usize; PAGES],
}

fn held(sim: &Sim) -> Held {
    Held {
        page_streams: sim.open_streams(),
        run_slots: RUN.lock().unwrap().iter().filter(|r| r.is_some()).count(),
        hollow_runs: HOLLOW_RUNS.lock().unwrap().len(),
        in_flight: HOLLOW_IN_FLIGHT.lock().unwrap().len(),
        page_slots: HOLLOW_PAGE_SLOT.lock().unwrap().len(),
        recovery_listeners: crate::gemini::recovery_listeners(),
        idle_listeners: std::array::from_fn(|i| IDLE[i].receiver_count()),
    }
}

/// Wait until everything a turn held is back at `base` (background tasks end on their own).
async fn back_to(sim: &Sim, base: &Held, after: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while held(sim) != *base {
        assert!(Instant::now() < deadline, "after {after}: {:?}, at the start {base:?}", held(sim));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// How many requests carried this prompt.
fn sent(sim: &Sim, prompt: &str) -> usize {
    sim.sends().iter().filter(|s| s.prompt == prompt || s.prompt.ends_with(&format!("\n{prompt}"))).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uplinks_cut_mid_turn_end_the_turn_with_its_reason_and_never_send_a_prompt_twice() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (mut d1, mut d2, mut d3) = (Downlink::new(), Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![
            d1.chunk(&[frame().model(sim::MODEL).text("Half")]),
            Ev::Gate("cut"),
            d1.chunk(&[frame().text("Half and whole.").token("t1").done()]),
        ]),
        Reply::Stream(vec![
            d2.chunk(&[frame().model(sim::MODEL).card(card(&title, "write file", "* path: new.txt\n* content: hello"))]),
            Ev::Gate("cut again"),
            d2.chunk(&[frame().token("t2").done()]),
        ]),
        Reply::Stream(vec![d3.chunk(&[Frame::of("5c0ffee9", REPLY).model(sim::MODEL).text("Back.").token("t3").done()])]),
    ]);

    // 1. The network drops while the reply streams: the reply still arrives in full; only the
    //    page's "done" POST fails, and the turn does not wait on it.
    let started = scene.start(None, "First", Permission::Auto);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the reply reaches the cut", || sim.waiting_at("cut")).await;
    sim.cut_uplinks(Some(sim::Cut::OnPrompt));
    sim.open("cut");
    tokio::time::timeout(Duration::from_secs(20), turn).await.expect("the turn ends").unwrap();
    let chat = store::chat(&id).unwrap();
    assert_eq!(reply_text(&chat), "Half and whole.");
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert!(sim.steps().contains(&"finish_turn".to_string()));

    // 2. Still cut, the prompt's POST fails: whether Gemini got it is unknown, so the reply says
    //    so and nothing is sent again by itself.
    let chat = scene.send(None, "Second", Permission::Auto).await;
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(receipt::UNCERTAIN));
    assert_eq!(delivery(&chat), receipt::Delivery::Uncertain);

    // 3. Cut before the prompt leaves: nothing reached Gemini, and the reply says the turn failed.
    sim.cut_uplinks(Some(sim::Cut::BeforePrompt));
    let starts = sim.steps().iter().filter(|s| *s == "start_turn").count();
    let chat = scene.send(None, "Third", Permission::Auto).await;
    let said = crate::gemini::hollow::page_error_text("fetch_failed");
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(said.as_str()), "in plain words");
    assert_eq!(delivery(&chat), receipt::Delivery::NotSent);
    assert_eq!(chat.url, None, "nothing reached Gemini");
    let tries = sim.steps().iter().filter(|s| *s == "start_turn").count() - starts;
    assert_eq!(tries, 1, "a prompt cut before it left is not tried again by itself");

    // 4. Back, then cut again between the card and its answer: the card's answer fails to go up,
    //    the turn ends with that reason, and the prompt is not sent again.
    sim.cut_uplinks(None);
    let started = scene.start(None, "Write new.txt", Permission::Auto);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the card reaches the cut", || sim.waiting_at("cut again")).await;
    sim.cut_uplinks(Some(sim::Cut::OnPrompt));
    sim.open("cut again");
    tokio::time::timeout(Duration::from_secs(20), turn).await.expect("the turn ends").unwrap();
    let chat = store::chat(&id).unwrap();
    assert!(chat.messages.last().unwrap().error.is_some(), "the card's answer did not go up");
    assert!(!scene.root.join("new.txt").exists());

    // 5. The network is back: the next turn works.
    sim.cut_uplinks(None);
    let chat = scene.send(None, "Fifth", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Back.");
    assert_eq!(chat.messages.last().unwrap().error, None);

    for prompt in ["First", "Second", "Write new.txt", "Always allow", "Fifth"] {
        assert_eq!(sent(&sim, prompt), 1, "{prompt:?} went up once");
    }
    assert_eq!(sent(&sim, "Third"), 0, "a prompt cut before it left never reached Gemini");
    assert_eq!(sim.unused(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_mixed_turns_give_back_every_stream_and_subscription_they_held() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (mut stop, mut dropped, mut status, mut tool) = (Downlink::new(), Downlink::new(), Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        answer(CONV, "Ready."),
        answer(CONV, "One."),
        Reply::Stream(vec![stop.chunk(&[frame().model(sim::MODEL).text("Partial")]), Ev::Hang]),
        Reply::Stream(vec![dropped.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("the page dropped the stream".into())]),
        Reply::Refuse(json!({ "ok": false, "stage": "uplink", "ofs0Status": 400 })),
        Reply::Stream(vec![status.status_error(13, "INTERNAL")]),
        Reply::Stream(vec![
            tool.chunk(&[frame().model(sim::MODEL).text("Checking.")]),
            tool.chunk(&[frame().text("Checking.").tool(0, &title, 1)]),
            Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
            tool.chunk(&[frame().text("Checking.").tool(0, &title, 4)]),
            tool.chunk(&[frame().text("Checking.It says first line.").token("t1").done()]),
        ]),
        Reply::Stream({
            let mut d = Downlink::new();
            vec![d.chunk(&[frame().model(sim::MODEL)]), changed(&mut d, frame().text("Hello.").done(), |detail| detail[4][0][1] = json!("Hello."))]
        }),
        asks_for(&scene, "write_file", json!({ "path": "stopped.txt", "content": "no" }), "Not reached."),
        answer(CONV, "Ten."),
    ]);

    // The first turn starts what lives on between turns (the page's idle timer), so the count
    // starts after it.
    scene.send(None, "Warm up", Permission::Auto).await;
    back_to(&sim, &held(&sim), "the warm-up").await;
    let base = held(&sim);
    assert_eq!((base.page_streams, base.run_slots, base.hollow_runs, base.in_flight), (0, 0, 0, 0), "{base:?}");

    // 1. A plain answer.
    let chat = scene.send(None, "One", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "One.");
    back_to(&sim, &base, "turn 1, an answer").await;

    // 2. Stop while the reply streams.
    let started = scene.start(None, "Two", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("the stream is open", || sim.open_streams() == 1 && sim.steps().iter().filter(|s| *s == "drain_stream").count() > 8).await;
    let running = held(&sim);
    assert!(running.page_streams == 1 && running.hollow_runs + running.run_slots == 1 && running.page_slots == 1, "a running turn holds its stream: {running:?}");
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    back_to(&sim, &base, "turn 2, Stop").await;

    // 3. The page drops the stream.
    let chat = scene.send(None, "Three", Permission::Auto).await;
    assert!(chat.messages.last().unwrap().error.is_some());
    back_to(&sim, &base, "turn 3, a dropped stream").await;

    // 4. Gemini refuses the request.
    let chat = scene.send(None, "Four", Permission::Auto).await;
    assert!(chat.messages.last().unwrap().error.is_some());
    back_to(&sim, &base, "turn 4, a refused request").await;

    // 5. Gemini answers with an error status.
    let chat = scene.send(None, "Five", Permission::Auto).await;
    assert!(chat.messages.last().unwrap().error.is_some());
    back_to(&sim, &base, "turn 5, an error status").await;

    // 6. A tool call inside the reply.
    let chat = scene.send(None, "Six", Permission::Auto).await;
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert_eq!(sim.calls().len(), 1);
    back_to(&sim, &base, "turn 6, a tool call").await;

    // 7. A reply in a changed shape.
    let chat = scene.send(None, "Seven", Permission::Auto).await;
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(crate::gemini::protocol::CHANGED_SHAPE_REASON));
    back_to(&sim, &base, "turn 7, a changed shape").await;

    // 8. The network drops as the prompt goes up (the prompt is counted, and no reply is used).
    sim.cut_uplinks(Some(sim::Cut::OnPrompt));
    let chat = scene.send(None, "Eight", Permission::Auto).await;
    sim.cut_uplinks(None);
    assert_eq!(chat.messages.last().unwrap().error.as_deref(), Some(receipt::UNCERTAIN));
    back_to(&sim, &base, "turn 8, a cut uplink").await;

    // 9. Stop while a call waits for its approval.
    let started = scene.start(None, "Nine", Permission::Ask);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("the call asks", || !asks().is_empty()).await;
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    assert!(!scene.root.join("stopped.txt").exists());
    crate::binding::forget_owed();
    back_to(&sim, &base, "turn 9, Stop at an approval").await;

    // 10. A plain answer again.
    let chat = scene.send(None, "Ten", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Ten.");
    back_to(&sim, &base, "turn 10, an answer").await;

    assert_eq!(sim.unused(), 0);
    assert_eq!(sim.sends().len(), 11, "one request a turn: nothing was sent again by itself");
}


// ---- Task 32: moving queued messages across chats ----

/// Messages queued in two chats during the usage-limit hold are moved (A2 before A1, then B1 ahead
/// of both); after the reset they go in the new order, each once, each in its own chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_moved_across_chats_during_the_hold_go_in_the_new_order_after_the_reset() {
    let scene = Scene::new().await;
    interaction::TEST_RESET_MARGIN.store(300, Ordering::Relaxed);
    let runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![
        gated(CONV, REPLY, "queue", LIMIT_TEXT),
        answer("5c0ffeeb", "From B."),
        answer(CONV, "Second from A."),
        answer(CONV, "First from A."),
    ]);
    let reset = store::now() + 1_500;
    sim.set_usage(sim::usage(100, Some(reset)));
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (a, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("queue")).await;
    let a1 = interaction::queue_message(turn_id, "A1 first").unwrap();
    let a2 = interaction::queue_message(turn_id, "A2 second").unwrap();
    let queued_b = {
        let mut runs = RUN.lock().unwrap();
        interaction::enqueue_send(&scene.app, scene.turn(None, "B1 other chat", Permission::Auto), vec![], &mut runs).unwrap()
    };
    let (b, b1) = (queued_b["chat"].as_str().unwrap().to_owned(), queued_b["queued"].as_str().unwrap().to_owned());
    sim.open("queue");
    turn.await.unwrap();
    assert!(interaction::holding());

    interaction::move_queued(&a, &a2, Some((&a, &a1))).unwrap();
    interaction::move_queued(&b, &b1, Some((&a, &a2))).unwrap();
    assert_eq!(queued(&a).0, ["A2 second", "A1 first"]);
    interaction::wake_queue();
    sim.set_usage(sim::usage(20, None));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(sim.sends().len(), 1, "nothing goes during the hold, moved or not");
    until("the held messages went", || sim.sends().len() == 4).await;
    until("their turns ended", || idle() && store::chat(&a).unwrap().messages.len() == 6).await;
    drop(runner);

    let prompts: Vec<_> = sim.sends().iter().skip(1).map(|s| s.prompt.clone()).collect();
    for (prompt, text) in prompts.iter().zip(["B1 other chat", "A2 second", "A1 first"]) {
        assert!(prompt.ends_with(text), "the new order: {prompts:?}");
    }
    assert_eq!(reply_text(&store::chat(&b).unwrap()), "From B.", "B1 went in its own chat");
    assert_eq!((queued(&a), queued(&b)), ((vec![], vec![]), (vec![], vec![])));
}

/// Run the notebook sync a finished turn starts (notebooks.rs; `finish_run` starts it through the
/// app's own handle, which scenarios have none of) and wait for it to end.
async fn notebooks_settled(app: &AppHandle) {
    crate::notebooks::kick(app);
    for _ in 0..200 {
        if crate::notebooks::idle() { return; }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the notebook sync did not end");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chats_go_into_their_projects_notebooks_and_a_moved_chat_takes_its_files_along() {
    let scene = Scene::new().await;
    crate::notebooks::TEST_ON.store(true, std::sync::atomic::Ordering::SeqCst);
    struct Off;
    impl Drop for Off { fn drop(&mut self) { crate::notebooks::TEST_ON.store(false, std::sync::atomic::Ordering::SeqCst); } }
    let _off = Off;
    let sim = Sim::install(vec![answer("5c0ffee1", "Plain."), answer("5c0ffee2", "In the project.")]);

    let foreign = crate::gemini::hollow::create_notebook(&scene.app, "Progravity: Chats").await.unwrap();
    // A chat without a project works in its own folder, and goes into the shared Chats notebook.
    let plain = start_turn(&scene.app, NewTurn { project: store::PLAIN.into(), ..scene.turn(None, "A quick question", Permission::Auto) }, Pick::User).unwrap();
    let plain_id = plain.chat.clone();
    let folder = crate::store::chat_folder(&plain_id).unwrap();
    assert!(folder.is_dir(), "its folder is there before the turn");
    drive(scene.app.clone(), plain, None).await;
    notebooks_settled(&scene.app).await;
    let chats_nb = sim.notebooks()[1].clone();
    assert_ne!(chats_nb.0, foreign, "a matching name proves no ownership");
    sim.drop_notebook(&foreign);
    assert_eq!(chats_nb.1, "Progravity: Chats");
    assert_eq!(sim.moves(), [("c_5c0ffee1".to_string(), chats_nb.0.clone())]);
    assert_eq!(store::chat(&plain_id).unwrap().notebook, Some(store::NotebookPlace { id: chats_nb.0.clone(), url: "/app/5c0ffee1".into() }));

    // Google created the project notebook, but the app closed before it saved the id.
    let name = store::project(&scene.project).unwrap().name;
    let title = format!("Progravity: {name}");
    let created = crate::gemini::hollow::create_notebook(&scene.app, &title).await.unwrap();
    let path = store::folder().unwrap().join("notebooks.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let account = crate::accounts::active_id(&scene.app);
    saved["creating"][&account] = json!({ "project": scene.project, "name": title, "before": [] });
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let project_chat = scene.send(None, "Work on the project", Permission::Auto).await;
    notebooks_settled(&scene.app).await;
    assert_eq!(sim.notebooks().len(), 2);
    assert!(serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap()["creating"].get(&account).is_none());
    let project_nb = sim.notebooks()[1].clone();
    assert_eq!(project_nb.0, created);
    assert_eq!(project_nb.1, format!("Progravity: {name}"));
    assert_eq!(sim.moves()[1..], [("c_5c0ffee2".to_string(), project_nb.0.clone())]);
    assert_eq!(project_chat.messages.len(), 2);

    // Moving the plain chat into the project takes its files along and its conversation follows.
    std::fs::create_dir(folder.join("docs")).unwrap();
    std::fs::write(folder.join("docs").join("idea.md"), "An idea").unwrap();
    std::fs::write(folder.join("notes.txt"), "taken").unwrap();
    let refused = move_chat(&plain_id, &scene.project).unwrap_err();
    assert!(refused.contains("notes.txt"), "a file the project has stops the move: {refused}");
    assert!(folder.join("docs").join("idea.md").exists() && !scene.root.join("docs").exists(), "nothing moved");
    std::fs::remove_file(folder.join("notes.txt")).unwrap();
    assert_eq!(move_chat(&plain_id, &scene.project).unwrap()["project"], scene.project);
    assert_eq!(std::fs::read_to_string(scene.root.join("docs").join("idea.md")).unwrap(), "An idea");
    assert!(!folder.exists(), "its own folder is gone");
    notebooks_settled(&scene.app).await;
    assert_eq!(sim.moves().last().unwrap(), &("c_5c0ffee1".to_string(), project_nb.0.clone()));
    assert_eq!(move_chat(&plain_id, store::PLAIN).unwrap_err(), "A chat in a project cannot leave it for Chats.");

    // A notebook deleted on Gemini's page is made again for the next chat that needs it.
    sim.drop_notebook(&project_nb.0);
    sim.push(answer("5c0ffee3", "Again."));
    scene.send(None, "Another task", Permission::Auto).await;
    notebooks_settled(&scene.app).await;
    let again = sim.notebooks().last().unwrap().clone();
    assert_eq!(again.1, format!("Progravity: {name}"));
    assert_ne!(again.0, project_nb.0);
    assert!(sim.moves().contains(&("c_5c0ffee3".to_string(), again.0.clone())), "{:?}", sim.moves());
    assert_eq!(sim.notebooks().len(), 2, "one notebook per project, no duplicates");

    // A conversation deleted on Gemini's page is remembered and never tried again.
    sim.push(answer("5c0ffee4", "Gone soon."));
    let gone = scene.send(None, "A chat the user deletes on Gemini", Permission::Auto).await;
    sim.delete_on_page("c_5c0ffee4");
    store::update_chat_atomic(&gone.id, |c| { c.previous_urls.push("/app/5c0ffee5".into()); Ok(()) }).unwrap();
    notebooks_settled(&scene.app).await;
    let tries = || sim.steps().iter().filter(|s| *s == "move_to_notebook").count();
    let (before, lists) = (tries(), sim.steps().iter().filter(|s| *s == "notebook_exists").count());
    let saved = std::fs::read_to_string(store::folder().unwrap().join("notebooks.json")).unwrap();
    assert!(saved.contains("/app/5c0ffee4"), "{saved}");
    assert!(sim.moves().iter().any(|(cid, _)| cid == "c_5c0ffee5"), "a missing current chat must not strand older conversations");
    notebooks_settled(&scene.app).await;
    assert_eq!((tries(), sim.steps().iter().filter(|s| *s == "notebook_exists").count()), (before, lists), "not tried again");

    // The queue reached disk but the app closed before the local project deletion.
    let reply = &project_chat.messages.last().unwrap().id;
    store::add_tool(&project_chat.id, reply, json!({ "name": "deep_research",
        "research": { "state": "running", "conversation": "c_5c0ffee6" } }), 0).unwrap();
    let project = std::slice::from_ref(&scene.project);
    let urls = store::conversations(|c| c.project == scene.project);
    let deleted = sim.deleted();
    let notebooks = sim.notebooks();
    crate::notebooks::forget(&scene.app, urls, project, || Ok(())).unwrap();
    let queued = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert!(!queued()["delete"][&account].as_array().unwrap().is_empty());
    assert_eq!(queued()["drop"][&account], json!([again.0]));
    notebooks_settled(&scene.app).await;
    assert_eq!(sim.deleted(), deleted);
    assert_eq!(sim.notebooks(), notebooks);
    assert_eq!(queued()["delete"][&account], json!([]));
    assert_eq!(queued()["drop"][&account], json!([]));
    assert_eq!(queued()["notebooks"][&account][&scene.project], again.0);

    store::update_tool(&project_chat.id, reply, |t| t["name"] == "deep_research",
        |t| t["research"]["state"] = json!("cancelled")).unwrap();
    crate::notebooks::forget_research(&scene.app, &account, "/app/5c0ffee6".into());
    notebooks_settled(&scene.app).await;
    assert!(sim.deleted().contains(&"c_5c0ffee6".to_string()));

    // A chat deleted here is deleted on Gemini too (as api.rs `chat_delete` does).
    let conversations = store::conversations(|c| c.id == project_chat.id);
    assert_eq!(conversations, ["/app/5c0ffee2"]);
    crate::notebooks::forget(&scene.app, conversations, &[], || store::delete_chat(&project_chat.id)).unwrap();
    notebooks_settled(&scene.app).await;
    assert!(sim.deleted().contains(&"c_5c0ffee2".to_string()), "{:?}", sim.deleted());

    // A removed project takes its chats and its notebook on Gemini; the Chats notebook stays.
    let notebook = sim.notebooks().into_iter().find(|(_, n)| *n == format!("Progravity: {name}")).unwrap().0;
    let rest = store::conversations(|c| c.project == scene.project);
    assert_eq!(rest.len(), 4, "{rest:?}");
    // A notebook outage must not block a user's separate conversation deletions.
    crate::notebooks::pause_notebooks_for_test(&account, true);
    crate::notebooks::forget(&scene.app, rest.clone(), project, || store::remove_project(&scene.project, || {})).unwrap();
    notebooks_settled(&scene.app).await;
    for url in &rest {
        assert!(sim.deleted().contains(&url.replace("/app/", "c_")), "{url} in {:?}", sim.deleted());
    }
    assert!(sim.notebooks().iter().any(|(id, _)| *id == notebook));
    crate::notebooks::pause_notebooks_for_test(&account, false);
    notebooks_settled(&scene.app).await;
    assert!(!sim.notebooks().iter().any(|(id, _)| *id == notebook), "{:?}", sim.notebooks());
    assert_eq!(sim.notebooks().len(), 1);
    assert_eq!(sim.notebooks()[0].1, "Progravity: Chats");
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(store::folder().unwrap().join("notebooks.json")).unwrap()).unwrap();
    assert!(saved["delete"].as_object().unwrap().values().all(|v| v.as_array().unwrap().is_empty()), "{saved}");
    assert!(saved["drop"].as_object().unwrap().values().all(|v| v.as_array().unwrap().is_empty()), "{saved}");
    assert!(saved["notebooks"].as_object().unwrap().values().all(|m| m.get(&scene.project).is_none()), "{saved}");
}
