//! Whole journeys on the simulator: one chat through a long task, with what interrupts it, and nothing lost at the end.
use super::*;
use crate::store::Message;

fn read(scene: &Scene, name: &str) -> String { std::fs::read_to_string(scene.root.join(name)).unwrap_or_default() }

/// A reply that makes these calls in turn, waits at `gate` if there is one, and ends with `text`.
pub(super) fn works(scene: &Scene, calls: &[(&str, Value)], gate: Option<&'static str>, text: &str) -> Reply {
    let title = entry_title(scene, 0);
    let mut d = Downlink::new();
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    for (tool, args) in calls { events.extend(tool_call(&mut d, &frame(), 0, &title, tool, args.clone())); }
    if let Some(gate) = gate { events.extend([d.chunk(&[frame().text("So far so good.")]), Ev::Gate(gate)]); }
    events.push(d.chunk(&[frame().text(text).token("t1").done()]));
    Reply::Stream(events)
}

/// Answer the approval that is up, once it is.
async fn decide(what: &str, allow: bool, reason: Option<&str>) {
    until(what, || !asks().is_empty()).await;
    approve(asks()[0], allow, reason);
}

fn texts(chat: &store::Chat) -> Vec<&str> { chat.messages.iter().filter(|m| m.role == "user").map(|m| m.text.as_str()).collect() }
fn steps(m: &Message) -> Vec<(&str, bool)> { m.tools.iter().map(|t| (t["name"].as_str().unwrap(), t["ok"] == true)).collect() }

/// The app ends as in a crash, at this moment: what is on the disk is all that the next start has.
pub(super) fn crash(scene: &Scene, turn: u64, to: &str) -> std::path::PathBuf {
    let saved = store::copy_for_test(&scene._dir.path().join("chats.json"), &scene._dir.path().join(to));
    chat_stop(Some(turn));
    saved
}

