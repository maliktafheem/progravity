//! Another app works with a chat over the local bridge (local_bridge.rs, connected.rs), with the simulator.
use super::*;
use crate::local_bridge::TestClient;

mod back;
mod commands;
mod night;

/// Gemini's time for a call is over quickly.
struct Window;
impl Window { fn short() -> Self { TEST_ASK_WINDOW.store(250, Ordering::Relaxed); Self } }
impl Drop for Window { fn drop(&mut self) { TEST_ASK_WINDOW.store(ASK_WINDOW.as_millis() as u64, Ordering::Relaxed); } }

struct Front { task: Value, client: TestClient, sim: Sim, title: String, _runner: QueueRunner, _settings: Box<dyn std::any::Any>, _listened: Listened, scene: Scene }

impl Front {
    async fn new() -> Front {
        let scene = Scene::new().await;
        let _settings = Box::new(crate::api::test_settings(|s| (s.wake_chats, s.local_bridge_enabled, s.local_bridge_ask_here) = (true, true, false)));
        let _runner = QueueRunner::start(&scene);
        let (sim, title) = (Sim::install(vec![]), entry_title(&scene, 0));
        let _listened = Listened::to(&scene.app);
        Front { task: Value::Null, client: TestClient::new(&scene.app).await, sim, title, _runner, _settings, _listened, scene }
    }

    fn message(&self, text: &str, mode: &str) -> Value {
        json!({ "app": "T3 Code", "project": self.scene.root.canonicalize().unwrap(), "prompt": text, "mode": mode, "model": sim::MODEL })
    }

    async fn send(&mut self, text: &str, mode: &str) { let message = self.message(text, mode); self.client.send("chat_send", message).await; }

    /// Everything up to and with the first `kind`.
    async fn to(&mut self, kind: &str) -> (Value, Vec<String>) {
        let mut seen = vec![];
        loop {
            let (event, data) = self.client.next().await;
            if event == "queued" { self.task = data["queued"].clone(); }
            seen.push(event.clone());
            if event == kind { return (data, seen); }
            assert!(event != "failed" && event != "result", "{event} before {kind}: {data} {seen:?}");
        }
    }

    /// What another connection of the same app does meanwhile.
    async fn beside(&self, method: &str, mut params: Value) -> Result<Value, Value> {
        if params.get("task").is_none() { params["task"] = self.task.clone(); }
        TestClient::new(&self.scene.app).await.call(method, params).await
    }
    fn notes(&self) -> String { std::fs::read_to_string(self.scene.root.join("notes.txt")).unwrap() }
}

fn edit() -> Value { json!({ "path": "notes.txt", "old_string": "first line", "new_string": "changed" }) }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_after_gemini_gave_up_still_counts_and_ends_the_same_request() {
    let mut f = Front::new().await;
    // The timeout is process-wide. Change and restore it while this scenario owns the locks.
    let _window = Window::short();
    f.sim.push(calls_then(&f.title, &[("edit_file", edit())], "It waits for you."));
    f.send("Change it", "ask").await;
    let (queued, _) = f.to("queued").await;
    let chat = queued["chat"].as_str().unwrap().to_owned();
    assert!(queued["root"].as_str().unwrap().ends_with("project"));
    let (ask, _) = f.to("approval").await;
    assert_eq!((&ask["ask"]["tool"], &ask["ask"]["here"], &ask["ask"]["args"]["new_string"]), (&json!("edit_file"), &json!(false), &json!("changed")));
    until("the reply ended without an answer", || idle() && store::chat(&chat).unwrap().messages[1].done.is_some()).await;
    tokio::time::sleep(Duration::from_millis(600)).await; // The request is still there.
    f.sim.push(answer(CONV, "Changed as you allowed."));
    f.beside("chat_approve", json!({ "chat": chat, "id": ask["ask"]["id"], "allow": true })).await.unwrap();
    let (_, before) = f.to("started").await;
    assert!(before.iter().any(|e| e == "tool") && !before.iter().any(|e| e == "done"), "{before:?}");
    let (done, _) = f.to("done").await;
    assert_eq!((done["text"].as_str(), f.notes().as_str()), (Some("Changed as you allowed."), "changed\n"));
    assert!(done["context"]["used"].as_u64().unwrap() > 0 && done["title"] == "Change it", "{done}");
    assert_eq!(f.client.next().await.0, "result");
    assert!(f.beside("chat_approve", json!({ "chat": chat, "id": ask["ask"]["id"], "allow": true })).await.unwrap_err()["code"] == "gone");
}

