//! A reply that the usage limit cut off goes on after the reset (chat/wake.rs), with the simulator.
use super::{wakes::write_in, *};

struct Limited { id: String, reset: u64, _runner: QueueRunner, sim: Sim, _settings: Box<dyn std::any::Any>, scene: Scene }

impl Limited {
    /// The first reply reads a file and then meets the limit, which resets after four seconds: a reset that passes
    /// before a slow computer has read it is none.
    async fn new(goes_on: bool) -> Limited {
        let scene = Scene::new().await;
        *USAGE.lock().unwrap() = Value::Null;
        interaction::TEST_RESET_MARGIN.store(200, Ordering::Relaxed);
        std::fs::write(scene.root.join("notes.txt"), "one\n").unwrap();
        // Background work has a switch of its own.
        let _settings = Box::new(crate::api::test_settings(move |s| (s.go_on_after_limit, s.wake_chats) = (goes_on, false)));
        let _runner = QueueRunner::start(&scene);
        let sim = Sim::install(vec![calls_then(&entry_title(&scene, 0), &[("read_file", json!({ "path": "notes.txt" }))], LIMIT_TEXT)]);
        let reset = store::now() + 4_000;
        sim.set_usage(sim::usage(100, Some(reset)));
        let id = scene.send(None, "Sum up my notes", Permission::AcceptEdits).await.id;
        assert!(store::chat(&id).unwrap().messages[1].error.as_deref().unwrap().starts_with(USAGE_LIMIT));
        Limited { id, reset, _runner, sim, _settings, scene }
    }

    async fn replied(&self, messages: usize) -> store::Chat {
        until("the chat was answered", || { let c = store::chat(&self.id).unwrap(); c.messages.len() == messages && c.messages[messages - 1].done.is_some() && idle() }).await;
        store::chat(&self.id).unwrap()
    }
}

