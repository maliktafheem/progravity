//! The user's own commands (`!`) while Gemini works in the chat, with the simulator and real commands.
use super::*;

const LAST: &str = "5e1f0003";

fn edit(old: &str, new: &str) -> Value { json!({ "path": "plan.txt", "old_string": old, "new_string": new }) }

/// A command that writes `text` over plan.txt and says so.
fn write(text: &str) -> String {
    if cfg!(windows) { format!("[IO.File]::WriteAllText(\"$PWD/plan.txt\", '{text}'); Write-Output formatted") } else { format!("printf '%s' '{text}' > plan.txt; echo formatted") }
}

async fn run(scene: &Scene, chat: &str, command: &str) -> Result<store::BangEntry, String> {
    super::super::bang(crate::accounts::DEFAULT, Some(chat), &scene.project, command).await.map(|(_, entry)| entry)
}

fn roles(chat: &store::Chat) -> Vec<&str> { chat.messages.iter().map(|m| m.role.as_str()).collect() }

/// It runs at once, and the reply stays the chat's last message. A file it changes is safe: Gemini's edit goes onto it,
/// a whole write from what Gemini read before is refused, and Undo asks before it takes both back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_runs_beside_the_reply_and_what_it_changes_is_kept() {
    let scene = Scene::new().await;
    let file = scene.root.join("plan.txt");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    let (title, mut d) = (entry_title(&scene, 0), Downlink::new());
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)])];
    events.extend(tool_call(&mut d, &frame(), 0, &title, "read_file", json!({ "path": "plan.txt" })));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "edit_file", edit("one", "ONE")));
    events.push(Ev::Gate("own"));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "write_file", json!({ "path": "plan.txt", "content": "all new\n" })));
    events.extend(tool_call(&mut d, &frame(), 0, &title, "edit_file", edit("two", "TWO")));
    events.push(d.chunk(&[frame().text("Done.").token("t9").done()]));
    let sim = Sim::install(vec![Reply::Stream(events), gated(CONV, LAST, "end", "I see.")]);

    let started = scene.start(None, "Change the plan", Permission::FullAccess);
    let (id, reply) = (started.chat.clone(), started.msg.clone());
    let turn = scene.spawn(started);
    until("the first edit is made", || sim.waiting_at("own")).await;
    let entry = run(&scene, &id, &write("ONE\ntwo\nthree\n")).await.unwrap();
    assert!(entry.later && entry.exit_code == Some(0) && entry.output.contains("formatted"), "{}", entry.output);
    let chat = store::chat(&id).unwrap();
    assert_eq!((roles(&chat), chat.pending_bangs.len()), (vec!["user", "gemini"], 1), "the reply is still the last message");
    // What needs an idle chat waits for such a command too.
    let hold = hold_for_bang(&scene.project, Some(&id)).unwrap();
    sim.open("own");
    turn.await.unwrap();
    assert!(while_idle(|chat, _| chat == id, "busy", || ()).is_err());
    drop(hold);
    assert!(while_idle(|chat, _| chat == id, "busy", || ()).is_ok());

    let calls = sim.calls();
    assert!(refusal(&calls[2].1).contains("read"), "{}", calls[2].1);
    assert_eq!(calls[3].1["result"]["isError"], false, "{}", calls[3].1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "ONE\nTWO\nthree\n");
    let undo = |replace| crate::tools::checkpoints::undo_edits(id.clone(), reply.clone(), replace);
    assert_eq!(undo(None).await.unwrap()[0].status, "conflict");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "ONE\nTWO\nthree\n", "the user's line is not lost without a word");

    // The next message takes the output along, and it gets its place before that message.
    sim.open("end");
    let chat = scene.send(Some(&id), "And now?", Permission::FullAccess).await;
    assert_eq!((roles(&chat), chat.pending_bangs.len()), (vec!["user", "gemini", "bang", "user", "gemini"], 0));
    assert_eq!(chat.messages[2].blocks["id"], entry.id);
    let prompt = &sim.sends()[1].prompt;
    assert!(prompt.contains("[Local shell commands run by the user before this message]") && prompt.contains("formatted"), "{prompt}");
    assert_eq!(undo(Some(vec!["plan.txt".into()])).await.unwrap()[0].status, "restored");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");
}

/// A message into the running reply is the user's next one: the output goes with it, once, without what was left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_into_the_reply_brings_the_output_along_once() {
    let scene = Scene::new().await;
    let (title, mut d) = (entry_title(&scene, 0), Downlink::new());
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL)]), Ev::Gate("own")];
    for _ in 0..2 { events.extend(tool_call(&mut d, &frame(), 0, &title, "read_file", json!({ "path": "notes.txt" }))); }
    events.push(d.chunk(&[frame().text("Done.").token("t9").done()]));
    let sim = Sim::install(vec![Reply::Stream(events), gated(CONV, LAST, "end", "I see.")]);
    let started = scene.start(None, "Read the notes", Permission::FullAccess);
    let (id, turn_id) = (started.chat.clone(), started.turn);
    let turn = scene.spawn(started);
    until("the reply waits", || sim.waiting_at("own")).await;
    let kept = run(&scene, &id, "echo not-for-gemini").await.unwrap();
    store::toggle_bang(&id, &kept.id, false).unwrap();
    run(&scene, &id, "echo for-gemini").await.unwrap();
    interaction::steer_message(turn_id, "Look at this").unwrap();
    sim.open("own");
    turn.await.unwrap();

    let calls = sim.calls();
    let first = calls[0].1.to_string();
    assert!(first.contains("Look at this") && first.contains("> echo for-gemini") && !first.contains("not-for-gemini"), "{first}");
    assert!(!calls[1].1.to_string().contains("for-gemini"));
    let bangs = store::chat(&id).unwrap().pending_bangs;
    assert_eq!(bangs.iter().map(|b| (b.included, b.told)).collect::<Vec<_>>(), [(false, false), (false, true)]);
    sim.open("end");
    let chat = scene.send(Some(&id), "Go on", Permission::FullAccess).await;
    assert_eq!(roles(&chat), ["user", "gemini", "bang", "bang", "user", "gemini"]);
    assert!(!sim.sends()[1].prompt.contains("for-gemini"), "it has read it already");
}