/// A line with a path or account details is blanked for the app, which answers the approval all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_with_a_blanked_line_is_still_answered_in_the_app() {
    let mut f = Front::new().await;
    let private = json!({ "path": "notes.txt", "old_string": "first line", "new_string": "data in C:\\Users\\someone\\set" });
    f.sim.push(calls_then(&f.title, &[("edit_file", private)], "Changed."));
    f.send("Change it", "ask").await;
    let chat = f.to("queued").await.0["chat"].as_str().unwrap().to_owned();
    let ask = f.to("approval").await.0["ask"].clone();
    assert_eq!((&ask["here"], &ask["hidden"]), (&json!(false), &json!(true)), "{ask}");
    assert!(!ask["args"]["new_string"].as_str().unwrap().contains("someone"), "{ask}");
    f.beside("chat_approve", json!({ "chat": chat, "id": ask["id"], "allow": true })).await.unwrap();
    let (done, _) = f.to("done").await;
    assert_eq!(done["text"], "Changed.");
    assert!(f.notes().contains("someone"), "the file has the whole line");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_is_approved_in_the_app_unless_the_user_prefers_it_here() {
    let mut f = Front::new().await;
    f.sim.push(calls_then(&f.title, &[("exec_command", json!({ "cmd": "echo hello" }))], "It ran."));
    f.send("Run it", "ask").await;
    let chat = f.to("queued").await.0["chat"].as_str().unwrap().to_owned();
    let ask = f.to("approval").await.0["ask"].clone();
    assert_eq!(ask["here"], false);
    assert_eq!(f.beside("chat_approve", json!({"chat":chat,"task":"other","id":ask["id"],"allow":true})).await.unwrap_err()["code"], "gone");
    assert!(f.beside("chat_mode", json!({"chat":chat,"task":"other","mode":"auto"})).await.is_err());
    f.beside("chat_approve", json!({ "chat": chat, "id": ask["id"], "allow": true })).await.unwrap();
    f.to("approval").await; // It is gone.
    let (step, _) = f.to("tool").await;
    assert!(step["ok"] == true && step["args"]["cmd"] == "echo hello", "{step}");
    f.to("result").await;

    let _here = crate::api::test_settings(|s| s.local_bridge_ask_here = true);
    f.sim.push(calls_then(&f.title, &[("exec_command", json!({ "cmd": "echo again" }))], "It ran again."));
    let mut message = f.message("Once more", "auto");
    message["chat"] = json!(chat);
    f.client.send("chat_send", message).await;
    let ask = f.to("approval").await.0["ask"].clone();
    assert_eq!(ask["here"], true);
    let stronger = json!({"chat":chat,"mode":"full_access"});
    assert_eq!(f.beside("chat_mode", stronger).await.unwrap_err()["code"], "mode_disallowed");
    let yes = json!({ "chat": chat, "id": ask["id"], "allow": true });
    assert_eq!(f.beside("chat_approve", yes).await.unwrap_err()["code"], "ask_here", "the other app may answer by itself");
    assert_eq!(open_asks(&chat).len(), 1);
    approve_from(&f.scene.app, None, ask["id"].as_u64().unwrap(), true, None, false).unwrap();
    let (gone, _) = f.to("approval").await;
    assert_eq!((&gone["ask"], &gone["id"]), (&Value::Null, &ask["id"]), "the other app takes its question back");
    f.to("result").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_folder_is_asked_about_in_the_app() {
    let mut f = Front::new().await;
    let folder = f.scene.root.parent().unwrap().join("fresh");
    std::fs::create_dir(&folder).unwrap();
    let mut message = f.message("Hello", "ask");
    message["project"] = json!(crate::browse::display_path(&folder.canonicalize().unwrap()));
    f.client.send("chat_send", message.clone()).await;
    let (ask, _) = f.to("folder").await;
    assert_eq!(ask["path"], message["project"]);
    f.beside("folder_answer", json!({ "id": ask["id"], "allow": false })).await.unwrap();
    assert_eq!(f.client.next().await.1["code"], "folder");
    assert!(store::projects().iter().all(|p| p.path != message["project"].as_str().unwrap()));

    f.sim.push(answer(CONV, "Hi."));
    f.client.send("chat_send", message).await;
    let (ask, _) = f.to("folder").await;
    f.beside("folder_answer", json!({ "id": ask["id"], "allow": true })).await.unwrap();
    assert_eq!(f.to("done").await.0["text"], "Hi.");
    assert!(f.beside("folder_answer", json!({ "id": ask["id"], "allow": true })).await.is_err(), "answered already");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_queue_does_not_send_the_user_here() {
    let mut f = Front::new().await;
    let waits = |f: &Front, text: &str, background| {
        interaction::enqueue_with_title(&f.scene.app, f.scene.turn(None, text, Permission::Ask), vec![], &mut RUN.lock().unwrap(), (None, None), background).unwrap();
        interaction::pause("The turn was stopped.");
        assert!(interaction::check_queue_not_paused(None).is_err());
    };
    // Left by a program that is gone.
    waits(&f, "Nobody waits for this", Some(interaction::BackgroundOrigin::Bridge));
    f.sim.push(answer(CONV, "Hi."));
    f.send("Hello", "ask").await;
    assert_eq!(f.to("done").await.0["text"], "Hi.");
    f.to("result").await;
    assert_eq!(f.sim.sends().len(), 1, "the message nobody waits for went out");

    // Messages the user holds back here are theirs.
    waits(&f, "My own", None);
    f.send("Hello again", "ask").await;
    let failed = loop { let (kind, data) = f.client.next().await; if kind == "failed" { break data; } assert_eq!(kind, "beat", "{data}"); };
    assert!(failed["message"].as_str().unwrap().contains("Press Continue"), "{failed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_waits_for_the_sign_in_and_goes_on_by_itself() {
    use crate::startup::{self, Progress, Reason, Step};
    let mut f = Front::new().await;
    let app = f.scene.app.clone();
    app.manage(startup::Startup::new(store::now()));
    startup::set(&app, Step::Signin, Reason::SignInRequired.progress());
    f.sim.push(answer(CONV, "Hi."));
    f.send("Hello", "ask").await;
    let waits = f.to("beat").await.0["waits"].clone();
    assert!(waits["user"] == true && waits["connect"].as_str().unwrap().contains("Google sign-in"), "{waits}");
    assert!(f.sim.sends().is_empty());
    startup::set(&app, Step::Signin, Progress::Done);
    assert_eq!(f.to("done").await.0["text"], "Hi.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_for_the_user_is_shown_and_settled_in_the_app() {
    let mut f = Front::new().await;
    let mut d = Downlink::new();
    f.sim.push(Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("One step is yours.")]), Ev::Gate("card"),
        d.chunk(&[frame().model(sim::MODEL).text("One step is yours.").token("t1").done()])]));
    f.send("Set it up", "auto").await;
    let started = f.to("started").await.0;
    let (chat, reply) = (started["chat"].as_str().unwrap().to_owned(), started["reply"].as_str().unwrap().to_owned());
    until("Gemini wrote", || f.sim.waiting_at("card")).await;
    let request = json!({ "id": "r1", "reply": reply, "config": { "mode": sim::MODEL, "permission": "auto" }, "kind": "step", "step": { "command": "gh auth login", "workdir": ".", "expected_files": [] }, "folder": null });
    store::update_chat_atomic(&chat, |c| { interaction::ask_for_test(&mut c.input, request); Ok(()) }).unwrap();
    interaction::emit_input(&f.scene.app, &chat, &store::chat(&chat).unwrap().input);
    assert_eq!(f.to("step").await.0["step"]["command"], "gh auth login");
    f.sim.push(answer(CONV, "Thanks."));
    f.sim.open("card");
    f.beside("chat_step", json!({ "chat": chat, "request": "r1", "done": true })).await.unwrap();
    assert_eq!(f.to("closed").await.0["request"], "r1");
    assert_eq!(f.to("result").await.0["text"], "Thanks.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_over_two_replies_is_one_request() {
    let mut f = Front::new().await;
    let plan = |second: &str| json!({ "plan": [{ "step": "One", "status": "completed" }, { "step": "Two", "status": second }] });
    f.sim.push(calls_then(&f.title, &[("read_file", json!({ "path": "notes.txt" })), ("update_plan", plan("in_progress"))], "One is done."));
    f.sim.push(calls_then(&f.title, &[("update_plan", plan("completed"))], "Two is done."));
    f.send("Do both", "auto").await;
    let (first, _) = f.to("started").await;
    let (next, seen) = f.to("started").await;
    assert!(first["wake"] == false && next["wake"] == true && !seen.iter().any(|e| e == "done"), "{seen:?}");
    assert_eq!(f.to("result").await.0["text"], "Two is done.");
}

/// Stop in another app is meant for its one chat. What it sent for its other chats goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_from_another_app_leaves_its_other_chats_alone() {
    let mut f = Front::new().await;
    f.sim.push(gated(CONV, REPLY, "never", "Late."));
    f.send("Take long", "auto").await;
    let started = f.to("started").await.0;
    until("Gemini works on it", || f.sim.waiting_at("never")).await;
    let mut other = TestClient::new(&f.scene.app).await;
    other.send("chat_send", f.message("Another chat", "auto")).await;
    assert_eq!(other.next().await.0, "queued");
    f.sim.push(answer("5c0ffee1", "Done here."));
    f.beside("chat_stop", json!({ "chat": started["chat"], "turn": started["turn"] })).await.unwrap();
    assert_eq!(f.to("failed").await.0["code"], "stopped");
    loop { match other.next().await { (e, r) if e == "result" => { assert_eq!(r["text"], "Done here."); break; } (e, r) => assert_ne!(e, "failed", "{r}") } }
}

