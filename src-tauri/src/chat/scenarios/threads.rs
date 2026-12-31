//! Subagents that report to the chat that started them, and go on after an interruption (agents.rs), with the simulator.
use super::*;
use agents::Status;

const ONE: &str = "5c0ffee8";
const TWO: &str = "5c0ffee9";

fn both(_: &Scene) -> Vec<Reply> { vec![gated(ONE, REPLY, "one", "One."), gated(TWO, REPLY, "two", "Two.")] }
fn ended(d: &Delegated, i: usize) -> bool { agents::test_job(&d.jobs[i]).unwrap().finished.is_some() }
fn news(chat: &store::Chat, message: usize) -> Vec<&str> { chat.messages[message].wake.iter().map(|n| n.text.as_str()).collect() }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagents_that_end_close_together_report_in_one_message() {
    let d = Delegated::new(Permission::Auto, both).await;
    let state = wake::state(&d.chat);
    assert_eq!(state["pending"], true, "a goal's next step waits for them");
    d.sim.open("one");
    until("the first one ended", || ended(&d, 0)).await;
    d.sim.push(answer(CONV, "Both are done."));
    d.sim.open("two");
    let chat = d.replied(4).await;
    let both = news(&chat, 2);
    assert!(both.len() == 2 && both[0].starts_with("First task is done after") && both[1].starts_with("Second task is done after"), "{both:?}");
    let prompt = d.sim.sends().last().unwrap().prompt.clone();
    for told in ["Subagent agent-1 (First task) finished\nRecorded by the app: ", "\nIts answer:\nOne.", "Subagent agent-2 (Second task) finished\nRecorded by the app: ", "\nIts answer:\nTwo.",
        "Tell the user in a line or two what the subagents found or changed."] { assert_eq!(prompt.matches(told).count(), 1, "{prompt}"); }
    assert!(agents_note(&prompt).is_empty() && prompt.contains("(From the app, not from the user"), "{prompt}");
    // It is said once.
    d.sim.push(answer(CONV, "Yes."));
    d.message(Some(&d.chat), "Sure?", Permission::Auto);
    d.replied(6).await;
    let prompt = d.sim.sends().last().unwrap().prompt.clone();
    assert!(!prompt.contains("Subagent agent-") && agents_note(&prompt).is_empty(), "{prompt}");
    d.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_one_does_not_hold_the_others_back_for_ever() {
    let d = Delegated::new(Permission::Auto, both).await;
    d.sim.open("one");
    until("the first one ended", || ended(&d, 0)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!runs_on_main() && d.sim.sends().len() == 3, "the other one may end any moment");
    d.sim.push(answer(CONV, "The first is done."));
    let chat = d.replied(4).await;
    assert_eq!((news(&chat, 2).len(), d.status(1)), (1, Status::Running));
    d.sim.push(answer(CONV, "The second too."));
    d.sim.open("two");
    let chat = d.replied(6).await;
    assert!(news(&chat, 4).len() == 1 && news(&chat, 4)[0].starts_with("Second task is done after"), "{:?}", news(&chat, 4));
    d.end().await;
}

/// Gemini reads the answer in its own reply: nothing is left to report.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_gemini_waited_for_is_not_reported_again() {
    let d = Delegated::new(Permission::Auto, |_| vec![gated(ONE, REPLY, "one", "One.")]).await;
    let title = entry_title(&d.scene, 0);
    let (mut down, base) = (Downlink::new(), Frame::of(CONV, REPLY2));
    let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("main")];
    events.extend(tool_call(&mut down, &base, 0, &title, "wait_agent", json!({ "timeout_ms": 5000 })));
    events.push(down.chunk(&[base.text("It says One.").token("t2").done()]));
    d.sim.push(Reply::Stream(events));
    d.message(Some(&d.chat), "What does it say?", Permission::Auto);
    until("the reply runs", || d.sim.waiting_at("main")).await;
    d.sim.open("main");
    tokio::time::sleep(Duration::from_millis(200)).await;
    d.sim.open("one");
    d.replied(4).await;
    let result = d.sim.calls().last().unwrap().1["result"].clone();
    assert_eq!(result["structuredContent"]["agents"][0]["result"], "One.");
    assert!(!result.to_string().contains("Its answer:"), "once is enough: {result}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(idle() && d.sim.sends().len() == 3 && wake::state(&d.chat)["pending"] == false);
    d.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_names_a_subagent_and_need_not_wait_for_it() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relay = crate::server::test_relay(&state, 1);
    let _settings = crate::api::test_settings(|s| (s.subagents, s.wake_chats) = (1, true));
    let _runner = QueueRunner::start(&scene);
    crate::connect::status(&scene.app, "connected");
    agents::test_clear();
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    let sim = Sim::install(vec![
        calls_then(&entry_title(&scene, 0), &[("start_agent", json!({ "brief": "Find out why checkout is slow and fix it.", "name": " Fix\n checkout " }))], "On it."),
        answer(ONE, "The cart asked for every price twice. Fixed in cart.ts."),
        answer(CONV, "Checkout is fast again."),
    ]);
    let id = scene.send(None, "Fix the slow checkout", Permission::Auto).await.id;
    let started = sim.calls()[0].1["result"]["structuredContent"].clone();
    assert_eq!((&started["agent"]["name"], started["next"].as_str().unwrap().contains("the app sends you its answer")), (&json!("Fix checkout"), true));
    until("the chat was told", || store::chat(&id).is_some_and(|c| c.messages.len() == 4 && c.messages[3].done.is_some()) && idle()).await;
    let chat = store::chat(&id).unwrap();
    assert!(chat.messages[2].wake[0].text.starts_with("Fix checkout is done after"), "{:?}", chat.messages[2].wake);
    let told = sim.sends()[2].prompt.clone();
    assert!(told.contains("Subagent agent-1 (Fix checkout) finished\nRecorded by the app: ") && told.contains("\nIts answer:\nThe cart asked"), "{told}");
    assert_eq!(chat.messages[3].receipt.as_ref().unwrap().mode, Permission::Auto);
    let shown = agents::listed(&id);
    assert_eq!((&shown[0]["name"], &shown[0]["status"]), (&json!("Fix checkout"), &json!("done")));
    dispatcher.abort();
    agents::test_clear();
}