/// A long task: edits and a command with approvals, a denied one, the usage limit with messages waiting behind it,
/// Stop, a crash in the middle of a reply, and going on after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_task_survives_the_limit_stop_and_a_crash() {
    let scene = Scene::new().await;
    interaction::TEST_RESET_MARGIN.store(300, Ordering::Relaxed);
    let runner = QueueRunner::start(&scene);
    let edit = |old: &str, new: &str| ("edit_file", json!({ "path": "notes.txt", "old_string": old, "new_string": new }));
    let sim = Sim::install(vec![
        works(&scene, &[("read_file", json!({ "path": "notes.txt" })), edit("first line", "the plan"), ("write_file", json!({ "path": "extra.txt", "content": "x" })),
            ("exec_command", json!({ "cmd": "echo checked" }))], None, "The plan is in notes.txt."),
        // The limit comes after an edit, with two messages waiting.
        works(&scene, &[edit("the plan", "the parser")], Some("limit"), LIMIT_TEXT),
        answer(CONV, "The parser is done."),
        works(&scene, &[edit("the parser", "the parser and its tests")], Some("stop"), "Never seen."),
        works(&scene, &[("write_file", json!({ "path": "docs.md", "content": "# Parser\n" }))], Some("crash"), "Never seen either."),
    ]);

    // Each change asks, and a no is no failure of the reply.
    let started = scene.start(None, "Write the plan down", Permission::Ask);
    let id = started.chat.clone();
    let turn = scene.spawn(started);
    decide("the edit asks", true, None).await;
    decide("the new file asks", false, Some("Only notes.txt, please.")).await;
    decide("the command asks", true, None).await;
    turn.await.unwrap();
    let chat = store::chat(&id).unwrap();
    assert_eq!((read(&scene, "notes.txt").as_str(), scene.root.join("extra.txt").exists()), ("the plan\n", false));
    assert_eq!(steps(&chat.messages[1]), [("read_file", true), ("edit_file", true), ("write_file", false), ("exec_command", true)]);
    let first = chat.messages[1].id.clone();

    // The limit: the waiting messages go after the reset, in their order.
    let reset = store::now() + 4_000; // later than a slow computer needs to read it
    sim.set_usage(sim::usage(100, Some(reset)));
    let started = scene.start(Some(&id), "Now the parser", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("it works", || sim.waiting_at("limit")).await;
    interaction::queue_message(turn_id, "Is the parser done?").unwrap();
    interaction::queue_message(turn_id, "Then its tests").unwrap();
    sim.open("limit");
    turn.await.unwrap();
    assert!(interaction::holding() && queued(&id).0.len() == 2 && paused(&id).is_none());
    reset_known().await;
    sim.set_usage(sim::usage(5, None));
    until("both went, and the second works", || sim.waiting_at("stop")).await;
    assert_eq!(read(&scene, "notes.txt"), "the parser and its tests\n");

    // Stop: what was done stays, and what was written so far is kept.
    chat_stop(running_turn(&id));
    until("it stopped", idle).await;
    let chat = store::chat(&id).unwrap();
    assert_eq!(texts(&chat), ["Write the plan down", "Now the parser", "Is the parser done?", "Then its tests"]);
    assert!(chat.messages[7].error.as_deref() == Some(STOPPED) && steps(&chat.messages[7]) == [("edit_file", true)], "{:?}", chat.messages[7].error);

    // A crash in the middle of the next reply, with a message waiting.
    let started = scene.start(Some(&id), "Write docs.md", Permission::Auto);
    let turn_id = started.turn;
    let turn = scene.spawn(started);
    until("it works on the docs", || sim.waiting_at("crash")).await;
    interaction::queue_message(turn_id, "And the changelog").unwrap();
    let saved = crash(&scene, turn_id, "crashed");
    turn.await.unwrap();
    interaction::clear_hold(&scene.app);
    let sent = sim.sends().len();
    store::load(saved.clone()).unwrap();
    interaction::wake_queue();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((sim.sends().len(), listed_interrupted(), queued(&id).0), (sent, vec![id.clone()], vec!["And the changelog".to_owned()]), "nothing goes by itself");
    let chat = store::chat(&id).unwrap();
    assert_eq!((texts(&chat).len(), steps(&chat.messages[9])), (5, vec![("write_file", true)]), "the step of the reply that was cut off is there");

    // Resume goes first, then what waited, and Gemini hears what was cut off.
    sim.push(answer(CONV, "docs.md is written."));
    sim.push(answer(CONV, "The changelog too."));
    let chat = scene.send(Some(&id), "Continue where you stopped.", Permission::Auto).await;
    let prompt = sim.sends()[sent].prompt.clone();
    assert!(prompt.contains("Write docs.md") && prompt.contains("write_file docs.md"), "{prompt}");
    assert_eq!((reply_text(&chat).as_str(), listed_interrupted()), ("docs.md is written.", vec![]));
    assert!(paused(&id).is_some(), "the message that waited is the user's to let go");
    store::resume_queue(None).unwrap();
    interaction::wake_queue();
    until("it went", || sim.sends().len() == sent + 2 && idle()).await;
    drop(runner);

    // All of it is in the chat, once, in its order, also after another start.
    let whole = |chat: store::Chat| serde_json::to_value(chat.messages).unwrap();
    let chat = store::chat(&id).unwrap();
    assert_eq!(texts(&chat), ["Write the plan down", "Now the parser", "Is the parser done?", "Then its tests", "Write docs.md", "Continue where you stopped.", "And the changelog"]);
    assert_eq!((chat.messages.len(), reply_text(&chat).as_str(), queued(&id)), (14, "The changelog too.", (vec![], vec![])));
    let before = whole(chat);
    store::close();
    store::load(saved).unwrap();
    assert_eq!(whole(store::chat(&id).unwrap()), before, "the next start shows the same chat");
    assert!(!store::has_uncertain_delivery(&id) && listed_interrupted().is_empty());
    assert_eq!(search::places("changelog"), [(id.clone(), 13)]);
    // The first reply's edit was changed since: Undo says so and takes nothing away.
    let files = crate::tools::checkpoints::undo_edits(id.clone(), first, None).await.unwrap();
    assert_eq!((files[0].status, read(&scene, "notes.txt").as_str()), ("conflict", "the parser and its tests\n"));
    crate::binding::forget_owed();
}