/// A command Gemini left running, and the app's request that waits for it.
async fn training(f: &mut Front, background: bool) -> String {
    let mut run = json!({ "cmd": super::wakes::until_told("go", "trained", 0) });
    if background { run["background"] = json!(true); }
    f.sim.push(calls_then(&f.title, &[("exec_command", run)], "It trains."));
    f.send("Train it", "auto").await;
    let chat = f.to("queued").await.0["chat"].as_str().unwrap().to_owned();
    // Allowed in the app, as its user would.
    let ask = f.to("approval").await.0;
    f.beside("chat_approve", json!({ "chat": chat, "id": ask["ask"]["id"], "allow": true })).await.unwrap();
    until("the command runs", || crate::shell::running_for(&chat)).await;
    chat
}

/// The app's request ends, as after its Stop.
async fn ended(f: &mut Front) { loop { let (event, _) = f.client.next().await; if event == "result" || event == "failed" { break; } } }

fn kept(chat: &str) -> bool { crate::shell::list(chat).first().is_some_and(|c| c["ended_at"].is_null() && c["background"] == true) }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_results_say_why_before_done() {
    let mut f = Front::new().await;
    let chat = training(&mut f, true).await;
    until("the reply ended", idle).await;
    wake::count_for_test(&chat, 3);
    std::fs::write(f.scene.root.join("go"), "").unwrap();
    let (done, events) = f.to("done").await;
    assert!(done["text"].as_str().unwrap().contains("without progress"), "{done} {events:?}");
    crate::shell::drop_for_test(&chat);
}

