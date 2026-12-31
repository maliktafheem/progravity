//! Turn-loop scenarios against the offline Gemini simulator (gemini/sim.rs).
//!
//! Each test scripts what Gemini answers, runs a real turn through `start_turn` and `drive` (the
//! card-hop loop, the recovery loop, the reply save, snapshots, subagents) and checks the saved
//! reply and the number of requests Gemini got.
#![allow(clippy::await_holding_lock)] // TEST_STORE is held across the turn, as in the other store tests.

use super::*;
use crate::gemini::sim::{self, Card, Downlink, Ev, Frame, Reply, Sim};

mod asides;
mod autochecks;
mod away;
mod bangs;
#[cfg(windows)] // The local bridge is a Windows pipe.
mod connected;
mod copies;
mod cut;
mod restarts;
mod scripts;
mod goals;
mod hooks;
mod journeys;
mod limit;
mod several;
mod steps;
mod threads;
mod waiting;
mod wakes;
mod words;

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
        // A full pool that an earlier scenario read would hold every message of this one.
        *USAGE.lock().unwrap() = Value::Null;
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("notes.txt"), "first line\n").unwrap();
        let project = store::add_project(crate::browse::display_path(&root.canonicalize().unwrap())).id;
        let app = sim::app();
        interaction::clear_hold(&app);
        // The main page's entry is reachable, as through a quick tunnel: a message waits for its entry.
        app.state::<crate::server::Shared>().lock().unwrap().live[0].origin = Some("https://sim.invalid".into());
        Scene { app, project, root, _dir: dir, _store: store_lock, _runs: runs, _scenario: scenario }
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
        self.app.state::<crate::server::Shared>().lock().unwrap_or_else(std::sync::PoisonError::into_inner).live[0].origin = None;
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
            Ev::Wait(Duration::from_secs(30)),
            slow.chunk(&[frame().thoughts("Looking at the project")]),
            Ev::Wait(Duration::from_secs(90)),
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
        answer("5c0ffee2", "Recovered once."),
        Reply::Stream(vec![
            stalled.chunk(&[frame().tool(0, &title, 1)]),
            Ev::Call { entry: 0, tool: "write_file".into(), args: json!({ "path": "saved.txt", "content": "once" }) },
            stalled.chunk(&[frame().tool(0, &title, 4)]),
            stalled.chunk(&[frame().text("Partial")]),
            Ev::Wait(Duration::from_secs(200)),
            stalled.chunk(&[frame(), frame().text("Partial")]),
            Ev::Wait(Duration::from_secs(50)),
            stalled.chunk(&[frame().text("Too late.").done()]),
        ]),
        answer("5c0ffee1", "Resumed."),
    ]);
    let chat = scene.send(None, "First", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Ready.");
    assert_eq!(sim.calls().len(), 1);
    assert!(sim.calls()[0].1.to_string().contains("first line"));
    let chat = scene.send(Some(&chat.id), "Second", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Recovered once.");
    let partial = scene.send(None, "Third", Permission::Auto).await;
    assert!(partial.messages.last().unwrap().error.as_deref().unwrap().contains("incomplete"));
    assert_eq!(reply_text(&partial), "Partial");
    assert_eq!(sim.sends().len(), 4, "visible partial output is not replayed");
    let resumed = scene.send(Some(&partial.id), "Continue where you stopped.", Permission::Auto).await;
    assert!(resumed.messages[2].handoff.is_none(), "Google stopped it, so its conversation goes on");
    let sends = sim.sends();
    assert_eq!(sends[4].conversation.as_deref(), Some(format!("c_{CONV}").as_str()));
    assert!(sends[4].prompt.contains("saved.txt") && sends[4].prompt.contains("Partial"));
    assert_eq!(sim.calls().len(), 2, "one read and one write across all sends");
    assert_eq!(std::fs::read_to_string(scene.root.join("saved.txt")).unwrap(), "once");
    assert_eq!(sim.open_streams(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_silent_follow_up_is_asked_again_in_its_conversation() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        answer(CONV, "Checkpoint ALPHA."),
        Reply::Stream(vec![
            d.chunk(&[Frame::of(CONV, REPLY2)]),
            Ev::Wait(Duration::from_secs(20)),
            d.chunk(&[Frame::of(CONV, REPLY2).thoughts("Still preparing.")]),
            Ev::Wait(Duration::from_secs(230)),
            d.chunk(&[Frame::of(CONV, REPLY2).text("Late").done()]),
        ]),
        answer(CONV, "Recovered."),
    ]);
    let first = scene.send(None, "Remember ALPHA", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "Continue", Permission::Auto).await;
    assert_eq!(chat.messages.len(), 4);
    assert_eq!(chat.messages.last().unwrap().receipt.as_ref().unwrap().attempts.len(), 2);
    let sends = sim.sends();
    assert_eq!(sends.len(), 3);
    assert_eq!(sends[2].conversation, Some(format!("c_{CONV}")));
    assert!(sends[2].prompt.contains("Continue") && chat.messages[2].handoff.is_none() && chat.previous_urls.is_empty());
    assert!(sim.deleted().is_empty());
    assert_eq!(reply_text(&chat), "Recovered.");
}

fn silence(conversation: &str, reply: &str) -> Reply {
    Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(conversation, reply)]), Ev::Wait(Duration::from_secs(900))])
}

/// Live 2026-12-27, a quarter of an hour long: silence, two errors, silence, an error, an answer without the tools, silence.
#[tokio::test(start_paused = true)]
async fn a_message_google_leaves_unanswered_goes_out_again_and_its_conversation_stays() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![
        answer(CONV, "Checkpoint ALPHA."),
        silence(CONV, REPLY2), answer(CONV, GEMINI_ERROR), answer(CONV, GEMINI_ERROR), answer(CONV, NO_TOOLS), silence(CONV, "5e1f0077"), answer(CONV, "It still runs."),
    ]);
    let first = scene.send(None, "Remember ALPHA", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "check", Permission::Auto).await;
    assert_eq!((reply_text(&chat).as_str(), sim.unused()), ("It still runs.", 0));
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert!(sim.sends()[1..].iter().all(|s| s.conversation == Some(format!("c_{CONV}"))), "never a new conversation");
    assert!(sim.sends()[2].prompt.contains("check") && sim.sends()[3].prompt.contains("check"));
    assert!(sim.sends()[5].prompt.contains("tools are connected now, and you have a new set of tool rounds. Use the tools for this request of mine:") && sim.sends()[6].prompt.contains("tools are connected now, and you have a new set of tool rounds. Use the tools for this request of mine:"));
    assert!(chat.messages.len() == 4 && chat.messages[2].handoff.is_none() && chat.previous_urls.is_empty() && sim.deleted().is_empty());
}

/// When Google does not confirm that it stopped the silent reply, that one may go on: the message moves to a new conversation.
#[tokio::test(start_paused = true)]
async fn a_silent_reply_that_google_did_not_stop_is_left_with_a_summary() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Checkpoint ALPHA."), silence(CONV, REPLY2), answer("5c0ffee1", GEMINI_ERROR), answer("5c0ffee2", "Recovered.")]);
    sim.fail_aborts(100);
    let first = scene.send(None, "Remember ALPHA", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "check", Permission::Auto).await;
    let sends = sim.sends();
    assert_eq!((sends.len(), reply_text(&chat).as_str()), (4, "Recovered."));
    assert!(sends[2..].iter().all(|s| s.conversation.is_none() && s.prompt.contains("ALPHA") && s.prompt.contains("check")));
    assert_eq!(chat.previous_urls, [format!("/app/{CONV}")]);
    assert_eq!(sim.deleted(), ["c_5c0ffee1"], "the chat's own conversation is kept");
}

/// Live 2026-12-28: a summary that opened new conversations went unanswered three times, and Google had kept it.
#[tokio::test(start_paused = true)]
async fn a_message_that_opened_a_conversation_is_asked_again_there() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![silence(CONV, REPLY), answer(CONV, "Hello.")]);
    let chat = scene.send(None, "Remember ALPHA", Permission::Auto).await;
    assert_eq!((reply_text(&chat).as_str(), sim.unused()), ("Hello.", 0));
    let sends = sim.sends();
    assert_eq!((sends[0].conversation.as_deref(), sends[1].conversation.as_deref()), (None, Some(format!("c_{CONV}").as_str())));
    assert!(sends[1].prompt.contains("ALPHA") && sim.deleted().is_empty() && chat.previous_urls.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_message_google_never_answers_ends_after_the_last_try_and_stays_in_its_conversation() {
    let scene = Scene::new().await;
    let mut script = vec![answer(CONV, "Hello.")];
    script.extend((0..=AGAIN.len()).map(|n| silence(CONV, &format!("5e1f00{}", 70 + n))));
    script.push(answer(CONV, "Back."));
    let sim = Sim::install(script);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "check", Permission::Auto).await;
    assert_eq!(sim.sends().len(), 2 + AGAIN.len());
    let error = chat.messages.last().unwrap().error.clone().unwrap();
    assert!(error.starts_with("Gemini did not answer within 90 seconds. Progravity asked 6 times. Your chat is safe."), "{error}");
    let chat = scene.send(Some(&first.id), "check", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Back.");
    assert_eq!(sim.sends().last().unwrap().conversation, Some(format!("c_{CONV}")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_the_wait_before_the_next_try() {
    let scene = Scene::new().await;
    let sim = Sim::install((0..8).map(|n| answer(&format!("5c0ffee{n}"), GEMINI_ERROR)).collect());
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the first try", || !sim.sends().is_empty()).await;
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    assert!(sim.sends().len() < 3);
    assert_eq!(store::chat(&id).unwrap().messages.last().unwrap().error.as_deref(), Some(STOPPED));
}

/// A message Gemini took and never answers goes out again after 35 seconds, and the next try gets 90, in case all of
/// Google is slow. A pause in the middle of a reply may last four minutes. A message with a file waits those as well
/// and takes its file along again.
#[tokio::test(start_paused = true)]
async fn a_reply_that_never_starts_is_asked_for_again_sooner() {
    let scene = Scene::new().await;
    attach::init(std::path::PathBuf::from(crate::test_dir::home()).join("sim-attachments"));
    let silent = || Reply::Stream(vec![Downlink::new().chunk(&[frame()]), Ev::Wait(Duration::from_secs(900))]);
    let sim = Sim::install(vec![silent(), answer("5c0ffee1", "Here."), silent(), silent(), answer("5c0ffee3", "There."),
        silent(), answer("5c0ffee2", "A report.")]);
    let begun = tokio::time::Instant::now();
    let chat = scene.send(None, "Hello", Permission::Auto).await;
    let took = begun.elapsed().as_secs();
    assert!((35..60).contains(&took), "{took} s");
    assert_eq!(reply_text(&chat), "Here.");
    let begun = tokio::time::Instant::now();
    let chat = scene.send(None, "Hello again", Permission::Auto).await;
    let took = begun.elapsed().as_secs();
    assert!((125..160).contains(&took), "{took} s");
    assert_eq!(reply_text(&chat), "There.");

    std::fs::write(scene.root.join("report.pdf"), b"%PDF-1.7\nshort").unwrap();
    let root = scene.root.canonicalize().unwrap();
    let mut turn = scene.turn(None, "Summarise the report.", Permission::Auto);
    turn.media = vec![attach::media(&root, root.join("report.pdf")).unwrap()];
    let started = start_turn(&scene.app, turn, Pick::User).unwrap();
    let id = started.chat.clone();
    let begun = tokio::time::Instant::now();
    drive(scene.app.clone(), started, None).await;
    let took = begun.elapsed().as_secs();
    assert!((240..270).contains(&took), "{took} s");
    assert_eq!(reply_text(&store::chat(&id).unwrap()), "A report.");
    let sends = sim.sends();
    assert_eq!(sends.len(), 7);
    assert!(sends[5].attachments.len() == 1 && sends[6].attachments.len() == 1, "the second try has the file too");
}

/// A message from the queue, such as the one that goes on after a background command, gets its second try as well.
#[tokio::test(start_paused = true)]
async fn a_queued_message_gemini_never_answers_is_asked_again_once() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![
        answer(CONV, "First."),
        Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(CONV, REPLY2)]), Ev::Wait(Duration::from_secs(900))]),
        answer(CONV, "Second."),
    ]);
    let chat = scene.send(None, "One", Permission::Auto).await;
    let id = chat.id.clone();
    let turn = |text| scene.turn(Some(&id), text, Permission::Auto);
    let item = interaction::enqueue_send(&scene.app, turn("Two"), vec![], &mut RUN.lock().unwrap()).unwrap()["queued"].as_str().unwrap().to_owned();
    // As the queue's runner starts it, but on the clock of this test.
    let started = start_turn_locked(&scene.app, turn("Two"), Pick::User, &mut RUN.lock().unwrap(), Some(&item)).unwrap();
    drive(scene.app.clone(), started, None).await;
    let chat = store::chat(&id).unwrap();
    assert_eq!((sim.sends().len(), reply_text(&chat).as_str()), (3, "Second."));
    assert!(queued(&id).0.is_empty() && paused(&id).is_none());
    assert_eq!(chat.messages.len(), 4);
}

#[tokio::test(start_paused = true)]
async fn saved_text_without_local_text_prevents_a_second_send() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::Stream(vec![
        Downlink::new().chunk(&[frame()]), Ev::Wait(Duration::from_secs(510)),
    ]), answer("5c0ffee1", "Duplicate")]);
    sim.saved_progress(32);
    let chat = scene.send(None, "Work", Permission::Auto).await;
    assert_eq!(sim.sends().len(), 1);
    assert!(chat.messages.last().unwrap().error.is_some());
}