impl Drop for Limited {
    fn drop(&mut self) {
        crate::shell::forget_owned(&self.id);
        interaction::clear_hold(&self.scene.app);
        interaction::TEST_RESET_MARGIN.store(interaction::RESET_MARGIN_MS, Ordering::Relaxed);
        *USAGE.lock().unwrap() = Value::Null;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_the_limit_cut_off_goes_on_after_the_reset() {
    let l = Limited::new(true).await;
    until("it waits in the queue", || queued(&l.id).0.len() == 1).await;
    // The app reads when the limit resets once the reply has ended.
    until("the reset is known", || interaction::held_until() == Some(l.reset)).await;
    assert!(crate::shell::work_alone(), "the chat needs the computer awake for the reset");
    let state = wake::state(&l.id);
    assert_eq!((&state["pending"], &state["limit"], &state["held"]), (&json!(true), &json!(true), &Value::Null), "a goal waits for it");
    l.sim.push(answer(CONV, "Your notes say one."));
    l.sim.set_usage(sim::usage(3, None));
    let chat = l.replied(4).await;
    assert!(chat.messages[2].time.unwrap() >= l.reset + 200, "not before the reset");
    let prompt = l.sim.sends()[1].prompt.clone();
    assert!(prompt.contains("usage limit cut your last reply off, and it has reset") && prompt.contains("Sum up my notes") && prompt.contains("read_file notes.txt"), "{prompt}");
    assert!(!prompt.contains("background work"), "{prompt}");
    let wake = &chat.messages[2].wake;
    assert!(wake.len() == 1 && wake[0].limit && reply_text(&chat) == "Your notes say one.");
    assert_eq!(chat.messages[3].receipt.as_ref().unwrap().mode, Permission::AcceptEdits, "in the mode it had");
    assert_eq!(wake::state(&l.id)["pending"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_user_can_take_it_back_and_the_switch_turns_it_off() {
    let l = Limited::new(true).await;
    until("it waits in the queue", || queued(&l.id).0.len() == 1).await;
    let item = json!(store::chat(&l.id).unwrap().input.shown())["queue"][0]["id"].as_str().unwrap().to_owned();
    interaction::remove_queued(&l.id, &item).unwrap();
    assert_eq!(wake::state(&l.id)["pending"], false);
    l.sim.set_usage(sim::usage(3, None));
    tokio::time::sleep(Duration::from_millis((l.reset + 900).saturating_sub(store::now()))).await;
    assert_eq!(l.sim.sends().len(), 1, "nothing goes by itself");
    l.sim.push(answer(CONV, "Here."));
    write_in(&l.scene, Some(&l.id), "Go on then");
    l.replied(4).await;
    drop(l);

    let l = Limited::new(false).await;
    l.sim.set_usage(sim::usage(3, None));
    tokio::time::sleep(Duration::from_millis((l.reset + 900).saturating_sub(store::now()))).await;
    assert!(l.sim.sends().len() == 1 && queued(&l.id).0.is_empty());
    drop(l);

    // Switched off while one waits.
    let l = Limited::new(true).await;
    until("it waits in the queue", || queued(&l.id).0.len() == 1).await;
    wake::limit_off();
    interaction::wake_queue();
    until("it left the queue", || queued(&l.id).0.is_empty()).await;
    assert_eq!(wake::state(&l.id)["pending"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_three_times_in_a_row_it_waits_for_the_user() {
    let l = Limited::new(true).await;
    for round in 2..=4 {
        l.sim.push(answer(CONV, LIMIT_TEXT));
        l.sim.set_usage(sim::usage(100, Some(store::now() + 7_000)));
        l.replied(round * 2).await;
    }
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(l.sim.sends().len() == 4 && queued(&l.id).0.is_empty(), "{} sends", l.sim.sends().len());
    assert_eq!(wake::state(&l.id)["pending"], false);
}

/// At a full pool Gemini answers on a much lighter model instead of refusing. Nothing goes out then, the user is told,
/// and the message goes on after the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_pool_stops_the_message_before_it_goes_out() {
    let scene = Scene::new().await;
    interaction::TEST_RESET_MARGIN.store(200, Ordering::Relaxed);
    let _settings = crate::api::test_settings(|s| (s.go_on_after_limit, s.wake_chats) = (true, false));
    let _runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![answer(CONV, "Your notes say one.")]);
    let reset = store::now() + 8_000;
    sim.set_usage(sim::usage(100, Some(reset)));
    *USAGE.lock().unwrap() = sim::usage(100, Some(reset));
    let id = scene.send(None, "Sum up my notes", Permission::AcceptEdits).await.id;
    let error = store::chat(&id).unwrap().messages[1].error.clone().unwrap();
    assert!(error.starts_with(USAGE_LIMIT) && error.contains("100% of this account's usage"), "{error}");
    assert!(sim.sends().is_empty(), "nothing went to Gemini");
    until("it waits in the queue", || queued(&id).0.len() == 1).await;
    reset_known().await;
    sim.set_usage(sim::usage(3, None));
    until("the chat was answered", || { let c = store::chat(&id).unwrap(); c.messages.len() == 4 && c.messages[3].done.is_some() && idle() }).await;
    let chat = store::chat(&id).unwrap();
    assert!(chat.messages[2].time.unwrap() >= reset, "not before the reset");
    assert_eq!(reply_text(&chat), "Your notes say one.");
    let prompt = sim.sends()[0].prompt.clone();
    assert!(prompt.contains("you have not read it yet") && prompt.contains("Sum up my notes"), "{prompt}");

    // The same in a chat that Gemini knows, with a file.
    crate::attach::init(std::path::PathBuf::from(crate::test_dir::home()).join("sim-attachments"));
    let root = scene.root.canonicalize().unwrap();
    std::fs::write(root.join("shot.png"), b"\x89PNG\r\n\x1a\n picture").unwrap();
    sim.push(answer(CONV, "It shows a bill."));
    let reset = store::now() + 8_000;
    sim.set_usage(sim::usage(100, Some(reset)));
    *USAGE.lock().unwrap() = sim::usage(100, Some(reset));
    let mut turn = scene.turn(Some(&id), "What does it show?", Permission::AcceptEdits);
    turn.media = vec![crate::attach::media(&root, root.join("shot.png")).unwrap()];
    drive(scene.app.clone(), start_turn(&scene.app, turn, Pick::User).unwrap(), None).await;
    assert_eq!((sim.sends().len(), sim.uploads().len()), (1, 0));
    reset_known().await;
    sim.set_usage(sim::usage(3, None));
    until("the question was answered", || { let c = store::chat(&id).unwrap(); c.messages.len() == 8 && c.messages[7].done.is_some() && idle() }).await;
    let prompt = sim.sends()[1].prompt.clone();
    assert!(prompt.contains("What does it show?\nAttached to it: shot.png.") && !prompt.contains("Sum up my notes"), "{prompt}");
    assert_eq!(sim.uploads().len(), 1);
    crate::shell::forget_owned(&id);
    interaction::clear_hold(&scene.app);
    interaction::TEST_RESET_MARGIN.store(interaction::RESET_MARGIN_MS, Ordering::Relaxed);
    *USAGE.lock().unwrap() = Value::Null;
}