/// T3 Code sends what the user writes during a reply as Stop and then that message. Stop alone ends it all afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_from_the_app_leaves_the_command_until_no_message_follows() {
    let mut f = Front::new().await;
    let chat = training(&mut f, true).await;
    let waits = loop { let (data, _) = f.to("beat").await; if !data["waits"].is_null() { break data["waits"].clone(); } };
    assert!(waits["commands"][0].as_str().unwrap().contains("trained"), "{waits}");
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(kept(&chat), "{:?}", crate::shell::list(&chat));
    // No message came: Progravity ends it, also with the app's program gone.
    until("Stop ended it", || !crate::shell::running_for(&chat)).await;
    assert_eq!(crate::shell::list(&chat)[0]["stop_reason"], "user");
    crate::shell::drop_for_test(&chat);
}

/// A Stop after a steer ends the first message's command too: the waiting row named it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_after_a_steer_ends_what_the_first_message_started() {
    let mut f = Front::new().await;
    let chat = training(&mut f, true).await;
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    f.sim.push(answer(CONV, "It still trains."));
    let mut more = f.message("Working?", "auto");
    more["chat"] = json!(chat);
    f.client.send("chat_send", more).await;
    assert_eq!(f.to("text").await.0["text"], "It still trains.");
    assert!(kept(&chat));
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    until("Stop ended it", || !crate::shell::running_for(&chat)).await;
    assert_eq!(crate::shell::list(&chat)[0]["stop_reason"], "user");
    crate::shell::drop_for_test(&chat);
}