#[tokio::test(start_paused = true)]
async fn interrupted_followup_never_reuses_the_token_before_a_write() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let base = Frame::of(CONV, REPLY2);
    let mut events = tool_call(&mut d, &base, 0, &entry_title(&scene, 0), "write_file",
        json!({"path":"saved.txt","content":"once"}));
    events.push(d.chunk(&[base.text("Checking")]));
    let sim = Sim::install(vec![answer(CONV, "Ready."), Reply::Stream(events), answer("5c0ffee1", "Checked.")]);
    let chat = scene.send(None, "Start", Permission::Auto).await;
    assert!(chat.hollow_token.is_some());
    sim.set_saved_answer("Conflicting text.");
    let cut = scene.send(Some(&chat.id), "Write saved.txt", Permission::Auto).await;
    assert!(cut.hollow_token.is_none());
    scene.send(Some(&chat.id), "Check it", Permission::Auto).await;
    assert_eq!(sim.sends()[2].conversation, Some(format!("c_{CONV}")));
    assert!(sim.sends()[2].prompt.contains("saved.txt"));
    assert_eq!(sim.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn history_compares_original_text_across_tool_paragraphs() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().text("Reading.")])];
    events.extend(tool_call(&mut d, &frame(), 0, &entry_title(&scene, 0), "read_file", json!({"path":"notes.txt"})));
    events.push(d.chunk(&[frame().text("Reading.Done")]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    sim.set_saved_answer("Reading.Done now.");
    let chat = scene.send(None, "Read", Permission::Auto).await;
    assert!(chat.messages.last().unwrap().error.is_none());
    assert!(reply_text(&chat).contains("Done now."));
    assert_eq!(sim.sends().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_recovered_refusal_does_not_retry_without_a_token() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::Stream(vec![Downlink::new().chunk(&[frame()]),
        Ev::Wait(Duration::from_secs(250))]), answer("5c0ffee2", "Unexpected retry")]);
    sim.set_saved_answer("I cannot access the project.");
    scene.send(None, "Read", Permission::Auto).await;
    assert_eq!(sim.sends().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn unchanged_saved_progress_does_not_keep_a_dead_stream_alive() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::Stream(vec![
        Downlink::new().chunk(&[frame().text("Partial")]),
        Ev::Wait(Duration::from_secs(500)),
        Downlink::new().chunk(&[frame().text("Late").done()]),
    ])]);
    sim.saved_progress(32);
    let chat = scene.send(None, "Work", Permission::Auto).await;
    assert_eq!(sim.steps().iter().filter(|s| *s == "saved_answer").count(), 2);
    assert_eq!(reply_text(&chat), "Partial");
    assert!(chat.messages.last().unwrap().error.is_some());
    assert_eq!((sim.sends().len(), sim.open_streams()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn an_early_close_accepts_only_the_matching_saved_answer() {
    let scene = Scene::new().await;
    let partial = || Reply::Stream(vec![Downlink::new().chunk(&[frame().text("Partial")])]);
    let sim = Sim::install(vec![partial(), partial()]);
    sim.set_saved_answer("Partial reply finished.");
    let first = scene.send(None, "Read", Permission::Auto).await;
    assert_eq!(reply_text(&first), "Partial reply finished.");
    sim.set_saved_answer("Different reply.");
    let second = scene.send(None, "Read again", Permission::Auto).await;
    assert_eq!(reply_text(&second), "Partial");
    assert!(second.messages.last().unwrap().error.is_some());
    assert_eq!(sim.sends().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn reconcile_a_write_after_consent_even_when_the_card_had_text() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut down = Downlink::new();
    let mut events = tool_call(&mut down, &Frame::of(CONV, REPLY2), 0, &title, "write_file",
        json!({"path":"saved.txt","content":"once"}));
    events.push(Ev::Wait(Duration::from_secs(250)));
    let sim = Sim::install(vec![
        Reply::Stream(vec![Downlink::new().chunk(&[frame().model(sim::MODEL)
            .text("Before the card.\n\nhttp://googleusercontent.com/action_card_content/286f86c1")
            .card(card(&title, "write file", "* path: saved.txt")).token("before").done()])]),
        Reply::Stream(events),
    ]);
    sim.set_saved_answer("Finished once.");
    let chat = scene.send(None, "Write saved.txt", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Before the card.\nFinished once.");
    assert_eq!(sim.sends().len(), 2, "only the prompt and consent");
    assert_eq!(sim.calls().len(), 1);
    assert!(chat.messages.last().unwrap().error.is_none());
    assert!(chat.hollow_token.is_none());
    assert_eq!(std::fs::read_to_string(scene.root.join("saved.txt")).unwrap(), "once");
}

#[tokio::test(start_paused = true)]
async fn saved_answer_after_a_silent_stream_does_not_send_again() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::Stream(vec![
        Downlink::new().chunk(&[frame()]), Ev::Wait(Duration::from_secs(250)),
    ])]);
    sim.set_saved_answer("Already answered.");
    let chat = scene.send(None, "Continue", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Already answered.");
    assert_eq!(sim.sends().len(), 1);
    assert_eq!(chat.messages.last().unwrap().error, None);
}

#[tokio::test(start_paused = true)]
async fn recovery_hands_back_tool_results_through_a_second_stall() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![
            d.chunk(&[frame().tool(0, &title, 1)]),
            Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
            d.chunk(&[frame().tool(0, &title, 4)]),
            Ev::Wait(Duration::from_secs(250)),
        ]),
        Reply::Stream(vec![Downlink::new().chunk(&[Frame::of(CONV, REPLY2)]), Ev::Wait(Duration::from_secs(250))]),
        answer(CONV, "It says first line."),
    ]);
    let chat = scene.send(None, "Read notes", Permission::Auto).await;
    let sends = sim.sends();
    assert_eq!((sends.len(), reply_text(&chat).as_str()), (3, "It says first line."));
    for again in &sends[1..] {
        assert_eq!(again.conversation.as_deref(), Some(format!("c_{CONV}").as_str()), "the conversation Google opened");
        assert_eq!(again.prompt.matches("first line").count(), 1, "{}", again.prompt);
    }
    assert_eq!(sim.calls().len(), 1);
    assert_eq!(chat.messages.last().unwrap().tools.len(), 1);
    until("Google stopped it", || sim.aborted().len() == 2).await;
    assert!(sim.deleted().is_empty() && chat.previous_urls.is_empty());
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

/// A message from the box over other programs (ask.rs) becomes a new chat that starts at once, or after the reply that
/// runs now. It never starts in Auto or Full access, as no new chat does by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_from_anywhere_starts_a_new_chat() {
    let scene = Scene::new().await;
    let _runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![gated(CONV, REPLY, "ask", "First."), answer("5c0ffee1", "Second.")]);
    let ask = |text: &str, permission| ask_anywhere(&scene.app, scene.project.clone(), text.into(), Some(sim::MODEL.into()), None, permission);
    for permission in [Permission::Auto, Permission::FullAccess] { assert!(ask("Hello", permission).is_err()); }
    assert!(ask("  ", Permission::Ask).is_err());
    let first = ask("What is due today?", Permission::Ask).unwrap();
    assert_eq!(first["waits"], false);
    until("the first starts", || sim.sends().len() == 1).await;
    let second = ask("And tomorrow?", Permission::Plan).unwrap();
    assert_eq!(second["waits"], true, "it says that it waits");
    assert_ne!(first["chat"], second["chat"]);
    sim.open("ask");
    let done = |id: &Value| store::chat(id.as_str().unwrap()).unwrap().messages.last().is_some_and(|m| m.done.is_some());
    until("both answered", || done(&first["chat"]) && done(&second["chat"])).await;
    let chat = |id: &Value| store::chat(id.as_str().unwrap()).unwrap();
    assert_eq!((chat(&first["chat"]).permission, chat(&second["chat"]).permission), (Some(Permission::Ask), Some(Permission::Plan)));
    assert_eq!(chat(&first["chat"]).messages[0].text, "What is due today?");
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

/// A message that meets Google's reading of old tool lists may never get a reply (2026-12-27).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_message_goes_out_while_a_tool_list_is_old() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relays = [0, 1].map(|entry| crate::server::test_relay(&state, entry));
    let old = || (0..2).for_each(|i| state.lock().unwrap().read_tools_ago(i, Duration::from_secs(299)));
    old();
    let sim = Sim::install(vec![answer(CONV, "One."), answer(CONV, "Two."), answer(CONV, "Three.")]);
    let order = |sim: &Sim| sim.steps().into_iter().filter(|s| s == "warm_tools" || s == "start_turn").collect::<Vec<_>>();
    let chat = scene.send(None, "First", Permission::Auto).await;
    scene.send(Some(&chat.id), "Right after", Permission::Auto).await;
    assert_eq!(order(&sim), ["warm_tools", "start_turn", "start_turn"], "a second message soon after finds them fresh");
    assert_eq!(sim.warmed(), [[0, 1]], "every connected entry, not only the one the message uses");
    old();
    scene.send(Some(&chat.id), "Later", Permission::Auto).await;
    assert_eq!(order(&sim)[3..], ["warm_tools", "start_turn"]);

    // Stop meanwhile: the message never left.
    old();
    sim.leave_unread(9);
    let running = scene.spawn(scene.start(Some(&chat.id), "Stopped", Permission::Auto));
    until("Google is asked", || sim.warmed().len() == 3).await;
    chat_stop(None);
    running.await.unwrap();
    assert_eq!(sim.sends().len(), 3);
}

/// Progravity on another computer has linked itself to the account: the app of the same name leads there. One with a new
/// ID through which Google does reach this computer is taken as ours.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_does_not_go_to_the_app_of_another_computer() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = crate::server::test_relay(&state, 0);
    state.lock().unwrap().own_connector(0, "the-one-before");
    let sim = Sim::install(vec![answer(CONV, "One."), answer(CONV, "Two.")]);
    sim.leave_unread(1);
    let chat = scene.send(None, "First", Permission::Auto).await;
    let error = chat.messages[1].error.clone().unwrap();
    assert!(error.contains("another computer") && error.contains("Link again"), "{error}");
    assert!(sim.sends().is_empty() && crate::relay::current(&scene.app).relay_notes.elsewhere);
    let chat = scene.send(Some(&chat.id), "Again", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "One.", "Google read the tools here");
    assert!(!crate::relay::current(&scene.app).relay_notes.elsewhere);

    // The user takes the place back: the entry is linked again.
    state.lock().unwrap().live[0].elsewhere = true;
    state.lock().unwrap().link_again();
    assert!(*state.lock().unwrap().live[0].repair.borrow());
    state.lock().unwrap().live[0].repair.send_replace(false);
}

/// Live 2026-12-30: the main entry's relay dropped while Google read its tool list, the message went out without
/// tools, and Gemini answered that it had hit a tool-call limit. Now it waits for the entry and has the list read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_waits_for_its_entry_and_a_list_google_could_not_read() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    state.lock().unwrap().live[0].origin = None;
    let relay = crate::server::test_relay(&state, 0);
    state.lock().unwrap().read_tools_ago(0, Duration::from_secs(301));
    let sim = Sim::install(vec![answer(CONV, "One.")]);
    sim.leave_unread(1);
    let running = scene.spawn(scene.start(None, "First", Permission::Auto));
    until("Google is asked", || sim.warmed().len() == 1).await;
    drop(relay);
    tokio::time::sleep(Duration::from_secs(13)).await;
    assert!(sim.sends().is_empty(), "nothing goes out while the entry is away");
    let _relay = crate::server::test_relay(&state, 0);
    running.await.unwrap();
    assert_eq!(sim.warmed(), [[0], [0]], "back, the list is asked for again");
    assert_eq!(sim.sends().len(), 1);
}

/// While Gemini thinks, the running reply gets one plain line of it: also after a step, never beside new
/// text, never again once something came after it, and nothing of it is saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_newest_thought_is_shown_as_one_line_until_text_or_a_step_comes() {
    use tauri::Listener;
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let one = "**Reading the notes**\n\nI will open [notes.txt](https://example.com) first.\n\n";
    let two = format!("{one}**Planning the answer**\n\nIt has one line.\n\n");
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL).thoughts("**Read")]), d.chunk(&[frame().thoughts(one)])];
    events.extend(tool_call(&mut d, &frame().thoughts(one), 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.push(d.chunk(&[frame().thoughts(&format!("{one}It is short.\n\n"))]));
    events.push(d.chunk(&[frame().thoughts(&two)]));
    events.push(d.chunk(&[frame().thoughts(&two).text("It says first line.")]));
    events.push(d.chunk(&[frame().thoughts(&format!("{two}And that is all.\n\n")).text("It says first line.").token("t1").done()]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    let seen = std::sync::Arc::new(Mutex::new(vec![]));
    let heard = seen.clone();
    let listener = scene.app.listen_any("chat", move |e| {
        let p: Value = serde_json::from_str(e.payload()).unwrap();
        assert!(p.get("thoughts").is_none(), "the whole text stays in the core: {p}");
        if p.get("segments").is_some() { heard.lock().unwrap().push((p["status"].as_str().unwrap().to_owned(), p["thought"].as_str().map(str::to_owned))); }
    });
    let chat = scene.send(None, "What do the notes say?", Permission::Auto).await;
    scene.app.unlisten(listener);

    let line = |status: &str, thought: Option<&str>| (status.to_owned(), thought.map(str::to_owned));
    assert_eq!(*seen.lock().unwrap(), [line("Thinking", None), line("Thinking", Some("Reading the notes")), line("Thinking", None),
        line("Thinking", Some("Planning the answer")), line("Writing", None), line("Thinking", None)]);
    assert_eq!((sim.sends().len(), reply_text(&chat).as_str()), (1, "It says first line."));
    assert!(!serde_json::to_string(&chat).unwrap().contains("Planning"), "thoughts are never saved");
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
async fn a_failed_consent_hop_keeps_the_text_before_the_card() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let _sim = Sim::install(vec![
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL)
            .text("Before the card.\n\nhttp://googleusercontent.com/action_card_content/286f86c1")
            .card(card(&title, "write file", "* path: new.txt\n* content: hello")).token("t1").done()])]),
        Reply::Refuse(json!({ "ok": false, "stage": "uplink", "ofs0Status": 400 })),
    ]);
    let chat = scene.send(None, "Write a file", Permission::FullAccess).await;
    assert!(chat.messages.last().unwrap().error.is_some());
    assert_eq!(reply_text(&chat), "Before the card.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_card_is_answered_always_allow() {
    use tauri::Listener;
    let scene = Scene::new().await;
    let writing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = writing.clone();
    let listener = scene.app.listen("chat", move |event| {
        let p: Value = serde_json::from_str(event.payload()).unwrap();
        if p["status"] == "Writing" && p["blocks"] == json!([]) {
            observed.store(true, Ordering::Relaxed);
        }
    });
    let title = entry_title(&scene, 0);
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame()
            .model(sim::MODEL)
            .text(" \n\nhttp://googleusercontent.com/action_card_content/286f86c1")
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
    scene.app.unlisten(listener);
    assert!(!writing.load(Ordering::Relaxed), "a hidden consent card is not an answer");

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

/// An app of the Google account that is not Progravity's own: nobody here can check what it does, so its card gets
/// a no, in Full access too, and the reply says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_of_a_foreign_app_gets_a_no_and_the_reply_says_so() {
    let scene = Scene::new().await;
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame()
            .model(sim::MODEL)
            .card(card("Other app", "send mail", "* to: someone"))
            .token("t1")
            .done()])]),
        Reply::Stream(vec![d2.chunk(&[Frame::of(CONV, REPLY2).text("I did not send it.").token("t2").done()])]),
    ]);
    let chat = scene.send(None, "Send it", Permission::FullAccess).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].prompt, "Don't allow");
    assert_eq!(reply_text(&chat), "I did not send it.");
    let note = chat.messages.last().unwrap().account_note.clone().unwrap_or_default();
    assert!(note.contains("Other app") && note.contains("Progravity said no"), "{note}");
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
/// and title. Live 2026-12-15, one card was read as an ordinary tool, answered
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
async fn a_gemini_error_is_asked_again_in_a_fresh_chat() {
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
async fn a_gemini_error_that_stays_ends_after_the_last_try_with_a_note() {
    let scene = Scene::new().await;
    let mut script: Vec<_> = (0..=AGAIN.len()).map(|n| answer(&format!("5c0ffee{n}"), GEMINI_ERROR)).collect();
    script.push(answer(CONV, "Hello."));
    let sim = Sim::install(script);
    let chat = scene.send(None, "Say hello", Permission::FullAccess).await;

    assert_eq!((sim.sends().len(), sim.unused()), (1 + AGAIN.len(), 1));
    assert_eq!(sim.deleted().len(), AGAIN.len(), "all but the last");
    let error = chat.messages.last().unwrap().error.clone().unwrap_or_default();
    assert!(reply_text(&chat).is_empty(), "boilerplate must not turn Try again into Continue");
    assert!(error.contains("asked 6 times") && error.contains("Your chat is safe"), "{error}");
    let retry = scene.send(Some(&chat.id), "Say hello", Permission::FullAccess).await;
    let last = sim.sends().pop().unwrap();
    assert_eq!(last.conversation, None, "do not resume a conversation containing only an error");
    assert!(last.prompt.contains("Say hello"));
    assert_eq!((reply_text(&retry).as_str(), retry.messages.len()), ("Hello.", 4));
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
    assert!(sends[2].prompt.ends_with("tools are connected now, and you have a new set of tool rounds. Use the tools for this request of mine:\n\nWhat does notes.txt say?"), "{}", sends[2].prompt);
    assert!(sim.deleted().is_empty(), "an ongoing chat is never deleted");
    assert_eq!(reply_text(&chat), "It says first line.");

    // It holds on to that: the second time the message goes to a new conversation with a summary.
    let sim = Sim::install(vec![answer(CONV, NO_TOOLS), answer(CONV, NO_TOOLS), answer("5c0ffee1", "Second line.")]);
    let chat = scene.send(Some(&chat.id), "And the second line?", Permission::Auto).await;
    let sends = sim.sends();
    assert_eq!((sends.len(), sends[2].conversation.as_deref()), (3, None));
    assert!(sends[2].prompt.contains("What does notes.txt say?") && sends[2].prompt.ends_with("And the second line?"), "{}", sends[2].prompt);
    assert!(sim.deleted().is_empty(), "the old conversation stays");
    assert_eq!((reply_text(&chat).as_str(), chat.url.as_deref()), ("Second line.", Some("/app/5c0ffee1")));
}

/// Live 2026-12-27: Gemini copied one of the 48 digits in the tool's internal name wrong, Google refused the call, and
/// every later reply of the chat said that the tool does not exist.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_misspelled_tool_name_is_asked_again() {
    const WRONG: &str = "I was unable to read notes.txt because the call (custom_mcp__0123456789abcdef0123456789abcdef0123456789abcdef:read_file) returned an error stating that the function is invalid.";
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, WRONG), answer("5c0ffee1", "First line."), answer("5c0ffee1", WRONG), answer("5c0ffee1", "Still first line.")]);
    let first = scene.send(None, "What does notes.txt say?", Permission::Auto).await;
    assert_eq!((reply_text(&first).as_str(), sim.deleted()), ("First line.", vec![format!("c_{CONV}")]), "the first message starts over");
    let chat = scene.send(Some(&first.id), "And now?", Permission::Auto).await;
    let prompt = &sim.sends()[3].prompt;
    assert!(prompt.contains("failed only because its name was misspelled. The "), "{prompt}");
    assert!(sim.sends().iter().all(|s| s.prompt.contains(&format!("named exactly {}:<tool>", sim::connector_id(0)))), "the right name is in every message");
    assert_eq!(reply_text(&chat), "Still first line.");

    let says = |text: &str| json!([{ "t": "p", "c": [{ "s": text }] }]);
    assert!(misspelled(&says(WRONG), true, "", &["read_file {}\nother text".into()]));
    assert!(!misspelled(&says(WRONG), true, "", &["read_file {}\nid = custom_mcp__0123456789abcdef0123456789abcdef0123456789abcdef".into()]), "it quotes a file");
    assert!(!misspelled(&says(WRONG), true, WRONG, &[]), "it quotes the user");
    assert!(!misspelled(&says("The prefix is custom_mcp__7."), false, "", &[]));
    // Live too: it says that a tool failed, without the name it used, though no call came.
    let failed = "I wasn't able to start the subagent because the start_agent tool returned an error indicating the function call is invalid or unavailable. Because of that, I couldn't read ash.txt.";
    assert!(misspelled(&says(failed), false, "Start one subagent", &[]));
    assert!(!misspelled(&says(failed), true, "Start one subagent", &[]), "a call came, so a tool can have failed");
    assert!(!misspelled(&says(failed), false, "Why did start_agent fail?", &[]), "it answers a question about it");
    assert!(!misspelled(&says("I can use read_file and start_agent here. The build failed twice."), false, "What can you do?", &[]));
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
    assert!(!sim.steps().iter().any(|s| s == "saved_answer"));
    // Reading the tool list first has a stream of its own.
    let own = sim.closed().iter().filter(|id| !id.starts_with('w')).count();
    assert_eq!(own, 1, "the open stream is closed: {:?}", sim.closed());
    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.error.as_deref(), Some(STOPPED));
    assert_eq!(reply_text(&chat), "Partial answer");
    assert_eq!(chat.url.as_deref(), Some(format!("/app/{CONV}").as_str()), "a stopped reply keeps its chat");
}