/// The app closed while a subagent worked. The user presses Continue: it goes on in its own chat, knows its last steps,
/// and reports as before. The app never does this by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_subagent_goes_on_in_its_own_chat() {
    let d = Delegated::new(Permission::Auto, |scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of(ONE, REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "read_file", json!({ "path": "notes.txt" })));
        events.extend([down.chunk(&[base.text("I read the notes and").token("t9")]), Ev::Gate("never")]);
        vec![Reply::Stream(events)]
    }).await;
    d.sim.open("one");
    until("it read the file", || d.sim.waiting_at("never")).await;
    // As after a restart: its turn is gone, and nothing says how it ended.
    agents::test_interrupt(&d.jobs[0]);
    until("it stopped", idle).await;
    until("Google stopped it", || d.sim.aborted().len() == 1).await;
    until("its stop is recorded", || !agents::test_job(&d.jobs[0]).unwrap().error.unwrap_or_default().starts_with("The app closed")).await;
    let job = agents::test_job(&d.jobs[0]).unwrap();
    // The app was killed before Google said that it stopped.
    crate::gemini::hollow::forget_stopped();
    store::update_chat_atomic(job.chat.as_ref().unwrap(), |c| { c.stopped_url = None; Ok(()) }).unwrap();
    assert_eq!(job.status, Status::Interrupted);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(d.sim.sends().len(), 2, "nothing goes on by itself");
    let own = job.chat.clone().unwrap();
    let before = store::chat(&own).unwrap().messages.len();

    // Gemini goes on from a reply it never finished in a new conversation, on the other page (the stopped one rests).
    let (title, base) = (entry_title(&d.scene, 2), Frame::of(TWO, REPLY2));
    let mut down = Downlink::new();
    let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)])];
    events.extend(tool_call(&mut down, &base, 2, &title, "read_file", json!({ "path": "notes.txt" })));
    events.push(down.chunk(&[base.text("The notes say first line.").token("t10").done()]));
    d.sim.push(Reply::Stream(events));
    d.sim.push(answer(CONV, "It is done after all."));
    agents::test_go_on(&d.chat, "agent-1").unwrap();
    assert!(agents::test_go_on(&d.chat, "agent-1").unwrap_err().contains("does not wait"), "a second click starts nothing");
    let chat = d.replied(4).await;
    let sends = d.sim.sends();
    assert_eq!(sends.len(), 4);
    assert!(sends[2].prompt.contains("Go on with your task from where it stopped.") && sends[2].prompt.contains("notes.txt"), "{}", sends[2].prompt);
    // Without a finished reply there is nothing to continue there: a new conversation gets the task and what was done.
    assert_eq!(sends[2].conversation, None);
    assert!(sends[2].prompt.contains("First task"), "{}", sends[2].prompt);
    let went_on = store::chat(&own).unwrap();
    assert_eq!(went_on.messages.last().unwrap().tools[0]["ok"], true, "its calls are its own");
    assert_eq!((went_on.url.as_deref(), went_on.previous_urls.as_slice()), (Some("/app/5c0ffee9"), [format!("/app/{ONE}")].as_slice()));
    let job = agents::test_job(&d.jobs[0]).unwrap();
    assert_eq!((job.status, job.chat.as_deref(), store::chat(&own).unwrap().messages.len()), (Status::Done, Some(own.as_str()), before + 2));
    assert!(news(&chat, 2)[0].starts_with("First task is done after"));
    d.end().await;
}

