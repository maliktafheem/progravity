//! A reply that Gemini broke off goes on by itself from what is on record (chat/wake.rs), with the simulator.
use super::{wakes::write_in, *};

struct Cut { _runner: QueueRunner, sim: Sim, _settings: Box<dyn std::any::Any>, scene: Scene }

impl Cut {
    async fn new(goes_on: bool, script: impl FnOnce(&Scene) -> Vec<Reply>) -> Cut {
        let scene = Scene::new().await;
        std::fs::write(scene.root.join("notes.txt"), "one\n").unwrap();
        let _settings = Box::new(crate::api::test_settings(move |s| s.wake_chats = goes_on));
        let _runner = QueueRunner::start(&scene);
        let sim = Sim::install(script(&scene));
        Cut { _runner, sim, _settings, scene }
    }
}

/// It reads the notes, and then the reply ends with `last`.
fn broken(scene: &Scene, last: Vec<Ev>) -> Reply {
    let title = entry_title(scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL).text("Reading.")])];
    events.extend(tool_call(&mut d, &frame().text("Reading."), 0, &title, "read_file", json!({ "path": "notes.txt" })));
    events.extend(last);
    Reply::Stream(events)
}

async fn settled(id: &str, messages: usize) -> store::Chat {
    until("the chat was answered", || { let c = store::chat(id).unwrap(); c.messages.len() == messages && c.messages[messages - 1].done.is_some() && idle() }).await;
    store::chat(id).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_broke_off_goes_on_by_itself_from_its_steps() {
    // The stream ends without its end, and Google's side fails.
    for last in [vec![], vec![Downlink::new().status_error(13, "INTERNAL_x")]] {
        let c = Cut::new(true, |s| vec![broken(s, last), answer("5c0ffee1", "Your notes say one.")]).await;
        // Little is left of the limit, which holds nothing back.
        c.sim.set_usage(sim::usage(95, Some(store::now() + 3_600_000)));
        let id = c.scene.send(None, "Sum up my notes", Permission::AcceptEdits).await.id;
        let chat = settled(&id, 4).await;
        assert!(chat.messages[1].error.is_some(), "what happened stays on record");
        assert!(chat.messages[2].wake.len() == 1 && chat.messages[2].wake[0].cut);
        assert_eq!(chat.messages[3].receipt.as_ref().unwrap().mode, Permission::AcceptEdits, "in the mode it had");
        assert_eq!((reply_text(&chat).as_str(), paused(&id)), ("Your notes say one.", None));
        let sends = c.sim.sends();
        assert_eq!(sends.len(), 2);
        let prompt = &sends[1].prompt;
        assert!(prompt.contains("your last reply broke off") && prompt.contains("Sum up my notes") && prompt.contains("read_file notes.txt"), "{prompt}");
        assert_eq!(wake::state(&id)["pending"], false);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_keeps_breaking_off_waits_for_the_user_in_the_end() {
    let c = Cut::new(true, |s| (0..5).map(|_| broken(s, vec![])).collect()).await;
    let id = c.scene.send(None, "Sum up my notes", Permission::Auto).await.id;
    settled(&id, 8).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(c.sim.sends().len(), 4, "three times by itself");
    assert_eq!(wake::state(&id)["pending"], false);
    // The user's word starts the count again.
    write_in(&c.scene, Some(&id), "Go on then");
    c.sim.push(answer(CONV, "Your notes say one."));
    assert_eq!(reply_text(&settled(&id, 12).await), "Your notes say one.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_without_any_work_a_stop_and_the_switch_send_nothing() {
    let c = Cut::new(true, |_| vec![Reply::Stream(vec![Downlink::new().status_error(13, "INTERNAL_x")])]).await;
    let id = c.scene.send(None, "Sum up my notes", Permission::Auto).await.id;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(store::chat(&id).unwrap().messages[1].error.is_some());
    assert_eq!(c.sim.sends().len(), 1, "nothing to go on with");
    drop(c);

    let c = Cut::new(true, |s| vec![broken(s, vec![Ev::Gate("stop")])]).await;
    let started = c.scene.start(None, "Sum up my notes", Permission::Auto);
    let turn_id = started.turn;
    let turn = c.scene.spawn(started);
    until("the reply reached the gate", || c.sim.waiting_at("stop")).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(c.sim.sends().len(), 1, "the user stopped it");
    drop(c);

    let c = Cut::new(false, |s| vec![broken(s, vec![])]).await;
    c.scene.send(None, "Sum up my notes", Permission::Auto).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(c.sim.sends().len(), 1, "switched off");
}

/// The stream's own reply, named as Gemini's Stop names it.
fn stopped_at_google(sim: &Sim) -> bool {
    matches!(&sim.aborted()[..], [one] if *one == json!({ "conversation": format!("c_{CONV}"), "reply": format!("r_{REPLY}"), "routing": sim::ROUTING }))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_ends_here_first_is_stopped_at_google_before_the_next_message() {
    // It broke off: Google is told, and only then the chat goes on. The first ask finds no connection.
    let c = Cut::new(true, |s| vec![broken(s, vec![]), answer("5c0ffee1", "Your notes say one.")]).await;
    c.sim.fail_aborts(1);
    let id = c.scene.send(None, "Sum up my notes", Permission::AcceptEdits).await.id;
    settled(&id, 4).await;
    assert!(stopped_at_google(&c.sim), "{:?}", c.sim.aborted());
    let steps = c.sim.steps();
    let [first, .., last] = &steps.iter().enumerate().filter(|(_, s)| *s == "start_turn").map(|(i, _)| i).collect::<Vec<_>>()[..] else { panic!("{steps:?}") };
    let aborts: Vec<_> = steps.iter().enumerate().filter(|(_, s)| *s == "abort_reply").map(|(i, _)| i).collect();
    assert!(aborts.len() == 2 && aborts.iter().all(|a| first < a && a < last), "{steps:?}");
    drop(c);

    // The user stops it.
    let c = Cut::new(true, |s| vec![broken(s, vec![Ev::Gate("stop")])]).await;
    let started = c.scene.start(None, "Sum up my notes", Permission::Auto);
    let turn_id = started.turn;
    let turn = c.scene.spawn(started);
    until("the reply reached the gate", || c.sim.waiting_at("stop")).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    until("Google stopped it", || stopped_at_google(&c.sim)).await;
    drop(c);

    // One that came to its end needs none, nor one that Google itself ended with an error.
    for errs in [false, true] {
        let c = Cut::new(false, |s| vec![if errs { broken(s, vec![Downlink::new().status_error(13, "INTERNAL_x")]) } else { answer(CONV, "Done.") }]).await;
        c.scene.send(None, "Hello", Permission::Auto).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(c.sim.aborted(), Vec::<Value>::new());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_chat_goes_on_in_its_conversation_after_the_app_started_again() {
    let c = Cut::new(true, |s| vec![broken(s, vec![Ev::Gate("stop")]), answer(CONV, "It says one.")]).await;
    let started = c.scene.start(None, "Sum up my notes", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = c.scene.spawn(started);
    until("the reply reached the gate", || c.sim.waiting_at("stop")).await;
    chat_stop(Some(turn_id));
    turn.await.unwrap();
    until("the chat keeps that Google stopped it", || store::chat(&id).unwrap().stopped_url.is_some()).await;
    crate::gemini::hollow::forget_stopped();
    let mut unsure = store::chat(&id).unwrap();
    assert!(!handoff::stale_continuation(&unsure), "its conversation takes the next message");
    unsure.stopped_url = None;
    assert!(handoff::stale_continuation(&unsure), "not when nobody knows");
    let chat = c.scene.send(Some(&id), "Go on", Permission::Auto).await;
    assert_eq!(reply_text(&chat), "It says one.");
    assert!(chat.messages[2].handoff.is_none() && chat.stopped_url.is_none(), "no summary");
    assert_eq!(c.sim.sends()[1].conversation, Some(format!("c_{CONV}")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quitting_stops_the_running_reply_at_google_and_keeps_it_interrupted() {
    // Google ends the stream of a stopped reply like any other.
    let c = Cut::new(true, |s| vec![broken(s, vec![Ev::Gate("quit"), Downlink::new().chunk(&[frame().text("Reading.").done()])])]).await;
    let started = c.scene.start(None, "Sum up my notes", Permission::Auto);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = c.scene.spawn(started);
    until("the reply reached the gate", || c.sim.waiting_at("quit")).await;
    crate::gemini::hollow::QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::gemini::hollow::stop_all(&c.scene.app).await;
    c.sim.open("quit");
    assert!(stopped_at_google(&c.sim), "{:?}", c.sim.aborted());
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(store::chat(&id).unwrap().messages[1].done.is_none(), "the next start lists it");
    crate::gemini::hollow::forget_stopped();
    chat_stop(Some(turn_id));
    turn.await.unwrap();
}