/// The chat remembers which edits Undo took back: the receipt reads it, a second Undo leaves those files
/// alone, going back passes them by, and Put back makes them count again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undone_edit_stays_undone_until_it_is_put_back() {
    use crate::tools::checkpoints::{go_back_for_test, removed, undo_edits};
    let scene = Scene::new().await;
    let edit = |old: &str, new: &str| json!({ "path": "notes.txt", "old_string": old, "new_string": new });
    let _sim = Sim::install(vec![
        works(&scene, &[("edit_file", edit("first line", "one")), ("write_file", json!({ "path": "new/made.txt", "content": "made" }))], None, "First."),
        works(&scene, &[("write_file", json!({ "path": "new/made.txt", "content": "made again" }))], None, "Second."),
        works(&scene, &[("edit_file", edit("first line", "three"))], None, "Third."),
    ]);
    let chat = scene.send(None, "Begin", Permission::FullAccess).await;
    let chat = scene.send(Some(&chat.id), "Go on", Permission::FullAccess).await;
    let (id, first, second) = (chat.id.clone(), chat.messages[1].id.clone(), chat.messages[3].id.clone());
    let marks = || store::chat(&id).unwrap().messages.iter().filter(|m| m.role == "gemini")
        .map(|m| m.undone.iter().map(|(path, by)| format!("{path} {}", if *by == first { 1 } else { 2 })).collect::<Vec<_>>()).collect::<Vec<_>>();
    let statuses = |files: &[crate::tools::checkpoints::UndoFile]| files.iter().map(|f| f.status).collect::<Vec<_>>();
    let (notes, made) = (scene.root.join("notes.txt"), scene.root.join("new/made.txt"));

    // The first reply's new file was changed since by the second: only its other edit goes.
    assert_eq!(statuses(&undo_edits(id.clone(), first.clone(), None).await.unwrap()), ["restored", "conflict"]);
    assert_eq!(marks(), [vec!["notes.txt 1"], vec!["notes.txt 1"]]);
    // A forced Undo takes the second reply's change to that file with it.
    let these = |path: &str| Some(vec![std::path::PathBuf::from(path)]);
    assert!(undo_edits(id.clone(), first.clone(), these("other.txt")).await.unwrap().is_empty(), "only a file that was named");
    let files = undo_edits(id.clone(), first.clone(), these("new/made.txt")).await.unwrap();
    assert_eq!(statuses(&files), ["removed"], "the file undone before is left alone");
    let all = vec!["new/made.txt 1", "notes.txt 1"];
    // It is in the chat's file, so a restart knows it too.
    store::load(scene._dir.path().join("chats.json")).unwrap();
    assert_eq!(marks(), [all.clone(), all.clone()]);
    assert!(!made.exists() && undo_edits(id.clone(), second, None).await.unwrap().is_empty());
    // A later edit of the same file is its own: Undo of the first reply cannot touch it any more.
    scene.send(Some(&id), "Again", Permission::FullAccess).await;
    assert!(undo_edits(id.clone(), first.clone(), these("notes.txt")).await.unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "three\n");
    assert_eq!(marks(), [all.clone(), all, vec![]]);
    // Put back: the file is there as both replies left it, so their changes count again.
    removed::put_back(id.clone(), files[0].kept.clone().unwrap()).await.unwrap();
    assert_eq!(std::fs::read_to_string(&made).unwrap(), "made again");
    assert_eq!(marks(), [vec!["notes.txt 1"], vec!["notes.txt 1"], vec![]]);
    // Going back to before all of it: the undone edit does not count as a change from outside.
    go_back_for_test(&id, &first);
    assert_eq!((std::fs::read_to_string(&notes).unwrap().as_str(), made.exists()), ("first line\n", false));
}

