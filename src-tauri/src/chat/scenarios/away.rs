//! A question nobody answers in time gets the choice Gemini recommends, if the user allows that.
use super::*;

const DATABASE: &str = r#"[{"header":"Database","question":"Which one?","options":[{"label":"Postgres"},{"label":"SQLite (Recommended)"}]}]"#;

/// Gemini's reply: it asks `questions`, and once the card has an answer its call comes and it says `then`.
fn asks(scene: &Scene, sim: &Sim, started: &Started, questions: &str, then: &str) {
    let (title, key) = (entry_title(scene, 0), format!("{}-1", started.msg));
    let (mut d1, mut d2) = (Downlink::new(), Downlink::new());
    sim.push(Reply::Stream(vec![d1.chunk(&[frame().model(sim::MODEL).text("One thing first.")
        .card(card(&title, "ask user", &format!("* key: {key}\n* questions: {questions}"))).token("t1").done()])]));
    sim.push(Reply::Stream(vec![
        d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 1)]),
        Ev::Call { entry: 0, tool: "ask_user".into(), args: json!({ "key": key, "questions": questions }) },
        d2.chunk(&[Frame::of(CONV, REPLY2).tool(0, &title, 4)]),
        d2.chunk(&[Frame::of(CONV, REPLY2).text(then).token("t2").done()]),
    ]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_nobody_answers_takes_the_recommended_choice() {
    let scene = Scene::new().await;
    let _settings = crate::api::test_settings(|s| s.away_answers = true);
    let _runner = QueueRunner::start(&scene);
    let sim = Sim::install(vec![]);
    let started = scene.start(None, "Set up the database", Permission::Auto);
    let id = started.chat.clone();
    wake::user_wrote(&id, 77);
    asks(&scene, &sim, &started, DATABASE, "It uses SQLite.");
    let turn = scene.spawn(started);
    until("the question opened", || interaction::has_open_request(&id)).await;
    interaction::wake_queue(); // as the window does when a card opens
    turn.await.unwrap();
    let chat = store::chat(&id).unwrap();
    assert_eq!(reply_text(&chat), "One thing first.\nIt uses SQLite.", "what stood before the card stays, before its step");
    let work = chat.messages[1].segments.as_ref().unwrap()["work"].clone();
    assert_eq!((work[0]["blocks"][0]["c"][0]["s"].as_str(), &work[1]["tool"]), (Some("One thing first."), &json!(0)), "{work}");
    let told = sim.calls()[0].1.to_string();
    assert!(told.contains("SQLite (Recommended)") && told.contains("did not answer in time"), "{told}");
    assert_eq!(chat.messages[1].tools[0]["summary"], "you were away: SQLite (Recommended)");
    assert_eq!(wake::stopped(&id), 77, "the app's answer is no word of the user");
    until("nothing of it goes on", || !super::super::at_work(&id) && !wake::follows(&id, true)).await;
    assert_eq!(report::of_chat(&id), None, "a short task speaks for itself");
    store::update_chat(&id, |c| { c.messages[0].time = c.messages[0].time.map(|t| t - 40 * 60_000); Ok(()) }).unwrap();
    assert_eq!(report::of_chat(&id).unwrap().lines[1], "You were away, so the recommended choice counted: SQLite (Recommended).");
}

/// Nothing is chosen for the user without a recommended choice, when the setting is off, or after Stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_questions_wait_for_the_user() {
    for (on, questions, stop) in [(true, COLOUR, false), (false, DATABASE, false), (true, DATABASE, true)] {
        let scene = Scene::new().await;
        let _settings = crate::api::test_settings(|s| s.away_answers = on);
        let _runner = QueueRunner::start(&scene);
        let sim = Sim::install(vec![]);
        let started = scene.start(None, "Ask me", Permission::Auto);
        let (id, turn_id) = (started.chat.clone(), started.turn);
        asks(&scene, &sim, &started, questions, "Thanks.");
        let turn = scene.spawn(started);
        until("the question opened", || interaction::has_open_request(&id)).await;
        if stop { chat_stop(Some(turn_id)); }
        interaction::wake_queue();
        tokio::time::sleep(Duration::from_millis(700)).await;
        interaction::wake_queue();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(interaction::has_open_request(&id) && sim.sends().len() == 1, "{on} {stop}");
        if !stop { interaction::answer_open_question(&id, vec![vec![0]]).unwrap(); }
        turn.await.unwrap();
    }
}