/// Its first message never reached Gemini. It tries again by itself, with the task and not only "go on".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_that_never_reached_gemini_goes_on_with_its_task() {
    let d = Delegated::with(Permission::Auto, false, |_| vec![gated(ONE, REPLY, "one", "One.")]).await;
    d.sim.push(Reply::Refuse(json!({ "ok": false, "stage": "uplink", "ofs0Status": 400 })));
    let second = agents::test_add(&d.jobs[0], "agent-2", "Second task");
    agents::wake();
    until("its message was refused", || d.sim.sends().len() == 3 && agents::test_job(&second).unwrap().status == Status::Queued).await;
    // Its own page rests after the failure, so it goes on on the other one, as soon as that is free.
    d.sim.push(answer(TWO, "Two."));
    d.sim.open("one");
    until("the first one ended", || d.status(0) == Status::Done).await;
    agents::wake();
    until("it is done", || agents::test_job(&second).unwrap().status == Status::Done).await;
    let sent = d.sim.sends().last().unwrap().clone();
    assert!(sent.conversation.is_none() && sent.prompt.contains("Second task") && sent.prompt.contains("Go on with your task"), "{}", sent.prompt);
    d.end().await;
}

/// Two tasks on the same files: the second waits for the first and starts with its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_starts_after_the_other_and_knows_its_answer() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relays = [crate::server::test_relay(&state, 1), crate::server::test_relay(&state, 2)];
    let _settings = crate::api::test_settings(|s| (s.subagents, s.wake_chats) = (2, true));
    let _runner = QueueRunner::start(&scene);
    crate::connect::status(&scene.app, "connected");
    agents::test_clear();
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    let title = entry_title(&scene, 0);
    let sim = Sim::install(vec![
        calls_then(&title, &[("start_agent", json!({ "brief": "Fix the cart.", "name": "Fix the cart" })),
            ("start_agent", json!({ "brief": "Test the cart.", "name": "Test the cart", "after": ["agent-1"] })),
            ("start_agent", json!({ "brief": "Nothing to follow.", "after": ["agent-7"] }))], "Both are on it."),
        gated(ONE, REPLY, "one", "The cart adds up now."),
        answer(TWO, "All green."),
        answer(CONV, "The cart is fixed and tested."),
    ]);
    let id = scene.send(None, "Fix and test the cart", Permission::Auto).await.id;
    assert!(sim.calls()[2].1.to_string().contains("No subagent agent-7 in this chat."), "{}", sim.calls()[2].1);
    until("the first one works", || sim.waiting_at("one")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let shown = agents::listed(&id);
    assert_eq!((&shown[1]["status"], &shown[1]["waiting"]), (&json!("queued"), &json!("Starts after Fix the cart.")), "a page is free, and still it waits");
    sim.open("one");
    until("the chat was told", || store::chat(&id).is_some_and(|c| c.messages.len() == 4 && c.messages[3].done.is_some()) && idle()).await;
    let prompt = sim.sends()[2].prompt.clone();
    assert!(prompt.contains("Done before this task, by other subagents") && prompt.contains("Fix the cart:\nThe cart adds up now.") && prompt.contains("Test the cart."), "{prompt}");
    assert_eq!(store::chat(&id).unwrap().messages[2].wake.len(), 2, "one message brings both");
    assert!(shown[1]["looked"].is_null());
    agents::test_look(&id, "agent-2");
    assert_eq!(agents::listed(&id)[1]["looked"], true);
    dispatcher.abort();
    agents::test_clear();
}

