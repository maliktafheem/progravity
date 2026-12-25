//! What the user writes to a subagent (agents/words.rs), with the simulator.
use super::*;
use agents::{words, Status};

const ONE: &str = "5c0ffee8";

fn own(d: &Delegated, i: usize) -> store::Chat { store::chat(agents::test_job(&d.jobs[i]).unwrap().chat.as_deref().unwrap()).unwrap() }
fn unread(d: &Delegated) -> Vec<String> { words::unread(&d.jobs[0]).into_iter().map(|s| s.text).collect() }
fn asked(chat: &store::Chat) -> Vec<(&str, bool)> { chat.messages.iter().filter(|m| m.role == "user").map(|m| (m.text.as_str(), m.said)).collect() }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_subagent_reads_the_user_with_its_next_step_and_a_finished_one_goes_on() {
    let d = Delegated::new(Permission::Auto, |scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of(ONE, REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "read_file", json!({ "path": "notes.txt" })));
        events.push(Ev::Gate("end"));
        events.push(down.chunk(&[base.text("All read.").token("t9").done()]));
        vec![Reply::Stream(events)]
    }).await;
    assert!(words::write(&d.chat, "agent-1", "  ").is_err() && words::write(&d.chat, "agent-7", "Hello").is_err()
        && words::write(&d.chat, "agent-1", &"x".repeat(20_001)).is_err() && words::write(&d.chat, "agent-1", "/imagine a cat").is_err());
    words::write(&d.chat, "agent-1", "Only the first page").unwrap();
    words::write(&d.chat, "agent-1", "Never mind this").unwrap();
    assert_eq!(unread(&d), ["Only the first page", "Never mind this"]);
    let second = words::unread(&d.jobs[0])[1].id.clone();
    words::take_back(&d.chat, "agent-1", &second).unwrap();
    d.sim.open("one");
    until("its step ran", || d.sim.waiting_at("end")).await;
    let result = d.sim.calls().pop().unwrap().1["result"]["structuredContent"]["userSteering"].clone();
    assert_eq!((result["messages"].as_array().unwrap().len(), result["messages"][0]["text"].as_str()), (1, Some("Only the first page")), "{result}");
    assert!(unread(&d).is_empty() && own(&d, 0).messages[1].tools[0]["steered"][0]["text"] == "Only the first page");
    assert!(words::take_back(&d.chat, "agent-1", &second).unwrap_err().contains("has read"));

    // No step comes after this one: the subagent goes on with it, in the same conversation, before it counts as finished.
    words::write(&d.chat, "agent-1", "And the last page?").unwrap();
    d.sim.push(answer(ONE, "The last page is empty."));
    d.sim.push(answer(CONV, "It is done."));
    d.sim.open("end");
    let chat = d.replied(4).await;
    let sent = d.sim.sends()[2].clone();
    assert_eq!(sent.conversation.as_deref(), Some("c_5c0ffee8"));
    assert!(sent.prompt.contains("The message below is from the user") && sent.prompt.contains("And the last page?") && !sent.prompt.contains("Go on with your task from where"), "{}", sent.prompt);
    assert_eq!(asked(&own(&d, 0)), [("First task", false), ("And the last page?", true)]);
    let told = d.sim.sends()[3].prompt.clone();
    assert!(told.contains("The last page is empty.") && told.contains("counts more than the task you gave it: \"Only the first page\" \"And the last page?\"\n") && chat.messages[2].wake.len() == 1, "the chat hears of it once: {told}");
    assert!(!own(&d, 0).input.has_queue(), "nothing of it waits as a message of a chat");

    // It is finished, and the user asks more.
    d.sim.push(answer(ONE, "Because it was printed on both sides."));
    d.sim.push(answer(CONV, "Now I know why."));
    words::write(&d.chat, "agent-1", "Why is it empty?").unwrap();
    let chat = d.replied(6).await;
    let sends = d.sim.sends();
    assert_eq!((sends.len(), sends[4].conversation.as_deref()), (6, Some("c_5c0ffee8")));
    assert!(sends[4].prompt.contains("Why is it empty?") && sends[5].prompt.contains("printed on both sides"), "{}", sends[5].prompt);
    assert_eq!((d.status(0), asked(&own(&d, 0)).len(), chat.messages[4].wake.len()), (Status::Done, 3, 1));
    d.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_or_stopped_subagent_gets_the_words_when_it_goes_on() {
    let d = Delegated::with(Permission::Auto, false, |_| vec![gated(ONE, REPLY, "one", "One.")]).await;
    // Stopping: nothing is taken that nobody would read.
    agents::agents_cancel(d.chat.clone(), Some("agent-1".into())).unwrap();
    if d.status(0) == Status::Running { assert!(words::write(&d.chat, "agent-1", "Wait").unwrap_err().contains("stopping")); }
    until("it stopped", || d.status(0) == Status::Cancelled && idle()).await;
    // Paused as a whole: it waits for Continue, and the words with it.
    let waits = agents::test_add(&d.jobs[0], "agent-2", "Second task");
    agents::order::hold(&d.chat, true).unwrap();
    words::write(&d.chat, "agent-2", "In Italian, please").unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((agents::test_job(&waits).unwrap().status, d.sim.sends().len()), (Status::Queued, 2));
    d.sim.push(answer("5c0ffee9", "Fatto."));
    agents::order::hold(&d.chat, false).unwrap();
    until("the second one is done", || agents::test_job(&waits).unwrap().status == Status::Done).await;
    let sent = d.sim.sends()[2].prompt.clone();
    assert!(sent.contains("Second task\n\nThe user adds:\nIn Italian, please"), "{sent}");
    // The stopped one takes the user's word for it.
    d.sim.push(answer("5c0ffeea", "One, after all."));
    words::write(&d.chat, "agent-1", "Go on after all, but only read").unwrap();
    until("it is done after all", || d.status(0) == Status::Done).await;
    assert!(d.sim.sends()[3].prompt.contains("Go on after all, but only read"));
    d.end().await;
}
