//! The project's automatic check: it runs after a reply that changed files, and its failure goes to Gemini.
use super::*;
use super::super::autocheck::{self, State};
use super::journeys::works;
use crate::actions;

/// The check passes while a file in `src` has the word ok in it.
fn set_up(scene: &Scene) {
    std::fs::create_dir_all(scene.root.join("src")).unwrap();
    std::fs::write(scene.root.join("src/a.txt"), "nothing\n").unwrap();
    let (program, args) = if cfg!(windows) {
        (std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\findstr.exe"), json!(["/S", "/C:ok", r"src\*.txt"]))
    } else {
        (["/usr/bin/grep", "/bin/grep"].map(std::path::PathBuf::from).into_iter().find(|p| p.is_file()).unwrap(), json!(["-r", "ok", "src"]))
    };
    std::fs::copy(program.canonicalize().unwrap(), scene.root.join("find.exe")).unwrap();
    let definition = serde_json::from_value(json!({ "name": "test", "program": "./find.exe", "args": args, "folder": ".", "timeout_ms": null })).unwrap();
    actions::add(&scene.project, definition).unwrap();
}

fn pick(scene: &Scene) {
    let root = scene.root.canonicalize().unwrap();
    let key = actions::prepare(scene.project.clone(), &root, "test").unwrap().check_fingerprint();
    actions::allow(&scene.project, &root, "test", &key).unwrap();
    store::set_auto_check(&scene.project, Some("test".into())).unwrap();
}

fn check(id: &str, reply: usize) -> Option<autocheck::Checked> { store::chat(id).unwrap().messages[reply].auto_check.clone() }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_check_goes_to_gemini_until_it_passes() {
    let scene = Scene::new().await;
    *USAGE.lock().unwrap() = Value::Null;
    let _settings = crate::api::test_settings(|s| s.wake_chats = true);
    set_up(&scene);
    let _runner = QueueRunner::start(&scene);
    let write = |text: &str| ("write_file", json!({ "path": format!("src/{text}.txt"), "content": text }));
    // Nothing picked: nothing runs.
    let sim = Sim::install(vec![works(&scene, &[write("one")], None, "One.")]);
    let id = scene.send(None, "Begin", Permission::Auto).await.id;
    assert_eq!(check(&id, 1), None);
    pick(&scene);

    // A reply that only reads is not checked.
    sim.push(works(&scene, &[("read_file", json!({ "path": "src/one.txt" }))], None, "Read."));
    scene.send(Some(&id), "Read it", Permission::Auto).await;
    assert_eq!(check(&id, 3), None);
    let sent = sim.sends().last().unwrap().prompt.clone();
    assert!(sent.contains("the app itself runs the named action test"), "an open chat hears of it: {sent}");

    // It fails, Gemini hears why and goes on by itself, and then it passes.
    sim.push(works(&scene, &[write("two")], None, "Two."));
    sim.push(works(&scene, &[write("ok")], None, "Fixed."));
    crate::notifications::SHOWN.lock().unwrap().clear();
    scene.send(Some(&id), "Change it", Permission::Auto).await;
    until("it passed", || store::chat(&id).unwrap().messages.len() == 8 && check(&id, 7).is_some_and(|c| c.state == State::Passed) && idle()).await;
    let failed = check(&id, 5).unwrap();
    assert_eq!((failed.state, failed.why.as_str(), failed.fix), (State::Failed, "exit code 1", Some(1)));
    let sent = sim.sends().last().unwrap().prompt.clone();
    assert!(sent.contains("The check test failed: exit code 1.") && sent.contains("Never weaken"), "{sent}");
    let chat = store::chat(&id).unwrap();
    assert_eq!((chat.messages.len(), chat.messages[6].wake.len()), (8, 1));
    let shown: Vec<_> = crate::notifications::SHOWN.lock().unwrap().iter().filter(|(chat, _)| *chat == id).map(|(_, text)| text.unwrap()).collect();
    assert_eq!(shown, ["Gemini finished."], "only the end is told");
    assert!(autocheck::chats().is_empty() && wake::state(&id)["pending"] == false);

    // The check changed since the user allowed it: it does not run by itself.
    let other = serde_json::from_value(json!({ "name": "test", "program": "./find.exe", "args": ["-r", "other", "src"], "folder": ".", "timeout_ms": null })).unwrap();
    actions::edit_action(&scene.project, "test", other).unwrap();
    sim.push(works(&scene, &[write("three")], None, "Three."));
    scene.send(Some(&id), "And three", Permission::Auto).await;
    until("it was refused", || check(&id, 9).is_some_and(|c| c.state != State::Running) && idle()).await;
    let refused = check(&id, 9).unwrap();
    assert_eq!((refused.state, refused.why.as_str(), refused.id), (State::Refused, "Action arguments changed.", None));
    let reply = store::chat(&id).unwrap().messages[9].id.clone();
    let key = refused.fingerprint.unwrap();
    let root = scene.root.canonicalize().unwrap();
    assert!(autocheck::again(&id, &reply, "wrong").is_err());
    std::fs::write(root.join("find.exe"), b"changed since the receipt").unwrap();
    assert!(autocheck::again(&id, &reply, &key).is_err());
    assert!(!actions::prepare(scene.project.clone(), &root, "test").unwrap().granted());
    // The action goes, and with it the automatic run.
    actions::delete_action(&scene.project, "test").unwrap();
    assert_eq!(store::project(&scene.project).unwrap().auto_check, None);
}

/// Three fixes, then it is the user's turn. A message that comes while the check runs takes over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_three_failed_fixes_the_check_waits_for_the_user() {
    let scene = Scene::new().await;
    *USAGE.lock().unwrap() = Value::Null;
    let _settings = crate::api::test_settings(|s| s.wake_chats = true);
    set_up(&scene);
    pick(&scene);
    let _runner = QueueRunner::start(&scene);
    let write = |n: usize| ("write_file", json!({ "path": format!("src/{n}.txt"), "content": "no" }));
    let sim = Sim::install((0..4).map(|n| works(&scene, &[write(n)], None, "Tried.")).collect());
    let id = scene.send(None, "Make it pass", Permission::Auto).await.id;
    until("the last one failed", || store::chat(&id).unwrap().messages.len() == 8 && check(&id, 7).is_some_and(|c| c.state == State::Failed) && idle()).await;
    assert_eq!([1, 3, 5, 7].map(|n| check(&id, n).unwrap().fix), [Some(1), Some(2), Some(3), None]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sim.sends().len(), 4, "nothing more goes out by itself");
    // The next message brings what failed along, and a reply without edits is not checked.
    sim.push(answer(CONV, "I see."));
    scene.send(Some(&id), "Why?", Permission::Auto).await;
    assert!(sim.sends().last().unwrap().prompt.contains("The check test failed"));
    assert_eq!(check(&id, 9), None);
}

