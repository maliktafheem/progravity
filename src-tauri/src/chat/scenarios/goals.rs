//! A goal goes on by itself until it is met (chat/goal.rs), with the simulator.
use super::*;
use super::autochecks::set_up;
use super::journeys::{crash, works};
use super::wakes::until_told;
use goal::{Goal, State, To};

fn goal(id: &str) -> Goal { store::chat(id).unwrap().aim.unwrap() }
fn prompt(sim: &Sim, i: usize) -> String { sim.sends()[i].prompt.clone() }
fn shown(id: &str) -> usize { crate::notifications::SHOWN.lock().unwrap().iter().filter(|(chat, _)| chat == id).count() }
fn write(name: &str, text: &str) -> (&'static str, Value) { ("write_file", json!({ "path": name, "content": text })) }

struct Aimed { id: String, allow: tokio::task::JoinHandle<()>, _runner: QueueRunner, sim: Sim, _settings: Box<dyn std::any::Any>, scene: Scene }

impl Aimed {
    /// Gemini goes on by itself only toward the goal: the switch for background work is off.
    async fn new(most: u32, replies: impl FnOnce(&Scene) -> Vec<Reply>) -> Aimed {
        let scene = Scene::new().await;
        *USAGE.lock().unwrap() = Value::Null;
        interaction::TEST_RESET_MARGIN.store(200, Ordering::Relaxed);
        crate::notifications::SHOWN.lock().unwrap().clear();
        let _settings = Box::new(crate::api::test_settings(|s| s.wake_chats = false));
        let _runner = QueueRunner::start(&scene);
        let sim = Sim::install(replies(&scene));
        // Only now, with the scene held: before it, this would answer the cards of the test that has it.
        let allow = tokio::spawn(async { loop { for id in asks() { approve(id, true, None); } tokio::time::sleep(Duration::from_millis(20)).await; } });
        let id = begin(&scene, None, most, None);
        Aimed { id, allow, _runner, sim, _settings, scene }
    }

    async fn rests(&self, state: State) -> Goal {
        until("the goal rests", || goal(&self.id).state == state && idle() && goal::looking().is_empty()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(idle(), "nothing goes on after that");
        goal(&self.id)
    }

    /// Nothing went out since `sends`, and nothing runs.
    async fn quiet(&self, sends: usize) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(idle() && self.sim.sends().len() == sends, "{} messages went out", self.sim.sends().len());
    }
}

impl Drop for Aimed {
    fn drop(&mut self) {
        self.allow.abort();
        crate::shell::drop_for_test(&self.id);
        interaction::clear_hold(&self.scene.app);
        interaction::TEST_RESET_MARGIN.store(interaction::RESET_MARGIN_MS, Ordering::Relaxed);
        *USAGE.lock().unwrap() = Value::Null;
    }
}

/// As the form starts it.
fn begin(scene: &Scene, chat: Option<&str>, most: u32, check: Option<(&str, &str)>) -> String {
    let wish = serde_json::from_value(json!({ "objective": "one.txt and two.txt exist", "most": most, "check": check.map(|c| c.0), "reviewed": check.map(|c| c.1), "mode": sim::MODEL })).unwrap();
    let sent = goal::start(&scene.app, chat.map(Into::into), scene.project.clone(), wish, Permission::Auto).unwrap();
    sent["chat"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_goes_on_by_itself_until_a_look_at_the_steps_agrees() {
    let a = Aimed::new(5, |scene| vec![
        works(scene, &[write("one.txt", "1")], None, "One is there.\n\nGOAL_CONTINUE: write two.txt"),
        // It says so without having done it.
        works(scene, &[], None, "Both are there.\n\nGOAL_COMPLETE: both files exist"),
        answer("51de", "NOT MET: no step wrote two.txt."),
        works(scene, &[write("two.txt", "2")], None, "Now both are.\n\nGOAL_COMPLETE: wrote two.txt"),
        answer("51df", "MET: step 2"),
    ]).await;
    let g = a.rests(State::Met).await;
    assert_eq!((g.used, g.why.as_str(), g.steps.len()), (3, "wrote two.txt", 3));
    assert!(g.steps[1].said.contains("no step wrote two.txt"), "{:?}", g.steps);
    let first = prompt(&a.sim, 0);
    assert!(first.contains("Goal mode (reply 1 of 5)") && first.contains("one.txt and two.txt exist"), "{first}");
    let second = prompt(&a.sim, 1);
    assert!(second.contains("Goal mode (reply 2 of 5)") && second.contains("write two.txt") && second.contains("the user set this chat a goal"), "{second}");
    let look = &a.sim.sends()[2];
    assert!(look.temporary && look.tool_mentions == 0 && look.prompt.contains("Step 1:") && look.prompt.contains("one.txt"), "{}", look.prompt);
    let third = prompt(&a.sim, 3);
    assert!(third.contains("Goal mode (reply 3 of 5)") && third.contains("not met yet: no step wrote two.txt."), "{third}");
    let chat = store::chat(&a.id).unwrap();
    assert_eq!((chat.messages.len(), chat.messages[2].wake.len()), (6, 1), "the app's own lines, and no trace of the looks");
    assert_eq!(chat.messages[5].receipt.as_ref().unwrap().mode, Permission::Auto);
    assert_eq!(shown(&a.id), 1, "only the end is told");
    assert_eq!(wake::state(&a.id)["pending"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_with_a_check_is_met_only_when_the_app_saw_it_pass() {
    let scene = Scene::new().await;
    *USAGE.lock().unwrap() = Value::Null;
    set_up(&scene);
    let _settings = crate::api::test_settings(|s| s.wake_chats = false);
    let _runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![
        works(&scene, &[write("src/one.txt", "one")], None, "Done.\n\nGOAL_COMPLETE: the check passes"),
        works(&scene, &[write("src/two.txt", "ok")], None, "Fixed.\n\nGOAL_COMPLETE: src has it now"),
    ]);
    let root = scene.root.canonicalize().unwrap();
    let print = crate::actions::prepare(scene.project.clone(), &root, "test").unwrap().check_fingerprint();
    // Another action than the form showed: nothing starts.
    let wish = |print: &str| serde_json::from_value(json!({ "objective": "x", "most": 4, "check": "test", "reviewed": print })).unwrap();
    assert!(goal::start(&scene.app, None, scene.project.clone(), wish("other"), Permission::Auto).is_err() && sim.sends().is_empty());

    let id = begin(&scene, None, 4, Some(("test", &print)));
    until("the goal is met", || goal(&id).state == State::Met && idle()).await;
    let g = goal(&id);
    assert_eq!((g.used, g.why.as_str()), (2, "The check test passed. src has it now"));
    let sent = prompt(&sim, 1);
    assert!(sent.contains("ran the check \"test\" after your last reply, and it failed: exit code 1") && sent.contains("Never weaken"), "{sent}");
    assert!(prompt(&sim, 0).contains("The check \"test\" must pass"));
    assert_eq!(sim.sends().len(), 2, "no reply and no look is spent on the check");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_rests_when_its_replies_are_used_and_gets_more_from_the_user() {
    let a = Aimed::new(2, |scene| vec![
        works(scene, &[write("one.txt", "1")], None, "GOAL_CONTINUE: the second file"),
        works(scene, &[], None, "No line about the goal here."),
        works(scene, &[write("two.txt", "2")], None, "GOAL_COMPLETE: both exist"),
        answer("51df", "MET: step 2"),
    ]).await;
    let g = a.rests(State::Spent).await;
    assert_eq!((g.used, g.why.as_str()), (2, "Used all its replies (2)."));
    assert_eq!((a.sim.sends().len(), shown(&a.id)), (2, 1));
    // Continue has nothing left to continue with; three more replies have.
    goal::turn(&a.id, To::Go).unwrap();
    a.quiet(2).await;
    goal::turn(&a.id, To::More).unwrap();
    let g = a.rests(State::Met).await;
    assert_eq!((g.used, g.most), (3, 5));
    // Dismissed: it is gone, and the chat stays.
    goal::turn(&a.id, To::Drop).unwrap();
    assert!(store::chat(&a.id).unwrap().aim.is_none() && goal::turn(&a.id, To::Go).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_pause_hold_a_goal_until_the_user_continues() {
    let a = Aimed::new(5, |scene| vec![
        works(scene, &[write("one.txt", "1")], Some("stop"), "Never seen."),
        works(scene, &[], Some("pause"), "GOAL_CONTINUE: the second file"),
        works(scene, &[write("two.txt", "2")], None, "GOAL_COMPLETE: both exist"),
        answer("51df", "MET: step 2"),
    ]).await;
    until("it works", || a.sim.waiting_at("stop")).await;
    chat_stop(None);
    let g = a.rests(State::Paused).await;
    assert_eq!((g.used, g.why.as_str()), (0, "You stopped it."), "a stopped reply counts for nothing");
    a.quiet(1).await;

    goal::turn(&a.id, To::Go).unwrap();
    until("it goes on", || a.sim.waiting_at("pause")).await;
    assert!(prompt(&a.sim, 1).contains("reply 1 of 5"), "{}", prompt(&a.sim, 1));
    // Pause lets the reply finish, and nothing comes after it.
    goal::turn(&a.id, To::Pause).unwrap();
    a.sim.open("pause");
    let g = a.rests(State::Paused).await;
    assert_eq!(g.why, "You paused it.");
    a.quiet(2).await;
    goal::turn(&a.id, To::Go).unwrap();
    a.rests(State::Met).await;
}

/// Its own background work, a message of the user and the usage limit all come first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_waits_for_background_work_and_for_the_limit() {
    let a = Aimed::new(6, |scene| vec![
        works(scene, &[("exec_command", json!({ "cmd": until_told("go", "2 tests failed", 1), "background": true }))], None, "GOAL_CONTINUE: read the result"),
        works(scene, &[write("one.txt", "1")], Some("limit"), LIMIT_TEXT),
        works(scene, &[write("two.txt", "2")], None, "GOAL_COMPLETE: both exist"),
        answer("51df", "MET: step 3"),
    ]).await;
    until("the first reply is over", || goal(&a.id).used == 1 && idle()).await;
    a.quiet(1).await;
    std::fs::write(a.scene.root.join("go"), "").unwrap();
    until("the second reply works", || a.sim.waiting_at("limit")).await;
    let reset = store::now() + 4_000;
    a.sim.set_usage(sim::usage(100, Some(reset)));
    a.sim.open("limit");
    until("the limit cut the second one off", || a.sim.sends().len() == 2 && idle()).await;
    let sent = prompt(&a.sim, 1);
    assert!(sent.contains("2 tests failed") && sent.contains("Goal mode (reply 2 of 6)"), "one message brings both: {sent}");
    assert_eq!(goal(&a.id).state, State::Active, "{:?}", goal(&a.id));
    reset_known().await;
    a.sim.set_usage(sim::usage(3, None));
    let g = a.rests(State::Met).await;
    assert_eq!(g.used, 2, "a reply that was cut off and the one that finished it are one step");
    assert!(store::chat(&a.id).unwrap().messages[4].time.unwrap() >= reset, "not before the reset");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_goes_on_after_the_app_was_closed() {
    let a = Aimed::new(5, |scene| vec![
        works(scene, &[write("one.txt", "1")], None, "GOAL_CONTINUE: the second file"),
        works(scene, &[], Some("crash"), "Never seen."),
        works(scene, &[write("two.txt", "2")], None, "GOAL_COMPLETE: both exist"),
        answer("51df", "MET: step 2"),
    ]).await;
    until("the second reply works", || a.sim.waiting_at("crash")).await;
    let turn = RUN.lock().unwrap().iter().flatten().next().unwrap().turn;
    let saved = crash(&a.scene, turn, "crash");
    until("the old app is gone", idle).await;
    interaction::clear_hold(&a.scene.app);
    wake::forget(&a.id);
    store::load(saved).unwrap();
    assert_eq!(goal(&a.id).state, State::Active);
    interaction::wake_queue();
    let g = a.rests(State::Met).await;
    assert_eq!(g.used, 2);

    // One that rested for days waits for the user.
    store::update_chat(&a.id, |c| { let g = c.aim.as_mut().unwrap(); (g.state, g.updated) = (State::Active, store::now() - 25 * 3_600_000); Ok(()) }).unwrap();
    interaction::wake_queue();
    let g = a.rests(State::Paused).await;
    assert_eq!((g.why.as_str(), a.sim.sends().len()), ("Nothing happened here for more than a day.", 4));
}