/// Stop before the page has posted the message: Gemini never got it, so the chat does not ask what
/// became of it, and the next message can be sent at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_before_the_message_left_is_not_an_uncertain_delivery() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![Reply::OnItsWay, answer(CONV, "Hello.")]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the message on its way", || !sim.sends().is_empty()).await;
    chat_stop(Some(turn_id));
    tokio::time::timeout(Duration::from_secs(10), turn).await.expect("Stop ends the turn").unwrap();
    let reply = store::chat(&id).unwrap().messages.pop().unwrap();
    assert_eq!(reply.error.as_deref(), Some(STOPPED));
    assert_eq!(reply.receipt.unwrap().delivery, receipt::Delivery::NotSent);
    let chat = scene.send(Some(&id), "Say hello", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Hello.");
}

/// Stop while the app writes down that the message goes out now: it never left, and no chat waits for a decision.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_as_the_message_is_about_to_leave_is_not_an_uncertain_delivery() {
    use tauri::Listener;
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let listener = scene.app.listen_any("chat-receipt", move |_| { chat_stop(Some(turn_id)); });
    scene.spawn(started).await.unwrap();
    scene.app.unlisten(listener);
    let reply = store::chat(&id).unwrap().messages.pop().unwrap();
    assert_eq!((reply.error.as_deref(), reply.receipt.unwrap().delivery), (Some(STOPPED), receipt::Delivery::NotSent));
    assert!(sim.sends().is_empty());
}

/// Hooks the user approved stop running when their file changes; the next reply says so once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_says_that_the_projects_hooks_are_paused() {
    use sha2::Digest;
    let scene = Scene::new().await;
    let _sim = Sim::install(vec![answer(CONV, "One."), answer(CONV, "Two."), answer(CONV, "Three.")]);
    let file = scene.root.join(".agents/hooks.json");
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    let hooks = |command: &str| format!(r#"{{"PreToolUse":[{{"matcher":"write_file","command":"{command}"}}]}}"#);
    std::fs::write(&file, hooks("exit 2")).unwrap();
    let sha256 = sha2::Sha256::digest(std::fs::read(&file).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
    store::set_project_config_approval(&scene.project, "hooks.json", Some(sha256)).unwrap();
    let note = |chat: &store::Chat| chat.messages.last().unwrap().account_note.clone();
    let chat = scene.send(None, "First", Permission::Auto).await;
    assert_eq!(note(&chat), None);
    std::fs::write(&file, hooks("exit 0")).unwrap();
    let chat = scene.send(Some(&chat.id), "Second", Permission::Auto).await;
    assert!(note(&chat).unwrap().contains("hooks changed"), "{:?}", note(&chat));
    let chat = scene.send(Some(&chat.id), "Third", Permission::Auto).await;
    assert_eq!(note(&chat), None, "said once");
}

/// A folder beside the project is to read only until the user opens it. Then Gemini edits files, makes new ones and
/// runs commands there, the user is asked as in the project, and Undo and Put back cover it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_works_in_another_folder_that_the_user_opened() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let web = scene._dir.path().join("web");
    std::fs::create_dir_all(web.join("src")).unwrap();
    std::fs::write(web.join("src/page.txt"), "old\n").unwrap();
    // A file of the same name in the project itself stays as it is.
    std::fs::create_dir(scene.root.join("src")).unwrap();
    std::fs::write(scene.root.join("src/page.txt"), "old\n").unwrap();
    let folder = store::add_context_folder(&scene.project, &web).unwrap().context_folders[0].clone();
    let change = json!({ "context_folder": "web", "files": [{ "path": "src/page.txt", "old_string": "old", "new_string": "new" }, { "path": "src/made.txt", "content": "made\n" }] });
    let command = json!({ "context_folder": "web", "workdir": "src", "cmd": if cfg!(windows) { "Get-Content page.txt" } else { "cat page.txt" } });
    let calls = [("edit_file", change), ("exec_command", command)];
    let sim = Sim::install(vec![calls_then(&title, &calls, "Refused."), calls_then(&title, &calls, "Done.")]);

    let chat = scene.send(None, "Change the page", Permission::Auto).await;
    let steps = |chat: &store::Chat| chat.messages.last().unwrap().tools.clone();
    assert!(steps(&chat).iter().all(|s| s["ok"] == false && s["summary"] == "You may only read this folder"), "{:?}", steps(&chat));
    assert!(refusal(&sim.calls()[0].1).contains("Other folders"));

    let project = store::set_context_folder_write(&scene.project, &folder.id, true).unwrap();
    assert!(crate::agent_files::first_message(&scene.root, &project, false, None).0.contains("may also change when the task needs it: `web`"));
    let chat = scene.send(Some(&chat.id), "I opened it, go on", Permission::Auto).await;
    let done = steps(&chat);
    assert!(done.iter().all(|s| s["ok"] == true) && done[1]["detail"].as_str().unwrap().contains("new"), "{done:?}");
    let read = |root: &std::path::Path, file: &str| std::fs::read_to_string(root.join(file)).unwrap_or_default();
    assert_eq!((read(&web, "src/page.txt").as_str(), read(&web, "src/made.txt").as_str(), read(&scene.root, "src/page.txt").as_str()), ("new\n", "made\n", "old\n"));
    assert_eq!(super::work(&chat.messages[2..]).files, ["[web] src/page.txt", "[web] src/made.txt"]);

    // Also once Gemini may only read it again: Undo is the user's.
    store::set_context_folder_write(&scene.project, &folder.id, false).unwrap();
    let reply = chat.messages[3].id.clone();
    let undone = crate::tools::checkpoints::undo_edits(chat.id.clone(), reply, None).await.unwrap();
    assert_eq!((read(&web, "src/page.txt").as_str(), web.join("src/made.txt").exists(), read(&scene.root, "src/page.txt").as_str()), ("old\n", false, "old\n"));
    assert_eq!(store::chat(&chat.id).unwrap().messages[3].undone.keys().collect::<Vec<_>>(), ["[web] src/made.txt", "[web] src/page.txt"]);
    let kept = undone.iter().find_map(|f| f.kept.clone()).unwrap();
    crate::tools::checkpoints::removed::put_back(chat.id.clone(), kept.clone()).await.unwrap();
    assert_eq!((read(&web, "src/made.txt").as_str(), scene.root.join("src/made.txt").exists()), ("made\n", false));
    assert_eq!(store::chat(&chat.id).unwrap().messages[3].undone.keys().collect::<Vec<_>>(), ["[web] src/page.txt"]);

    // A folder that left the project is out of reach, for Undo too.
    store::remove_context_folder(&scene.project, &folder.id).unwrap();
    let undone = crate::tools::checkpoints::undo_edits(chat.id.clone(), chat.messages[3].id.clone(), Some(vec!["[web] src/made.txt".into()])).await.unwrap();
    assert!(undone[0].status == "error" && web.join("src/made.txt").exists());
}

