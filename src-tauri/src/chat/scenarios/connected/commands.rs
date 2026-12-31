//! The "/" and "$" menus of another app, and what it sees while Gemini works.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_menu_has_the_commands_and_each_does_its_part() {
    let mut f = Front::new().await;
    let skill = f.scene.root.join(".agents/skills/dance");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: dance\ndescription: How we dance\n---\nTwo steps.").unwrap();
    let cwd = json!(f.scene.root.canonicalize().unwrap());
    let list = f.beside("commands_list", json!({ "cwd": cwd })).await.unwrap();
    let names: Vec<_> = list.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    for name in ["usage", "compact", "btw", "goal", "style", "imagine", "deepresearch", "review", "$dance"] { assert!(names.contains(&name), "{name} in {names:?}"); }

    f.sim.push(answer(CONV, "Hi."));
    f.send("Hello", "auto").await;
    let chat = f.to("queued").await.0["chat"].clone();
    f.to("result").await;
    f.sim.set_usage(sim::usage(40, Some(store::now() + 3_600_000)));
    let run = async |text: &str| f.beside("command", json!({ "cwd": cwd, "chat": chat, "text": text })).await.unwrap();
    let usage = run("/usage").await["say"].as_str().unwrap().to_owned();
    assert!(usage.contains("**These 5 hours:** 40% used, resets ") && usage.contains("**This week:**") && usage.contains("**This chat:**"), "{usage}");
    assert_eq!(run("/nothing here").await, json!({}), "no command: the words go as they are");
    assert_eq!(run("/goal all tests pass").await["goal"], "all tests pass");
    let image = run("/imagine a cat").await;
    assert!(image["makes"] == "image" && image["asks"] == "Make this image?" && image["send"].as_str().unwrap().ends_with("\n\na cat"), "{image}");
    assert!(run("/review the parser").await["send"].as_str().unwrap().contains("the parser"));
    assert!(run("$dance slowly").await["send"].as_str().unwrap().contains("\"dance\"") && run("$unknown").await == json!({}));
    assert_eq!(run("/style short").await["style"], "short");
    assert!(run("/style loud").await["say"].as_str().unwrap().contains("short"));
    assert_eq!(run("/compact keep the names").await["compacted"], true);
    let saved = store::chat(chat.as_str().unwrap()).unwrap();
    assert_eq!((saved.style.as_deref(), saved.compact_notes.as_deref()), (Some("short"), Some("keep the names")));
    assert_eq!(f.sim.sends().len(), 1, "no command went to Gemini");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_from_the_app_goes_on_in_the_same_request() {
    let mut f = Front::new().await;
    f.sim.push(answer(CONV, "One is there.\n\nGOAL_CONTINUE: write two"));
    f.sim.push(answer(CONV, "Two is there.\n\nGOAL_CONTINUE: write three"));
    f.sim.push(gated(CONV, REPLY, "never", "Late."));
    let mut message = f.message("/goal Three files", "auto");
    message["goal"] = json!("Three files");
    f.client.send("chat_send", message).await;
    let chat = f.to("queued").await.0["chat"].as_str().unwrap().to_owned();
    assert_eq!(f.to("started").await.0["wake"], false);
    let (next, seen) = f.to("started").await;
    assert!(next["wake"] == true && !seen.iter().any(|e| e == "done"), "{seen:?}");
    assert!(f.sim.sends()[0].prompt.contains("Three files"), "{}", f.sim.sends()[0].prompt);
    assert_eq!(store::chat(&chat).unwrap().aim.unwrap().objective, "Three files");
    f.beside("chat_stop", json!({ "chat": chat })).await.unwrap();
    ended(&mut f).await;
}

/// Pictures and research cost much of the usage: only the user's own command starts one from another app.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_users_command_makes_something_from_an_app() {
    let mut f = Front::new().await;
    let draw = json!({ "prompt": "a cat" });
    f.sim.push(calls_then(&f.title, &[("generate_image", draw.clone())], "I cannot."));
    f.send("Draw a cat", "auto").await;
    let step = f.to("tool").await.0;
    assert!(step["ok"] == false && step["summary"].as_str().unwrap().contains("/imagine"), "{step}");
    f.to("result").await;
    f.sim.push(calls_then(&f.title, &[("generate_image", draw)], "Here."));
    let mut message = f.message("Generate an image", "auto");
    message["makes"] = json!("image");
    f.client.send("chat_send", message).await;
    let started = f.to("tool_started").await.0;
    assert_eq!(started["name"], "generate_image", "it was let through");
    f.to("tool").await;
    f.to("result").await;
}

/// What the app sees while Gemini works: its thoughts, each call from its start, and how full the conversation is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_app_sees_thoughts_and_steps_as_they_begin() {
    let mut f = Front::new().await;
    let mut d = Downlink::new();
    let one = "**Reading the notes**\n\n";
    let mut events = vec![d.chunk(&[frame().model(sim::MODEL).thoughts(one)])];
    events.extend(tool_call(&mut d, &frame().thoughts(one), 0, &f.title, "read_file", json!({ "path": "notes.txt" })));
    events.push(d.chunk(&[frame().text("Read.").token("t1").done()]));
    f.sim.push(Reply::Stream(events));
    f.send("Read it", "auto").await;
    let mut seen = vec![];
    let (mut call, mut thought) = (Value::Null, Value::Null);
    loop {
        let (event, data) = f.client.next().await;
        match event.as_str() {
            "tool_started" => { assert_eq!(data["args"]["path"], "notes.txt"); call = data["call"].clone(); }
            "tool" => assert_eq!(data["call"], call, "{data}"),
            "thought" => thought = data["text"].clone(),
            "context" => assert!(data["used"].as_u64().unwrap() > 0 && data["size"].as_u64().unwrap() > 0),
            _ => {}
        }
        seen.push(event.clone());
        if event == "result" { break; }
    }
    assert!(call.is_u64() && thought == "Reading the notes", "{thought} {seen:?}");
    let at = |event: &str| seen.iter().position(|e| e == event).unwrap_or(usize::MAX);
    assert!(at("thought") < at("tool_started") && at("tool_started") < at("tool") && at("context") < at("done"), "{seen:?}");
    assert!(store::chat_list().iter().all(|c| store::chat(c["id"].as_str().unwrap()).unwrap().messages.iter().all(|m| m.tools.iter().all(|t| t["call"].is_null()))), "the number is not saved");
}
