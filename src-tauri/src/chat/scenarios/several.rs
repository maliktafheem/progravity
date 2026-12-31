//! A second chat while one works (chat/apart.rs), with the simulator and a real Git repository.
use super::*;
use super::copies::{calls, change, git, repository, TEXT};
use crate::git::copies::State;

const OTHER: &str = "5c0ffeea";
fn edits(scene: &Scene) -> Reply {
    calls(scene, 0, CONV, REPLY, &[("edit_file", change("one", "ONE"))], "one", "One.")
}

/// The main entry and two extras are connected.
/// The scene goes last: the next test starts when it does.
struct Several { sim: Sim, _runner: QueueRunner, _relays: Vec<crate::server::TestRelay>, _settings: Box<dyn std::any::Any>, scene: Scene }

impl Several {
    async fn new(set_up: impl FnOnce(&Scene), settings: fn(&mut crate::api::Settings), replies: impl FnOnce(&Scene) -> Vec<Reply>) -> Self {
        let scene = Scene::new().await;
        set_up(&scene);
        let state = scene.app.state::<crate::server::Shared>().inner().clone();
        let _relays = (0..=2).map(|entry| crate::server::test_relay(&state, entry)).collect();
        let _settings = Box::new(crate::api::test_settings(settings));
        let sim = Sim::install(replies(&scene));
        let _runner = QueueRunner::start(&scene);
        Self { sim, _runner, _relays, _settings, scene }
    }
    fn message(&self, chat: Option<&str>, text: &str, mode: Permission) -> String { self.message_in(&self.scene.project, chat, text, mode) }
    fn message_in(&self, project: &str, chat: Option<&str>, text: &str, mode: Permission) -> String {
        let turn = NewTurn { project: project.into(), ..self.scene.turn(chat, text, mode) };
        send_or_queue(&self.scene.app, turn, vec![]).unwrap()["chat"].as_str().unwrap().to_owned()
    }
    async fn at(&self, gate: &'static str) { until(gate, || self.sim.waiting_at(gate)).await; }
    fn read(&self, path: &str) -> String { std::fs::read_to_string(self.scene.root.join(path)).unwrap_or_else(|_| "(none)".into()) }
    async fn end(self) {
        chat_stop(None);
        until("every turn ended", idle).await;
        crate::binding::forget_owed();
    }
}
fn ended(chat: &str) -> bool { store::chat(chat).is_some_and(|c| c.messages.last().is_some_and(|m| m.done.is_some())) && !RUN.lock().unwrap().iter().flatten().any(|r| r.chat == chat) }
fn holds(chat: &str) -> Option<String> { interaction::queue_snapshot()["holds"][chat].as_str().map(str::to_owned) }
fn apart(chat: &str) -> Option<State> { store::chat(chat).unwrap().messages.last().unwrap().apart.clone() }
fn worktrees(s: &Several) -> usize { git(&s.scene.root, &["worktree", "list"]).lines().count() - 1 }

/// In another project it starts at once, in its own folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_in_another_project_works_beside_the_first() {
    let mut other = None;
    let s = Several::new(|scene| {
        let root = scene.root.parent().unwrap().join("other");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), TEXT).unwrap();
        other = Some((store::add_project(crate::browse::display_path(&root.canonicalize().unwrap())).id, root));
    }, |_| {}, |scene| vec![gated(CONV, REPLY, "one", "One."), calls(scene, 1, OTHER, REPLY, &[("edit_file", change("one", "ONE"))], "two", "Two.")]).await;
    let (project, root) = other.unwrap();
    let first = s.message(None, "First", Permission::FullAccess);
    s.at("one").await;
    let second = s.message_in(&project, None, "Second", Permission::FullAccess);
    s.at("two").await;
    assert_eq!((std::fs::read_to_string(root.join("a.txt")).unwrap(), s.read("a.txt")), (TEXT.replace("one", "ONE"), "(none)".into()));
    assert!(!ended(&first) && apart(&second).is_none());
    s.sim.open("two");
    until("the second is done", || ended(&second)).await;
    assert_eq!(reply_text(&store::chat(&second).unwrap()), "Two.");
    s.sim.open("one");
    until("the first had its turn", || ended(&first)).await;
    assert_eq!(reply_text(&store::chat(&first).unwrap()), "One.");
    s.end().await;
}