/// The app's program closed: no Stop was pressed, and the command goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_app_keeps_the_command() {
    let mut f = Front::new().await;
    let chat = training(&mut f, true).await;
    drop(f.client);
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert!(kept(&chat), "{:?}", crate::shell::list(&chat));
    std::fs::write(f.scene.root.join("go"), "").unwrap();
    until("it ended by itself", || !crate::shell::running_for(&chat)).await;
    assert_eq!(crate::shell::list(&chat)[0]["exit_code"], 0);
    crate::shell::drop_for_test(&chat);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn words_after_the_apps_stop_leave_the_command_to_gemini() {
    let mut f = Front::new().await;
    let chat = training(&mut f, true).await;
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    f.sim.push(answer(CONV, "It still trains."));
    let mut more = f.message("Working?", "auto");
    more["chat"] = json!(chat);
    f.client.send("chat_send", more).await;
    let (text, _) = f.to("text").await;
    assert_eq!(text["text"], "It still trains.");
    tokio::time::sleep(Duration::from_millis(2_500)).await; // past the time a Stop alone has
    assert!(kept(&chat));
    // The same request goes on with its end.
    f.sim.push(answer(CONV, "Trained."));
    std::fs::write(f.scene.root.join("go"), "").unwrap();
    assert_eq!(f.to("result").await.0["text"], "Trained.");
    let prompt = f.sim.sends().last().unwrap().prompt.clone();
    assert!(prompt.contains("trained") && !prompt.contains("stopped this command"), "{prompt}");
}

/// A command the reply waits for when the app stops it goes on as if started in the background.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_under_way_outlives_the_apps_stop() {
    let mut f = Front::new().await;
    let chat = training(&mut f, false).await;
    assert!(running_turn(&chat).is_some(), "the reply waits for it");
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(kept(&chat), "{:?}", crate::shell::list(&chat));
    std::fs::write(f.scene.root.join("go"), "").unwrap();
    until("it ended by itself", || !crate::shell::running_for(&chat)).await;
    assert!(crate::shell::list(&chat)[0]["exit_code"] == 0, "{:?}", crate::shell::list(&chat));
    crate::shell::drop_for_test(&chat);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_waits_in_line_says_for_what_and_stops_at_once() {
    let mut f = Front::new().await;
    f.sim.push(calls_then(&f.title, &[("edit_file", edit())], "Changed."));
    f.send("Change it", "ask").await;
    let ask = f.to("approval").await.0;
    let mut second = TestClient::new(&f.scene.app).await;
    second.send("chat_send", f.message("And this", "ask")).await;
    let (kind, queued) = second.next().await;
    assert_eq!(kind, "queued");
    assert_eq!(second.next().await, ("beat".into(), json!({ "waits": { "chat": "Change it" } })));
    let mut stop = json!({ "chat": queued["chat"], "queued": queued["queued"] });
    assert_eq!(f.beside("chat_stop", stop.clone()).await.unwrap_err()["code"], "gone");
    stop["task"] = queued["queued"].clone();
    let mode = json!({"chat":queued["chat"],"task":queued["queued"],"mode":"plan"});
    f.beside("chat_mode", mode).await.unwrap();
    assert_eq!(serde_json::to_value(store::chat(queued["chat"].as_str().unwrap()).unwrap().input).unwrap()["queue"][0]["config"]["permission"], "plan");
    f.beside("chat_stop", stop).await.unwrap();
    let error = loop { let (kind, data) = second.next().await; if kind != "beat" { assert_eq!(kind, "failed", "{data}"); break data; } };
    assert_eq!(error["message"], "The queued turn was removed before it started.");
    assert!(store::chat(queued["chat"].as_str().unwrap()).unwrap().messages.is_empty());
    let mut lost = TestClient::new(&f.scene.app).await;
    lost.send("chat_send", f.message("Disconnect", "ask")).await;
    let waiting = lost.next().await.1;
    drop(lost);
    until("a disconnected task left the queue", || !store::chat(waiting["chat"].as_str().unwrap()).unwrap().input.has_queue()).await;
    f.beside("chat_approve", json!({ "chat": ask["chat"], "id": ask["ask"]["id"], "allow": true })).await.unwrap();
    f.to("result").await;
}

