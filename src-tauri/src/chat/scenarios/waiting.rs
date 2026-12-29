//! Steps that the user answers after Gemini's call ended (chat/late.rs), with the simulator.
use super::{wakes::{until_told, write_in}, *};

struct Away { id: String, _runner: QueueRunner, sim: Sim, _settings: Box<dyn std::any::Any>, _window: Window, scene: Scene }

/// Gemini's time for a call is over quickly.
struct Window;
impl Window { fn short() -> Self { TEST_ASK_WINDOW.store(250, Ordering::Relaxed); Self } }
impl Drop for Window { fn drop(&mut self) { TEST_ASK_WINDOW.store(ASK_WINDOW.as_millis() as u64, Ordering::Relaxed); } }

impl Away {
    /// Gemini asks for `calls`, nobody answers, and its reply ends.
    async fn new(mode: Permission, calls: &[(&str, Value)]) -> Away {
        let scene = Scene::new().await;
        *USAGE.lock().unwrap() = Value::Null;
        std::fs::write(scene.root.join("notes.txt"), "one\n").unwrap();
        let _settings = Box::new(crate::api::test_settings(|s| s.wake_chats = true));
        let _runner = QueueRunner::start(&scene);
        let _window = Window::short();
        let sim = Sim::install(vec![calls_then(&entry_title(&scene, 0), calls, "It waits for you.")]);
        let id = scene.send(None, "Do it", mode).await.id;
        Away { id, _runner, sim, _settings, _window, scene }
    }

    fn cards(&self) -> Vec<Value> { open_asks(&self.id) }
    fn click(&self, allow: bool, reason: Option<&str>) -> Result<Option<String>, String> {
        late::answer(None, self.cards()[0]["ask"]["id"].as_u64().unwrap(), allow, reason, false).expect("the card is open")
    }
    async fn replied(&self, messages: usize) -> store::Chat {
        until("the chat was answered", || { let c = store::chat(&self.id).unwrap(); c.messages.len() == messages && c.messages[messages - 1].done.is_some() && idle() }).await;
        store::chat(&self.id).unwrap()
    }
    async fn step(&self) -> Value {
        until("the step says how it went", || store::chat(&self.id).unwrap().messages[1].tools[0].get("waits").is_none()).await;
        store::chat(&self.id).unwrap().messages[1].tools[0].clone()
    }
    fn prompt(&self, i: usize) -> String { self.sim.sends()[i].prompt.clone() }
}