/// In the same folder it gets a copy, and what it changed is in the project when its reply ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_in_the_same_folder_works_in_a_copy() {
    let s = Several::new(repository, |_| {}, |scene| vec![edits(scene),
        calls(scene, 1, OTHER, REPLY, &[("write_file", json!({"path":"before.txt","content":"earlier"})), ("edit_file", change("two", "two of the second")), ("exec_command", json!({ "cmd": if cfg!(windows) { "[IO.File]::WriteAllText((Join-Path $PWD 'made.txt'), \"made`n\")" } else { "echo made > made.txt" } }))], "two", "Two.")]).await;
    let first = s.message(None, "First", Permission::FullAccess);
    s.at("one").await;
    let second = s.message(None, "Second", Permission::FullAccess);
    until("the second works in a copy", || store::own_copy(&second).is_some()).await;
    s.at("two").await;
    let copy = store::own_copy(&second).unwrap();
    assert_eq!(holds(&second).as_deref(), Some("Works in its own copy, because \"First\" is changing a.txt."));
    assert!(store::own_copy(&first).is_none() && s.read("a.txt") == TEXT.replace("one", "ONE") && s.read("before.txt") == "earlier" && s.read("made.txt") == "(none)" && worktrees(&s) == 1);
    let told = s.sim.sends().last().unwrap().prompt.clone();
    assert!(told.contains("First") && told.contains("a.txt") && told.contains("own_copy"), "{told}");
    let row = store::chat(&second).unwrap().summary();
    assert_eq!((&row["worktree"], &row["copy"]), (&Value::Null, &json!({ "settles": [], "why": null })), "the window shows the project as ever");
    // The user and the first chat go on in the same file meanwhile.
    std::fs::write(s.scene.root.join("a.txt"), TEXT.replace("one", "ONE").replace("five", "five of the user")).unwrap();
    s.sim.open("two");
    until("the second is done", || ended(&second)).await;
    // The first chat still changes a.txt, so nothing of the second comes into the project yet.
    assert_eq!((s.read("a.txt"), s.read("made.txt")), (TEXT.replace("one", "ONE").replace("five", "five of the user"), "(none)".into()));
    assert_eq!(store::chat(&second).unwrap().summary()["copy"]["why"], json!("Waits for \"First\" to finish with a.txt."));
    assert!(store::own_copy(&second).is_some() && !ended(&first));

    s.sim.open("one");
    until("the first is done", || ended(&first)).await;
    until("the second's changes came back", || store::own_copy(&second).is_none() && matches!(apart(&second), Some(State::Back { .. }))).await;
    assert_eq!((s.read("a.txt"), s.read("made.txt")), (TEXT.replace("one", "ONE").replace("two", "two of the second").replace("five", "five of the user"), "made\n".into()));
    assert_eq!(apart(&second), Some(State::Back { files: vec!["a.txt".into(), "made.txt".into()], left: vec![], commits: None }));
    until("its copy is gone", || worktrees(&s) == 0 && !std::path::Path::new(&copy.root).exists()).await;
    let project = store::chat_project(&second).unwrap();
    until("the removal of the copy has ended", || !crate::chat::workspace_mutating(&project)).await;
    let reply = store::chat(&second).unwrap().messages.last().unwrap().id.clone();
    crate::tools::checkpoints::undo_edits(second.clone(), reply, None).await.unwrap();
    assert_eq!(s.read("before.txt"), "(none)");
    assert_eq!(s.read("made.txt"), "(none)");
    assert_eq!(s.read("a.txt"), TEXT.replace("one", "ONE").replace("five", "five of the user"));

    // Its next message works in the project when that is free, and Gemini hears it once.
    for (reply, says) in [("5e1f0003", true), ("5e1f0004", false)] {
        s.sim.push(gated(OTHER, reply, reply, "More."));
        s.message(Some(&second), "More", Permission::FullAccess);
        s.at(reply).await;
        let prompt = s.sim.sends().last().unwrap().prompt.clone();
        assert!(store::own_copy(&second).is_none() && prompt.contains("are in the project folder now") == says, "{prompt}");
        s.sim.open(reply);
        until("it is done", || ended(&second)).await;
    }
    s.end().await;
}

