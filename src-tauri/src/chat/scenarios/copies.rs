//! Subagents that change files at the same time, each in a copy of the project (agents/copy.rs), with the simulator and
//! a real Git repository.
use super::*;
use agents::{copy, Status};

const ONE: &str = "5c0ffee8";
const TWO: &str = "5c0ffee9";
pub(super) const TEXT: &str = "one\ntwo\nthree\nfour\nfive\n";

pub(super) fn git(root: &std::path::Path, args: &[&str]) -> String {
    let done = std::process::Command::new("git").arg("-C").arg(root).args(["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "core.autocrlf=false"]).args(args).output().unwrap();
    assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8(done.stdout).unwrap()
}
pub(super) fn repository(scene: &Scene) {
    std::fs::write(scene.root.join("a.txt"), TEXT).unwrap();
    git(&scene.root, &["init", "-q"]);
    git(&scene.root, &["config", "core.autocrlf", "false"]);
    git(&scene.root, &["add", "-A"]);
    git(&scene.root, &["commit", "-qm", "First"]);
}
pub(super) fn change(old: &str, new: &str) -> Value { json!({ "path": "a.txt", "old_string": old, "new_string": new }) }

/// A subagent on page `entry` that makes these calls, stops at its gate and says `done`.
pub(super) fn calls(scene: &Scene, entry: usize, conversation: &str, reply: &str, calls: &[(&str, Value)], gate: &'static str, done: &str) -> Reply {
    let (title, mut down, base) = (entry_title(scene, entry), Downlink::new(), Frame::of(conversation, reply));
    let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)])];
    for (tool, args) in calls { events.extend(tool_call(&mut down, &base, entry, &title, tool, args.clone())); }
    events.push(Ev::Gate(gate));
    events.push(down.chunk(&[base.text(done).token("t1").done()]));
    Reply::Stream(events)
}
/// The first works in the project and only waits. The second changes a.txt beside it.
async fn two(second: &[(&'static str, Value)], reports: bool) -> Delegated {
    let second = second.to_vec();
    Delegated::with(Permission::FullAccess, reports, move |scene| {
        repository(scene);
        vec![gated(ONE, REPLY, "one", "One."), calls(scene, 2, TWO, REPLY, &second, "two", "Two.")]
    }).await
}
fn read(d: &Delegated, path: &str) -> String { std::fs::read_to_string(d.scene.root.join(path)).unwrap_or_else(|_| "(none)".into()) }
fn job(d: &Delegated, i: usize) -> agents::Job { agents::test_job(&d.jobs[i]).unwrap() }
fn chat_of(d: &Delegated, i: usize) -> String { job(d, i).chat.unwrap() }
fn copies_left(d: &Delegated) -> usize { git(&d.scene.root, &["worktree", "list"]).lines().count() - 1 }
fn state(d: &Delegated, i: usize) -> Value {
    agents::listed(&d.chat).as_array().unwrap().iter().find(|j| j["handle"] == format!("agent-{}", i + 1)).unwrap()["copy"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_second_one_that_writes_has_a_copy_and_its_changes_come_back() {
    let d = two(&[("edit_file", change("one", "one of the copy")), ("exec_command", json!({ "cmd": if cfg!(windows) { "[IO.File]::WriteAllText((Join-Path $PWD 'made.txt'), \"made`n\")" } else { "echo made > made.txt" } }))], true).await;
    assert_eq!((read(&d, "a.txt"), read(&d, "made.txt")), (TEXT.into(), "(none)".into()), "it works in its copy");
    assert!(store::own_copy(&chat_of(&d, 0)).is_none() && state(&d, 0).is_null());
    let own = store::own_copy(&chat_of(&d, 1)).unwrap();
    assert_eq!((copies_left(&d), &state(&d, 1)["state"]), (1, &json!("works")));
    let first = d.sim.sends().iter().map(|s| s.prompt.clone()).find(|p| p.contains("Second task")).unwrap();
    assert!(first.contains("You work in your own copy of the project") && first.contains(&own.path), "{first}");
    // The user works on in the same file.
    std::fs::write(d.scene.root.join("a.txt"), TEXT.replace("five", "five of the user")).unwrap();

    d.sim.push(answer(CONV, "Both are done."));
    d.sim.open("two");
    until("the second one is done", || d.status(1) == Status::Done).await;
    assert_eq!((read(&d, "a.txt"), read(&d, "made.txt")), (TEXT.replace("one", "one of the copy").replace("five", "five of the user"), "made\n".into()));
    assert!(store::own_copy(&chat_of(&d, 1)).is_none() && !std::path::Path::new(&own.root).exists() && copies_left(&d) == 0);
    assert_eq!(state(&d, 1), json!({ "state": "back", "files": ["a.txt", "made.txt"], "left": [] }));

    // Undo as before: its own reply has them, also the file that a command made.
    let chat = store::chat(&chat_of(&d, 1)).unwrap();
    d.sim.open("one");
    d.replied(4).await;
    let told = d.sim.sends().last().unwrap().prompt.clone();
    assert!(told.contains("files created or changed with the file tools: a.txt, made.txt") && told.contains("its changes are in the project folder now"), "{told}");
    until("nothing runs", idle).await;
    crate::tools::checkpoints::undo_edits(chat.id.clone(), chat.messages.last().unwrap().id.clone(), None).await.unwrap();
    assert_eq!((read(&d, "a.txt"), read(&d, "made.txt")), (TEXT.replace("five", "five of the user"), "(none)".into()));
    d.end().await;
}

/// Both sides changed the same line: the subagent settles it in its copy, and the project is written once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clash_goes_back_to_the_subagent() {
    let d = two(&[("edit_file", change("two", "two of the copy"))], false).await;
    let users = TEXT.replace("two", "two of the user");
    std::fs::write(d.scene.root.join("a.txt"), &users).unwrap();
    let marks = "<<<<<<< worktree/project\ntwo of the user\n=======\ntwo of the copy\n>>>>>>> worktree/subagent\n";
    d.sim.push(gated(TWO, REPLY2, "again", "Settled, I think."));
    d.sim.open("two");
    until("it goes on", || d.sim.waiting_at("again")).await;
    let asked = d.sim.sends().last().unwrap().prompt.clone();
    assert!(asked.contains("the project changed in the same places as you did: a.txt.") && !asked.contains("The user set up a hook"), "{asked}");
    assert_eq!((read(&d, "a.txt"), &state(&d, 1)), (users.clone(), &json!({ "state": "works", "settles": ["a.txt"] })));
    // It leaves the marks, so it hears of them again.
    d.sim.push(calls(&d.scene, 2, TWO, "5e1f0003", &[("edit_file", change(marks, "two of both\n"))], "settled", "Settled."));
    d.sim.open("again");
    until("it settles it", || d.sim.waiting_at("settled")).await;
    assert_eq!(d.sim.calls().last().unwrap().1["result"]["isError"], false, "{:?}", d.sim.calls().last());
    assert!(d.sim.sends().last().unwrap().prompt.contains("still have the marks of a clash: a.txt."));
    assert_eq!(read(&d, "a.txt"), users);
    d.sim.open("settled");
    until("it is done", || d.status(1) == Status::Done).await;
    assert_eq!((read(&d, "a.txt"), copies_left(&d)), (TEXT.replace("two", "two of both"), 0));
    d.end().await;
}

/// A stopped one keeps what it did, and only the user decides about it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_copy_of_a_stopped_one_waits_for_the_user() {
    let d = two(&[("edit_file", change("one", "one of the copy"))], false).await;
    agents::cancel(&d.chat, "agent-2").unwrap();
    until("it stopped", || d.status(1) == Status::Cancelled).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((read(&d, "a.txt"), &state(&d, 1)["state"], copies_left(&d)), (TEXT.into(), &json!("kept"), 1));
    let refused = copy::leaving(|_, parent, _| parent == d.chat).await.unwrap_err();
    assert!(refused.contains("bring them back or delete the copy"), "{refused}");
    assert_eq!(copy::bring_back(&d.chat, "agent-1").await.unwrap_err(), "This subagent still works. Stop it first.");
    assert!(!copy::bring_back(&d.chat, "agent-2").await.unwrap());
    assert_eq!((read(&d, "a.txt"), &state(&d, 1)["state"], copies_left(&d)), (TEXT.replace("one", "one of the copy"), &json!("back"), 0));
    assert!(copy::bring_back(&d.chat, "agent-2").await.unwrap_err().contains("no copy any more"));
    d.end().await;
}

/// Without a change there is nothing to decide, and a project that cannot have copies works as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_copy_stays_or_is_made_for_nothing() {
    let d = two(&[("read_file", json!({ "path": "a.txt" }))], false).await;
    assert_eq!(copies_left(&d), 1);
    agents::cancel(&d.chat, "agent-2").unwrap();
    until("its copy went by itself", || copies_left(&d) == 0 && state(&d, 1).is_null()).await;
    assert!(copy::leaving(|_, parent, _| parent == d.chat).await.unwrap().is_empty());
    d.end().await;

    let d = Delegated::with(Permission::Auto, false, |scene| vec![gated(ONE, REPLY, "one", "One."), calls(scene, 2, TWO, REPLY, &[("write_file", json!({ "path": "b.txt", "content": "b" }))], "two", "Two.")]).await;
    assert_eq!((read(&d, "b.txt"), state(&d, 1)), ("b".into(), json!({ "state": "shared", "why": "the project is not in a Git repository" })));
    d.end().await;
}

/// The limit refused its first message, so its chat goes. Its copy waits for the next try and is not left behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_copy_of_a_refused_one_is_used_again() {
    let d = Delegated::with(Permission::FullAccess, false, |scene| { repository(scene); vec![gated(ONE, REPLY, "one", "One.")] }).await;
    let full = sim::usage(100, Some(store::now() + 60_000));
    d.sim.set_usage(full.clone());
    *USAGE.lock().unwrap() = full;
    let second = agents::test_add(&d.jobs[0], "agent-2", "Second task");
    agents::wake();
    until("the limit refused it", || agents::test_waiting(&second).is_some_and(|w| w.contains("usage limit")) && agents::test_job(&second).unwrap().chat.is_none()).await;
    assert_eq!(copies_left(&d), 1);
    assert!(matches!(crate::git::copies::ready::have(&second), Some(crate::git::copies::ready::Got::Copy(_))), "the next try has it");
    agents::cancel(&d.chat, "agent-2").unwrap();
    until("nobody needs it", || copies_left(&d) == 0).await;
    d.end().await;
}