impl Drop for Away {
    fn drop(&mut self) { crate::shell::forget_owned(&self.id); crate::shell::drop_for_test(&self.id); }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_waits_for_the_user_and_its_result_goes_on_the_chat() {
    let a = Away::new(Permission::Ask, &[("exec_command", json!({ "cmd": until_told("go", "3 tests pass", 0), "purpose": "Runs the tests" })), ("exec_command", json!({ "cmd": until_told("go", "3 tests pass", 0), "purpose": "Runs the tests again" }))]).await;
    let told = refusal(&a.sim.calls()[0].1);
    assert!(told.contains("It waits for them") && told.contains("Do not call it again"), "{told}");
    assert!(refusal(&a.sim.calls()[1].1).contains("already waits"));
    let cards = a.cards();
    assert_eq!((cards.len(), &cards[0]["detached"], cards[0]["ask"].get("left_ms")), (1, &json!(true), None), "one card, without an end");
    let before = store::chat(&a.id).unwrap();
    assert_eq!((&before.messages[1].tools[0]["waits"], &before.messages[1].tools[0]["summary"]), (&cards[0]["ask"]["waits"], &json!("Waits for you")));
    assert!(waiting_chats().iter().any(|c| c.chat == a.id) && !before.background.is_empty());
    assert_eq!(a.sim.sends().len(), 1, "nothing goes out before the answer");

    a.sim.push(answer(CONV, "All tests pass."));
    a.click(true, None).unwrap();
    assert!(a.cards().is_empty() && late::answer(None, cards[0]["ask"]["id"].as_u64().unwrap(), true, None, false).is_none(), "a second click runs nothing");
    // The step has its answer before the command may end: a shell that starts fast would otherwise put the end in it.
    let step = a.step().await;
    std::fs::write(a.scene.root.join("go"), "").unwrap();
    let chat = a.replied(4).await;
    let prompt = a.prompt(1);
    assert!(prompt.contains("Exit code 0.") && prompt.contains("3 tests pass"), "{prompt}");
    assert_eq!((chat.messages[2].wake.len(), reply_text(&chat).as_str()), (1, "All tests pass."));
    assert!(step["ok"] == true && step["summary"] == "still running", "{step}");
    assert!(chat.background.is_empty() && a.sim.sends().len() == 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_written_once_allowed_and_undo_takes_it_back() {
    let a = Away::new(Permission::Ask, &[("write_file", json!({ "path": "new.txt", "content": "hello\n" }))]).await;
    assert!(!a.scene.root.join("new.txt").exists());
    a.sim.push(answer(CONV, "It is there now."));
    a.click(true, None).unwrap();
    let chat = a.replied(4).await;
    assert_eq!(std::fs::read_to_string(a.scene.root.join("new.txt")).unwrap(), "hello\n");
    let step = a.step().await;
    assert!(step["ok"] == true && step["created"] == true && step["detail"].as_str().unwrap().contains("+hello"), "{step}");
    let prompt = a.prompt(1);
    assert!(prompt.contains("The user allowed a call") && prompt.contains("[as you sent it]"), "{prompt}");
    assert_eq!(chat.messages[2].wake[0].text, "You allowed it: Write new.txt");
    let files = crate::tools::checkpoints::undo_edits(a.id.clone(), chat.messages[1].id.clone(), None).await.unwrap();
    assert!(files.len() == 1 && !a.scene.root.join("new.txt").exists(), "Undo of the reply that asked covers it");
}

/// One card for a change to several files, one step that lists them, and one Undo for all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_yes_changes_several_files_and_undo_takes_all_back() {
    let files = json!([{ "path": "notes.txt", "old_string": "one", "new_string": "two" }, { "path": "docs/new.txt", "content": "hello\n" }]);
    let a = Away::new(Permission::Ask, &[("edit_file", json!({ "files": files }))]).await;
    let cards = a.cards();
    assert_eq!((cards.len(), &cards[0]["ask"]["args"]["files"], cards[0]["ask"].get("suggest_rule")), (1, &files, None));
    let read = |file: &str| std::fs::read_to_string(a.scene.root.join(file)).unwrap_or_default();
    assert_eq!((read("notes.txt").as_str(), read("docs/new.txt").as_str()), ("one\n", ""));
    a.sim.push(answer(CONV, "Both are done."));
    a.click(true, None).unwrap();
    let chat = a.replied(4).await;
    assert_eq!((read("notes.txt").as_str(), read("docs/new.txt").as_str()), ("two\n", "hello\n"));
    let step = a.step().await;
    assert_eq!((&step["summary"], &step["args"]), (&json!("+2 −1"), &json!({ "files": [{ "path": "notes.txt" }, { "path": "docs/new.txt" }] })));
    assert_eq!((&step["files"][0]["summary"], &step["files"][1]["created"]), (&json!("+1 −1"), &json!(true)));
    let prompt = a.prompt(1);
    assert!(prompt.contains("docs/new.txt") && !prompt.contains("old_string"), "{prompt}");
    assert_eq!(chat.messages[2].wake[0].text, "You allowed it: Edit notes.txt, docs/new.txt");
    assert_eq!(crate::chat::work(&chat.messages[..2]).files, ["notes.txt", "docs/new.txt"]);
    let undone = crate::tools::checkpoints::undo_edits(a.id.clone(), chat.messages[1].id.clone(), None).await.unwrap();
    assert_eq!((undone.len(), read("notes.txt").as_str(), a.scene.root.join("docs/new.txt").exists()), (2, "one\n", false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_changed_while_the_step_waited_is_left_alone() {
    let a = Away::new(Permission::Ask, &[("write_file", json!({ "path": "new.txt", "content": "Gemini's\n" }))]).await;
    std::fs::write(a.scene.root.join("new.txt"), "the user's\n").unwrap();
    // A later turn fully reads the new file. The earlier card still covers creation only.
    let root = a.scene.root.canonicalize().unwrap();
    tools::call_in(a.id.clone(), root, Instant::now() + Duration::from_secs(10),
        "read_file", &json!({ "path": "new.txt" })).await.unwrap();
    a.sim.push(answer(CONV, "I will read it first."));
    a.click(true, None).unwrap();
    let chat = a.replied(4).await;
    assert_eq!(std::fs::read_to_string(a.scene.root.join("new.txt")).unwrap(), "the user's\n");
    assert_eq!((&a.step().await["ok"], chat.messages[2].wake[0].text.as_str()), (&json!(false), "It did not work: Write new.txt"));
}

/// The user undid an earlier reply, which took this one's edits of the file back too. An edit that runs after that
/// is there, so the receipt and Undo count it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_that_runs_after_an_undo_counts_again() {
    let a = Away::new(Permission::Ask, &[("write_file", json!({ "path": "new.txt", "content": "hello\n" }))]).await;
    store::update_chat(&a.id, |c| { for file in ["new.txt", "old.txt"] { c.messages[1].undone.insert(file.into(), "earlier".into()); } Ok(()) }).unwrap();
    a.sim.push(answer(CONV, "It is there now."));
    a.click(true, None).unwrap();
    let chat = a.replied(4).await;
    assert_eq!(chat.messages[1].undone.keys().collect::<Vec<_>>(), ["old.txt"]);
    let files = crate::tools::checkpoints::undo_edits(a.id.clone(), chat.messages[1].id.clone(), None).await.unwrap();
    assert!(files.len() == 1 && !a.scene.root.join("new.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_no_costs_no_message_and_a_reason_goes_at_once() {
    let edit = |to: &str| ("edit_file", json!({ "path": "notes.txt", "old_string": "one", "new_string": to }));
    let a = Away::new(Permission::Ask, &[edit("two"), edit("three")]).await;
    assert_eq!(a.cards().len(), 2);
    a.click(false, None).unwrap();
    assert_eq!(a.step().await["summary"], "The user denied this call");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(a.sim.sends().len(), 1);
    a.sim.push(answer(CONV, "Then four."));
    a.click(false, Some("Make it four.")).unwrap();
    a.replied(4).await;
    let prompt = a.prompt(1);
    assert!(prompt.contains("said: Make it four.") && prompt.contains("The user denied this call in Progravity"), "both answers: {prompt}");
    assert_eq!(std::fs::read_to_string(a.scene.root.join("notes.txt")).unwrap(), "one\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plan_mode_still_counts_when_the_user_allows() {
    let a = Away::new(Permission::Ask, &[("write_file", json!({ "path": "new.txt", "content": "x" }))]).await;
    let mode = |mode| store::update_chat(&a.id, |c| { c.permission = Some(mode); Ok(()) }).unwrap();
    mode(Permission::Plan);
    assert!(a.click(true, None).unwrap_err().contains("Plan mode") && a.cards().len() == 1, "the card stays");
    mode(Permission::Ask);
    a.sim.push(answer(CONV, "Done."));
    a.click(true, None).unwrap();
    a.replied(4).await;
    assert!(a.scene.root.join("new.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_what_its_reply_asked_and_keeps_what_an_older_one_asked() {
    let a = Away::new(Permission::Ask, &[("write_file", json!({ "path": "old.txt", "content": "x" }))]).await;
    let mut d = Downlink::new();
    a.sim.push(Reply::Stream(vec![
        d.chunk(&[Frame::of(CONV, REPLY2).model(sim::MODEL).tool(0, &entry_title(&a.scene, 0), 1)]),
        Ev::Call { entry: 0, tool: "write_file".into(), args: json!({ "path": "new.txt", "content": "x" }) },
        Ev::Gate("late"),
    ]));
    let started = a.scene.start(Some(&a.id), "And another", Permission::Ask);
    let turn_id = started.turn;
    let turn = a.scene.spawn(started);
    until("the reply goes on without its answer", || a.sim.waiting_at("late")).await;
    assert_eq!(a.cards().len(), 2);
    wake::user_wrote(&a.id, turn_id);
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    let cards = a.cards();
    assert_eq!((cards.len(), cards[0]["ask"]["args"]["path"].as_str()), (1, Some("old.txt")));
    // Going back in the chat, or deleting it, ends them all.
    crate::shell::taken_back(&a.id, u64::MAX);
    assert!(a.cards().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_that_waited_when_the_app_closed_never_runs_and_gemini_hears_so() {
    let a = Away::new(Permission::Ask, &[("write_file", json!({ "path": "new.txt", "content": "x" }))]).await;
    until("the chat remembers it", || !store::chat(&a.id).unwrap().background.is_empty()).await;
    late::forget(&a.id); // memory is gone
    a.sim.push(answer(CONV, "I will ask again."));
    write_in(&a.scene, Some(&a.id), "Go on");
    let chat = a.replied(4).await;
    let prompt = a.prompt(1);
    assert!(prompt.contains("- Write new.txt: waited for the user's permission when the app closed, and did not run."), "{prompt}");
    assert!(chat.background.is_empty() && !a.scene.root.join("new.txt").exists());
}

/// A subagent does not wait either: it reports, and the chat that started it hears of the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagents_step_waits_in_the_chat_that_started_it() {
    let d = Delegated::new(Permission::Ask, |scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of("5c0ffee8", REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "write_file", json!({ "path": "a.txt", "content": "a" })));
        events.push(down.chunk(&[base.text("a.txt waits for the user.").token("t9").done()]));
        vec![Reply::Stream(events)]
    }).await;
    let _window = Window::short(); // Under the scene's lock, as in `Away`.
    d.sim.open("one");
    until("the subagent ended", || idle() && d.status(0) == agents::Status::Done).await;
    let cards = open_asks(&d.chat);
    assert_eq!((cards.len(), &cards[0]["ask"]["worker"], &cards[0]["detached"]), (1, &json!("agent-1"), &json!(true)));
    assert!(refusal(&d.sim.calls()[0].1).contains("the chat that started you gets the result"));
    d.sim.push(answer(CONV, "agent-1 is through."));
    late::answer(None, cards[0]["ask"]["id"].as_u64().unwrap(), true, None, false).unwrap().unwrap();
    let chat = d.replied(4).await;
    assert!(d.scene.root.join("a.txt").exists() && open_asks(&d.chat).is_empty());
    let prompt = d.sim.sends().last().unwrap().prompt.clone();
    assert!(prompt.contains("The user allowed a call of subagent agent-1 that had waited"), "{prompt}");
    // Its answer waited for the user's, so one message brings both.
    let news: Vec<&str> = chat.messages[2].wake.iter().map(|n| n.text.as_str()).collect();
    assert!(news.len() == 2 && news[0].starts_with("First task is done after") && news[1] == "You allowed it: Write a.txt", "{news:?}");
    let worker = agents::test_job(&d.jobs[0]).unwrap().chat.unwrap();
    until("the subagent's step says so", || store::chat(&worker).unwrap().messages[1].tools[0]["ok"] == true).await;
    d.end().await;
}