/// Without its ground a later one never starts: it waits while the first can still go on, and is off with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_does_not_start_without_the_work_it_builds_on() {
    let d = Delegated::new(Permission::Auto, |_| vec![gated(ONE, REPLY, "one", "One.")]).await;
    let second = agents::test_after(&d.jobs[0], "agent-2", "Second task");
    until("it waits", || agents::test_waiting(&second).is_some_and(|w| w == "Starts after First task.")).await;
    agents::test_interrupt(&d.jobs[0]);
    agents::test_requeue(&second);
    until("the first one stopped", idle).await;
    // Its stopped turn reports last: Continue before that would be overwritten, which the app never sees, since there
    // the interrupt comes only at a start, with nothing running.
    until("its stop is recorded", || !agents::test_job(&d.jobs[0]).unwrap().error.unwrap_or_default().starts_with("The app closed")).await;
    until("it still waits", || agents::test_waiting(&second).is_some_and(|w| w == "Starts after First task, which did not finish.")).await;
    d.sim.push(gated(ONE, REPLY2, "one", "One."));
    agents::test_go_on(&d.chat, "agent-1").unwrap();
    until("the first one works again", || d.sim.waiting_at("one")).await;
    agents::stop(&d.chat, Some("agent-1")).unwrap();
    until("it is off too", || agents::test_job(&second).unwrap().status == Status::Cancelled).await;
    assert_eq!(agents::test_job(&second).unwrap().error.as_deref(), Some("It was to start after First task, which was stopped."));
    d.end().await;
}

/// Pause lets the running step end and starts no other. Continue takes up each one in its own chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_comes_after_the_step_and_all_go_on_together() {
    let d = Delegated::new(Permission::Auto, |scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of(ONE, REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "read_file", json!({ "path": "notes.txt" })));
        events.push(Ev::Gate("next"));
        events.extend(tool_call(&mut down, &base, 1, &title, "write_file", json!({ "path": "new.txt", "content": "x" })));
        events.push(down.chunk(&[base.text("Done.").token("t9").done()]));
        vec![Reply::Stream(events)]
    }).await;
    d.sim.open("one");
    until("it read the file", || d.sim.waiting_at("next")).await;
    agents::test_hold(&d.chat, true).unwrap();
    let later = agents::test_add(&d.jobs[0], "agent-2", "Second task");
    agents::wake();
    until("the queued one waits", || agents::test_waiting(&later).is_some_and(|w| w == "Paused.")).await;
    assert_eq!(agents::listed(&d.chat)[0]["paused"], true);
    assert_eq!(d.status(0), Status::Running, "its step still runs");
    d.sim.open("next");
    until("it stopped before the next one", || idle() && d.status(0) != Status::Running).await;
    let job = agents::test_job(&d.jobs[0]).unwrap();
    assert_eq!((job.status, job.error.as_deref()), (Status::Interrupted, Some("The user paused this subagent. It goes on where it stopped when they press Continue.")));
    assert!(!d.scene.root.join("new.txt").exists(), "the next step did not run");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((d.sim.sends().len(), wake::state(&d.chat)["pending"].clone()), (2, json!(true)), "a pause is no news");

    d.sim.push(answer(ONE, "The notes are read."));
    d.sim.push(answer(TWO, "Two."));
    d.sim.push(answer(CONV, "Both are done."));
    agents::test_hold(&d.chat, false).unwrap();
    let chat = d.replied(4).await;
    assert_eq!(chat.messages[2].wake.len(), 2, "{:?}", news(&chat, 2));
    let sends = d.sim.sends();
    assert!(sends[2..4].iter().any(|s| s.prompt.contains("Go on with your task from where it stopped.")));
    assert!(agents::test_hold(&d.chat, true).unwrap_err().contains("No subagent works"), "nothing is left to pause");
    d.end().await;
}