const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_and_a_chat_id_come_from_the_other_app() {
    crate::attach::init_for_test();
    let mut f = Front::new().await;
    let png = PIXEL;
    let first = f.client.call("file_add", json!({ "name": "image-1.png", "data": &png[..40], "last": false })).await.unwrap();
    assert!(f.beside("file_add", json!({"name":"a.png","file":first["file"],"data":"YQ==","last":true})).await.is_err());
    let file = f.client.call("file_add", json!({ "name": "image-1.png", "file": first["file"], "data": &png[40..], "last": true })).await.unwrap();
    f.sim.push(answer(CONV, "One pixel."));
    let mut message = f.message("What is this?", "plan");
    (message["files"], message["new_chat"]) = (json!([file["attachment"]]), json!("abcdefghij23"));
    assert!(f.beside("chat_send", message.clone()).await.is_err());
    f.client.send("chat_send", message.clone()).await;
    assert_eq!(f.to("result").await.0["chat"], "abcdefghij23");
    assert!(f.beside("chat_get", json!({"chat":"abcdefghij23","cwd":f.scene.root.parent().unwrap()})).await.is_err());
    assert!(f.beside("chat_get", json!({"chat":"abcdefghij23","cwd":f.scene.root})).await.is_ok());
    assert_eq!(f.sim.sends()[0].attachments.len(), 1);
    f.client.send("chat_send", message.clone()).await;
    assert_eq!(f.client.next().await.0, "failed", "the file went out already");
    message["files"] = json!([]);
    for id in ["abcdefghij23", "../../../../x", "short"] {
        message["new_chat"] = json!(id);
        f.client.send("chat_send", message.clone()).await;
        assert_eq!(f.client.next().await.0, "failed", "{id}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_usage_limit_says_when_it_ends_and_the_task_goes_on_there() {
    let mut f = Front::new().await;
    f.sim.pause_wall_time();
    let reset = store::now() + 300_000;
    f.sim.set_usage(sim::usage(100, Some(reset)));
    f.sim.push(answer(CONV, "You've reached your usage limit. Limit resets at 5 PM."));
    f.send("Say hello", "auto").await;
    // The request stays open with a row that says what it waits for, and the reply after the reset comes in it.
    // The first beat can precede the usage read that supplies the reset time.
    let waits = loop { let (data, _) = f.to("beat").await; if !data["waits"]["until"].is_null() { break data["waits"].clone(); } };
    assert_eq!((&waits["limit"], &waits["until"]), (&json!(true), &json!(reset)), "{waits}");
    f.sim.push(answer(CONV, "Hello."));
    f.sim.set_usage(sim::usage(3, None));
    tokio::time::advance(Duration::from_secs(240)).await;
    assert!(store::now() < reset && f.sim.sends().len() == 1, "not before the reset");
    tokio::time::advance(Duration::from_secs(125)).await;
    assert_eq!(f.to("result").await.0["text"], "Hello.");
    interaction::clear_hold(&f.scene.app);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_is_answered_in_the_other_app() {
    let mut f = Front::new().await;
    let questions = r#"[{"header":"Colour","question":"Which colour?","options":[{"label":"Red"},{"label":"Blue"}]}]"#;
    // The card names the reply it belongs to, which exists only once the message went out.
    let mut d = Downlink::new();
    f.sim.push(Reply::Stream(vec![d.chunk(&[frame().model(sim::MODEL).text("Let me ask.")]), Ev::Gate("card"),
        d.chunk(&[frame().model(sim::MODEL).text("Let me ask.").token("t1").done()])]));
    f.send("Ask me a colour", "auto").await;
    let started = f.to("started").await.0;
    let (chat, reply) = (started["chat"].as_str().unwrap().to_owned(), started["reply"].as_str().unwrap().to_owned());
    until("Gemini wrote", || f.sim.waiting_at("card")).await;
    let request = json!({ "id": "r1", "reply": reply, "config": { "mode": sim::MODEL, "permission": "auto" }, "kind": "question", "questions": serde_json::from_str::<Value>(questions).unwrap() });
    store::update_chat_atomic(&chat, |c| { interaction::ask_for_test(&mut c.input, request); Ok(()) }).unwrap();
    interaction::emit_input(&f.scene.app, &chat, &store::chat(&chat).unwrap().input);
    let asked = f.to("question").await.0;
    assert_eq!((&asked["request"], &asked["questions"][0]["options"][1]["label"]), (&json!("r1"), &json!("Blue")));
    f.sim.push(answer(CONV, "Blue it is."));
    f.sim.open("card");
    f.beside("chat_answer", json!({ "chat": chat, "request": "r1", "answers": [{ "options": [1], "other": null }] })).await.unwrap();
    assert_eq!(f.to("closed").await.0["request"], "r1");
    assert_eq!(f.to("result").await.0["text"], "Blue it is.");
    assert!(f.sim.sends().last().unwrap().prompt.contains("Blue"));
}

/// What the user writes in the app while a reply runs reaches it with the next step's result, as Steer in Progravity's
/// window does: the same reply goes on, and no new request goes to Gemini.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn words_written_in_the_app_reach_the_running_reply() {
    let mut f = Front::new().await;
    let mut d = Downlink::new();
    f.sim.push(Reply::Stream(vec![
        d.chunk(&[frame().model(sim::MODEL).text("Reading.")]),
        Ev::Gate("steer"),
        d.chunk(&[frame().text("Reading.").tool(0, &f.title, 1)]),
        Ev::Call { entry: 0, tool: "read_file".into(), args: json!({ "path": "notes.txt" }) },
        d.chunk(&[frame().text("Reading.").tool(0, &f.title, 4)]),
        d.chunk(&[frame().text("Reading. It has one line.").token("t1").done()]),
    ]));
    f.send("Read notes.txt", "auto").await;
    let chat = f.to("started").await.0["chat"].as_str().unwrap().to_owned();
    until("the reply reached the gate", || f.sim.waiting_at("steer")).await;
    let steered = f.beside("chat_steer", json!({ "chat": chat, "text": "Also count the lines" })).await.unwrap();
    assert!(steered["id"].is_string(), "{steered}");
    f.sim.open("steer");
    assert!(f.to("result").await.0["text"].as_str().unwrap().contains("one line"));
    assert_eq!(f.sim.sends().len(), 1, "the same reply went on");
    let result = f.sim.calls()[0].1.to_string();
    assert!(result.contains("userSteering") && result.contains("Also count the lines"), "{result}");
    assert!(f.beside("chat_steer", json!({ "chat": chat, "text": "Late" })).await.is_err(), "the task is over");
}

/// Words that find no step left go out as the next message when the reply ends, in the same request of the app.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn words_written_after_the_last_step_go_on_in_the_same_request() {
    let mut f = Front::new().await;
    f.sim.push(gated(CONV, REPLY, "steer", "Done."));
    f.send("Say done", "auto").await;
    let chat = f.to("started").await.0["chat"].as_str().unwrap().to_owned();
    until("the reply reached the gate", || f.sim.waiting_at("steer")).await;
    f.beside("chat_steer", json!({ "chat": chat, "text": "Then say more" })).await.unwrap();
    f.sim.push(answer(CONV, "More."));
    f.sim.open("steer");
    let (next, seen) = f.to("started").await;
    assert!(next["wake"] == true && !seen.iter().any(|e| e == "done"), "{seen:?}");
    assert_eq!(f.to("result").await.0["text"], "More.");
    assert!(f.sim.sends()[1].prompt.contains("Then say more"), "{}", f.sim.sends()[1].prompt);
    assert!(crate::connected::has(&chat), "the chat is still the app's");
}

/// A chat whose first message started a subagent that waits at the gate `one`, and a second one that comes after it.
async fn delegated(f: &mut Front) -> (String, tokio::task::JoinHandle<()>, crate::server::TestRelay) {
    let state = f.scene.app.state::<crate::server::Shared>().inner().clone();
    let relay = crate::server::test_relay(&state, 1);
    agents::test_clear();
    f.sim.push(calls_then(&f.title, &[("start_agent", json!({ "brief": "Check notes" }))], "It works."));
    f.sim.push(gated("5c0ffee9", REPLY2, "one", "Checked."));
    let runs = tokio::spawn(agents::run(f.scene.app.clone()));
    f.send("Delegate it", "auto").await;
    let chat = f.to("queued").await.0["chat"].as_str().unwrap().to_owned();
    until("the subagent works", || f.sim.waiting_at("one")).await;
    until("the reply ended", || store::chat(&chat).unwrap().messages[1].done.is_some()).await;
    agents::test_after(&agents::test_id(&chat, "agent-1"), "agent-2", "Then count");
    (chat, runs, relay)
}

fn statuses(chat: &str) -> [Value; 2] { let all = agents::listed(chat); [all[0]["status"].clone(), all[1]["status"].clone()] }

/// Only Stop itself ends the subagents: the other app has no list of them with a Stop of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_from_the_app_ends_the_subagents_unless_a_message_follows() {
    let mut f = Front::new().await;
    let (chat, runs, _relay) = delegated(&mut f).await;
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    f.sim.push(answer(CONV, "It still works."));
    let mut more = f.message("How far?", "auto");
    more["chat"] = json!(chat);
    f.client.send("chat_send", more).await;
    assert_eq!(f.to("text").await.0["text"], "It still works.", "beside the subagents");
    tokio::time::sleep(APP_STOP_GRACE + Duration::from_millis(300)).await;
    assert_eq!(statuses(&chat), ["running", "queued"], "a steer leaves them");
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    until("both are stopped", || idle() && statuses(&chat) == ["cancelled", "cancelled"]).await;
    runs.abort();
    agents::test_clear();
    crate::binding::forget_owed();
}