/// Work in the background, a mode made stricter on the way, going back in the chat, and the bin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_work_a_stricter_mode_going_back_and_the_bin() {
    let scene = Scene::new().await;
    *USAGE.lock().unwrap() = Value::Null;
    let settings = crate::api::test_settings(|s| s.wake_chats = true);
    let runner = QueueRunner::start(&scene);
    let build = |name: &str| ("exec_command", json!({ "cmd": wakes::until_told(name, "1 test failed", 1), "background": true }));
    let edit = |old: &str, new: &str| ("edit_file", json!({ "path": "notes.txt", "old_string": old, "new_string": new }));
    let tell = |name: &str| std::fs::write(scene.root.join(name), "").unwrap();
    let sim = Sim::install(vec![answer(CONV, "Ready."), works(&scene, &[edit("first line", "one"), build("a")], None, "The build runs.")]);
    let id = scene.send(None, "Hello", Permission::FullAccess).await.id;
    scene.send(Some(&id), "Fix the build", Permission::FullAccess).await;

    // The build fails, and Gemini goes on by itself: it edits and builds again.
    sim.push(works(&scene, &[edit("one", "two"), build("b")], None, "I build again."));
    tell("a");
    until("it went on", || store::chat(&id).unwrap().messages.len() == 6 && idle()).await;
    assert_eq!(read(&scene, "notes.txt"), "two\n");

    // The user makes the chat careful. The next result still comes, and Gemini cannot change anything.
    choose_permission(&id, Permission::Plan).unwrap();
    sim.push(works(&scene, &[edit("two", "three"), build("c")], None, "I may only plan now."));
    tell("b");
    until("it went on in Plan", || store::chat(&id).unwrap().messages.len() == 8 && idle()).await;
    let chat = store::chat(&id).unwrap();
    assert_eq!((read(&scene, "notes.txt").as_str(), steps(&chat.messages[7])), ("two\n", vec![("edit_file", false), ("exec_command", false)]));

    // One more build in the background, then the user goes back to before all of it, with the files.
    sim.push(works(&scene, &[build("d")], None, "It runs."));
    scene.send(Some(&id), "Build once more", Permission::FullAccess).await;
    assert!(crate::shell::running_for(&id));
    let reply = store::chat(&id).unwrap().messages[3].id.clone();
    assert_eq!(tools::checkpoints::go_back_for_test(&id, &reply), None);
    assert_eq!((read(&scene, "notes.txt").as_str(), texts(&store::chat(&id).unwrap())), ("first line\n", vec!["Hello"]));
    until("the last build ended with it", || !crate::shell::running_for(&id)).await;
    tell("d");
    let sent = sim.sends().len();
    interaction::wake_queue();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(sim.sends().len(), sent, "nothing of it comes back by itself");

    // Deleted by mistake and brought back, the chat goes on: in a new conversation, which hears what was said.
    store::bin_chat(&id).unwrap();
    assert!(!store::chat_exists(&id));
    bin::restore(std::slice::from_ref(&id)).unwrap();
    sim.push(answer("5c0ffee7", "Hello again."));
    let chat = scene.send(Some(&id), "Are you there?", Permission::Auto).await;
    let last = sim.sends().last().unwrap().clone();
    assert!(last.conversation.is_none() && last.prompt.contains("Hello") && !last.prompt.contains("Build once more") && !last.prompt.contains(" ended [command-"), "{}", last.prompt);
    assert_eq!((texts(&chat), reply_text(&chat).as_str()), (vec!["Hello", "Are you there?"], "Hello again."));
    drop(runner);
    drop(settings);
    crate::shell::forget_owned(&id);
}