/// The project's main chat: Gemini hears once that it may start subagents by itself, each change of the goal, and
/// when the chat is not the main one any more. A message that never went through is no reason to forget it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_main_chat_knows_its_role_and_the_goal() {
    const ROLE: &str = "this is the project's main conversation";
    let scene = Scene::new().await;
    let id = store::open_main_chat(&scene.project, &crate::accounts::active_id(&scene.app)).unwrap().id;
    crate::main_chat::test_goal(&scene.project, "Get the shop ready for launch");
    let sim = Sim::install(vec![answer(CONV, "Hello."), answer(CONV, "Two things are open."), answer(CONV, "Noted."), answer(CONV, "Fine."), answer(ONE, "Hi.")]);
    let ask = async |chat: Option<&str>, text: &str| { scene.send(chat, text, Permission::Ask).await; sim.sends().last().unwrap().prompt.clone() };
    let first = ask(Some(&id), "Hello").await;
    assert!(first.contains(ROLE) && first.contains("The user's goal for this project: \"Get the shop ready for launch\"."), "{first}");
    assert!(first.contains("follow its delegation instructions") && first.contains("use start_agent without being asked"));
    let second = ask(Some(&id), "What is open?").await;
    assert!(!second.contains(ROLE) && !second.contains("goal for this project"), "{second}");
    crate::main_chat::test_goal(&scene.project, "Sell the first hundred");
    let third = ask(Some(&id), "The goal is another one now").await;
    assert!(!third.contains(ROLE) && third.contains("\"Sell the first hundred\""), "{third}");
    store::set_main_chat(&scene.project, None).unwrap();
    assert!(ask(Some(&id), "And now?").await.contains("no longer the project's main conversation"));
    assert!(store::chat(&id).unwrap().main_told.is_none());
    // Any other chat of the project is told nothing of it.
    let other = ask(None, "Hi").await;
    assert!(other.contains("do the work yourself, unless the user asks for subagents") && !other.contains("use start_agent without being asked"));
    assert!(!other.contains(ROLE) && !other.contains("goal for this project"), "{other}");
}

