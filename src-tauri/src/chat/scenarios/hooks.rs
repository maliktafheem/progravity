//! The user's own hooks at every moment they can run, with the simulator.
use super::*;
use super::journeys::works;
use crate::hooks::ON_IN_TESTS;

/// Hooks run while it lives.
struct Hooks;

impl Hooks {
    /// The project's hooks.json, as the user approved it.
    fn approve(scene: &Scene, hooks: Value) -> Hooks {
        let file = crate::agent_files::owner_config_path(&scene.root, "hooks.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, hooks.to_string()).unwrap();
        let project = store::project(&scene.project).unwrap();
        let review = json!(crate::agent_files::project_config(&project, &scene.root.canonicalize().unwrap(), "hooks.json").unwrap().review());
        store::set_project_config_approval(&scene.project, "hooks.json", review["sha256"].as_str().map(str::to_owned)).unwrap();
        ON_IN_TESTS.store(true, Ordering::Relaxed);
        Hooks
    }
}

impl Drop for Hooks {
    fn drop(&mut self) { ON_IN_TESTS.store(false, Ordering::Relaxed); }
}

/// A command that says `why` and ends with 2 when what it reads has `word` in it.
fn no(word: &str, why: &str) -> Value {
    json!(if cfg!(windows) { format!("if ([Console]::In.ReadToEnd() -match '{word}') {{ [Console]::Error.WriteLine('{why}'); exit 2 }}") }
        else { format!("if grep -q '{word}'; then echo '{why}' >&2; exit 2; fi") })
}

/// One that ends with 2 while the project has no such file.
fn wants(file: &str) -> Value {
    json!(if cfg!(windows) { format!("if (-not (Test-Path '{file}')) {{ [Console]::Error.WriteLine('{file} is missing'); exit 2 }}") }
        else { format!("[ -e '{file}' ] || {{ echo '{file} is missing' >&2; exit 2; }}") })
}

/// One that keeps what it read, a line for each time.
fn keeps(file: &str) -> Value {
    json!(if cfg!(windows) { format!("[IO.File]::AppendAllText((Join-Path (Get-Location) '{file}'), [Console]::In.ReadToEnd())") } else { format!("cat >> '{file}'") })
}

fn kept(scene: &Scene, file: &str) -> Vec<Value> {
    std::fs::read_to_string(scene.root.join(file)).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// A hook adds what Gemini should know when a chat starts, and one keeps a message here that must not go out, also one
/// into a running reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_adds_to_a_message_or_keeps_it_here() {
    let scene = Scene::new().await;
    let _hooks = Hooks::approve(&scene, json!({
        "SessionStart": [{ "matcher": "startup", "command": "echo the-branch-is-main" }, { "matcher": "compact", "command": "echo never" }],
        "UserPromptSubmit": [{ "command": no("secret", "Take the secret out.") }, { "command": "echo it-is-friday" }],
    }));
    let sim = Sim::install(vec![answer(CONV, "Hello.")]);
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    let first = sim.sends()[0].prompt.clone();
    assert!(first.contains("[Added by the user's SessionStart hook]\nthe-branch-is-main") && first.contains("[Added by the user's UserPromptSubmit hook]\nit-is-friday"), "{first}");
    assert!(!first.contains("never\n") && first.trim_end().ends_with("Hi"), "{first}");

    let chat = scene.send(Some(&id), "The secret is 42", Permission::Auto).await;
    let kept = chat.messages.last().unwrap();
    assert_eq!(kept.error.as_deref(), Some("Your UserPromptSubmit hook did not let this message go out: Take the secret out."));
    assert_eq!((sim.sends().len(), kept.receipt.as_ref().unwrap().delivery), (1, receipt::Delivery::NotSent));

    // The next one goes, without what only a new chat gets and without the one that stayed here.
    sim.push(gated(CONV, REPLY, "steer", "Done."));
    let started = scene.start(Some(&id), "Go on", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("the reply reached the gate", || sim.waiting_at("steer")).await;
    let refused = interaction::steer_allowed(turn_id, Some("And the secret"), None).await.unwrap_err();
    assert!(refused.contains("did not let this message go out: Take the secret out."), "{refused}");
    assert_eq!(interaction::steer_allowed(turn_id, Some("And more"), None).await, Ok(()));
    sim.open("steer");
    turn.await.unwrap();
    let sent = sim.sends()[1].prompt.clone();
    assert!(sent.contains("it-is-friday") && !sent.contains("the-branch-is-main") && !sent.contains("42"), "{sent}");
}

/// A hook that cannot say yes is no yes: nothing goes out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_does_not_pass_a_broken_guard() {
    let scene = Scene::new().await;
    let _hooks = Hooks::approve(&scene, json!({ "UserPromptSubmit": [{ "command": "exit 1" }] }));
    let sim = Sim::install(vec![]);
    let chat = scene.send(None, "Hi", Permission::Auto).await;
    assert!(chat.messages[1].error.as_deref().unwrap().starts_with("Your UserPromptSubmit hook failed, so the message was not sent."), "{:?}", chat.messages[1].error);
    assert!(sim.sends().is_empty());
}

/// The Stop hook is not satisfied: Gemini goes on until it is, and only then the user is told. After three times it is theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_hook_sends_gemini_back_until_it_is_satisfied() {
    let scene = Scene::new().await;
    *USAGE.lock().unwrap() = Value::Null;
    let _settings = crate::api::test_settings(|s| s.wake_chats = true);
    let _hooks = Hooks::approve(&scene, json!({
        "Stop": [{ "command": keeps("stops.txt") }, { "command": wants("done.txt") }],
        "PostToolUseFailure": [{ "matcher": "read_file", "command": keeps("failures.txt") }],
    }));
    let _runner = QueueRunner::start(&scene);
    let write = |path: &str| ("write_file", json!({ "path": path, "content": "x" }));
    let sim = Sim::install(vec![works(&scene, &[write("one.txt"), ("read_file", json!({ "path": "no-such-file.txt" }))], None, "One."), works(&scene, &[write("done.txt")], None, "Two.")]);
    crate::notifications::SHOWN.lock().unwrap().clear();
    let id = scene.send(None, "Begin", Permission::Auto).await.id;
    until("the second reply passed", || store::chat(&id).unwrap().messages.len() == 4 && idle() && crate::hooks::stopping().is_empty()
        && !crate::notifications::SHOWN.lock().unwrap().is_empty()).await;
    let sent = sim.sends()[1].prompt.clone();
    assert!(sent.contains("The user's Stop hook looked at your last reply and is not satisfied.\n[Stop hook feedback]\ndone.txt is missing"), "{sent}");
    let chat = store::chat(&id).unwrap();
    assert_eq!(chat.messages[2].wake[0].text, "The Stop hook sent the last reply back.");
    let shown: Vec<_> = crate::notifications::SHOWN.lock().unwrap().iter().filter(|(c, _)| *c == id).map(|(_, text)| text.unwrap()).collect();
    assert_eq!(shown, ["Gemini finished."], "only the end is told");
    let stops = kept(&scene, "stops.txt");
    assert_eq!(stops.iter().map(|s| (s["status"].as_str().unwrap(), s["last_message"].as_str().unwrap(), s["sent_back"].as_u64().unwrap())).collect::<Vec<_>>(),
        [("finished", "One.", 0), ("finished", "Two.", 1)]);
    let failures = kept(&scene, "failures.txt");
    assert_eq!((failures.len(), failures[0]["tool"].as_str(), failures[0]["ok"].as_bool()), (1, Some("read_file"), Some(false)));
    assert!(!failures[0]["error"].as_str().unwrap().is_empty());