/// The app can end at any moment. Whatever is on the disk then, the next start has every message that was there
/// before, says nothing of damage, and finds no chat twice or in the bin and the list at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_at_any_moment_loses_nothing_that_was_there() {
    let scene = Scene::new().await;
    let data = scene._dir.path().to_path_buf();
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let taken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // What each moment left on the disk, and how many messages of each chat had been finished before it.
    let finished = std::sync::Arc::new(Mutex::new((Vec::<(String, usize)>::new(), None::<String>)));
    let watcher = {
        let (data, done, finished, taken) = (data.clone(), done.clone(), finished.clone(), taken.clone());
        std::thread::spawn(move || {
            let mut moments = vec![];
            // The files on both sides of the bin. A copy during which one of them came or went is no moment that was.
            let names = |root: &std::path::Path| ["history/chats", "bin"].map(|dir| {
                let mut names: Vec<_> = std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
                names.sort();
                names
            });
            while !done.load(Ordering::Relaxed) {
                let (known, before) = (finished.lock().unwrap().clone(), names(&data));
                let to = data.join(format!("moment-{}", moments.len()));
                let path = store::copy_for_test(&data.join("chats.json"), &to);
                let rest = if known.1.is_none() { 15 } else { 0 };
                // A slow copy can span both a move and its undo. The source names then agree
                // while the copy missed the file in both directories.
                if names(&data) == before && names(&to) == before { moments.push((path, known)); } else { std::fs::remove_dir_all(&to).unwrap(); }
                taken.store(moments.len(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(rest));
            }
            moments
        })
    };
    let edit = |n: usize| works(&scene, &[("write_file", json!({ "path": format!("f{n}.txt"), "content": "x" })), ("read_file", json!({ "path": "notes.txt" }))], None, "Done.");
    let _sim = Sim::install((0..6).map(edit).collect());
    let mut ids: Vec<String> = vec![];
    for n in 0..6 {
        let chat = scene.send(if n < 3 { None } else { Some(ids[n - 3].as_str()) }, &format!("Task {n}"), Permission::FullAccess).await;
        let mut known = finished.lock().unwrap();
        match known.0.iter_mut().find(|(id, _)| *id == chat.id) { Some(known) => known.1 = chat.messages.len(), None => known.0.push((chat.id.clone(), chat.messages.len())) }
        if n < 3 { ids.push(chat.id); }
    }
    // One goes to the bin and comes back, again and again, and one goes there for good.
    finished.lock().unwrap().1 = Some(ids[0].clone());
    // Until enough moments were caught: on a busy machine a copy takes longer than a short pause, so the pauses grow.
    for n in 0.. {
        if n >= 12 && taken.load(Ordering::Relaxed) > 20 { break; }
        assert!(n < 200, "the watcher took {} moments", taken.load(Ordering::Relaxed));
        store::bin_chat(&ids[0]).unwrap();
        tokio::time::sleep(Duration::from_millis(5 + n)).await;
        bin::restore(std::slice::from_ref(&ids[0])).unwrap();
        tokio::time::sleep(Duration::from_millis(5 + n)).await;
    }
    finished.lock().unwrap().1 = Some(ids[1].clone());
    store::bin_chat(&ids[1]).unwrap();
    done.store(true, Ordering::Relaxed);
    let mut moments = watcher.join().unwrap();
    assert!(moments.len() > 20, "{} moments", moments.len());
    // Include the final bin state even when every 5 ms pause was shorter than a copy.
    let last = store::copy_for_test(&data.join("chats.json"), &data.join("last"));
    moments.push((last, finished.lock().unwrap().clone()));

    let mut in_bin = 0;
    for (i, (path, (known, moving))) in moments.into_iter().enumerate() {
        store::notices_for_test();
        store::load(path).unwrap();
        in_bin += known.iter().filter(|(id, _)| bin::holds(id)).count();
        for (id, messages) in known {
            // A chat on its way to the bin or back is on one side.
            let there = store::chat(&id);
            if moving.as_ref() == Some(&id) || there.is_none() {
                assert!(there.is_some() != bin::holds(&id), "moment {i}: in the list {}, in the bin {}", there.is_some(), bin::holds(&id));
            }
            if let Some(chat) = there { assert!(chat.messages.len() >= messages, "moment {i}: {} of {messages} messages", chat.messages.len()); }
        }
        let list: Vec<String> = store::chat_list().iter().map(|c| c["id"].as_str().unwrap().to_owned()).collect();
        assert_eq!(list.iter().collect::<std::collections::HashSet<_>>().len(), list.len());
        assert_eq!(store::notices_for_test(), Vec::<String>::new(), "moment {i}");
    }
    assert!(in_bin > 0, "no moment saw a chat in the bin");
}

