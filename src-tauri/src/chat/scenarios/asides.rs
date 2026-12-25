//! Side questions (chat/aside.rs), with the simulator.
use super::*;
use aside::{ask, State};

fn asides(chat: &str) -> Vec<aside::Aside> { aside::list(chat) }
fn side(scene: &Scene, chat: &str, question: &str) -> Result<aside::Aside, String> { ask(&scene.app, chat.into(), question.into(), Some(sim::MODEL.into()), None) }
async fn settled(chat: &str) -> aside::Aside {
    until("the side question is over", || asides(chat).last().is_some_and(|a| a.state != State::Asking) && !beside::running()).await;
    asides(chat).pop().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_question_is_answered_while_gemini_works_and_leaves_no_trace_in_the_chat() {
    let scene = Scene::new().await;
    std::fs::write(scene.root.join("limits.toml"), "max = 5\n").unwrap();
    let sim = Sim::install(vec![answer(CONV, "The limits stand in limits.toml."),
        journeys::works(&scene, &[("read_file", json!({ "path": "limits.toml" }))], Some("end"), "It is 5."),
        answer("51de", "**limits.toml**")]);
    let id = scene.send(None, "Where are the limits?", Permission::Auto).await.id;
    assert!(side(&scene, "gone", "What?").is_err() && side(&scene, &id, " ").is_err());

    let started = scene.start(Some(&id), "How high are they?", Permission::Auto);
    let work = scene.spawn(started);
    until("Gemini works", || sim.waiting_at("end")).await;
    let before = store::chat(&id).unwrap();
    let asked = side(&scene, &id, "Which file was it?").unwrap();
    assert_eq!(asked.state, State::Asking);
    assert!(side(&scene, &id, "And why?").unwrap_err().contains("still answers"), "one at a time");
    let got = settled(&id).await;
    assert_eq!((got.state, got.blocks[0]["t"].as_str(), got.error), (State::Answered, Some("p"), None));
    let sent = sim.sends().pop().unwrap();
    assert!(sent.temporary && sent.tool_mentions == 0 && sent.conversation.is_none(), "no tools, and nothing in Gemini's history");
    assert!(sent.prompt.contains("The limits stand in limits.toml.") && sent.prompt.contains("has not finished:\nUser message:\nHow high are they?")
        && sent.prompt.contains("read_file limits.toml") && sent.prompt.ends_with("The side question:\nWhich file was it?"), "{}", sent.prompt);
    assert!(!sent.prompt.contains("user-reviewed") && !sent.prompt.contains("handoff"));
    let now = store::chat(&id).unwrap();
    assert_eq!((now.messages.len(), now.url), (before.messages.len(), before.url));

    sim.open("end");
    work.await.unwrap();
    assert_eq!(crate::tokens::reply_text(&store::chat(&id).unwrap().messages[3].blocks).trim(), "It is 5.", "the reply went on");
    // The next one knows the ones before it; the chat knows none.
    sim.push(answer("51df", "Because of the plan."));
    side(&scene, &id, "Why there?").unwrap();
    settled(&id).await;
    let sent = sim.sends().pop().unwrap().prompt;
    assert!(sent.contains("Question: Which file was it?\nAnswer: **limits.toml**") && !sent.contains("has not finished"), "{sent}");
    sim.push(answer(CONV, "Done."));
    scene.send(Some(&id), "Thanks", Permission::Auto).await;
    assert!(!sim.sends().pop().unwrap().prompt.contains("Why there?"));
    recall::remove(&store::data_dir().unwrap(), &id);
    assert!(asides(&id).is_empty(), "a chat that is gone for good takes them along");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_question_can_be_stopped_and_says_what_went_wrong() {
    let scene = Scene::new().await;
    let sim = Sim::install(vec![answer(CONV, "Hello."), gated("51de", "r_1", "never", "Late."), answer("51df", GEMINI_ERROR), answer("51e0", "Now.")]);
    let id = scene.send(None, "Hi", Permission::Auto).await.id;
    let first = side(&scene, &id, "What did I say?").unwrap();
    until("its words show as they come", || asides(&id)[0].blocks.as_array().is_some_and(|b| !b.is_empty()) || sim.waiting_at("never")).await;
    aside::stop(&scene.app, &id, first.id);
    // Asked again at once: it waits until the first one is really over.
    side(&scene, &id, "What did I say, then?").unwrap();
    let second = settled(&id).await;
    assert_eq!((asides(&id)[0].state, second.state), (State::Stopped, State::Failed));
    assert!(second.error.unwrap().contains("Try again") && sim.open_streams() == 0);
    side(&scene, &id, "And now?").unwrap();
    assert_eq!(settled(&id).await.state, State::Answered);
    let sent = sim.sends().pop().unwrap().prompt;
    assert!(!sent.contains("side questions before"), "only what was answered goes along: {sent}");
}
