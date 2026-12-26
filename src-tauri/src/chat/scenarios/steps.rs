//! Gemini ends a reply after so many steps without any sign of it. What goes on then follows from the recorded plan,
//! whatever the reply says (agents::finished, chat/wake.rs), with the simulator.
use super::*;
use agents::Status;

const ONE: &str = "5c0ffee8";

fn plan(first: &str, second: &str) -> (&'static str, Value) {
    ("update_plan", json!({ "plan": [{ "step": "Read the notes", "status": first }, { "step": "Write the sum", "status": second }] }))
}
fn read(range: usize) -> (&'static str, Value) { ("read_file", json!({ "path": "notes.txt", "start_line": range, "end_line": range })) }

#[tokio::test(start_paused = true)]
async fn saved_progress_keeps_the_original_stream_after_a_write() {
    let scene = Scene::new().await;
    let (title, mut down, base) = (entry_title(&scene, 0), Downlink::new(), frame());
    let mut events = vec![];
    for (tool, args) in [plan("completed", "in_progress"),
        ("write_file", json!({"path":"saved.txt","content":"once"}))] {
        events.extend(tool_call(&mut down, &base, 0, &title, tool, args));
    }
    events.push(Ev::Wait(Duration::from_secs(270)));
    events.push(down.chunk(&[base.text("Finished on the original stream.").token("t9").done()]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    sim.saved_progress(32);
    let chat = scene.send(None, "Work through the plan", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "Finished on the original stream.");
    assert!(sim.steps().iter().any(|s| s == "saved_answer"));
    assert_eq!(sim.sends().len(), 1);
    assert_eq!(sim.calls().len(), 2);
    assert_eq!(std::fs::read_to_string(scene.root.join("saved.txt")).unwrap(), "once");
    assert_eq!(sim.open_streams(), 0);
}

/// A reply of page `entry` that makes these calls one after the other and ends with `words`.
fn steps(scene: &Scene, entry: usize, conversation: &str, reply: &str, calls: &[(&str, Value)], words: &str) -> Reply {
    let (title, mut down, base) = (entry_title(scene, entry), Downlink::new(), Frame::of(conversation, reply));
    let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)])];
    for (tool, args) in calls { events.extend(tool_call(&mut down, &base, entry, &title, tool, args.clone())); }
    events.push(down.chunk(&[base.text(words).token("t9").done()]));
    Reply::Stream(events)
}

/// One subagent whose replies are scripted, run to its end. Returns its job, its chat and what Gemini got.
async fn worker(replies: impl FnOnce(&Scene) -> Vec<Reply>) -> (agents::Job, store::Chat, Vec<sim::Send>, std::path::PathBuf, Scene) {
    let scene = Scene::new().await;
    let _quiet = crate::api::test_settings(|s| s.wake_chats = false);
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = crate::server::test_relay(&state, 1);
    let sim = Sim::install(vec![answer(CONV, "I'll ask a subagent.")]);
    sim.forgets_plans();
    let parent = scene.send(None, "Use a subagent", Permission::AcceptEdits).await;
    for reply in replies(&scene) { sim.push(reply); }
    crate::connect::status(&scene.app, "connected");
    let job = agents::test_start(&scene.app, &parent.id, &scene.project, "Sum up the notes", Permission::AcceptEdits, sim::MODEL);
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    until("the subagent ended", || {
        crate::binding::forget_owed(); // its page rests for a minute after a dropped stream
        agents::wake();
        agents::test_job(&job).unwrap().finished.is_some() && idle()
    }).await;
    let job = agents::test_job(&job).unwrap();
    dispatcher.abort();
    agents::test_clear();
    assert_eq!(sim.unused(), 0);
    let chat = store::chat(job.chat.as_deref().unwrap()).unwrap();
    (job, chat, sim.sends(), scene.root.clone(), scene)
}