/// Gemini finds another chat of the same project by its words and reads it, and nothing outside the project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_looks_in_the_other_chats_of_its_project() {
    let scene = Scene::new().await;
    let long = "x".repeat(900);
    let sim = Sim::install(vec![
        works(&scene, &[("read_file", json!({ "path": "notes.txt" }))], None, "The login loops because the cookie path is wrong."),
        answer(CONV, &format!("Fixed it with a session cookie. {long}")),
        answer(CONV, "Unrelated."),
    ]);
    let login = scene.send(None, "Why does the login loop?", Permission::Auto).await.id;
    scene.send(Some(&login), "Fix it", Permission::Auto).await;
    let other = store::add_project(crate::browse::display_path(&scene._dir.path().canonicalize().unwrap())).id;
    let elsewhere = start_turn(&scene.app, NewTurn { project: other, ..scene.turn(None, "The login secret of another project", Permission::Auto) }, Pick::User).unwrap();
    let foreign = elsewhere.chat.clone();
    drive(scene.app.clone(), elsewhere, None).await;

    // In a third chat Gemini searches, then reads what it found.
    sim.push(works(&scene, &[("recall", json!({ "scope": "project", "query": "Login cookie" }))], None, "Found it."));
    let chat = scene.send(None, "Do it like the login fix", Permission::Auto).await;
    let step = &chat.messages[1].tools[0];
    assert_eq!((step["ok"].as_bool(), step["summary"].as_str()), (Some(true), Some("1 chat")), "{step}");
    let until = || Instant::now() + Duration::from_secs(20);
    let call = |args: Value| recall::call(&chat.id, &scene.root, &args, until());
    let found = call(json!({ "scope": "project", "query": "login" })).unwrap();
    let chats: Vec<_> = found["chats"].as_array().unwrap().iter().map(|c| c["chat"].as_str().unwrap()).collect();
    assert_eq!(chats, [login.as_str()], "not itself and not another project: {found}");
    assert!(found["chats"][0]["excerpt"].as_str().unwrap().to_lowercase().contains("login"));
    // How it went: what was said, the newest answer longer, and no steps.
    let read = call(json!({ "chat": login })).unwrap();
    let said: Vec<_> = read["items"].as_array().unwrap().iter().map(|i| i["text"].as_str().unwrap()).collect();
    assert_eq!((said.len(), said[0], read["chat"]["title"].as_str()), (4, "Why does the login loop?", Some("Why does the login loop?")));
    assert!(said[3].trim_end().ends_with(&long) && read["summary"] == "Why does the login loop?", "{read}");
    // More of it, by a word or by its id.
    let more = call(json!({ "chat": login, "query": "cookie path" })).unwrap();
    let id = more["items"][0]["id"].as_str().unwrap();
    assert!(call(json!({ "chat": login, "id": id })).unwrap()["text"].as_str().unwrap().contains("cookie path"));
    assert!(call(json!({ "chat": foreign })).unwrap_err().contains("No such chat in this project"));
    store::update_chat_atomic(&login, |c| {
        c.title = "password=privateTitle".into();
        c.messages[2].text = format!("password={}privateTail", "x".repeat(60));
        c.updated += 1;
        Ok(())
    }).unwrap();
    assert!(!call(json!({ "chat": login })).unwrap().to_string().contains("privateTitle"));
    for word in ["privateTitle", "privateTail"] {
        assert_eq!(call(json!({ "scope": "project", "query": word })).unwrap()["chats"], json!([]));
    }
    // Its own chat as before, and nothing elsewhere once the user switched it off.
    assert!(!call(json!({ "query": "login", "scope": "chat" })).unwrap()["items"].as_array().unwrap().is_empty());
    let _off = crate::api::test_settings(|s| s.look_in_chats = false);
    assert!(call(json!({ "chat": login })).unwrap_err().contains("switched this off"));
    assert!(call(json!({ "query": "login" })).is_ok());
    crate::binding::forget_owed();
}

