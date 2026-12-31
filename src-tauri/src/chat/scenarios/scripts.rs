//! A script of Gemini's that calls its tools (script.rs), with the simulator and the real interpreter.
use super::*;

fn script(code: &str) -> (&'static str, Value) { ("run_script", json!({ "code": code, "purpose": "Raises the limit" })) }

/// Three files, two of which say `max = 3`, and a folder with instructions of its own.
fn files(scene: &Scene) {
    std::fs::create_dir(scene.root.join("api")).unwrap();
    std::fs::write(scene.root.join("api/AGENTS.md"), "Keep the api small.\n").unwrap();
    for (path, text) in [("a.txt", "max = 3\n"), ("b.txt", "min = 1\n"), ("api/c.txt", "max = 3\n")] { std::fs::write(scene.root.join(path), text).unwrap(); }
}
fn read(scene: &Scene, path: &str) -> String { std::fs::read_to_string(scene.root.join(path)).unwrap() }
const RAISE: &str = "const done = [];\nfor (const { path } of (await grep_search({ pattern: 'max = 3', include_pattern: '*.txt' })).matches) {\n  await edit_file({ path, old_string: 'max = 3', new_string: 'max = 5' });\n  done.push(path);\n}\nconsole.log(done.length, 'files');\ndone.sort()";

/// Each call in it is a step of its own that Undo covers, and all of them are one round of Gemini's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_changes_what_a_search_found_in_one_round() {
    let scene = Scene::new().await;
    files(&scene);
    let calls = [script(RAISE), script("const x = ("), script("require('fs').readFileSync('a.txt')"), script("start_agent({ brief: 'x' })"),
        script("await Promise.all(['a.txt', 'none.txt', 'b.txt'].map(path => read_file({ path }).catch(e => ({ error: e.message }))))")];
    let sim = Sim::install(vec![calls_then(&entry_title(&scene, 0), &calls, "Raised.")]);
    let chat = scene.send(None, "Raise the limit", Permission::AcceptEdits).await;
    let calls = sim.calls();
    let told = &calls[0].1["result"]["structuredContent"];
    assert_eq!((&told["value"], &told["output"], &told["calls"]), (&json!(["a.txt", "api/c.txt"]), &json!("2 files\n"), &json!(3)), "{told}");
    assert!(told["instructions"].as_str().unwrap().contains("Keep the api small."), "Gemini gets the folder's instructions: {told}");
    assert_eq!((read(&scene, "a.txt"), read(&scene, "api/c.txt")), ("max = 5\n".into(), "max = 5\n".into()));

    let tools = &chat.messages[1].tools;
    let of: Vec<_> = tools.iter().map(|t| (t["name"].as_str().unwrap(), t["script"].is_string())).collect();
    assert_eq!(of[..4], [("grep_search", true), ("edit_file", true), ("edit_file", true), ("run_script", false)]);
    assert!(tools[1]["script"] == tools[3]["run"] && tools[1]["detail"].as_str().unwrap().contains("+max = 5"), "{}", tools[3]);
    assert_eq!(tools.iter().filter(|t| t["script"].is_null()).count(), 5);

    assert!(refusal(&calls[1].1).contains("SyntaxError"));
    for (call, name) in [(2, "require"), (3, "start_agent")] { assert!(refusal(&calls[call].1).contains(&format!("'{name}' is not defined")) || refusal(&calls[call].1).contains(&format!("{name} is not defined")), "{}", calls[call].1); }
    let several = &calls[4].1["result"]["structuredContent"];
    assert!(several["value"][0]["content"] == "max = 5\n" && several["value"][1]["error"].is_string() && several["value"][2]["content"] == "min = 1\n", "{several}");
    assert!(several["failed_calls"][0].as_str().unwrap().starts_with("read_file: "), "{several}");

    let undone = crate::tools::checkpoints::undo_edits(chat.id.clone(), chat.messages[1].id.clone(), None).await.unwrap();
    assert_eq!((undone.len(), read(&scene, "a.txt"), read(&scene, "api/c.txt")), (2, "max = 3\n".into(), "max = 3\n".into()));
}

