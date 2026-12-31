//! The app ends by itself in the middle of work, and the next start goes on with it (chat/journal.rs).
use super::journeys::works;
use super::*;

const READ: (&str, Value) = ("read_file", Value::Null);
fn read(scene: &Scene, gate: &'static str) -> Reply { works(scene, &[(READ.0, json!({ "path": "notes.txt" }))], Some(gate), "Never seen.") }

/// What the file of open tasks says.
pub(super) fn tasks(file: Option<&journal::TestFile>) -> Value { serde_json::from_slice(&std::fs::read(&file.unwrap().0).unwrap()).unwrap() }

/// The app ends and starts again, with what is on the disk at this moment.
pub(super) async fn restart(scene: &Scene, id: &str, file: &mut Option<journal::TestFile>) {
    let next = scene._dir.path().join(store::new_id());
    let saved = {
        let open = &file.as_ref().unwrap().0;
        let saved = store::copy_for_test(&open.with_file_name("chats.json"), &next);
        std::fs::copy(open, journal::path(&next)).unwrap();
        saved
    };
    *file = None;
    let turns: Vec<_> = RUN.lock().unwrap().iter().flatten().map(|r| r.turn).collect();
    for turn in turns { chat_stop(Some(turn)); }
    until("the old app is gone", idle).await;
    interaction::clear_hold(&scene.app);
    crate::shell::forget_owned(id);
    wake::forget(id);
    store::load(saved).unwrap();
    *file = Some(journal::TestFile::new(&next));
}

/// A chat at work in the app, with the file of open tasks.
struct Night { id: String, file: Option<journal::TestFile>, _runner: QueueRunner, sim: Sim, _settings: Box<dyn std::any::Any>, scene: Scene }

impl Night {
    async fn new() -> Night {
        let n = Self::with(Permission::Auto, |scene| read(scene, "crash")).await;
        until("it works", || n.sim.waiting_at("crash")).await;
        n
    }

    async fn with(mode: Permission, reply: impl Fn(&Scene) -> Reply) -> Night {
        let scene = Scene::new().await;
        *USAGE.lock().unwrap() = sim::usage(3, None);
        let _settings = Box::new(crate::api::test_settings(|s| s.wake_chats = true));
        let _runner = QueueRunner::start(&scene);
        let file = Some(journal::TestFile::new(scene._dir.path()));
        let sim = Sim::install(vec![reply(&scene)]);
        sim.set_usage(sim::usage(3, None));
        let started = scene.start(None, "Sum up my notes", mode);
        let id = started.chat.clone();
        scene.spawn(started);
        Night { id, file, _runner, sim, _settings, scene }
    }

    fn tasks(&self) -> Value { tasks(self.file.as_ref()) }

    async fn restart(&mut self) { restart(&self.scene, &self.id, &mut self.file).await; }

    async fn replied(&self, messages: usize) -> store::Chat {
        until("the chat was answered", || { let c = store::chat(&self.id).unwrap(); c.messages.len() == messages && c.messages[messages - 1].done.is_some() && idle() }).await;
        store::chat(&self.id).unwrap()
    }

    async fn stays(&self, sends: usize) {
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(idle() && self.sim.sends().len() == sends, "{} messages went out", self.sim.sends().len());
    }
}

impl Drop for Night { fn drop(&mut self) { crate::shell::forget_owned(&self.id); wake::forget(&self.id); *USAGE.lock().unwrap() = Value::Null; } }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_the_app_ended_on_goes_on_from_its_steps() {
    let mut n = Night::new().await;
    until("it is on the list", || n.tasks()["chats"][&n.id]["running"] == true).await;
    n.sim.push(answer("5c0ffee1", "Your notes say one."));
    n.restart().await;
    assert!(listed_interrupted().is_empty(), "no card asks about it");
    let chat = n.replied(4).await;
    let prompt = n.sim.sends()[1].prompt.clone();
    assert!(prompt.contains("broke off before it was complete") && prompt.contains("Sum up my notes") && prompt.contains("read_file notes.txt"), "{prompt}");
    assert_eq!((chat.messages[2].wake[0].text.as_str(), chat.messages[3].receipt.as_ref().unwrap().mode), ("Progravity closed in the middle of the last reply.", Permission::Auto));
    until("nothing is open any more", || n.tasks()["chats"] == json!({})).await;
    n.restart().await;
    n.stays(2).await;
}

/// The step of a command is on record when it ends. After a crash Gemini started one again that it knew nothing of (live
/// 2026-12-31).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_hears_of_the_command_its_reply_waited_for() {
    let mut n = Night::with(Permission::FullAccess, |scene| works(scene, &[("exec_command", json!({ "cmd": super::LONG_COMMAND }))], None, "Never seen.")).await;
    until("the command is noted", || !store::chat(&n.id).unwrap().background.is_empty()).await;
    n.sim.push(answer("5c0ffee1", "It may have run."));
    n.restart().await;
    let chat = n.replied(4).await;
    let prompt = n.sim.sends()[1].prompt.clone();
    assert!(prompt.contains("were at work when the app closed") && prompt.contains(super::LONG_COMMAND), "{prompt}");
    assert!(chat.background.is_empty());
    drop(n);

    // One that ended is on record as a step, and nothing says that it was lost.
    let short = if cfg!(windows) { "Start-Sleep 3" } else { "sleep 3" };
    let n = Night::with(Permission::FullAccess, |scene| works(scene, &[("exec_command", json!({ "cmd": short }))], Some("after"), "Done.")).await;
    until("the command is noted", || !store::chat(&n.id).unwrap().background.is_empty()).await;
    until("it ended", || n.sim.waiting_at("after") && store::chat(&n.id).unwrap().background.is_empty()).await;
    n.sim.open("after");
    n.replied(2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_goes_on_after_quit_stop_or_too_many_crashes() {
    let mut n = Night::new().await;
    journal::quit();
    n.restart().await;
    n.stays(1).await;
    assert_eq!(listed_interrupted(), std::slice::from_ref(&n.id), "the user decides");
    drop(n);

    let mut n = Night::new().await;
    chat_stop(running_turn(&n.id));
    until("it stopped", || idle() && n.tasks()["chats"] == json!({})).await;
    n.restart().await;
    n.stays(1).await;
    drop(n);

    let mut n = Night::new().await;
    for (start, sends) in [(1, 2), (2, 3), (3, 4)] {
        n.sim.push(read(&n.scene, "crash"));
        n.restart().await;
        until("it goes on", || n.sim.sends().len() == sends && n.sim.waiting_at("crash")).await;
        until("the start is noted", || n.tasks()["starts"].as_array().unwrap().len() == start && n.tasks()["chats"][&n.id]["running"] == true).await;
    }
    n.restart().await;
    n.stays(4).await;
}

#[tokio::test]
async fn the_journal_retries_a_failed_stop_save() {
    let scene = Scene::new().await;
    let file = journal::TestFile::new(&scene._dir.path().join(store::HISTORY));
    let store = scene._dir.path().join("chats.json");
    journal::note([("active".into(), journal::Task::default())].into(), vec![]);
    store::refuse_saves_for_test(&store, true);
    let retry = journal::note(Default::default(), vec![]);
    store::refuse_saves_for_test(&store, false);
    journal::note(Default::default(), vec![]);
    assert_eq!(tasks(Some(&file))["chats"], json!({}));
    assert!(retry.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_journal_does_not_reopen_a_globally_paused_queue() {
    let n = Night::new().await;
    interaction::queue_message(running_turn(&n.id).unwrap(), "Wait for me").unwrap();
    interaction::pause("The queue was stopped.");
    wake::pass(&n.scene.app);
    assert_eq!(n.tasks()["chats"][&n.id]["queue"], false);
    chat_stop(running_turn(&n.id));
    until("it stopped", idle).await;
}

/// The user's own message that waited goes out and takes along what the last reply was cut off at. A limit still holds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_waited_goes_on_too_and_the_limit_still_counts() {
    let mut n = Night::new().await;
    interaction::queue_message(running_turn(&n.id).unwrap(), "Then the plan").unwrap();
    interaction::wake_queue(); // As the window's command does.
    until("both are on the list", || { let t = n.tasks()["chats"][&n.id].clone(); t["running"] == true && t["queue"] == true }).await;
    n.sim.push(answer("5c0ffee1", "Your notes say one, and that is the plan."));
    interaction::TEST_RESET_MARGIN.store(200, Ordering::Relaxed);
    let reset = store::now() + 3_000;
    n.sim.set_usage(sim::usage(100, Some(reset)));
    *USAGE.lock().unwrap() = Value::Null; // The next start has not read it yet.
    n.restart().await;
    n.stays(1).await;
    read_usage_hollow(&n.scene.app).await;
    n.stays(1).await;
    reset_known().await;
    n.sim.set_usage(sim::usage(3, None));
    until("both were answered", || n.sim.sends().len() == 2 && idle()).await;
    let prompt = n.sim.sends()[1].prompt.clone();
    assert!(["Sum up my notes", "read_file notes.txt", "Then the plan"].iter().all(|part| prompt.contains(part)), "{prompt}");
    assert_eq!((paused(&n.id), queued(&n.id).0), (None, vec![]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_news_keeps_the_strictest_permission() {
    let scene = Scene::new().await;
    let _sim = Sim::install(vec![answer(CONV, "Done.")]);
    let id = scene.send(None, "Check", Permission::Auto).await.id;
    let news = crate::shell::Unheard {
        id: "command".into(), news: Some(wake::News::default()),
        asked: vec![interaction::Config::strict(Permission::Auto), interaction::Config::strict(Permission::Plan)],
        ..Default::default()
    };
    wake::resume(&id, journal::Task { news: vec![news], ..Default::default() });
    let permission = crate::shell::news()[&id].asked[0].permission;
    crate::shell::forget_owned(&id);
    wake::forget(&id);
    assert_eq!(permission, Some(Permission::Plan));
}

/// A subagent goes on in its own chat, and its report still comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagents_go_on_too() {
    let d = Delegated::new(Permission::Auto, |_| vec![gated("5c0ffee9", REPLY, "one", "One.")]).await;
    let ids = agents::active();
    assert_eq!(ids, d.jobs);
    d.sim.push(answer("5c0ffee9", "Checked after all."));
    d.sim.push(answer(CONV, "It is checked."));
    agents::test_interrupt(&d.jobs[0]);
    until("the old app is gone", || idle() && !agents::test_job(&d.jobs[0]).unwrap().error.unwrap_or_default().starts_with("The app closed")).await;
    agents::resume(&ids);
    let chat = d.replied(4).await;
    assert_eq!(reply_text(&chat), "It is checked.");
    d.end().await;
}