/// A rule about new files counts for a new file among several edits too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_to_several_files_keeps_to_the_rules_of_each() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    std::fs::write(scene.root.join("notes.txt"), "first\n").unwrap();
    let edit = json!({ "path": "notes.txt", "old_string": "first", "new_string": "1st" });
    let both = json!({ "files": [edit, { "path": "new.txt", "content": "hello" }] });
    let _sim = Sim::install(vec![calls_then(&title, &[("edit_file", both.clone())], "Blocked."), calls_then(&title, &[("edit_file", both)], "Done.")]);
    let same = |text: &str| assert_eq!((std::fs::read_to_string(scene.root.join("notes.txt")).unwrap().as_str(), scene.root.join("new.txt").exists()), (text, text == "1st\n"));
    let summary = |chat: &store::Chat| { let step = &chat.messages.last().unwrap().tools[0]; (step["ok"] == true, step["summary"].as_str().unwrap().to_owned()) };

    let rule = |id: &str| crate::permissions::PermissionRule { id: id.into(), effect: crate::permissions::RuleEffect::Deny, kind: crate::permissions::RuleKind::Tool, pattern: "write_file".into() };
    store::update_project_rules(&scene.project, |rules| { rules.push(rule("rule00000001")); Ok(true) }).unwrap();
    let chat = scene.send(None, "Change both", Permission::Auto).await;
    assert!(!summary(&chat).0 && summary(&chat).1.contains("Blocked by permission rule"), "{:?}", summary(&chat));
    same("first\n");

    store::update_project_rules(&scene.project, |rules| { rules.clear(); Ok(true) }).unwrap();
    let chat = scene.send(Some(&chat.id), "Now", Permission::Auto).await;
    assert_eq!(summary(&chat), (true, "+2 −1".into()));
    same("1st\n");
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
    let _relay = [0,1].map(|i| crate::server::test_relay(&state, i));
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
    sim.forgets_plans();
    let parent = scene.send(None, "Read notes.txt with a subagent", Permission::Auto).await;
    crate::connect::status(&scene.app, "connected");
    let job = agents::test_start(&scene.app, &parent.id, &scene.project, "Read notes.txt", Permission::Auto, sim::MODEL);
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    let deadline = Instant::now() + Duration::from_secs(20);
    let done = loop {
        let j = agents::test_job(&job).unwrap();
        if j.finished.is_some() { break j; }
        assert!(Instant::now() < deadline, "the subagent never finished: {:?} {:?}", j.status, agents::test_waiting(&job));
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    dispatcher.abort();
    agents::test_clear();

    let sends = sim.sends();
    assert_eq!(sends.len(), 3, "the worker goes on in its own conversation");
    assert_eq!(sends[2].conversation.as_deref(), Some("c_5c0ffee9"));
    assert!(sends[2].prompt.contains("Go on with your task from where it stopped."), "{}", sends[2].prompt);
    assert_eq!(sim.calls().len(), 1, "nothing ran twice");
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

// ---- Live checks as scenarios ----

/// Wait until `ok`, failing with `what` after a minute: a build beside the tests can hold everything up for many seconds,
/// and only a test that fails waits so long. `PROGRAVITY_UNTIL` sets other seconds, to look for a fault.
async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let most = std::env::var("PROGRAVITY_UNTIL").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let (began, real) = (tokio::time::Instant::now(), std::time::Instant::now());
    let deadline = began + Duration::from_secs(most);
    while !ok() {
        // A paused clock runs as fast as nobody works, while files and sockets take real time: 20 times as fast at most.
        std::thread::sleep((began.elapsed() / 20).saturating_sub(real.elapsed()));
        if tokio::time::Instant::now() >= deadline {
            let log = crate::log::snapshot();
            panic!("timed out: {what}\n{}", log[log.len().saturating_sub(40)..].join("\n"));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The app read when the limit resets. The simulator's usage may drop only after that, as Google's does.
async fn reset_known() { until("the reset is known", || !interaction::holding() || interaction::held_until().is_some()).await; }

/// No turn holds a page any more (a turn the queue started runs in the background).
/// No reply runs, and every subagent whose reply ended has heard how (that comes just after the run ends).
fn idle() -> bool {
    let runs = RUN.lock().unwrap().iter().all(Option::is_none);
    runs && !agents::test_any_running()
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
    assert!(sends[2].prompt.contains("Last part of your reply:\nHalf an"), "it says what was cut off: {}", sends[2].prompt);
    assert!(sim.deleted().is_empty(), "an ongoing chat is never deleted");
    assert_eq!(chat.messages.len(), 6, "both attempts stay in the history");
    assert_eq!(reply_text(&chat), "Hello there.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

/// Try again after the chat's first reply dropped, before any continuation token. When Google does not stop that
/// reply, the message goes to a new Gemini chat with a handoff (`handoff::prepare_legacy_hollow`). Otherwise it stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn try_again_after_a_dropped_first_reply_hands_off_to_a_new_chat() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![
        Reply::Stream(vec![Downlink::new().chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("TypeError".into())]),
        answer(CONV, "Hello there."),
    ]);
    let first = scene.send(None, "Say hello", Permission::Auto).await;
    let chat = scene.send(Some(&first.id), "Say hello", Permission::Auto).await;
    assert_eq!(sim.sends()[1].conversation.as_deref(), Some(format!("c_{CONV}").as_str()));
    assert!(chat.messages[2].handoff.is_none() && chat.url.as_deref() == Some(&format!("/app/{CONV}")));
    drop(sim);

    let mut d = Downlink::new();
    let sim = Sim::install(vec![
        Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Half an")]), Ev::Fail("TypeError".into())]),
        answer("5c0ffee1", "Hello there."),
    ]);
    sim.refuse_aborts();
    let first = scene.send(None, "Say hello", Permission::Auto).await;
    until("Google answered", || sim.aborted().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let chat = scene.send(Some(&first.id), "Say hello", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "one more request");
    assert_eq!(sends[1].conversation, None);
    let user = &chat.messages[chat.messages.len() - 2];
    assert_eq!(user.handoff.as_ref().map(|h| h.reason), Some(handoff::Reason::Recovery));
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

/// Google ends a reply after eleven rounds of tool calls and does not say so. The results of the two before the last do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_hears_when_its_tool_rounds_run_out() {
    let _settings = crate::api::test_settings(|s| s.wake_chats = true);
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut stream = vec![d.chunk(&[frame().model(sim::MODEL).text("Reading.")])];
    for _ in 0..11 {
        stream.push(d.chunk(&[frame().text("Reading.").tool(0, &title, 1)]));
        stream.push(Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) });
        stream.push(d.chunk(&[frame().text("Reading.").tool(0, &title, 4)]));
        stream.push(Ev::Wait(Duration::from_millis(300)));
    }
    stream.push(d.chunk(&[frame().text("Reading.It has one line.").token("t1").done()]));
    // The limit is no end of the task: with no plan on record, Gemini is asked once more, and then it is.
    let _runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![Reply::Stream(stream), answer(CONV, "It has one line. Nothing is left.")]);
    let id = scene.send(None, "Read notes.txt often", Permission::Auto).await.id;
    until("it was asked", || store::chat(&id).unwrap().messages.len() == 4 && idle()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(sim.sends().len(), 2);
    assert!(sim.sends()[1].prompt.contains("no plan says whether the task is done"), "{}", sim.sends()[1].prompt);
    let left: Vec<_> = sim.calls().iter().map(|c| {
        let said = c.1.to_string();
        (1..=11).find(|n| said.contains(&format!("after about {n} more round")))
    }).collect();
    assert_eq!(left, [vec![None; 8], vec![Some(2), Some(1), None]].concat());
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
#[tokio::test(start_paused = true)]
async fn a_message_held_at_the_usage_limit_goes_after_the_reset() {
    let scene = Scene::new().await;
    let runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![gated(CONV, REPLY, "queue", LIMIT_TEXT), answer(CONV, "Then this.")]);
    sim.pause_wall_time();
    let reset = store::now() + 300_000;
    let id = limit_with_a_queued_message(&scene, &sim, reset).await;
    assert!(interaction::holding());
    assert_eq!(interaction::held_until(), Some(reset));
    assert_eq!(paused(&id), None, "a hold is not a pause");
    sim.set_usage(sim::usage(20, None));
    tokio::time::advance(Duration::from_secs(240)).await;
    assert_eq!(sim.sends().len(), 1, "nothing goes during the hold");
    tokio::time::advance(Duration::from_secs(125)).await;
    until("the held message went", || sim.sends().len() == 2).await;
    let sent_at = store::now();
    until("its turn ended", || idle() && store::chat(&id).unwrap().messages.len() == 4).await;
    drop(runner);
    let chat = store::chat(&id).unwrap();

    assert!(sent_at >= reset + interaction::RESET_MARGIN_MS, "not before the reset and its margin");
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

/// A finished answer survives a failed final save: it is shown from memory, and a later try writes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_answer_survives_a_failed_final_save() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![gated(CONV, REPLY, "save", "Hello there.")]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("save")).await;
    let file = scene._dir.path().join("chats.json");
    store::refuse_saves_for_test(&file, true);
    sim.open("save");
    turn.await.unwrap();

    let chat = store::chat(&id).unwrap();
    assert_eq!(reply_text(&chat), "Hello there.", "the answer the user watched is still there");
    assert_eq!(chat.messages.last().unwrap().error, None);
    assert!(chat.messages.last().unwrap().done.is_some());
    let on_disk = || store::saved_for_test(&file).to_string().contains("Hello there.");
    assert!(!on_disk(), "the write failed");
    store::refuse_saves_for_test(&file, false);
    until("the answer was saved by itself", on_disk).await;
}

/// The file could not be written from before the first word on: the proof that Gemini has the message
/// is kept in memory, so the whole answer is no uncertain delivery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_is_never_uncertain_because_its_proof_could_not_be_saved() {
    let scene = Scene::new().await;
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![Ev::Gate("first word"), d.chunk(&[frame().model(sim::MODEL).text("Hello there.").token("t1").done()])])]);
    let started = scene.start(None, "Say hello", Permission::Auto);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the message was sent", || sim.waiting_at("first word")).await;
    let file = scene._dir.path().join("chats.json");
    store::refuse_saves_for_test(&file, true);
    sim.open("first word");
    turn.await.unwrap();
    store::refuse_saves_for_test(&file, false);

    let chat = store::chat(&id).unwrap();
    assert_eq!(reply_text(&chat), "Hello there.");
    assert_eq!(chat.messages.last().unwrap().error, None);
}

/// Quit mid-reply: the chats as they were on disk while Gemini was still answering.
async fn quit_mid_reply(scene: &Scene, sim: &Sim) -> (String, std::path::PathBuf) {
    let started = scene.start(None, "Write a long answer", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("quit")).await;
    let saved = store::copy_for_test(&scene._dir.path().join("chats.json"), &scene._dir.path().join("quit"));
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
    crate::gemini::hollow::forget_stopped(); // The new session cannot know.
    assert_eq!(listed_interrupted(), std::slice::from_ref(&id), "the start-up card lists the cut-off chat");
    let chat = scene.send(Some(&id), "Continue where you stopped.", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends.len(), 2, "Resume is one request");
    // The conversation was acknowledged but no continuation was saved.
    assert_eq!(sends[1].conversation, None);
    assert!(sends[1].prompt.contains("Continue where you stopped."));
    assert!(sends[1].prompt.contains("Write a long answer"), "the new chat learns what was asked");
    assert_eq!(chat.messages[2].handoff.as_ref().map(|h| h.reason), Some(handoff::Reason::Recovery));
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
        c.messages.last_mut().unwrap().tokens = Some(950_000);
        Ok(())
    })
    .unwrap();
    let before = crate::tokens::chat(store::context_share(&first.id).unwrap().0, false);
    assert!(before["tokens"].as_u64().unwrap() > 900_000);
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

/// The figures move while Gemini works, with one small read for new steps and none while nothing happened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_moves_while_gemini_works() {
    let scene = Scene::new().await;
    std::fs::write(scene.root.join("notes.txt"), "one line").unwrap();
    let (title, mut down, base) = (entry_title(&scene, 0), Downlink::new(), Frame::of(CONV, REPLY));
    let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("start")];
    events.extend(tool_call(&mut down, &base, 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.push(Ev::Gate("read"));
    events.push(down.chunk(&[base.text("Done.").token("t1").done()]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    let reads = || sim.steps().iter().filter(|s| *s == "fetch_usage").count();
    let used = || USAGE.lock().unwrap()["current"]["used"].clone();
    let started = scene.start(None, "Read it", Permission::Auto);
    let turn = scene.spawn(started);
    until("the reply runs", || sim.waiting_at("start")).await;
    sim.set_usage(sim::usage(12, None));
    follow_usage(&scene.app, true).await;
    assert_eq!((reads(), used()), (1, json!(12)));
    follow_usage(&scene.app, true).await;
    assert_eq!(reads(), 1, "no step ended since");
    sim.open("start");
    until("the step ran", || sim.waiting_at("read")).await;
    sim.set_usage(sim::usage(15, None));
    follow_usage(&scene.app, false).await;
    assert_eq!((reads(), used()), (1, json!(12)), "the window is hidden, and the last read is new");
    follow_usage(&scene.app, true).await;
    assert_eq!((reads(), used()), (2, json!(15)));
    sim.set_usage(sim::usage(16, None));
    sim.open("read");
    turn.await.unwrap();
    assert_eq!((reads(), used()), (3, json!(16)), "the end of a reply is always read");
    follow_usage(&scene.app, true).await;
    assert_eq!(reads(), 3, "nothing runs any more");
}

/// Live check: an account switch while messages wait. The queued message never goes on the
/// other account; switching back and resuming sends it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_messages_go_out_as_one() {
    let scene = Scene::new().await;
    let _runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![gated(CONV, REPLY, "ask", "Done."), answer(CONV, "Both done."), answer(CONV, "And that.")]);
    let started = scene.start(None, "Begin", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("ask")).await;
    assert!(interaction::join_queued(&id).is_err(), "nothing waits");
    for text in ["Fix the title", "Then the footer"] { interaction::queue_message(turn_id, text).unwrap(); }
    // Another mode keeps its own reply.
    {
        let mut runs = RUN.lock().unwrap();
        interaction::enqueue_send(&scene.app, scene.turn(Some(&id), "Only look", Permission::Plan), vec![], &mut runs).unwrap();
    }
    interaction::join_queued(&id).unwrap();
    assert_eq!(queued(&id).0, ["Fix the title\n\nThen the footer", "Only look"]);
    assert!(interaction::join_queued(&id).is_err());
    sim.open("ask");
    turn.await.unwrap();
    until("both went", || store::chat(&id).unwrap().messages.len() == 6 && idle()).await;
    let asked: Vec<_> = store::chat(&id).unwrap().messages.iter().filter(|m| m.role == "user").map(|m| m.text.clone()).collect();
    assert_eq!((asked[1].as_str(), sim.sends().len()), ("Fix the title\n\nThen the footer", 3));
}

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
    // One attachment folder per simulator process.
    attach::init(std::path::PathBuf::from(crate::test_dir::home()).join("sim-attachments"));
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
    attach::init(std::path::PathBuf::from(crate::test_dir::home()).join("sim-attachments"));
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

// ---- Release smoke checks as scenarios ----

/// The ids of the approvals waiting on the main page.
fn asks() -> Vec<u64> {
    RUN.lock().unwrap()[0].as_ref().map_or(vec![], |r| r.asks.iter().map(|a| a.id).collect())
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

/// Release smoke "Late call": Stop while Gemini is still preparing a call, then a new turn in the same
/// chat. The stopped turn's call arrives during the new turn and is refused without an approval.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_call_from_a_stopped_turn_is_refused_in_the_next_turn() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let late = json!({ "path": "late.txt", "content": "from the stopped turn" });
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame().model(sim::MODEL).text("Writing.").tool(0, &title, 1)]), Ev::Hang]),
        Reply::Stream([
            vec![d2.chunk(&[Frame::of(CONV, REPLY2).model(sim::MODEL)]), Ev::Call { entry: 0, tool: "write_file".into(), args: late }],
            tool_call(&mut d2, &Frame::of(CONV, REPLY2), 0, &title, "read_file", json!({ "path": "notes.txt" })),
            vec![d2.chunk(&[Frame::of(CONV, REPLY2).text("Nothing was written.").token("t2").done()])],
        ].concat()),
    ]);
    let started = scene.start(None, "Write late.txt", Permission::Ask);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the call was announced", || sim.steps().iter().filter(|s| *s == "drain_stream").count() > 2).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    let chat = scene.send(Some(&id), "What happened?", Permission::Ask).await;

    let calls = sim.calls();
    assert_eq!(calls.len(), 2);
    assert!(refusal(&calls[0].1).contains("No single running chat"), "{}", calls[0].1);
    assert_eq!((calls[1].0.as_str(), &calls[1].1["result"]["isError"]), ("read_file", &json!(false)), "the new reply's own call is not refused for the old one: {}", calls[1].1);
    assert!(asks().is_empty(), "the late call never asked");
    assert!(!scene.root.join("late.txt").exists(), "the stopped turn's call never ran");
    assert_eq!(chat.messages[1].error.as_deref(), Some(STOPPED));
    assert_eq!(reply_text(&chat), "Nothing was written.");
    crate::binding::forget_owed();
}

/// Release smoke "Denied approval": the file stays and Gemini is told the user said no.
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

/// The user allows a call right away, but the file it replaces was deleted while the card was up: it stays deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_allowed_write_does_not_bring_back_a_deleted_file() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![calls_then(&entry_title(&scene, 0), &[("read_file", json!({ "path": "notes.txt" })),
        ("write_file", json!({ "path": "notes.txt", "content": "new\n" }))], "It is gone.")]);
    let started = scene.start(None, "Rewrite notes.txt", Permission::Ask);
    let turn = scene.spawn(started);
    until("the approval card is up", || !asks().is_empty()).await;
    std::fs::remove_file(scene.root.join("notes.txt")).unwrap();
    approve(asks()[0], true, None);
    turn.await.unwrap();
    assert!(refusal(&sim.calls()[1].1).contains("was removed while this write waited"), "{:?}", sim.calls());
    assert!(!scene.root.join("notes.txt").exists());
}

/// Release smoke "Cancelled approval": Stop while the card waits closes it; the file stays.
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

/// Release smoke "Restart with a queued turn": quit while a turn runs with a second message queued. After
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
    let saved = store::copy_for_test(&scene._dir.path().join("chats.json"), &scene._dir.path().join("quit"));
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

/// Release smoke "Undo with an outside save": Gemini edits a file, the user saves the same file in an
/// editor, then presses Undo. Undo refuses and the file keeps the user's text; only the
/// explicit choice of that file (the UI's "Replace anyway") puts the original back.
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

    let files = crate::tools::checkpoints::undo_edits(chat.id.clone(), reply.clone(), None).await.unwrap();
    assert_eq!(files.iter().map(|f| f.status).collect::<Vec<_>>(), ["conflict"], "Undo refuses");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "the user's line\n", "the file keeps the user's text");
    let files = crate::tools::checkpoints::undo_edits(chat.id.clone(), reply, Some(vec!["notes.txt".into()])).await.unwrap();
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

/// Release smoke "Stop with a command running": Stop ends the command's whole process tree, and its
/// completion is reported once, in the next turn, and never again. On Windows this is the Job
/// Object check of the release smoke test (`Get-Process ping` shows nothing), by hand.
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
        assert_eq!(std::fs::read_to_string(scene.root.join("notes.txt")).unwrap(), "1st line two\n", "ordered: {ordered}: {:?}", sim.calls());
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
/// (`hollow.js` `streams`), the run slots, the hollow stream maps, and the watch subscriptions on
/// recovery and on each page's idle timer.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    page_streams: usize,
    run_slots: usize,
    in_flight: usize,
    page_slots: usize,
    recovery_listeners: usize,
    idle_listeners: [usize; PAGES],
}