/// For a big job the user sees the whole list first, leaves one out and starts the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_list_starts_only_what_the_user_kept() {
    let scene = Scene::new().await;
    let state = scene.app.state::<crate::server::Shared>().inner().clone();
    let _relays = [crate::server::test_relay(&state, 1), crate::server::test_relay(&state, 2)];
    let _settings = crate::api::test_settings(|s| (s.subagents, s.wake_chats) = (2, true));
    let _runner = QueueRunner::start(&scene);
    crate::connect::status(&scene.app, "connected");
    agents::test_clear();
    let dispatcher = tokio::spawn(agents::run(scene.app.clone()));
    let title = entry_title(&scene, 0);
    let one = |name: &str, after: &[&str]| json!({ "name": name, "brief": format!("{name}, in full."), "after": after });
    let list = json!({ "agents": [one("Fix the cart", &[]), one("Redraw the logo", &[]), one("Test the cart", &["fix the cart", "Redraw the logo"])] });
    let sim = Sim::install(vec![
        calls_then(&title, &[("propose_agents", json!({ "agents": [one("Test the cart", &["Fix the cart"])] })),
            ("propose_agents", json!({ "agents": [one("Same", &[]), one("same", &[])] })),
            ("propose_agents", json!({ "agents": [one("Fix", &[]), { "name": "Test", "brief": "Test it.", "after": "Fix" }] })), ("propose_agents", list),
            ("start_agent", json!({ "brief": "Fix the cart." }))], "Three tasks, if you agree."),
        answer(CONV, "Not yet, press Start."),
    ]);
    let id = scene.send(None, "Get the shop ready", Permission::Auto).await.id;
    let refused = |i: usize| sim.calls()[i].1["result"]["structuredContent"]["error"].as_str().unwrap_or_default().to_owned();
    assert!(refused(0).contains("not earlier in the list") && refused(1).contains("Two subagents are called same"), "{} {}", refused(0), refused(1));
    assert!(refused(2).contains("must be a list") && refused(4).contains("waits for the user"), "{} {}", refused(2), refused(4));
    let request = || store::chat(&id).unwrap().input.shown()["request"].clone();
    let shown = request();
    assert_eq!((&shown["kind"], &shown["agents"][2]["after"], shown["agents"].as_array().unwrap().len()), (&json!("agents"), &json!([0, 1]), 3));
    assert!(store::chat(&id).unwrap().input.waits() && agents::listed(&id) == json!([]), "nothing runs before");
    // Saved and read again it is the same list.
    let saved: interaction::Input = serde_json::from_value(json!(store::chat(&id).unwrap().input)).unwrap();
    assert_eq!(saved.shown()["request"], shown);
    // The user can write meanwhile, and Gemini knows that nothing of it runs.
    scene.send(Some(&id), "Did it start?", Permission::Auto).await;
    assert!(sim.sends()[1].prompt.contains("the list you proposed still waits for the user's Start"), "{}", sim.sends()[1].prompt);
    let list_id = shown["id"].as_str().unwrap().to_owned();
    let decide = |keep: Option<&[usize]>| agents::proposal::decide(&id, &list_id, keep);
    assert!(decide(Some(&[])).unwrap_err().contains("at least one") && request() == shown, "it stays open");

    sim.push(answer(ONE, "The cart adds up."));
    sim.push(answer(TWO, "All green."));
    sim.push(answer(CONV, "The cart is fixed and tested."));
    decide(Some(&[0, 2])).unwrap();
    assert!(decide(Some(&[0, 2])).unwrap_err().contains("no longer open"), "a second click starts nothing");
    let step = store::chat(&id).unwrap().messages[1].tools[3].clone();
    assert_eq!(step["summary"], "agent-1, agent-2 started");
    until("the chat was told", || store::chat(&id).is_some_and(|c| c.messages.len() == 6 && c.messages[5].done.is_some()) && idle()).await;
    let jobs = agents::listed(&id);
    assert_eq!([&jobs[0]["name"], &jobs[1]["name"]], ["Fix the cart", "Test the cart"]);
    let sends = sim.sends();
    assert!(sends[3].prompt.contains("Fix the cart:\nThe cart adds up."), "the second knows the first: {}", sends[3].prompt);
    let told = &sends[4].prompt;
    assert!(told.contains("The app started agent-1 (Fix the cart), agent-2 (Test the cart). The user left out: Redraw the logo."), "{told}");
    assert_eq!(store::chat(&id).unwrap().messages[4].wake.len(), 2);
    dispatcher.abort();
    agents::test_clear();
}

/// Not now: nothing starts, no message goes out for it, and Gemini hears of it with the user's next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_list_can_be_turned_down() {
    let scene = Scene::new().await;
    let _settings = crate::api::test_settings(|s| s.wake_chats = true);
    let _runner = QueueRunner::start(&scene);
    agents::test_clear();
    let title = entry_title(&scene, 0);
    let sim = Sim::install(vec![calls_then(&title, &[("propose_agents", json!({ "agents": [{ "name": "Fix", "brief": "Fix it." }] }))], "One task."), answer(CONV, "All right.")]);
    let id = scene.send(None, "Get it ready", Permission::Ask).await.id;
    let list = store::chat(&id).unwrap().input.shown()["request"]["id"].as_str().unwrap().to_owned();
    agents::proposal::decide(&id, &list, None).unwrap();
    let chat = store::chat(&id).unwrap();
    assert_eq!((chat.messages[1].tools[0]["summary"].as_str(), chat.input.waits()), (Some("Not started"), false));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((sim.sends().len(), agents::listed(&id)), (1, json!([])));
    scene.send(Some(&id), "I do it myself.", Permission::Ask).await;
    let prompt = sim.sends()[1].prompt.clone();
    assert!(prompt.contains("The user did not start the subagents you proposed.") && !prompt.contains("still waits for the user's Start"), "{prompt}");
}