/// A goal's required check runs without a reply of Gemini's: the goal reads how it ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_app_runs_a_goals_check_and_says_how_it_ended() {
    let scene = Scene::new().await;
    set_up(&scene);
    let write = |text: &str| ("write_file", json!({ "path": format!("src/{text}.txt"), "content": text }));
    let sim = Sim::install(vec![works(&scene, &[write("one")], None, "GOAL_COMPLETE: done")]);
    let id = scene.send(None, "Begin", Permission::Auto).await.id;
    let reply = || store::chat(&id).unwrap().messages.last().unwrap().id.clone();
    // Nobody allowed it: nothing runs, and nothing stands under the reply.
    let came = autocheck::for_goal(&id, &reply(), "test").await.unwrap();
    assert_eq!((came["state"].as_str(), check(&id, 1)), (Some("refused"), None));
    let root = scene.root.canonicalize().unwrap();
    let key = actions::prepare(scene.project.clone(), &root, "test").unwrap().check_fingerprint();
    assert!(actions::allow(&scene.project, &root, "test", "another one").is_err());
    actions::allow(&scene.project, &root, "test", &key).unwrap();
    let came = autocheck::for_goal(&id, &reply(), "test").await.unwrap();
    assert_eq!((came["state"].as_str(), came["why"].as_str()), (Some("failed"), Some("exit code 1")));
    let failed = check(&id, 1).unwrap();
    assert_eq!((failed.state, failed.fix), (State::Failed, None));
    assert!(!crate::shell::news().contains_key(&id) && autocheck::chats().is_empty(), "the goal takes it from here");
    assert!(autocheck::for_goal(&id, "an older reply", "test").await.is_err());

    // It passes.
    sim.push(works(&scene, &[write("ok")], None, "GOAL_COMPLETE: fixed"));
    scene.send(Some(&id), "Go on", Permission::Auto).await;
    assert_eq!(autocheck::for_goal(&id, &reply(), "test").await.unwrap()["state"], "passed");
    assert_eq!(check(&id, 3).unwrap().state, State::Passed);
    assert_eq!(sim.sends().len(), 2, "no reply was spent on it");
    store::update_chat_atomic(&id, |c| { c.choose_mode(Permission::Plan); Ok(()) }).unwrap();
    assert!(autocheck::for_goal(&id, &reply(), "test").await.is_err());
}

/// A check that still runs when the next message goes out is over: that reply changes the files again, and is checked itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_message_takes_over_from_a_running_check() {
    let scene = Scene::new().await;
    let slow = if cfg!(windows) { ("ping", std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\ping.exe"), json!(["-n", "20", "127.0.0.1"])) }
        else { ("sleep", ["/usr/bin/sleep", "/bin/sleep"].map(std::path::PathBuf::from).into_iter().find(|p| p.is_file()).unwrap(), json!(["20"])) };
    std::fs::copy(slow.1.canonicalize().unwrap(), scene.root.join("slow.exe")).unwrap();
    std::fs::create_dir_all(scene.root.join("src")).unwrap();
    let definition = serde_json::from_value(json!({ "name": "test", "program": "./slow.exe", "args": slow.2, "folder": ".", "timeout_ms": null })).unwrap();
    actions::add(&scene.project, definition).unwrap();
    pick(&scene);
    let write = ("write_file", json!({ "path": "src/a.txt", "content": "a" }));
    let sim = Sim::install(vec![works(&scene, &[write], None, "Done.")]);
    let id = scene.send(None, "Begin", Permission::Auto).await.id;
    until("it runs", || check(&id, 1).is_some_and(|c| c.id.is_some())).await;
    assert_eq!((autocheck::starting(&scene.project), wake::state(&id)["pending"] == true), (vec!["test".to_owned()], crate::api::settings().wake_chats));
    // A reply without edits is checked all the same: the check of the one before never came to an end.
    sim.push(answer(CONV, "Hello."));
    scene.send(Some(&id), "Hello", Permission::Auto).await;
    until("the first one is over", || check(&id, 1).is_some_and(|c| c.state == State::Stopped)).await;
    assert_eq!(check(&id, 1).unwrap().why, "a new message went out");
    let reply = store::chat(&id).unwrap().messages.last().unwrap().id.clone();
    autocheck::cancel(&id);
    assert!(autocheck::admit(&id, &reply, &scene.project, &scene.root.canonicalize().unwrap()).is_err());
    autocheck::forget(&id);
    until("nothing runs", || !crate::shell::running_for(&id)).await;
}