    // Never satisfied.
    std::fs::remove_file(scene.root.join("done.txt")).unwrap();
    for _ in 0..4 { sim.push(answer(CONV, "Again.")); }
    crate::notifications::SHOWN.lock().unwrap().clear();
    send_or_queue(&scene.app, scene.turn(Some(&id), "More", Permission::Auto), vec![], false).unwrap();
    until("the last one", || store::chat(&id).unwrap().messages.len() == 12 && idle() && crate::hooks::stopping().is_empty()
        && !crate::notifications::SHOWN.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sim.sends().len(), 6, "three more, then nothing goes out by itself");
}

/// A subagent's result goes to the user's hook before the chat gets it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_sends_a_subagents_result_back() {
    let mut hooks = None;
    let d = Delegated::new(Permission::Auto, |scene| {
        hooks = Some(Hooks::approve(scene, json!({
            "SubagentStart": [{ "matcher": "general", "command": "echo use-short-words" }, { "matcher": "code-reviewer", "command": "echo never" }],
            "SubagentStop": [{ "command": keeps("agents.txt") }, { "command": wants("done.txt") }],
            "SessionStart": [{ "matcher": "startup", "command": "echo for-chats-only" }],
        })));
        vec![gated("5c0ffee8", REPLY, "one", "One.")]
    }).await;
    let first = d.sim.sends()[1].prompt.clone();
    assert!(first.contains("[Added by the user's SubagentStart hook]\nuse-short-words") && !first.contains("for-chats-only") && !first.contains("\nnever"), "{first}");
    d.sim.push(gated("5c0ffee8", REPLY2, "two", "One, checked."));
    d.sim.open("one");
    until("it goes on", || d.sim.waiting_at("two")).await;
    let again = d.sim.sends()[2].prompt.clone();
    assert!(again.contains("The user set up a hook that looks at your result") && again.contains("done.txt is missing"), "{again}");
    std::fs::write(d.scene.root.join("done.txt"), "").unwrap();
    d.sim.push(answer(CONV, "The subagent is done."));
    d.sim.open("two");
    d.replied(4).await;
    let job = agents::test_job(&d.jobs[0]).unwrap();
    assert_eq!((job.status, job.result.as_deref()), (agents::Status::Done, Some("One, checked.")));
    let told = kept(&d.scene, "agents.txt");
    assert_eq!(told.iter().map(|t| (t["agent"].as_str().unwrap(), t["last_message"].as_str().unwrap(), t["sent_back"].as_u64().unwrap())).collect::<Vec<_>>(),
        [("general", "One.", 0), ("general", "One, checked.", 1)]);
    d.end().await;
    drop(hooks);
}

/// What the app would tell the user goes to their hook as well, with the same words.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_hears_what_the_app_tells_the_user() {
    let scene = Scene::new().await;
    let _hooks = Hooks::approve(&scene, json!({ "Notification": [{ "matcher": "finished|approval", "command": keeps("told.txt") }] }));
    let _sim = Sim::install(vec![answer(CONV, "Hello.")]);
    crate::notifications::set_main_focused(false);
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    until("the hook ran", || !kept(&scene, "told.txt").is_empty()).await;
    let told = &kept(&scene, "told.txt")[0];
    assert_eq!((told["kind"].as_str(), told["title"].as_str(), told["text"].as_str(), told["chat"].as_str()), (Some("finished"), Some("Hi"), Some("Gemini finished."), Some(id.as_str())));
}