fn held(sim: &Sim) -> Held {
    Held {
        page_streams: sim.open_streams(),
        run_slots: RUN.lock().unwrap().iter().filter(|r| r.is_some()).count(),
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
    assert_eq!((base.page_streams, base.run_slots, base.in_flight), (0, 0, 0), "{base:?}");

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
    assert!(running.page_streams == 1 && running.run_slots == 1 && running.page_slots == 1, "a running turn holds its stream: {running:?}");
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
#[tokio::test(start_paused = true)]
async fn messages_moved_across_chats_during_the_hold_go_in_the_new_order_after_the_reset() {
    let scene = Scene::new().await;
    let runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![
        gated(CONV, REPLY, "queue", LIMIT_TEXT),
        answer("5c0ffeeb", "From B."),
        answer(CONV, "Second from A."),
        answer(CONV, "First from A."),
    ]);
    sim.pause_wall_time();
    let reset = store::now() + 300_000;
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
    tokio::time::advance(Duration::from_secs(240)).await;
    assert_eq!(sim.sends().len(), 1, "nothing goes during the hold, moved or not");
    tokio::time::advance(Duration::from_secs(125)).await;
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

/// Gemini's usage limit with a second account and an accepted switch: the turn really goes on there,
/// in a new Gemini chat that gets the history, and its reply says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_on_one_account_is_answered_on_the_other() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hi."), answer(CONV, LIMIT_TEXT), answer("5c0ffee1", "Hello from here."), answer("5c0ffee1", "Still here.")]);
    let first = scene.send(None, "Hi", Permission::Auto).await;
    let accounts = crate::accounts::test_second_account(&scene.app);
    let chat = scene.send(Some(&first.id), "Say hello", Permission::Auto).await;
    let active = crate::accounts::active_id(&scene.app);
    let next = scene.send(Some(&first.id), "And now?", Permission::Auto).await;
    drop(accounts);

    let sends = sim.sends();
    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.error, None);
    assert_eq!(sends.len(), 4, "the turn was sent again on the other account, once");
    assert_eq!(sends[2].conversation, None);
    assert!(sends[2].prompt.contains("Context handoff") && sends[2].prompt.ends_with("Say hello"), "{}", sends[2].prompt);
    assert_eq!(chat.messages.len(), 4, "the same message and reply");
    assert!(reply.account_note.as_deref().is_some_and(|n| n.starts_with("Continued on Account 2.")), "{:?}", reply.account_note);
    assert_eq!(reply_text(&chat), "Hello from here.");
    assert_eq!((chat.account_id.as_str(), chat.url.as_deref()), (active.as_str(), Some("/app/5c0ffee1")));
    assert!(!interaction::holding(), "nothing waits for the first account's reset");
    assert_eq!(sends[3].conversation.as_deref(), Some("c_5c0ffee1"));
    assert_eq!(reply_text(&next), "Still here.");
}

/// A chat back from the bin: its conversation is gone, so the next message starts a new one, and Gemini
/// gets a summary of what the chat holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_back_from_the_bin_goes_on_in_a_new_conversation() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "The port is 8080."), answer("5c0ffee1", "Still 8080."), answer("5c0ffee1", "Yes.")]);
    let chat = scene.send(None, "Which port does it use?", Permission::Auto).await;
    store::bin_chat(&chat.id).unwrap();
    assert!(start_turn(&scene.app, scene.turn(Some(&chat.id), "Hello?", Permission::Auto), Pick::User).is_err(), "it is not in the app");
    bin::restore(std::slice::from_ref(&chat.id)).unwrap();
    let back = scene.send(Some(&chat.id), "And now?", Permission::Auto).await;
    let next = scene.send(Some(&chat.id), "Sure?", Permission::Auto).await;

    let sends = sim.sends();
    assert_eq!(sends[1].conversation, None);
    for words in ["Context handoff", "Which port does it use?", "The port is 8080."] { assert!(sends[1].prompt.contains(words), "{}", sends[1].prompt); }
    assert_eq!((back.messages.len(), back.url.as_deref()), (4, Some("/app/5c0ffee1")));
    assert_eq!(back.messages[2].handoff.as_ref().unwrap().detached, Some(store::Detached::Bin));
    assert_eq!(sends[2].conversation.as_deref(), Some("c_5c0ffee1"), "from then on as any chat");
    assert_eq!(reply_text(&next), "Yes.");
}

/// A second reply that writes a file and more text, then waits at gate `cut`.
fn writes_then_waits(scene: &Scene) -> Reply {
    let title = entry_title(scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL).text("Writing the file.")])];
    events.extend(tool_call(&mut d, &frame().text("Writing the file."), 0, &title, "write_file", json!({ "path": "new.txt", "content": "hello" })));
    events.push(d.chunk(&[frame().text("Writing the file.Now I check the second")]));
    events.push(Ev::Gate("cut"));
    events.push(Ev::Hang);
    Reply::Stream(events)
}

/// A reply cut off after the chat's first one leaves the older continuation token, so the next
/// message says what was asked, what ran and how far the text came. Once: a finished reply ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_message_after_a_stopped_reply_says_what_was_cut_off() {
  for refused in [false, true] {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hi."), writes_then_waits(&scene), answer(CONV, "Done."), answer(CONV, "Yes.")]);
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    if refused { sim.refuse_aborts(); }
    let started = scene.start(Some(&id), "Create new.txt and check it", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("cut")).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    if refused { tokio::time::sleep(Duration::from_millis(100)).await; }
    scene.send(Some(&id), "Continue where you stopped.", Permission::Auto).await;
    scene.send(Some(&id), "And now?", Permission::Auto).await;

    let sends = sim.sends();
    let prompt = &sends[2].prompt;
    assert_eq!(sends[2].conversation, (!refused).then(|| format!("c_{CONV}")), "Google may still write there unless it said that it stopped");
    assert_eq!(sim.calls().len(), 1, "Continue did not repeat the write");
    for part in ["Create new.txt and check it", "write_file new.txt", "Now I check the second"] {
        assert!(prompt.contains(part), "{part:?} is missing: {prompt}");
    }
    assert!(prompt.ends_with("Continue where you stopped."), "{prompt}");
    assert!(!sends[3].prompt.contains("Create new.txt and check it"), "told once: {}", sends[3].prompt);
    crate::binding::forget_owed();
  }
}

/// The same after a quit in the middle of a later reply: what was saved goes with Resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_after_a_quit_in_a_later_reply_says_what_was_cut_off() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hi."), writes_then_waits(&scene), answer(CONV, "Done.")]);
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    let started = scene.start(Some(&id), "Create new.txt and check it", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("cut")).await;
    let saved = store::copy_for_test(&scene._dir.path().join("chats.json"), &scene._dir.path().join("quit"));
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    store::load(saved).unwrap();
    assert_eq!(listed_interrupted(), std::slice::from_ref(&id));
    scene.send(Some(&id), "Continue where you stopped.", Permission::Auto).await;

    let prompt = sim.sends()[2].prompt.clone();
    assert!(prompt.contains("Create new.txt and check it") && prompt.contains("write_file new.txt"), "{prompt}");
    crate::binding::forget_owed();
}

/// Gemini refuses a message at its usage limit before any reply: it was not delivered, so nothing asks
/// the user to settle it, and the messages queued behind it go after the reset.
#[tokio::test(start_paused = true)]
async fn a_limit_before_any_reply_is_no_uncertain_delivery_and_the_queue_goes_after_the_reset() {
    let scene = Scene::new().await;
    let runner = QueueRunner::start(&scene);
    let mut d = Downlink::new();
    let sim = Sim::install(vec![Reply::Stream(vec![Ev::Gate("queue"), d.status_error(8, "RESOURCE_EXHAUSTED")]), answer(CONV, "Then this.")]);
    sim.pause_wall_time();
    let id = limit_with_a_queued_message(&scene, &sim, store::now() + 300_000).await;
    let refused = store::chat(&id).unwrap();
    assert!(interaction::holding(), "queued messages wait for the reset");
    assert_eq!(delivery(&refused), receipt::Delivery::NotSent);
    let error = refused.messages.last().unwrap().error.clone().unwrap();
    assert!(error.starts_with("Gemini usage limit: "), "{error}");
    sim.set_usage(sim::usage(20, None));
    tokio::time::advance(Duration::from_secs(365)).await;
    until("the queued message went after the reset", || sim.sends().len() == 2).await;
    until("its turn ended", || idle() && store::chat(&id).unwrap().messages.len() == 4).await;
    drop(runner);

    assert!(sim.sends()[1].prompt.contains("And then?"));
    assert_eq!(reply_text(&store::chat(&id).unwrap()), "Then this.");
}

/// A limit met by an automatic retry counts like one met by the message itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_during_a_retry_holds_the_queue() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![gated(CONV, REPLY, "queue", NO_TOOLS), answer("5c0ffee1", LIMIT_TEXT)]);
    let reset = store::now() + 60 * 60 * 1000;
    let id = limit_with_a_queued_message(&scene, &sim, reset).await;
    let (held, until) = (interaction::holding(), interaction::held_until());
    interaction::clear_hold(&scene.app);

    assert_eq!(sim.sends().len(), 2);
    let error = store::chat(&id).unwrap().messages.last().unwrap().error.clone().unwrap();
    assert!(error.starts_with("Gemini usage limit: "), "{error}");
    assert!(held, "held until the reset, not paused as an error");
    assert_eq!((until, paused(&id)), (Some(reset), None));
}

/// Two subagents at the usage limit: the first request that meets it stops the other from being sent,
/// both wait, and both run after the reset.
#[tokio::test(start_paused = true)]
async fn subagents_wait_at_the_usage_limit_and_run_after_the_reset() {
    let scene = Scene::new().await;
    let _quiet = crate::api::test_settings(|s| s.wake_chats = false); // no report of their own
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = [0,1].map(|i| crate::server::test_relay(&state, i));
    let sim = Sim::install(vec![answer(CONV, "I'll ask two subagents."), answer("5c0ffee7", LIMIT_TEXT), answer("5c0ffee8", "One."), answer("5c0ffee9", "Two.")]);
    let parent = scene.send(None, "Use two subagents", Permission::Auto).await;
    let runner = QueueRunner::start(&scene);
    sim.pause_wall_time();
    let reset = store::now() + 300_000;
    sim.set_usage(sim::usage(100, Some(reset)));
    let one = agents::test_start(&scene.app, &parent.id, &scene.project, "First task", Permission::Auto, sim::MODEL);
    let two = agents::test_add(&one, "agent-2", "Second task");
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    let status = |id: &str| agents::test_job(id).unwrap().status;
    until("both wait for the reset", || interaction::held_until() == Some(reset) && agents::test_waiting(&two).is_some_and(|w| w.contains("usage limit")) && status(&one) == agents::Status::Queued).await;
    let held = (sim.sends().len(), status(&one), status(&two));
    sim.set_usage(sim::usage(20, None));
    tokio::time::advance(Duration::from_secs(365)).await;
    until("both ran after the reset", || [&one, &two].iter().all(|id| agents::test_job(id).unwrap().finished.is_some())).await;
    let results = [&one, &two].map(|id| agents::test_job(id).unwrap().result.unwrap_or_default());
    dispatcher.abort();
    agents::test_clear();
    drop(runner);

    assert_eq!(held, (2, agents::Status::Queued, agents::Status::Queued), "one request met the limit, nothing failed");
    assert_eq!(results, ["One.", "Two."]);
    assert_eq!(sim.sends().len(), 4);
}

/// One subagent page, two jobs and a message the user sent meanwhile: the message goes when the first
/// job ends, before the second.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_message_goes_before_the_next_queued_subagent() {
    let scene = Scene::new().await;
    let _quiet = crate::api::test_settings(|s| s.wake_chats = false); // no report of their own
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = [0,1].map(|i| crate::server::test_relay(&state, i));
    let sim = Sim::install(vec![answer(CONV, "I'll ask two subagents."), gated("5c0ffee8", REPLY, "job", "One."),
        answer(CONV, "Here I am."), answer("5c0ffee9", "Two.")]);
    let parent = scene.send(None, "Use two subagents", Permission::Auto).await;
    let runner = QueueRunner::start(&scene);
    let one = agents::test_start(&scene.app, &parent.id, &scene.project, "First task", Permission::Auto, sim::MODEL);
    let two = agents::test_add(&one, "agent-2", "Second task");
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    until("the first job runs", || sim.waiting_at("job")).await;
    interaction::enqueue_send(&scene.app, scene.turn(Some(&parent.id), "Are you there?", Permission::Auto), vec![], &mut RUN.lock().unwrap()).unwrap();
    sim.open("job");
    until("the second job ended", || agents::test_job(&two).unwrap().finished.is_some()).await;
    until("the message was answered", || idle() && store::chat(&parent.id).unwrap().messages.len() == 4).await;
    let started = |chat: &str, i: usize| store::chat(chat).unwrap().messages[i].time.unwrap();
    let (message, second) = (started(&parent.id, 2), started(&agents::test_job(&two).unwrap().chat.unwrap(), 0));
    dispatcher.abort();
    agents::test_clear();
    drop(runner);

    assert!(message <= second, "the message started {} ms after the second job", message - second);
    assert_eq!(sim.sends().len(), 4);
}

/// Stop on the main reply leaves its subagents at work, and the chat is told how many.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_on_the_main_reply_says_that_subagents_still_work() {
    use tauri::Listener;
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = [0,1,2].map(|i| crate::server::test_relay(&state, i));
    let sim = Sim::install(vec![gated(CONV, REPLY, "main", "Never seen."), gated("5c0ffee8", REPLY, "job", "Never seen.")]);
    let started = scene.start(None, "Use a subagent", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the main reply runs", || sim.waiting_at("main")).await;
    crate::connect::status(&scene.app, "connected");
    let one = agents::test_start(&scene.app, &id, &scene.project, "First task", Permission::Auto, sim::MODEL);
    agents::test_add(&one, "agent-2", "Second task");
    until("the job runs", || sim.waiting_at("job")).await;
    let told = std::sync::Arc::new(Mutex::new(vec![]));
    let heard = told.clone();
    let listener = scene.app.listen_any("chat-agents-left", move |e| heard.lock().unwrap().push(serde_json::from_str::<Value>(e.payload()).unwrap()));
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    scene.app.unlisten(listener);
    let (told, working) = (told.lock().unwrap().clone(), agents::test_job(&one).unwrap().status);
    agents::stop(&id, None).unwrap();
    until("Stop them ended the job", idle).await;
    agents::test_clear();
    crate::binding::forget_owed();

    assert_eq!(told, [json!({ "chat": id, "turn": turn_id, "running": 1, "queued": 1 })]);
    assert_eq!(working, agents::Status::Running, "Stop on the main reply leaves it at work");
}

/// A chat whose own reply has ended while its subagents (two at once) go on, each in a scripted reply.
struct Delegated {
    sim: Sim,
    chat: String,
    jobs: Vec<String>,
    dispatcher: tokio::task::JoinHandle<()>,
    _runner: QueueRunner,
    _relays: Vec<crate::server::TestRelay>,
    _settings: Box<dyn std::any::Any>,
    /// Last: it holds the locks.
    scene: Scene,
}

impl Delegated {
    /// `replies`: one per subagent, each of which must stop at the gate with its place's name.
    async fn new(mode: Permission, replies: impl FnOnce(&Scene) -> Vec<Reply>) -> Delegated { Self::with(mode, true, replies).await }

    /// `reports`: a finished subagent goes on the chat by itself.
    async fn with(mode: Permission, reports: bool, replies: impl FnOnce(&Scene) -> Vec<Reply>) -> Delegated {
        let scene = Scene::new().await;
        let state = scene.app.state::<crate::server::Shared>().inner().clone();
        let replies = replies(&scene);
        let pages = replies.len().max(2);
        let _relays = (0..=pages).map(|entry| crate::server::test_relay(&state, entry)).collect();
        let _settings = Box::new(crate::api::test_settings(move |s| (s.subagents, s.wake_chats) = (pages as _, reports)));
        let sim = Sim::install(vec![answer(CONV, "I'll ask subagents.")]);
        let chat = scene.send(None, "Use subagents", mode).await.id;
        let _runner = QueueRunner::start(&scene);
        let mut jobs: Vec<String> = vec![];
        let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
        for (i, reply) in replies.into_iter().enumerate() {
            sim.push(reply);
            jobs.push(match jobs.first() {
                None => agents::test_start(&scene.app, &chat, &scene.project, "First task", mode, sim::MODEL),
                Some(first) => { let id = agents::test_add(first, ["agent-2", "agent-3"][i - 1], ["Second task", "Third task"][i - 1]); agents::wake(); id }
            });
            until("the subagent runs", || sim.waiting_at(["one", "two", "three"][i])).await;
        }
        Delegated { scene, sim, chat, jobs, dispatcher, _runner, _relays, _settings }
    }