/// What the user changes between two messages goes along with the next one, once: files Gemini had read or
/// written, edits taken back, and the project's instructions. Its own edits and notes never do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_hears_once_what_changed_behind_its_back() {
    use crate::tools::checkpoints::undo_edits;
    use super::super::noticed::How;
    let scene = Scene::new().await;
    let put = |name: &str, text: &str| std::fs::write(scene.root.join(name), text).unwrap();
    put("AGENTS.md", "Use tabs.\n");
    put("a.txt", "a\n");
    put("b.txt", "b\n");
    put("c.txt", "c\n");
    let read = |name: &str| ("read_file", json!({ "path": name }));
    let edit = |old: &str, new: &str| ("edit_file", json!({ "path": "notes.txt", "old_string": old, "new_string": new }));
    let sim = Sim::install(vec![
        works(&scene, &[read("a.txt"), ("read_many_files", json!({ "include": ["b.*"] })), edit("first line", "one")], None, "First."),
        answer(CONV, "Second."),
    ]);
    let id = scene.send(None, "Begin", Permission::FullAccess).await.id;
    let prompt = |n: usize| sim.sends()[n].prompt.clone();
    assert!(prompt(0).contains("Use tabs."));
    let chat = scene.send(Some(&id), "Go on", Permission::FullAccess).await;
    assert!(!prompt(1).contains("(Progravity:") && chat.messages[3].noticed.is_empty(), "its own edit is no news: {}", prompt(1));

    // The user edits one file, deletes another, takes the edit back and changes the instructions. A file that
    // Gemini never read is none of its business.
    put("a.txt", "a, by hand\n");
    put("c.txt", "c, by hand\n");
    std::fs::remove_file(scene.root.join("b.txt")).unwrap();
    undo_edits(id.clone(), chat.messages[1].id.clone(), None).await.unwrap();
    put("AGENTS.md", "Use spaces.\n");
    // The message does not reach Gemini, so the next one says it.
    sim.push(Reply::Refuse(json!({ "ok": false, "stage": "uplink", "ofs0Status": 400 })));
    let chat = scene.send(Some(&id), "And now?", Permission::FullAccess).await;
    assert!(chat.messages.last().unwrap().error.is_some());
    let unsaid = chat.messages.last().unwrap().noticed.is_empty();
    sim.push(answer(CONV, "Third."));
    let chat = scene.send(Some(&id), "Again", Permission::FullAccess).await;
    let sent = prompt(sim.sends().len() - 1);
    assert!(sent.contains(r#"a command: ["a.txt"]"#) && sent.contains(r#"with Undo: ["notes.txt"]"#) && sent.contains(r#"No longer there: ["b.txt"]"#), "{sent}");
    assert!(sent.contains("Use spaces.") && !sent.contains("c.txt") && sent.ends_with("Again"), "{sent}");
    let told: Vec<_> = chat.messages.last().unwrap().noticed.iter().map(|n| (n.name.as_str(), n.how)).collect();
    assert_eq!(told, [("a.txt", How::Changed), ("b.txt", How::Gone), ("notes.txt", How::Undone), ("Project instructions (AGENTS.md)", How::Context)]);
    assert!(unsaid, "a message that did not arrive told nothing");

    // Once is enough, also after a restart.
    store::load(scene._dir.path().join("chats.json")).unwrap();
    sim.push(works(&scene, &[read("a.txt"), ("write_file", json!({ "path": "AGENTS.md", "content": "Use both.\n" })),
        ("remember", json!({ "scope": "project", "text": "runs with make" }))], None, "Fourth."));
    sim.push(answer(CONV, "Fifth."));
    let before = sim.sends().len();
    scene.send(Some(&id), "Go on", Permission::FullAccess).await;
    assert!(!prompt(before).contains("(Progravity:"), "{}", prompt(before));
    // Instructions and notes that Gemini wrote itself are not sent back to it. A note from elsewhere is.
    scene.send(Some(&id), "Go on", Permission::FullAccess).await;
    let last = prompt(sim.sends().len() - 1);
    assert!(!last.contains("(Progravity:"), "{last}");
    let home = crate::agent_files::Source::global().unwrap();
    crate::agent_files::memory::add_notes(&home, Some(&scene.project), "- from another chat").unwrap();
    sim.push(answer(CONV, "Sixth."));
    scene.send(Some(&id), "Go on", Permission::FullAccess).await;
    let last = prompt(sim.sends().len() - 1);
    assert!(last.contains("Added to Project memory:\n- from another chat") && !last.contains("runs with make"), "{last}");
}

/// The user picks how Gemini answers: a new chat starts with it, an open one hears of it with its next message, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_style_goes_along_when_it_changes() {
    let scene = Scene::new().await;
    let _settings = crate::api::test_settings(|s| s.answer_style = Some("short".into()));
    let sim = Sim::install((0..5).map(|n| answer(CONV, &format!("{n}."))).collect());
    let last = || sim.sends().last().unwrap().prompt.clone();
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    assert!(last().contains("Answer style:\nThe user wants short answers.") && store::chat(&id).unwrap().style.as_deref() == Some("short"), "{}", last());
    let choose = |style: Option<&str>| { store::organize_chat(&id, |c| { c.style = style.map(str::to_owned); Ok(()) }).unwrap() };
    assert_eq!(choose(Some("teaching"))["style"], "teaching");
    let chat = scene.send(Some(&id), "Teach me", Permission::Auto).await;
    assert!(last().contains("Answer style:\nThe user wants to learn by doing.") && !last().contains("short answers"), "{}", last());
    assert_eq!(chat.messages.last().unwrap().noticed.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Answer style"], "the thread says so");
    scene.send(Some(&id), "And more", Permission::Auto).await;
    assert!(!last().contains("Answer style"), "once: {}", last());
    choose(None);
    scene.send(Some(&id), "As before", Permission::Auto).await;
    assert!(last().contains("Answer style: no longer applies."), "{}", last());
    // A copy of the chat answers as the chat does.
    choose(Some("explaining"));
    let copy = fork_at(&store::chat(&id).unwrap(), "Before".into(), None).unwrap();
    assert_eq!(store::chat(&copy.id).unwrap().style.as_deref(), Some("explaining"));
}