/// The words of a cut-off reply can claim anything, in any language. It goes on until its plan is complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_out_of_steps_goes_on_whatever_it_says() {
    for words in ["Everything is finished and tested.", "I ran out of tools, so nothing is saved.", "Le quota est épuisé 🙂", "ok"] {
        let (job, chat, sends, root, _scene) = worker(|s| vec![
            steps(s, 1, ONE, REPLY, &[plan("in_progress", "pending"), read(1)], words),
            // The second one forgets its plan, but it did something new.
            steps(s, 1, ONE, REPLY2, &[("write_file", json!({ "path": "sum.txt", "content": "one line" }))], words),
            steps(s, 1, ONE, "5e1f0003", &[plan("completed", "completed")], "The notes have one line. The sum is in sum.txt."),
        ]).await;
        assert_eq!((job.status, job.result.as_deref(), job.error.as_deref()), (Status::Done, Some("The notes have one line. The sum is in sum.txt."), None), "{words}");
        assert!(root.join("sum.txt").is_file() && json!(job)["files"] == json!(["sum.txt"]));
        assert_eq!((sends.len(), chat.messages.len()), (4, 6), "each reply once, all in its own chat");
        for go_on in &sends[2..] {
            assert!(go_on.conversation.as_deref().is_some_and(|c| c.trim_start_matches("c_") == ONE), "{:?}", go_on.conversation);
            assert!(go_on.prompt.contains("The app has no record that it is finished") && !go_on.prompt.contains("I ran out of tools"), "{}", go_on.prompt);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_that_gets_no_further_ends_unfinished() {
    let (job, _, sends, ..) = worker(|s| vec![
        steps(s, 1, ONE, REPLY, &[plan("completed", "pending"), read(1)], "Done."),
        // The same read again is nothing new, and neither is a plan.
        steps(s, 1, ONE, REPLY2, &[plan("completed", "pending"), read(1)], "Done."),
        steps(s, 1, ONE, "5e1f0003", &[], "Done, as I said."),
        steps(s, 1, ONE, "5e1f0004", &[], "Really done."),
    ]).await;
    assert_eq!((job.status, job.error.as_deref()), (Status::Failed, Some("It stopped with 1 of 2 plan steps open and got no further.")));
    assert_eq!((job.result.as_deref(), sends.len()), (Some("Really done."), 5));
}

/// It is asked once for its plan. One that then uses no step has said all it had to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_that_only_thinks_is_done_after_one_more_word() {
    let (job, _, sends, ..) = worker(|s| vec![steps(s, 1, ONE, REPLY, &[], "Use a queue."), steps(s, 1, ONE, REPLY2, &[], "That was all.")]).await;
    assert_eq!((job.status, job.result.as_deref(), sends.len()), (Status::Done, Some("Use a queue.\n\nThat was all."), 3));
}

/// An error in the middle is no end either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_goes_on_after_a_dropped_stream() {
    let (job, _, sends, ..) = worker(|s| {
        let (title, mut down, base) = (entry_title(s, 1), Downlink::new(), Frame::of(ONE, REPLY));
        let mut cut = vec![down.chunk(&[base.clone().model(sim::MODEL)])];
        cut.extend(tool_call(&mut down, &base, 1, &title, "read_file", json!({ "path": "notes.txt" })));
        cut.extend([down.chunk(&[base.text("I read the").token("t8")]), Ev::Fail("TypeError".into())]);
        vec![Reply::Stream(cut), steps(s, 1, ONE, REPLY2, &[plan("completed", "completed")], "One line.")]
    }).await;
    assert_eq!((job.status, job.result.as_deref(), sends.len()), (Status::Done, Some("One line."), 3), "{:?}", job.error);
}

/// The chat's own replies: a full one with an open plan goes on, however often that takes. A short one, a complete plan
/// and the user's own message do not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_goes_on_with_its_open_plan_when_a_reply_ran_out_of_steps() {
    let scene = Scene::new().await;
    let _settings = crate::api::test_settings(|s| s.wake_chats = true);
    std::fs::write(scene.root.join("notes.txt"), (1..200).map(|n| format!("line {n}\n")).collect::<String>()).unwrap();
    let _runner = QueueRunner::start(&scene);
    let full = |from: usize, reply: &str, state: &str| {
        let mut calls = vec![plan("in_progress", "pending")];
        calls.extend((from..from + 9).map(read));
        calls.push(plan("completed", state));
        steps(&scene, 0, CONV, reply, &calls, "All done, there is nothing left.")
    };
    let sim = Sim::install(vec![full(1, "5e1f0010", "pending"), full(10, "5e1f0011", "pending"), full(100, "5e1f0020", "completed")]);
    let id = scene.send(None, "Sum up the notes", Permission::AcceptEdits).await.id;
    // More of them than wakes go out in a row for background work.
    wake::count_for_test(&id, 5);
    until("its plan is complete", || store::chat(&id).unwrap().messages.len() == 6 && idle()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let chat = store::chat(&id).unwrap();
    assert_eq!((sim.sends().len(), chat.messages.len()), (3, 6), "a complete plan ends it");
    let told = || crate::notifications::SHOWN.lock().unwrap().iter().filter(|(chat, _)| *chat == id).filter_map(|(_, body)| *body).collect::<Vec<_>>();
    assert_eq!(told(), ["Gemini finished."], "once, at the end of the task");
    assert_eq!(chat.messages[2].wake[0].text, "The reply ran out of steps with its plan still open.");
    let prompt = &sim.sends()[1].prompt;
    assert!(prompt.contains("your plan still has open steps") && !prompt.contains("background work"), "{prompt}");

    // Three steps and an open plan: Gemini stopped by itself, and it is the user's turn.
    sim.push(steps(&scene, 0, CONV, "5e1f0021", &[plan("completed", "pending"), read(120), read(121)], "Shall I write it?"));
    scene.send(Some(&id), "And now?", Permission::AcceptEdits).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(sim.sends().len() == 4 && wake::state(&id)["pending"] == false);
    assert_eq!(told(), ["Gemini finished."; 2]);

    // The rest of the plan waits for the user: this reply is the last one for now.
    let _off = crate::api::test_settings(|s| s.wake_chats = false);
    sim.push(full(130, "5e1f0022", "pending"));
    scene.send(Some(&id), "Write it", Permission::AcceptEdits).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((sim.sends().len(), told().len()), (5, 3));
}