/// Words that Gemini had not read when the user pressed Stop went out as a message, and the subagents went on (live
/// 2026-12-31).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_right_after_a_steer_ends_everything_and_hands_the_words_back() {
    let mut f = Front::new().await;
    let (chat, runs, _relay) = delegated(&mut f).await;
    f.sim.push(gated(CONV, "5e1f0003", "two", "Never seen."));
    f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    ended(&mut f).await;
    let mut more = f.message("How far?", "auto");
    more["chat"] = json!(chat);
    f.client.send("chat_send", more).await;
    f.to("started").await;
    until("it works", || f.sim.waiting_at("two")).await;
    let sends = f.sim.sends().len();
    f.beside("chat_steer", json!({ "chat": chat, "text": "Also count" })).await.unwrap();
    let stopped = f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.unwrap();
    assert_eq!(stopped["unread"], json!(["Also count"]));
    ended(&mut f).await;
    until("all is stopped", || idle() && statuses(&chat) == ["cancelled", "cancelled"]).await;
    assert_eq!((f.sim.sends().len(), queued(&chat)), (sends, (vec![], vec![])));
    runs.abort();
    agents::test_clear();
    crate::binding::forget_owed();
}

/// Only the user lets an interrupted one go on, and they are asked where they write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_subagent_is_asked_about_before_the_next_message() {
    let mut f = Front::new().await;
    let (chat, runs, _relay) = delegated(&mut f).await;
    runs.abort();
    let first = agents::test_id(&chat, "agent-1");
    agents::test_interrupt(&first);
    ended(&mut f).await;
    until("it stopped", || idle() && !agents::test_job(&first).unwrap().error.unwrap_or_default().starts_with("The app closed")).await;
    let mut more = f.message("Go on", "auto");
    more["chat"] = json!(chat);
    for (allow, after) in [(false, "interrupted"), (true, "queued")] {
        if allow { agents::test_ask_again(&first); }
        f.sim.push(answer(CONV, "Fine."));
        f.client.send("chat_send", more.clone()).await;
        let ask = f.to("unfinished").await.0;
        assert!(ask["body"].as_str().unwrap().contains("**Check notes** was interrupted"), "{ask}");
        f.beside("folder_answer", json!({ "id": ask["id"], "allow": allow })).await.unwrap();
        f.to("text").await;
        assert_eq!(statuses(&chat)[0], after);
        f.beside("chat_stop", json!({ "chat": chat, "turn": null })).await.ok();
        ended(&mut f).await;
    }
    until("Stop ended them", || idle() && statuses(&chat)[0] == "cancelled").await;
    agents::test_clear();
    crate::binding::forget_owed();
}