/// Both changed the same line: once the first chat is done with it, Gemini settles it in the copy with a reply of its
/// own, and the project is written once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clash_is_settled_before_the_project_changes() {
    let s = Several::new(repository, |_| {}, |scene| vec![edits(scene), calls(scene, 1, OTHER, REPLY, &[("edit_file", change("two", "two of the second"))], "two", "Two.")]).await;
    let first = s.message(None, "First", Permission::Auto);
    s.at("one").await;
    let second = s.message(None, "Second", Permission::Auto);
    s.at("two").await;
    let users = TEXT.replace("one", "ONE").replace("two", "two of the user");
    std::fs::write(s.scene.root.join("a.txt"), &users).unwrap();
    let marks = "<<<<<<< worktree/project\ntwo of the user\n=======\ntwo of the second\n>>>>>>> worktree/subagent\n";
    // The first chat is done by then, so the reply that settles it runs on the main page.
    s.sim.push(calls(&s.scene, 0, OTHER, REPLY2, &[("edit_file", change(marks, "two of both\n"))], "settled", "Settled."));
    s.sim.open("two");
    // Settled only once the first chat is done with a.txt.
    until("the second is done", || ended(&second)).await;
    assert_eq!(store::chat(&second).unwrap().summary()["copy"]["why"], json!("Waits for \"First\" to finish with a.txt."));
    s.sim.open("one");
    until("the first is done", || ended(&first)).await;
    s.at("settled").await;
    let asked = s.sim.sends().last().unwrap().prompt.clone();
    assert!(asked.contains("the project changed in the same places as you did: a.txt.") && !asked.contains("Another chat works in the project folder"), "{asked}");
    assert_eq!((s.read("a.txt"), &store::chat(&second).unwrap().summary()["copy"]), (users, &json!({ "settles": ["a.txt"], "why": null })));
    s.sim.open("settled");
    until("it is settled", || ended(&second) && store::own_copy(&second).is_none()).await;
    assert_eq!((s.read("a.txt"), worktrees(&s)), (TEXT.replace("one", "ONE").replace("two", "two of both"), 0));
    s.end().await;
}

/// Without a reply that settles it, the changes wait in the copy for the user.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_that_did_not_come_back_wait_for_the_user() {
    let s = Several::new(repository, |s| s.wake_chats = false, |scene| vec![gated(CONV, REPLY, "one", "One."), calls(scene, 1, OTHER, REPLY, &[("list_files", json!({"own_copy":true})), ("edit_file", change("two", "two of the second"))], "two", "Two.")]).await;
    s.message(None, "First", Permission::Auto);
    s.at("one").await;
    let second = s.message(None, "Second", Permission::Auto);
    s.at("two").await;
    assert_eq!(apart::copy_back(&s.scene.app, &second).await.unwrap_err(), "Gemini still works in this chat. Wait until it is done, or stop it.");
    let users = TEXT.replace("two", "two of the user");
    std::fs::write(s.scene.root.join("a.txt"), &users).unwrap();
    s.sim.open("two");
    until("the second is done", || ended(&second)).await;
    let copy = || store::chat(&second).unwrap().summary()["copy"].clone();
    assert_eq!((s.read("a.txt"), copy()["why"].as_str()), (users.clone(), Some("They clash with the project in a.txt.")));
    // Neither deleted nor moved with the changes in it.
    let refused = crate::agents::copy::leaving(|_, parent, _| parent == second).await.unwrap_err();
    assert!(refused.starts_with("The changes of the chat \"") && refused.contains("bring them back or delete the copy"), "{refused}");
    assert!(apart::copy_back(&s.scene.app, &second).await.unwrap_err().contains("Gemini settles that first"));
    assert_eq!(s.read("a.txt"), users);
    // The user settles it by hand, then brings them back.
    let own = store::own_copy(&second).unwrap();
    std::fs::write(std::path::Path::new(&own.path).join("a.txt"), TEXT.replace("two", "two by hand")).unwrap();
    assert!(!apart::copy_back(&s.scene.app, &second).await.unwrap());
    assert_eq!((s.read("a.txt"), copy(), worktrees(&s)), (TEXT.replace("two", "two by hand"), Value::Null, 0));
    assert!(apart::copy_drop(&s.scene.app, &second).await.unwrap_err().contains("no copy of the project any more"));
    s.end().await;
}