    /// Send as the message box does.
    fn message(&self, chat: Option<&str>, text: &str, mode: Permission) -> Value {
        send_or_queue(&self.scene.app, self.scene.turn(chat, text, mode), vec![]).unwrap()
    }

    fn status(&self, i: usize) -> agents::Status { agents::test_job(&self.jobs[i]).unwrap().status }

    async fn replied(&self, messages: usize) -> store::Chat {
        until("the message was answered", || store::chat(&self.chat).is_some_and(|c| c.messages.len() == messages
            && c.messages.last().unwrap().done.is_some()) && !runs_on_main()).await;
        store::chat(&self.chat).unwrap()
    }

    async fn end(self) {
        let _ = agents::stop(&self.chat, None);
        until("every turn ended", idle).await;
        self.dispatcher.abort();
        agents::test_clear();
        crate::binding::forget_owed();
    }
}

fn runs_on_main() -> bool { RUN.lock().unwrap()[0].is_some() }

/// The subagents' lines of a prompt.
fn agents_note(prompt: &str) -> &str {
    prompt.lines().find(|l| l.contains("subagents of this chat:")).unwrap_or_default()
}

/// The user writes while two subagents work: the reply starts at once beside them and is told that they
/// work on. It reads the one that ends meanwhile; the other's result comes with the next message, and
/// neither is told twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_goes_out_beside_the_chats_own_subagents() {
    let d = Delegated::with(Permission::Auto, false, |_| vec![gated("5c0ffee8", REPLY, "one", "One."), gated("5c0ffee9", REPLY, "two", "Two.")]).await;
    let title = entry_title(&d.scene, 0);
    let (mut down, base) = (Downlink::new(), Frame::of(CONV, REPLY2));
    let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)])];
    events.extend(tool_call(&mut down, &base, 0, &title, "list_agents", json!({})));
    events.push(Ev::Gate("main"));
    events.extend(tool_call(&mut down, &base, 0, &title, "wait_agent", json!({ "timeout_ms": 1000 })));
    events.push(down.chunk(&[base.text("The first one says One.").token("t2").done()]));
    d.sim.push(Reply::Stream(events));

    let sent = d.message(Some(&d.chat), "How is it going?", Permission::Auto);
    assert!(sent["turn"].is_u64(), "it starts now: {sent}");
    until("the new reply listed them", || d.sim.waiting_at("main")).await;
    assert_eq!([d.status(0), d.status(1)], [agents::Status::Running; 2], "they work on beside it");
    d.sim.open("one");
    until("the first one ended", || agents::test_job(&d.jobs[0]).unwrap().finished.is_some()).await;
    d.sim.open("main");
    let chat = d.replied(4).await;
    assert_eq!(reply_text(&chat), "The first one says One.");
    let note = agents_note(&d.sim.sends()[3].prompt).to_owned();
    assert!(note.contains("agent-1 is still running; agent-2 is still running") && note.contains("work on beside this reply"), "{note}");
    let results: Vec<Value> = d.sim.calls().iter().map(|(_, r)| r["result"]["structuredContent"].clone()).collect();
    assert_eq!(results[0]["agents"].as_array().unwrap().len(), 2, "{}", results[0]);
    let waited: Vec<_> = results[1]["agents"].as_array().unwrap().iter().map(|a| (a["handle"].clone(), a["result"].clone())).collect();
    assert_eq!(waited, [(json!("agent-1"), json!("One.")), (json!("agent-2"), Value::Null)]);

    d.sim.open("two");
    until("the second one ended", idle).await;
    for (text, told) in [("And the second?", 1), ("Thanks", 0)] {
        d.sim.push(answer(CONV, "Noted."));
        assert!(d.message(Some(&d.chat), text, Permission::Auto)["turn"].is_u64());
        until("the reply ended", || idle() && d.sim.unused() == 0).await;
        let prompt = d.sim.sends().last().unwrap().prompt.clone();
        assert!(prompt.ends_with(text) && agents_note(&prompt).is_empty(), "{prompt}");
        assert_eq!(prompt.matches("Subagent agent-2 (Second task) finished\nRecorded by the app: ").count(), told, "each result is told once: {prompt}");
    }
    d.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_runs_beside_subagents_but_an_automatic_goal_waits() {
    let d = Delegated::new(Permission::Auto, |_| vec![gated("5c0ffee8", REPLY, "one", "One.")]).await;
    let schedule = interaction::enqueue_with_title(&d.scene.app, d.scene.turn(Some(&d.chat), "Every day", Permission::Auto), vec![], &mut RUN.lock().unwrap(),
        (None, None), Some(interaction::BackgroundOrigin::Schedule("daily".into()))).unwrap();
    let (chat, id) = (schedule["chat"].as_str().unwrap(), schedule["queued"].as_str().expect("it waits"));
    let head = interaction::queue_snapshot()["items"][0].clone();
    if head["id"] != id { interaction::move_queued(chat, id, Some((head["chat"].as_str().unwrap(), head["id"].as_str().unwrap()))).unwrap(); }
    assert_eq!(interaction::queue_snapshot()["items"][0]["id"], id);
    assert_eq!(interaction::dispatch_head(&d.scene.app), None, "{schedule} must wait for the subagent");
    // Behind them in the queue the user's own message keeps its place too.
    let queued = d.message(Some(&d.chat), "How is it going?", Permission::Auto);
    assert!(queued["queued"].is_string(), "{queued}");
    interaction::remove_queued(schedule["chat"].as_str().unwrap(), schedule["queued"].as_str().unwrap()).unwrap();
    d.sim.push(answer(CONV, "Fine."));
    interaction::wake_queue();
    let chat = d.replied(4).await;
    assert_eq!((reply_text(&chat).as_str(), d.status(0)), ("Fine.", agents::Status::Running));
    d.end().await;
}

/// A subagent's question goes to the reply that runs in its parent chat, also when that reply starts
/// later, and stands alone again when the reply ends. Allow works in both places.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagents_approval_moves_into_the_new_reply_and_back() {
    let d = Delegated::new(Permission::Ask, |scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of("5c0ffee8", REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "write_file", json!({ "path": "a.txt", "content": "a" })));
        events.extend(tool_call(&mut down, &base, 1, &title, "write_file", json!({ "path": "b.txt", "content": "b" })));
        events.push(down.chunk(&[base.text("Both written.").token("t9").done()]));
        vec![Reply::Stream(events)]
    }).await;
    let shown = |d: &Delegated| open_asks(&d.chat).into_iter().map(|a| (a["turn"].as_u64().unwrap(), a["detached"] == true,
        a["ask"]["args"]["path"].as_str().unwrap_or_default().to_owned(), a["ask"]["worker"].as_str().unwrap_or_default().to_owned())).collect::<Vec<_>>();
    let worker_turn = RUN.lock().unwrap()[1].as_ref().unwrap().turn;
    d.sim.open("one");
    until("the subagent asks", || !shown(&d).is_empty()).await;
    assert_eq!(shown(&d), [(worker_turn, true, "a.txt".to_owned(), "agent-1".to_owned())], "no reply runs, so it stands alone");

    d.sim.push(gated(CONV, REPLY2, "main", "Carry on."));
    let turn = d.message(Some(&d.chat), "How is it going?", Permission::Ask)["turn"].as_u64().unwrap();
    until("the new reply runs", || d.sim.waiting_at("main")).await;
    assert_eq!(shown(&d), [(turn, false, "a.txt".to_owned(), "agent-1".to_owned())], "shown in the reply that runs");
    let allow = |d: &Delegated| approve_held(open_asks(&d.chat)[0]["ask"]["id"].as_u64().unwrap(), true, None, false).unwrap();
    allow(&d);
    until("the next question came", || shown(&d).iter().any(|a| a.2 == "b.txt")).await;
    assert!(d.scene.root.join("a.txt").exists());
    assert_eq!(shown(&d)[0].0, turn);
    d.sim.open("main");
    d.replied(4).await;
    assert_eq!(shown(&d), [(worker_turn, true, "b.txt".to_owned(), "agent-1".to_owned())], "the reply ended, so it stands alone again");
    allow(&d);
    until("the subagent ended", idle).await;
    assert_eq!((d.status(0), d.scene.root.join("b.txt").exists()), (agents::Status::Done, true));
    d.end().await;
}

/// Stop on the new reply ends that reply only, and the chat is told again how many work on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_on_the_reply_beside_subagents_leaves_them_at_work() {
    use tauri::Listener;
    let d = Delegated::new(Permission::Auto, |_| vec![gated("5c0ffee8", REPLY, "one", "One."), gated("5c0ffee9", REPLY, "two", "Two.")]).await;
    d.sim.push(gated(CONV, REPLY2, "main", "Never seen."));
    let turn = d.message(Some(&d.chat), "How is it going?", Permission::Auto)["turn"].as_u64().unwrap();
    until("the new reply runs", || d.sim.waiting_at("main")).await;
    let told = std::sync::Arc::new(Mutex::new(vec![]));
    let heard = told.clone();
    let listener = d.scene.app.listen_any("chat-agents-left", move |e| heard.lock().unwrap().push(serde_json::from_str::<Value>(e.payload()).unwrap()));
    chat_stop(Some(turn));
    let chat = d.replied(4).await;
    until("the chat was told", || !told.lock().unwrap().is_empty()).await;
    d.scene.app.unlisten(listener);
    assert_eq!(chat.messages[3].error.as_deref(), Some(STOPPED));
    assert_eq!(*told.lock().unwrap(), [json!({ "chat": d.chat, "turn": turn, "running": 2, "queued": 0 })]);
    assert_eq!([d.status(0), d.status(1)], [agents::Status::Running; 2]);
    // The next message goes out beside them as well.
    d.sim.push(answer(CONV, "Here."));
    assert!(d.message(Some(&d.chat), "Go on", Permission::Auto)["turn"].is_u64());
    d.replied(6).await;
    d.end().await;
}

/// A subagent stopped just before its call arrives: the call comes during the new reply and is refused,
/// with no approval and no step in either chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_call_from_a_stopped_subagent_never_reaches_the_new_reply() {
    let d = Delegated::new(Permission::Ask, |scene| {
        let title = entry_title(scene, 1);
        let mut down = Downlink::new();
        let base = Frame::of("5c0ffee8", REPLY);
        vec![Reply::Stream(vec![down.chunk(&[base.clone().model(sim::MODEL).text("Writing.").tool(1, &title, 1)]), Ev::Gate("one")]),
            gated("5c0ffee9", REPLY, "two", "Two.")]
    }).await;
    let mut down = Downlink::new();
    d.sim.push(Reply::Stream(vec![down.chunk(&[Frame::of(CONV, REPLY2).model(sim::MODEL)]), Ev::Gate("main"),
        Ev::Call { entry: 1, tool: "write_file".into(), args: json!({ "path": "late.txt", "content": "late" }) },
        down.chunk(&[Frame::of(CONV, REPLY2).text("Nothing was written.").token("t2").done()])]));
    assert!(d.message(Some(&d.chat), "Stop the first one", Permission::Ask)["turn"].is_u64());
    until("the new reply runs", || d.sim.waiting_at("main")).await;
    agents::cancel(&d.chat, "agent-1").unwrap();
    until("it was stopped", || d.status(0) == agents::Status::Cancelled).await;
    d.sim.open("main");
    let chat = d.replied(4).await;
    let calls = d.sim.calls();
    assert_eq!(calls.len(), 1);
    assert!(refusal(&calls[0].1).contains("may still arrive"), "{}", calls[0].1);
    assert!(open_asks(&d.chat).is_empty() && !d.scene.root.join("late.txt").exists());
    assert!(chat.messages.iter().all(|m| m.tools.is_empty()), "no step in the chat");
    assert_eq!(d.status(1), agents::Status::Running);
    d.end().await;
}

const COLOUR: &str = r#"[{"header":"Colour","question":"Which colour?","options":[{"label":"Red"},{"label":"Blue"}]}]"#;

/// A reply that ends at an `ask_user` card for this turn.
fn asks_a_colour(scene: &Scene, started: &Started, conversation: &str) -> Reply {
    let mut d = Downlink::new();
    Reply::Stream(vec![d.chunk(&[Frame::of(conversation, REPLY).model(sim::MODEL)
        .card(card(&entry_title(scene, 0), "ask user", &format!("* key: {}-1\n* questions: {COLOUR}", started.msg)))
        .token("t1").done()])])
}

/// Stop while a question is open says that the user stopped the reply. The question stays open, and a
/// later reply's question takes its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_at_a_question_is_a_stop_and_a_newer_question_replaces_it() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Ask me a colour", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    sim.push(asks_a_colour(&scene, &started, CONV));
    let turn = scene.spawn(started);
    until("the question opened", || interaction::has_open_request(&id)).await;
    let old = interaction::open_request_id(&id);
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    assert_eq!(store::chat(&id).unwrap().messages.last().unwrap().error.as_deref(), Some(STOPPED));
    assert_eq!(interaction::open_request_id(&id), old, "it can still be answered");

    let started = scene.start(Some(&id), "Ask me again", Permission::Auto);
    let mut d = Downlink::new();
    sim.push(asks_a_colour(&scene, &started, "5c0ffee1"));
    sim.push(Reply::Stream(vec![d.chunk(&[Frame::of("5c0ffee1", REPLY2).text("Thanks.").token("t2").done()])]));
    let turn = scene.spawn(started);
    until("the new question opened", || interaction::open_request_id(&id).is_some_and(|r| Some(r) != old)).await;
    interaction::answer_open_question(&id, vec![vec![1]]).unwrap();
    turn.await.unwrap();
    assert_eq!(reply_text(&store::chat(&id).unwrap()), "Thanks.");
}

/// After an answered card Gemini may close its reply before its call comes, so the turn waits for that
/// call. Stop ends that wait at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_after_a_card_does_not_wait_for_a_late_call() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    let sim = Sim::install(vec![
        Reply::Stream(vec![d1.chunk(&[frame().model(sim::MODEL).card(card(&title, "write file", "* path: new.txt")).token("t1").done()])]),
        Reply::Stream(vec![d2.chunk(&[Frame::of(CONV, REPLY2).done()])]),
    ]);
    let started = scene.start(None, "Write new.txt", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the card was answered", || sim.sends().len() == 2 && sim.open_streams() == 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stopped = Instant::now();
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    assert!(stopped.elapsed() < Duration::from_secs(2), "{:?}", stopped.elapsed());
    assert_eq!(store::chat(&id).unwrap().messages.last().unwrap().error.as_deref(), Some(STOPPED));
}