/// One that only reads needs no copy, so its edits are refused until the user asks it for one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_only_reads_works_beside_another_without_a_copy() {
    let mut d = Delegated::with(Permission::FullAccess, false, |scene| { repository(scene); vec![gated(ONE, REPLY, "one", "One.")] }).await;
    d.sim.push(calls(&d.scene, 2, TWO, REPLY, &[("read_file", json!({ "path": "a.txt" })), ("edit_file", change("one", "changed"))], "two", "Line one is wrong."));
    let second = agents::test_add(&d.jobs[0], "agent-2", "Only look");
    agents::test_only_reads(&second);
    d.jobs.push(second);
    agents::wake();
    until("it looked", || d.sim.waiting_at("two")).await;
    assert!(d.sim.sends().last().unwrap().prompt.contains("look, and change no files"));
    let refused = d.sim.calls().last().unwrap().1.to_string();
    assert!(refused.contains("started with reads_only") && read(&d, "a.txt") == TEXT && copies_left(&d) == 0 && state(&d, 1).is_null(), "{refused}");
    agents::words::write(&d.chat, "agent-2", "Then fix it").unwrap();
    d.sim.push(calls(&d.scene, 2, TWO, REPLY2, &[("edit_file", change("one", "fixed"))], "fixed", "Fixed."));
    d.sim.open("two");
    until("it fixed it", || d.sim.waiting_at("fixed")).await;
    assert_eq!(read(&d, "a.txt"), TEXT.replace("one", "fixed"));
    d.end().await;
}