/// The chat's mode decides at each call. A No reaches the script as an error and what was done before stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_change_in_a_script_is_asked_about() {
    let scene = Scene::new().await;
    files(&scene);
    let sim = Sim::install(vec![calls_then(&entry_title(&scene, 0), &[script(RAISE)], "One of two."), calls_then(&entry_title(&scene, 0), &[script(RAISE)], "I cannot.")]);
    let started = scene.start(None, "Raise the limit", Permission::Ask);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    let open = || RUN.lock().unwrap().iter().flatten().flat_map(|r| r.asks.iter().map(|a| (a.id, a.args["path"].clone()))).collect::<Vec<_>>();
    let mut paths = vec![];
    for allow in [true, false] {
        until("the script asks", || !open().is_empty()).await;
        let (ask, path) = open().remove(0);
        paths.push(path);
        approve(ask, allow, None);
        until("the card is gone", || open().iter().all(|a| a.0 != ask)).await;
    }
    turn.await.unwrap();
    let said = refusal(&sim.calls()[0].1);
    assert!(said.contains("script.js:3") && said.contains("denied") && said.contains("It had made 3 calls, 1 of them failed"), "{said}");
    let texts: Vec<_> = paths.iter().map(|p| read(&scene, p.as_str().unwrap())).collect();
    assert_eq!(texts, ["max = 5\n", "max = 3\n"]);

    std::fs::write(scene.root.join(paths[0].as_str().unwrap()), "max = 3\n").unwrap();
    let chat = scene.send(Some(&id), "Again, but only plan", Permission::Plan).await;
    assert!(refusal(&sim.calls()[1].1).contains("Plan mode blocked edit_file"), "{}", sim.calls()[1].1);
    assert_eq!((read(&scene, "a.txt"), chat.messages[3].tools.len()), ("max = 3\n".into(), 3), "the search, the refused edit and the script");
}

/// Gemini waits about a minute for a call. The script goes on, and another call hears the rest. It ends with the reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_script_is_waited_for_and_ends_with_its_reply() {
    let scene = Scene::new().await;
    files(&scene);
    let _short = crate::script::short_wait();
    let title = entry_title(&scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    let (_, args) = script("const { content } = await read_file({ path: 'a.txt' });\nawait edit_file({ path: 'a.txt', old_string: 'max = 3', new_string: 'max = 5' });\ncontent");
    events.extend(tool_call(&mut d, &frame(), 0, &title, "run_script", args));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "run_script", json!({ "code": "1" })));
    events.push(Ev::Gate("reply"));
    events.push(d.chunk(&[frame().text("Done.").token("t9").done()]));
    let sim = Sim::install(vec![Reply::Stream(events)]);
    let started = scene.start(None, "Raise the limit", Permission::Ask);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("both calls came back", || sim.waiting_at("reply")).await;
    let first = sim.calls()[0].1["result"]["structuredContent"].clone();
    assert!(first["running"] == true && first["calls"] == 2 && first["now"] == "edit_file", "{first}");
    assert!(refusal(&sim.calls()[1].1).contains("still runs in this reply"));
    assert!(crate::script::runs(turn_id));

    sim.open("reply");
    turn.await.unwrap();
    until("the script ended with its reply", || !crate::script::runs(turn_id)).await;
    assert_eq!(read(&scene, "a.txt"), "max = 3\n", "nobody said yes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_can_overfill_both_pipes_and_still_finish() {
    let scene = Scene::new().await;
    files(&scene);
    let calls = [script("await Promise.all(Array.from({length:500}, () => read_file({path:'a.txt'})))")];
    let sim = Sim::install(vec![calls_then(&entry_title(&scene, 0), &calls, "Done.")]);
    scene.send(None, "Read", Permission::AcceptEdits).await;
    assert!(refusal(&sim.calls()[0].1).contains("at most 200"));
}