/// A first message that Gemini refuses goes out again in a new Gemini chat. Stopped there, the chat
/// goes on from that conversation, which did the work, not from the refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_retry_keeps_its_own_conversation() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let base = Frame::of("5c0ffee1", REPLY2);
    let mut events = vec![d.chunk(&[base.clone().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &base, 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.push(Ev::Gate("stop"));
    let sim = Sim::install(vec![answer(CONV, NO_TOOLS), Reply::Stream(events)]);
    let started = scene.start(None, "Read notes.txt", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the retry read the file", || sim.waiting_at("stop")).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    let chat = store::chat(&id).unwrap();

    assert_eq!(chat.url.as_deref(), Some("/app/5c0ffee1"));
    assert_eq!(chat.hollow_token, None, "the refused chat's token does not go with the new address");
    assert_eq!(sim.deleted(), [format!("c_{CONV}")]);
    crate::binding::forget_owed();
}

/// A `remember` step shows what was saved, so a note the user did not ask for is seen in the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remember_step_shows_the_saved_text() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, "remember", json!({ "scope": "project", "text": "Tests run with npm test" })));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "remember", json!({ "scope": "nowhere", "text": "Not saved" })));
    events.push(d.chunk(&[frame().text("Noted.").token("t1").done()]));
    let _sim = Sim::install(vec![Reply::Stream(events)]);
    let chat = scene.send(None, "Remember how the tests run", Permission::Ask).await;

    let tools = &chat.messages.last().unwrap().tools;
    assert_eq!((&tools[0]["ok"], &tools[0]["args"]), (&json!(true), &json!({ "scope": "project", "text": "Tests run with npm test" })));
    assert_eq!((&tools[1]["ok"], &tools[1]["args"]), (&json!(false), &json!({ "scope": "nowhere", "bytes": 9 })), "a refused note is not kept");
}

/// A note the user did not ask for is only offered: nothing is saved before Keep, also in Full access and for every
/// project. After No the same note is not offered again, and a reply offers one at most.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_suggested_note_is_saved_only_when_the_user_keeps_it() {
    use crate::agent_files::memory::answer_suggested;
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let (kept, no) = (format!("Use pnpm {}", store::new_id()), format!("Never use emoji {}", store::new_id()));
    let reply = |notes: &[&str], scope: &str, suggest: Value| {
        let mut d = Downlink::new();
        let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
        for text in notes { events.extend(tool_call(&mut d, &frame(), 0, &title, "remember", json!({ "scope": scope, "text": text, "suggest": suggest }))); }
        events.push(d.chunk(&[frame().text("Done.").token("t1").done()]));
        Reply::Stream(events)
    };
    let sim = Sim::install(vec![reply(&[&kept, "A second one"], "global", json!(true))]);
    let chat = scene.send(None, "No, we use pnpm", Permission::FullAccess).await;
    let id = chat.id.clone();
    let last = |c: &store::Chat| { let m = c.messages.last().unwrap(); (m.id.clone(), m.tools.clone(), m.note_answer) };
    let (first, tools, answer) = last(&chat);
    assert_eq!((&tools[0]["ok"], &tools[0]["args"]["text"], &tools[0]["args"]["suggest"], answer), (&json!(true), &json!(kept), &json!(true), None));
    assert_eq!(tools[1]["ok"], json!(false), "one offer in a reply");
    assert!(!global_memory().contains(&kept), "nothing is saved without the user's press");
    answer_suggested(&id, &first, true).unwrap();
    assert!(global_memory().contains(&kept));
    assert!(answer_suggested(&id, &first, false).is_err(), "it is answered once");
    assert_eq!(store::chat(&id).unwrap().messages.last().unwrap().note_answer, Some(true));

    sim.push(reply(&[&kept, &no], "global", json!(true)));
    let other = scene.send(None, "And no emoji", Permission::Plan).await;
    let (second, tools, _) = last(&other);
    assert_eq!((&tools[0]["ok"], &tools[1]["ok"]), (&json!(false), &json!(true)), "one that is saved already is not offered");
    answer_suggested(&other.id, &second, false).unwrap();
    assert!(!global_memory().contains(&no));

    sim.push(reply(&[&no], "global", json!(true)));
    let (_, tools, _) = last(&scene.send(None, "Go on", Permission::FullAccess).await);
    assert_eq!(tools[0]["ok"], json!(false), "after No it does not come back");
    // A reply without an offer has nothing to keep.
    sim.push(reply(&[], "global", json!(true)));
    let again = scene.send(None, "Again", Permission::FullAccess).await;
    assert!(answer_suggested(&again.id, &last(&again).0, true).is_err());

    let _off = crate::api::test_settings(|s| s.suggest_notes = false);
    sim.push(reply(&["Tabs everywhere"], "project", json!(true)));
    let (_, tools, _) = last(&scene.send(None, "Tabs", Permission::FullAccess).await);
    assert_eq!(tools[0]["ok"], json!(false), "switched off in Settings");
}

/// The notes Gemini reads in every project.
fn global_memory() -> String {
    std::fs::read_to_string(store::data_dir().unwrap().join("memory").join("MEMORY.md")).unwrap_or_default()
}

/// A memory note for every project waits for the user with its whole text, in Plan as in Auto. Allow saves
/// it, Deny does not, and Full access does not ask.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_for_every_project_is_saved_only_after_the_user_allows_it() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    for (mode, allow) in [(Permission::Plan, true), (Permission::Auto, false), (Permission::FullAccess, true)] {
        let text = format!("Prefers tabs {}\nand short names", store::new_id());
        let args = json!({ "scope": "global", "text": text });
        sim.push(asks_for(&scene, "remember", args.clone(), "Done."));
        let started = scene.start(None, "Remember that everywhere", mode);
        let id = started.chat.clone();
        let turn = scene.spawn(started);
        if mode != Permission::FullAccess {
            until("the note asks", || !asks().is_empty()).await;
            let ask = open_asks(&id)[0]["ask"].clone();
            assert_eq!((&ask["tool"], &ask["args"], ask.get("suggest_rule")), (&json!("remember"), &args, None), "the whole note, and no rule to allow all of them");
            assert!(!global_memory().contains(text.lines().next().unwrap()), "nothing is saved before the answer");
            approve(asks()[0], allow, None);
        }
        turn.await.unwrap();
        assert_eq!(global_memory().contains(text.lines().next().unwrap()), allow, "{mode:?}");
        let step = store::chat(&id).unwrap().messages.last().unwrap().tools[0].clone();
        assert_eq!((step["ok"] == true, step["args"]["text"].as_str()), (allow, allow.then_some(text.as_str())), "{mode:?}");
    }
}

/// The same for a subagent: the question comes to the parent chat, and its Deny keeps the note out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagents_note_for_every_project_asks_in_the_parent_chat() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = [0,1].map(|i| crate::server::test_relay(&state, i));
    let text = format!("From a subagent {}", store::new_id());
    let args = json!({ "scope": "global", "text": text });
    let title = entry_title(&scene, 1);
    let (mut d, base) = (Downlink::new(), Frame::of("5c0ffee8", REPLY));
    let mut events = vec![d.chunk(&[base.clone().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &base, 1, &title, "remember", args.clone()));
    events.push(d.chunk(&[base.text("Not saved.").token("t9").done()]));
    let sim = Sim::install(vec![answer(CONV, "I'll ask a subagent."), Reply::Stream(events)]);
    let parent = scene.send(None, "Use a subagent", Permission::Auto).await.id;
    crate::connect::status(&scene.app, "connected");
    agents::test_start(&scene.app, &parent, &scene.project, "Remember it", Permission::Auto, sim::MODEL);
    until("the subagent asks", || !open_asks(&parent).is_empty()).await;
    let ask = open_asks(&parent)[0]["ask"].clone();
    assert_eq!((&ask["worker"], &ask["args"]), (&json!("agent-1"), &args));
    approve(ask["id"].as_u64().unwrap(), false, None);
    until("the subagent ended", idle).await;
    agents::test_clear();
    assert_eq!(refusal(&sim.calls()[0].1), denial_message(None));
    assert!(!global_memory().contains(&text));
}

/// A saved edit names its file and shows its diff, without the text it wrote. When Gemini misses its
/// tool results, it still gets the whole call back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_edit_leaves_the_file_text_out_and_recovery_still_has_it() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, "write_file", json!({ "path": "new.txt", "content": "hello from the file" })));
    events.push(d.chunk(&[frame().text(NO_TOOLS).token("t1").done()]));
    let mut d = Downlink::new();
    let next = || Frame::of(CONV, REPLY2);
    let mut more = vec![d.chunk(&[next().model(sim::MODEL).text("Changing it.")])];
    more.extend(tool_call(&mut d, &next().text("Changing it."), 0, &title, "edit_file",
        json!({ "path": "new.txt", "old_string": "hello", "new_string": "goodbye" })));
    more.push(d.chunk(&[next().text("Changing it.Changed.").token("t2").done()]));
    let sim = Sim::install(vec![Reply::Stream(events), answer(CONV, "new.txt is written."), Reply::Stream(more)]);
    let chat = scene.send(None, "Write new.txt", Permission::Auto).await;

    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.tools[0]["args"], json!({ "path": "new.txt" }));
    assert!(reply.tools[0]["detail"].as_str().unwrap().contains("+hello from the file"), "{}", reply.tools[0]);
    let sends = sim.sends();
    assert_eq!(sends.len(), 2);
    assert!(sends[1].prompt.contains("\"content\":\"hello from the file\""), "{}", sends[1].prompt);

    let chat = scene.send(Some(&chat.id), "Say goodbye instead", Permission::Auto).await;
    let reply = chat.messages.last().unwrap();
    assert_eq!(reply.tools[0]["args"], json!({ "path": "new.txt" }));
    assert_eq!(std::fs::read_to_string(scene.root.join("new.txt")).unwrap(), "goodbye from the file");
    assert_eq!(reply.segments.as_ref().unwrap()["work"][1], json!({ "tool": 0 }), "the step still stands in the work fold");
}

/// What waits on `page`, as the UI gets it: its id and the programs named as new.
fn first_use(page: Page) -> Option<(u64, Value)> {
    let runs = RUN.lock().unwrap();
    let ask = own_ask(runs[page.i()].as_ref()?)?;
    assert!(ask["new_programs"].is_null() || ask["suggest_rule"].is_null(), "one way to remember: {ask}");
    Some((ask["id"].as_u64().unwrap(), ask["new_programs"].clone()))
}

/// Auto asks once about a program the project does not know, and an Allow holds for the project: later calls,
/// subagents, a restart. A Deny, an Allow through the local bridge, and an Allow in another mode do not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_asks_once_per_new_program_and_remembers_it_for_the_project() {
    let scene = Scene::new().await;
    let second = scene.root.parent().unwrap().join("second");
    std::fs::create_dir(&second).unwrap();
    let other = store::add_project(crate::browse::display_path(&second.canonicalize().unwrap())).id;
    let run = |turn, chat: &str, project: &str, root: &std::path::Path, mode| Run { turn, chat: chat.into(), project_id: project.into(),
        project: root.canonicalize().unwrap(), ..super::tests::run(mode) };
    let put = |page: Page, run| { RUN.lock().unwrap()[page.i()] = Some(run); };
    let worker = Page::from_entry(1);
    let call = |page: Page, cmd: &str| {
        let args = json!({ "cmd": cmd });
        tokio::spawn(async move { authorize_in(page, &mut None, &mut None, "exec_command", &args, Instant::now()).await.map(|_| ()) })
    };
    let ran = |call: tokio::task::JoinHandle<Result<(), String>>| async { tokio::time::timeout(Duration::from_secs(5), call).await.expect("not held").unwrap() };
    let known = || store::known_programs(&scene.project);
    put(Page::MAIN, run(1, "a", &scene.project, &scene.root, Permission::Auto));
    let as_worker = Worker { job: "a/agent-1".into(), handle: "agent-1".into(), parent: "a".into(), tools: None, said: 0, copy: None };
    put(worker, Run { worker: Some(as_worker), ..run(2, "w", &scene.project, &scene.root, Permission::Auto) });

    // Everyday work runs at once. A new program waits, and a Deny refuses this call only.
    ran(call(Page::MAIN, "git status")).await.unwrap();
    let held = call(Page::MAIN, "ffmpeg -i a.mov a.mp4");
    until("the first use asks", || first_use(Page::MAIN).is_some()).await;
    let (id, new) = first_use(Page::MAIN).unwrap();
    assert_eq!(new, json!(["ffmpeg"]));
    approve(id, false, None);
    assert_eq!(ran(held).await, Err(denial_message(None)));
    assert!(known().is_empty());

    // A program on the local bridge may allow one call. It teaches Auto nothing.
    let held = call(Page::MAIN, "ffmpeg -i a.mov a.mp4");
    until("a denied program asks again", || first_use(Page::MAIN).is_some()).await;
    approve_held_for(Some("a"), first_use(Page::MAIN).unwrap().0, true, None, false).unwrap();
    ran(held).await.unwrap();
    assert!(known().is_empty());

    // The user's Allow holds for the subagent's call that waits for the same program, not for its other one.
    let held = call(Page::MAIN, "npm run build; if ($?) { ffmpeg -i a b | magick - c.png }");
    let (same, more) = (call(worker, "ffmpeg -version"), call(worker, "ffprobe a.mp4"));
    until("all three wait", || first_use(Page::MAIN).is_some() && RUN.lock().unwrap()[1].as_ref().unwrap().asks.len() == 2).await;
    let (id, new) = first_use(Page::MAIN).unwrap();
    assert_eq!(new, json!(["ffmpeg", "magick"]), "one question names both");
    assert_eq!(approve_held(id, true, None, false).unwrap().as_deref(), Some(scene.project.as_str()), "Settings is told");
    ran(held).await.unwrap();
    ran(same).await.unwrap();
    assert_eq!(first_use(worker).unwrap().1, json!(["ffprobe"]));
    approve(first_use(worker).unwrap().0, false, None);
    ran(more).await.unwrap_err();
    assert_eq!(known(), ["ffmpeg", "magick"]);

    // It stays after a restart, and is this project's only.
    let path = scene.root.parent().unwrap().join("chats.json");
    store::load(path).unwrap();
    ran(call(Page::MAIN, "ffmpeg -version")).await.unwrap();
    put(worker, run(3, "b", &other, &second, Permission::Auto));
    let held = call(worker, "ffmpeg -version");
    until("the other project asks for itself", || first_use(worker).is_some()).await;
    approve(first_use(worker).unwrap().0, true, None);
    ran(held).await.unwrap();
    assert_eq!((known().len(), store::known_programs(&other)), (2, vec!["ffmpeg".to_owned()]));

    // Forgotten, it asks again, beside what asks anyway.
    store::update_known_programs(&scene.project, |known| { known.retain(|name| name != "ffmpeg"); true }).unwrap();
    let held = call(Page::MAIN, "ffmpeg -version; Remove-Item a.mp4");
    until("a forgotten program asks", || first_use(Page::MAIN).is_some()).await;
    assert_eq!(first_use(Page::MAIN).unwrap().1, json!(["ffmpeg"]));
    approve(first_use(Page::MAIN).unwrap().0, true, None);
    ran(held).await.unwrap();
    assert_eq!(known(), ["magick", "ffmpeg"]);
    let held = call(Page::MAIN, "ffmpeg -version; Remove-Item a.mp4");
    until("deleting still asks each time", || first_use(Page::MAIN).is_some()).await;
    assert_eq!(first_use(Page::MAIN).unwrap().1, Value::Null);
    approve(first_use(Page::MAIN).unwrap().0, false, None);
    ran(held).await.unwrap_err();
}