/// The usage limit cuts a subagent off at work: it goes on after the reset in its own chat, and its chat hears only
/// of the end. Not with the switch off.
#[tokio::test]
async fn a_subagent_the_limit_cut_off_goes_on_after_the_reset() {
    let work = |scene: &Scene| {
        let title = entry_title(scene, 1);
        let (mut down, base) = (Downlink::new(), Frame::of(ONE, REPLY));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate("one")];
        events.extend(tool_call(&mut down, &base, 1, &title, "read_file", json!({ "path": "notes.txt" })));
        events.push(down.chunk(&[base.text(LIMIT_TEXT).token("t9").done()]));
        vec![Reply::Stream(events)]
    };
    let d = Delegated::new(Permission::Auto, work).await;
    let reset = store::now() + 300_000;
    d.sim.set_usage(sim::usage(100, Some(reset)));
    d.sim.open("one");
    until("it waits for the reset", || d.status(0) == Status::Queued && idle()).await;
    assert_eq!(agents::test_waiting(&d.jobs[0]).as_deref(), Some("Waiting for Gemini's usage limit to reset."));
    let own = agents::test_job(&d.jobs[0]).unwrap().chat.unwrap();
    d.sim.push(answer(ONE, "The notes say first line."));
    d.sim.push(answer(CONV, "It is done."));
    reset_known().await;
    d.sim.set_usage(sim::usage(3, None));
    tokio::time::pause();
    d.sim.pause_wall_time();
    tokio::time::advance(Duration::from_secs(365)).await;
    tokio::time::resume();
    let chat = d.replied(4).await;
    assert!(news(&chat, 2).len() == 1 && news(&chat, 2)[0].starts_with("First task is done after"), "{:?}", news(&chat, 2));
    let go_on = &d.sim.sends()[2];
    assert!(go_on.prompt.contains("Go on with your task from where it stopped."), "{}", go_on.prompt);
    let child = store::chat(&own).unwrap();
    assert!(child.messages.len() == 4 && child.messages[2].time.unwrap() >= reset + interaction::RESET_MARGIN_MS, "in its own chat, not before the reset");
    d.end().await;

    // The user takes another account instead of waiting: it goes on there at once, with what it had.
    let d = Delegated::new(Permission::Auto, work).await;
    let accounts = crate::accounts::test_second_account(&d.scene.app);
    d.sim.set_usage(sim::usage(100, Some(store::now() + 60_000)));
    d.sim.open("one");
    until("it waits for the reset", || d.status(0) == Status::Queued && idle()).await;
    d.sim.push(answer("5c0ffeea", "The notes say first line."));
    d.sim.push(answer("5c0ffeeb", "It is done."));
    reset_known().await;
    d.sim.set_usage(sim::usage(3, None));
    crate::accounts::test_take_second(&accounts);
    let _relay = crate::server::test_relay(d.scene.app.state::<crate::server::Shared>().inner(), 1); // it has its own
    agents::wake();
    until("it is done", || d.status(0) == Status::Done).await;
    let go_on = &d.sim.sends()[2];
    assert!(go_on.conversation.is_none() && go_on.prompt.contains("End of context handoff.") && go_on.prompt.contains("Go on with your task from where it stopped."), "{}", go_on.prompt);
    d.end().await;
    drop(accounts);

    let d = Delegated::new(Permission::Auto, work).await;
    let _off = crate::api::test_settings(|s| s.go_on_after_limit = false);
    d.sim.push(answer(CONV, "It met the limit."));
    d.sim.set_usage(sim::usage(3, None));
    d.sim.open("one");
    until("it failed", || d.status(0) == Status::Failed).await;
    interaction::clear_hold(&d.scene.app);
    d.end().await;
    drop(_off);

    // The switch goes off while it waits.
    let d = Delegated::new(Permission::Auto, work).await;
    d.sim.set_usage(sim::usage(100, Some(store::now() + 60_000)));
    d.sim.open("one");
    until("it waits for the reset", || d.status(0) == Status::Queued && idle()).await;
    let _off = crate::api::test_settings(|s| s.go_on_after_limit = false);
    wake::limit_off();
    assert_eq!(d.status(0), Status::Failed);
    interaction::clear_hold(&d.scene.app);
    d.end().await;
}