/// A stopped reply leaves its edits in the project, as it does without a copy. A commit on no branch gets one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_reply_brings_its_changes_too() {
    let s = Several::new(repository, |_| {}, |scene| vec![gated(CONV, REPLY, "one", "One."), calls(scene, 1, OTHER, REPLY,
        &[("exec_command", json!({"cmd":"git restore -- a.txt"})), ("edit_file", change("two", "two of the second")), ("exec_command", json!({ "cmd": "git -c user.name=T -c user.email=t@example.invalid commit -qam Second" }))], "two", "Two.")]).await;
    s.message(None, "First", Permission::FullAccess);
    s.at("one").await;
    let second = s.message(None, "Second", Permission::FullAccess);
    until("the second works in a copy", || store::own_copy(&second).is_some()).await;
    s.at("two").await;
    assert_eq!(s.read("a.txt"), TEXT);
    let turn = RUN.lock().unwrap().iter().flatten().find(|r| r.chat == second).unwrap().turn;
    chat_stop(Some(turn));
    until("it stopped", || ended(&second)).await;
    let Some(State::Back { files, commits: Some(branch), .. }) = apart(&second) else { panic!("{:?} {:?}", apart(&second), apart::why(&second)) };
    assert_eq!((files, s.read("a.txt"), worktrees(&s)), (vec!["a.txt".to_owned()], TEXT.replace("two", "two of the second"), 0));
    assert_eq!(git(&s.scene.root, &["log", "-1", "--format=%s", &branch]).trim(), "Second");
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn different_files_share_the_project_even_in_different_modes() {
    let s = Several::new(repository, |_| {}, |scene| vec![edits(scene), calls(scene, 1, OTHER, REPLY,
        &[("write_file", json!({"path":"b.txt","content":"second"}))], "two", "Two.")]).await;
    s.message(None, "First", Permission::Auto);
    s.at("one").await;
    let second = s.message(None, "Second", Permission::FullAccess);
    s.at("two").await;
    assert_eq!((s.read("a.txt"), s.read("b.txt"), worktrees(&s)), (TEXT.replace("one","ONE"), "second".into(), 0));
    assert!(store::own_copy(&second).is_none());
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_copy_only_the_clashing_edit_waits() {
    let s = Several::new(|scene| std::fs::write(scene.root.join("a.txt"), TEXT).unwrap(), |_| {}, |scene| vec![
        edits(scene), calls(scene, 1, OTHER, REPLY, &[("edit_file", change("two", "TWO"))], "two", "Two.")]).await;
    s.message(None, "First", Permission::Auto);
    s.at("one").await;
    let second = s.message(None, "Second", Permission::Auto);
    until("the edit waits", || holds(&second).is_some()).await;
    assert_eq!(holds(&second).unwrap(), "Waits for \"First\" to finish with a.txt.");
    assert_eq!(s.read("a.txt"), TEXT.replace("one", "ONE"));
    s.sim.open("one");
    s.at("two").await;
    assert!(holds(&second).is_none());
    assert_eq!(s.read("a.txt"), TEXT.replace("one", "ONE").replace("two","TWO"));
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn six_chats_run_and_workers_leave_the_last_entry_free() {
    let gates = ["one", "two", "three", "four", "five", "six"];
    let s = Several::new(|_| {}, |_| {}, |_| gates.iter().enumerate()
        .map(|(i, gate)| gated(&format!("5c0ffee{i}"), REPLY, gate, "Done.")).collect()).await;
    let state = s.scene.app.state::<crate::server::Shared>().inner().clone();
    let _extra = (3..6).map(|entry| crate::server::test_relay(&state, entry)).collect::<Vec<_>>();
    for (i, gate) in gates.iter().enumerate() {
        if i == 5 {
            let job = s.scene.turn(None, "Worker", Permission::Auto);
            assert!(matches!(start_turn(&s.scene.app, job, Pick::Worker(15)), Err(Refused::Wait(why)) if why.contains("last free")));
        }
        s.message(None, gate, if i == 0 { Permission::Plan } else { Permission::FullAccess });
        s.at(gate).await;
    }
    assert_eq!(RUN.lock().unwrap().iter().flatten().count(), 6);
    s.end().await;
}

#[tokio::test]
async fn a_stopped_stricter_reply_refuses_unattended_calls_without_a_card() {
    use crate::binding::{self, channel::Record, HollowCapture};
    use Permission::*;
    let _scene = Scene::new().await;
    let modes = [Plan, Ask, AcceptEdits, Auto, FullAccess];
    for old in modes {
        let now = Instant::now();
        let stopped = HollowCapture::open(7401, Some(1));
        stopped.begin(now, None);
        stopped.record(now, now, Record { position: (1,0), counter: 1, conversation: "eeee", reply: "1111", entry: Some(1), delivered: None });
        stopped.close_in(false, old);
        binding::stopped(1);
        for mode in modes {
            RUN.lock().unwrap()[0] = Some(super::super::tests::run(mode));
            let result = authorize_in(Page::MAIN, &mut None, &mut None, "read_file", &json!({"path":"a.txt"}), Instant::now()).await;
            if old.rank() < mode.rank() {
                assert!(result.unwrap_err().contains("Call it again in a few seconds."));
            } else { assert!(result.is_ok(), "{old:?}, {mode:?}"); }
            assert!(asks().is_empty());
        }
        binding::forget_owed();
    }
    RUN.lock().unwrap()[0] = None;
}