/// The other modes stay as they were, rules go before the question, and a switch to Auto keeps it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_uses_ask_in_auto_only_and_rules_go_before() {
    let scene = Scene::new().await;
    let args = json!({ "cmd": "pandoc a.md -o a.docx" });
    let mut run = Run { project_id: scene.project.clone(), project: scene.root.canonicalize().unwrap(), ..super::tests::run(Permission::Auto) };
    let mut policy = |mode| { run.permission = mode; run_policy(&run, "exec_command", &args) };
    let modes = [Permission::Plan, Permission::Ask, Permission::AcceptEdits, Permission::Auto, Permission::FullAccess];
    assert_eq!(modes.map(&mut policy), [Policy::Deny, Policy::Ask, Policy::Ask, Policy::Ask, Policy::Allow]);
    use crate::permissions::{PermissionRule, RuleEffect, RuleKind};
    let rule = |effect, kind, pattern: &str| store::update_project_rules(&scene.project, |rules| {
        *rules = vec![PermissionRule { id: "r".into(), effect, kind, pattern: pattern.into() }];
        Ok(true)
    }).unwrap();
    rule(RuleEffect::Allow, RuleKind::Command, "pandoc");
    assert_eq!(policy(Permission::Auto), Policy::Allow);
    rule(RuleEffect::Allow, RuleKind::Tool, "exec_command");
    assert_eq!(policy(Permission::Auto), Policy::Allow);
    rule(RuleEffect::Deny, RuleKind::Command, "pandoc");
    assert_eq!(policy(Permission::Auto), Policy::RuleDenied("pandoc".into()));
    store::update_project_rules(&scene.project, |rules| { rules.clear(); Ok(true) }).unwrap();

    // Held in Ask first: that card names no first use, and an Allow there is for this call only.
    let turn = run.turn;
    run.permission = Permission::Ask;
    RUN.lock().unwrap()[0] = Some(run);
    let call = || { let args = args.clone(); tokio::spawn(async move { authorize("exec_command", &args, Instant::now()).await.map(|_| ()) }) };
    let held = call();
    until("Ask first asks", || !asks().is_empty()).await;
    assert_eq!(first_use(Page::MAIN).unwrap().1, Value::Null);
    approve(asks()[0], true, None);
    held.await.unwrap().unwrap();
    assert!(store::known_programs(&scene.project).is_empty());
    // Switched to Auto while the next one waits: now it is a first use. Full access lets it go.
    let held = call();
    until("Ask first asks again", || !asks().is_empty()).await;
    chat_set_permission(turn, Permission::Auto).await.unwrap();
    assert_eq!(first_use(Page::MAIN).unwrap().1, json!(["pandoc"]));
    chat_set_permission(turn, Permission::FullAccess).await.unwrap();
    held.await.unwrap().unwrap();
    assert!(store::known_programs(&scene.project).is_empty(), "nobody was asked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remembered_programs_survive_a_damaged_or_older_file() {
    let scene = Scene::new().await;
    let path = scene.root.parent().unwrap().join("chats.json");
    crate::shell::programs::remember(&scene.project, &["ffmpeg".into(), "FFMPEG".into(), "magick".into()]).unwrap();
    assert_eq!(store::known_programs(&scene.project), ["ffmpeg", "magick"]);
    let saved = store::saved_for_test(&path);
    let at = saved["projects"].as_array().unwrap().iter().position(|p| p["id"] == scene.project.as_str()).unwrap();
    for (words, left) in [(Some(json!("ffmpeg")), vec![]), (Some(json!({ "ffmpeg": true })), vec![]), (Some(Value::Null), vec![]), (None, vec![]),
        (Some(json!([1, "", "ffmpeg", null, ["x"]])), vec!["ffmpeg"])]
    {
        let mut file = saved.clone();
        let project = file["projects"][at].as_object_mut().unwrap();
        match &words { Some(words) => project.insert("known_programs".into(), words.clone()), None => project.remove("known_programs") };
        store::save_for_test(&path, &file);
        store::load(path.clone()).unwrap();
        assert_eq!(store::known_programs(&scene.project), left, "{words:?}");
        assert!(store::project(&scene.project).is_some(), "the project stays");
    }
    // A full list lets its oldest go, and a project that is gone remembers nothing.
    let many: Vec<String> = (0..250).map(|i| format!("tool{i}")).collect();
    crate::shell::programs::remember(&scene.project, &many).unwrap();
    let known = store::known_programs(&scene.project);
    assert_eq!((known.len(), known.last().unwrap().as_str()), (200, "tool249"));
    assert!(crate::shell::programs::remember("gone", &many).is_err());
}

/// The whole way: Gemini starts a program new to the project, the user allows it, and the command runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_allowed_first_use_runs_the_command() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![asks_for(&scene, "exec_command", json!({ "cmd": "no-such-program-here --version" }), "It is not installed.")]);
    let started = scene.start(None, "Which version is it?", Permission::Auto);
    let turn = scene.spawn(started);
    until("the first use asks", || first_use(Page::MAIN).is_some()).await;
    let (id, new) = first_use(Page::MAIN).unwrap();
    assert_eq!(new, json!(["no-such-program-here"]));
    approve(id, true, None);
    turn.await.unwrap();
    let result = sim.calls()[0].1.to_string();
    assert!(result.contains("exit") && !result.contains("denied") && !result.contains("approval"), "{result}");
}

/// Every text Gemini reads about Auto names what Auto really asks about (asks.rs, approval.rs, programs.rs).
#[test]
fn gemini_is_told_what_auto_asks_about() {
    let auto = |lines: &str| lines.lines().find(|line| line.starts_with("- Auto:")).unwrap().to_owned();
    let pinned = crate::prompt::tune::PINNED.into_iter().find(|line| line.starts_with("- Auto:")).unwrap();
    assert_eq!(auto(crate::prompt::TEMPLATE), pinned);
    let tools = tools::list();
    let exec = tools.as_array().unwrap().iter().find(|tool| tool["name"] == "exec_command").unwrap()["description"].as_str().unwrap();
    for text in [pinned, mode_note(Permission::Auto, false), mode_note(Permission::Auto, true), exec] {
        for (words, example) in [("delete or overwrite", "Set-Content a.txt x"), ("discard Git changes", "git reset --hard"), ("push", "git push"),
            ("publish", "npm publish"), ("deploy", "wrangler deploy"), ("install software", "winget install x"), ("or Git settings", "git config core.editor x"),
            ("or Git settings", "reg delete HKCU\\Software\\X"), (".env", "Get-Content .env"), ("keys", "Get-Content server.pem"), ("cloud logins", "cat ~/.aws/credentials"),
            (".agents/ignore", "Set-Content .agents/ignore x"), ("unclear effects", "iex $x")]
        {
            assert!(text.contains(words), "{words}: {text}");
            assert!(crate::shell::command_needs_approval(example), "{example}");
        }
        assert!(text.contains("change system or Git settings") || text.contains("change Windows or Git settings"), "{text}");
        assert!(text.contains("once before a program that is new to th"), "{text}");
    }
}

/// The text so far is saved with each step and during a long answer without steps, so an app closed
/// in the middle keeps it, the chat says that the reply is not finished, and Continue passes it on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quit_mid_reply_keeps_the_text_written_so_far() {
    let scene = Scene::new().await;
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL).text("First I read the notes.")])];
    events.extend(tool_call(&mut d, &frame().text("First I read the notes."), 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.push(Ev::Gate("step"));
    events.push(d.chunk(&[frame().text("First I read the notes.Then I wrote a long answer")]));
    events.push(Ev::Gate("answer"));
    events.push(Ev::Hang);
    let sim = Sim::install(vec![answer(CONV, "Hi."), Reply::Stream(events), answer(CONV, "Done.")]);
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    let started = scene.start(Some(&id), "Write a long answer", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    let file = scene._dir.path().join("chats.json");
    let on_disk = |text: &str| store::saved_for_test(&file).to_string().contains(text);
    until("the reply read the file", || sim.waiting_at("step")).await;
    assert!(on_disk("First I read the notes."), "saved with the step");
    sim.open("step");
    until("the answer is under way", || sim.waiting_at("answer")).await;
    until("the text was saved without a step", || on_disk("Then I wrote a long answer")).await;
    let copy = store::copy_for_test(&file, &scene._dir.path().join("quit"));
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    assert!(!store::chat(&id).unwrap().messages.last().unwrap().partial, "an ended reply is not partial");

    store::load(copy).unwrap();
    assert_eq!(listed_interrupted(), std::slice::from_ref(&id));
    let shown = crate::api::chat_get(id.clone()).unwrap();
    let reply = shown["messages"].as_array().unwrap().last().unwrap();
    assert_eq!((&reply["partial"], &reply["error"]), (&json!(true), &json!("The app closed before Gemini finished this reply.")));
    assert_eq!(reply_text(&store::chat(&id).unwrap()), "First I read the notes.\nThen I wrote a long answer");
    assert_eq!(reply["segments"]["work"][1], json!({ "tool": 0 }), "the step stands where it ran");
    scene.send(Some(&id), "Continue where you stopped.", Permission::Auto).await;
    assert!(sim.sends()[2].prompt.contains("Then I wrote a long answer"), "{}", sim.sends()[2].prompt);
    crate::binding::forget_owed();
}

fn own_mode(chat: &str) -> Option<Permission> { store::chat(chat).unwrap().permission }

/// Each chat keeps the mode the user chose there. A turn that starts by itself brings its own mode and
/// leaves the chat's; one that starts a chat leaves it careful.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_keeps_the_mode_chosen_there_whatever_starts_by_itself() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "One."), answer("5c0ffeec", "Two."), answer("5c0ffeed", "Nightly."),
        answer(CONV, "Bridge."), answer(CONV, "Later.")]);
    let a = scene.send(None, "First chat", Permission::Ask).await.id;
    let b = scene.send(None, "Second chat", Permission::Plan).await.id;
    let choose = |chat: &str, mode| store::organize_chat(chat, |c| { c.choose_mode(mode); Ok(()) }).unwrap();
    assert_eq!(choose(&a, Permission::AcceptEdits)["permission"], "accept_edits");
    assert_eq!((own_mode(&a), own_mode(&b)), (Some(Permission::AcceptEdits), Some(Permission::Plan)));

    // A schedule starts a chat in Auto, a program works in the user's chat in Auto, and the user waits.
    let queue = |chat: Option<&str>, text: &str, background| interaction::enqueue_with_title(&scene.app,
        scene.turn(chat, text, Permission::Auto), vec![], &mut RUN.lock().unwrap(), (None, None), background).unwrap()["chat"].as_str().unwrap().to_owned();
    let nightly = queue(None, "Nightly", Some(interaction::BackgroundOrigin::Bridge));
    queue(Some(&a), "From a program", Some(interaction::BackgroundOrigin::Bridge));
    queue(Some(&a), "Later", None);
    assert_eq!((own_mode(&nightly), own_mode(&a)), (Some(Permission::Ask), Some(Permission::AcceptEdits)));
    let waiting = |chat: &str| serde_json::to_value(&store::chat(chat).unwrap().input).unwrap()["queue"].as_array().unwrap().iter()
        .map(|q| q["config"]["permission"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(waiting(&a), ["auto", "auto"], "a message goes in the mode it was sent with");
    // A stricter choice holds for the user's own waiting message; a looser one never opens it up again.
    choose(&a, Permission::Plan);
    assert_eq!(waiting(&a), ["auto", "plan"]);
    choose(&a, Permission::FullAccess);
    assert_eq!(waiting(&a), ["auto", "plan"]);
    drop(sim);
}

/// A mode chosen while the reply runs is the reply's and the chat's, and so is one a plan is approved into.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_chosen_during_a_reply_stays_with_its_chat() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![gated(CONV, REPLY, "main", "Done.")]);
    let started = scene.start(None, "Work", Permission::Ask);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply runs", || sim.waiting_at("main")).await;
    chat_set_permission(turn_id, Permission::Auto).await.unwrap();
    assert_eq!(own_mode(&id), Some(Permission::Auto));
    sim.open("main");
    turn.await.unwrap();
    assert_eq!(own_mode(&id), Some(Permission::Auto));

}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_plan_leaves_its_chat_in_the_approved_mode() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Plan and write plan.txt", Permission::Plan);
    let (key, plan) = plan_card(&scene, &started, &PLAN);
    sim.push(Reply::Stream(vec![Downlink::new().chunk(&[frame().model(sim::MODEL).card(plan).token("t1").done()])]));
    sim.push(after_plan(&scene, &key));
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    until("the plan card opened", || interaction::has_open_request(&id)).await;
    interaction::decide_open_plan(&id, Some(Permission::AcceptEdits), None).unwrap();
    turn.await.unwrap();
    assert_eq!(own_mode(&id), Some(Permission::AcceptEdits));
}

/// The user makes the chat stricter while only its subagents work: its own reply has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stricter_mode_holds_for_the_subagents_that_work_alone() {
    let d = Delegated::new(Permission::FullAccess, |scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of("5c0ffee8", REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "write_file", json!({ "path": "a.txt", "content": "a" })));
        events.push(down.chunk(&[base.text("Written.").token("t9").done()]));
        vec![Reply::Stream(events)]
    }).await;
    let queued = agents::test_add(&d.jobs[0], "agent-2", "Second task");
    choose_permission(&d.chat, Permission::Plan).unwrap();
    d.sim.open("one");
    until("the subagent wrote or was refused", || d.sim.calls().len() == 1).await;
    let (written, waits) = (d.scene.root.join("a.txt").exists(), agents::test_job(&queued).unwrap().permission);
    d.end().await;
    assert!(!written, "a subagent wrote a file in a chat that is in Plan");
    assert_eq!(waits, Permission::Plan, "the queued one starts later, in the mode before");
}

/// A subagent's page drops its stream, so its delivery is unclear. Nobody can settle that: its chat is
/// not one the user writes in. So it must not hold up the queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagents_unclear_delivery_does_not_shut_the_queue() {
    let scene = Scene::new().await;
    let _quiet = crate::api::test_settings(|s| s.wake_chats = false); // no report of their own
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = [0,1].map(|i| crate::server::test_relay(&state, i));
    let sim = Sim::install(vec![answer(CONV, "I'll ask a subagent."), Reply::Stream(vec![Ev::Fail("the page dropped the stream".into())]), answer("5c0ffee4", "Hi.")]);
    let parent = scene.send(None, "Use a subagent", Permission::Auto).await;
    let runner = QueueRunner::start(&scene);
    let one = agents::test_start(&scene.app, &parent.id, &scene.project, "First task", Permission::Auto, sim::MODEL);
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    until("the job ended", || agents::test_job(&one).unwrap().finished.is_some() && idle()).await;
    let worker = agents::test_job(&one).unwrap().chat.unwrap();
    let unclear = receipt::unresolved(&store::chat(&worker).unwrap()).map(str::to_owned);
    // A message that waits its turn, as one written while another reply works.
    interaction::enqueue_send(&scene.app, scene.turn(None, "Hello", Permission::Auto), vec![], &mut RUN.lock().unwrap()).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let (sends, resumed) = (sim.sends().len(), store::resume_queue(None));
    let settled = store::update_chat_atomic(&parent.id, |c| receipt::mark_delivered(c, unclear.as_deref().unwrap_or_default()));
    let paused = interaction::queue_snapshot()["paused"].clone();
    dispatcher.abort();
    agents::test_clear();
    drop(runner);
    assert_eq!((sends, &resumed), (3, &Ok(())), "unclear: {unclear:?}, paused: {paused}, Mark as delivered on the open chat: {settled:?}");
}

/// the same after the user stops a subagent that has not answered yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_a_subagent_early_does_not_shut_the_queue() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = [0,1].map(|i| crate::server::test_relay(&state, i));
    let mut d = Downlink::new();
    let late = Reply::Stream(vec![Ev::Gate("job"), d.chunk(&[Frame::of("5c0ffee8", REPLY).model(sim::MODEL).text("Late.").token("t").done()])]);
    let sim = Sim::install(vec![answer(CONV, "I'll ask a subagent."), late]);
    let parent = scene.send(None, "Use a subagent", Permission::Auto).await;
    let runner = QueueRunner::start(&scene);
    let one = agents::test_start(&scene.app, &parent.id, &scene.project, "First task", Permission::Auto, sim::MODEL);
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    until("the job runs", || sim.waiting_at("job")).await;
    agents::stop(&parent.id, None).unwrap();
    until("it stopped", || idle() && agents::test_job(&one).unwrap().finished.is_some()).await;
    let shut = store::has_uncertain_delivery(&parent.id);
    dispatcher.abort();
    drop(runner);
    agents::test_clear();
    crate::binding::forget_owed();
    assert!(!shut, "the queue is shut");
}