/// Every subagent the app allows and the chat itself look at a picture at the same time. No page is free then, and none
/// is needed: a few looks run at once, the others wait in line, and each answer reaches the reply that asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_subagents_and_the_chat_look_at_pictures_at_once() {
    fn looks(scene: &Scene, entry: usize, conversation: &str, gate: &'static str) -> Reply {
        let (title, mut down, base) = (entry_title(scene, entry), Downlink::new(), Frame::of(conversation, REPLY2));
        let mut events = vec![down.chunk(&[base.clone().model(sim::MODEL)]), Ev::Gate(gate)];
        events.extend(tool_call(&mut down, &base, entry, &title, "view_media", json!({ "path": "shot.png", "question": format!("What does {gate} see?") })));
        events.push(down.chunk(&[base.text("I saw it.").token("t2").done()]));
        Reply::Stream(events)
    }
    let d = Delegated::with(Permission::Auto, false, |s| vec![looks(s, 1, ONE, "one"), looks(s, 2, TWO, "two"), looks(s, 3, "5c0ffeea", "three")]).await;
    attach::init(std::path::PathBuf::from(crate::test_dir::home()).join("sim-attachments"));
    std::fs::write(d.scene.root.join("shot.png"), b"\x89PNG\r\n\x1a\nnot really").unwrap();
    d.sim.push(looks(&d.scene, 0, CONV, "main"));
    d.message(Some(&d.chat), "Look too", Permission::Auto);
    until("the chat's reply runs beside them", || d.sim.waiting_at("main")).await;
    for _ in 0..4 { d.sim.push(gated("5c0ffef0", REPLY, "look", "A red square.")); }
    let before = d.sim.sends().len();
    for gate in ["one", "two", "three", "main"] { d.sim.open(gate); }
    until("three of them look", || d.sim.sends().len() == before + 3).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((d.sim.sends().len(), beside::running()), (before + 3, true), "the fourth waits in line");
    d.sim.open("look");
    d.replied(4).await;
    until("the subagents are done", || (0..3).all(|i| d.status(i) == Status::Done)).await;
    let calls: Vec<_> = d.sim.calls().into_iter().filter(|(tool, _)| tool == "view_media").map(|(_, result)| result["result"]["structuredContent"]["answer"].clone()).collect();
    assert_eq!(calls, vec![json!("A red square."); 4]);
    let asked: std::collections::BTreeSet<_> = d.sim.sends()[before..].iter().map(|s| (s.prompt.clone(), s.tool_mentions)).collect();
    assert!(asked.len() == 4 && asked.iter().all(|(prompt, tools)| prompt.starts_with("What does") && *tools == 0), "{asked:?}");
    assert!(!beside::running());
    d.end().await;
}

/// The page of a subagent goes away while nobody knows whether its message arrived: nothing is sent again, and the chat
/// hears of it as of any failure. One that comes after it does not start, holds nothing up, and is named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_page_is_reported_and_the_one_behind_it_holds_nothing() {
    let d = Delegated::new(Permission::Auto, |_| vec![Reply::Stream(vec![Ev::Gate("one")])]).await;
    let second = agents::test_after(&d.jobs[0], "agent-2", "Second task");
    until("it waits", || agents::test_waiting(&second).is_some_and(|w| w == "Starts after First task.")).await;
    assert!(crate::shell::background_chats().contains(&d.chat));
    d.sim.push(answer(CONV, "The first one failed."));
    interrupt_page(Page::from_entry(1));
    let chat = d.replied(4).await;
    let prompt = d.sim.sends().last().unwrap().prompt.clone();
    assert!(prompt.contains("Subagent agent-1 (First task) failed: ") && prompt.contains("do not start: agent-2 (Second task)."), "{prompt}");
    assert_eq!((news(&chat, 2).len(), d.sim.sends().len(), d.status(0)), (1, 3, Status::Failed), "told once, and nothing went out twice");
    assert_eq!(agents::test_job(&second).unwrap().status, Status::Queued);
    assert!(!crate::shell::background_chats().contains(&d.chat) && !wake::follows(&d.chat, true), "nobody waits for it");
    let note = agents::note_for(&d.chat, false).0.unwrap();
    assert!(note.contains("agent-2 does not start") && !note.contains("They work on"), "{note}");
    d.end().await;
}
