//! Engine turns and reads against the offline Gemini simulator (gemini/sim.rs), below the chat.
use super::super::sim::{self, Downlink, Ev, Frame, Reply, Sim};
use super::*;

/// What Google answers when it cannot serve a list: HTTP 200 with an error row.
fn error_row(rpc: &str) -> Value {
    json!({ "ok": true, "status": 200, "body": format!(")]}}'\n\n{}\n", json!([["wrb.fr", rpc, null, null, null, [13], "generic"]])) })
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_list_is_reported_and_never_kept() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let sim = Sim::install(vec![]);
    sim.answer_rpc("otAQ7b", error_row("otAQ7b"));
    let said = models_menu(&app, None).await.unwrap_err();
    assert!(said.starts_with("Gemini's models could not be read."), "{said}");
    // The next read asks again and gets the list.
    assert_eq!(models(&app).await.unwrap()[0].name, sim::MODEL);
    // A later unreadable read is an error too, and the list read before it stays in use.
    sim.answer_rpc("otAQ7b", json!({ "ok": true, "status": 200, "body": "" }));
    assert!(models_fresh(&app).await.is_err());
    assert_eq!(models(&app).await.unwrap()[0].name, sim::MODEL);

    sim.answer_rpc("cYRIkd", error_row("cYRIkd"));
    let title = crate::server::title(&app, 0);
    let said = resolve_connector(&app, &title).await.unwrap_err();
    assert!(said.starts_with("Gemini's list of connected apps could not be read."), "{said}");
    assert_eq!(resolve_connector(&app, &title).await.unwrap()[1], title);
}

fn ask() -> HollowTurnRequest {
    HollowTurnRequest { prompt: "Say hello".into(), ..Default::default() }
}

#[tokio::test(start_paused = true)]
async fn a_start_without_an_answer_is_closed_and_uncertain_only_if_the_prompt_went_out() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let sim = Sim::install(vec![Reply::NoAnswer { posted: true }, Reply::NoAnswer { posted: false }]);
    let res = run_turn_streaming_with_id(&app, "sent", ask(), None, |_| {}, || false).await.unwrap();
    assert!(res.uplink_sent && !res.ok);
    assert_eq!(res.status_error.as_deref(), Some(UNCERTAIN_SEND));
    let not_sent = run_turn_streaming_with_id(&app, "kept", ask(), None, |_| {}, || false).await;
    assert_eq!(not_sent.unwrap_err(), super::super::NO_ANSWER);
    assert_eq!(sim.closed(), ["sent", "kept"], "neither start is left open in the page");
}

#[tokio::test(start_paused = true)]
async fn a_reply_without_the_done_mark_keeps_its_text_and_says_it_is_cut() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let partial = || { let mut d = Downlink::new(); Reply::Stream(vec![d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("The first half")])]) };
    let mut whole = Downlink::new();
    let _sim = Sim::install(vec![partial(), partial(), Reply::Stream(vec![whole.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("All of it.").done()])])]);
    let cut = run_turn_streaming(&app, ask(), None, |_| {}, || false).await.unwrap();
    assert_eq!((cut.ok, cut.done, cut.text.as_str()), (false, false, "The first half"));
    assert_eq!(cut.status_error.as_deref(), Some(super::super::protocol::ENDED_EARLY_REASON));
    // A video's or a track's reply only starts the work.
    let media = run_turn_streaming(&app, HollowTurnRequest { media_tool: 1, ..ask() }, None, |_| {}, || false).await.unwrap();
    assert!(media.ok && media.status_error.is_none());
    let whole = run_turn_streaming(&app, ask(), None, |_| {}, || false).await.unwrap();
    assert!(whole.ok && whole.done && whole.status_error.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_list_refused_for_old_tokens_is_read_once_more_with_new_ones() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let sim = Sim::install(vec![]);
    sim.answer_rpc("otAQ7b", json!({ "ok": false, "status": 400 }));
    assert_eq!(models(&app).await.unwrap()[0].name, sim::MODEL);
    let steps = || sim.steps().into_iter().filter(|s| s != "ping").collect::<Vec<_>>();
    assert_eq!(steps(), ["batchexecute", "bootstrap", "batchexecute"]);
    // Refused again, or refused for another reason: no further try.
    sim.answer_rpc("otAQ7b", json!({ "ok": false, "status": 403 }));
    sim.answer_rpc("otAQ7b", json!({ "ok": false, "status": 403 }));
    assert!(models_fresh(&app).await.is_err());
    sim.answer_rpc("otAQ7b", json!({ "ok": false, "status": 503 }));
    assert!(models_fresh(&app).await.is_err());
    assert_eq!(steps().len(), 3 + 3 + 1);
}

#[tokio::test(start_paused = true)]
async fn an_app_missing_from_geminis_list_is_linked_again_but_never_on_an_unreadable_list() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let sim = Sim::install(vec![]);
    let title = crate::server::title(&app, 0);
    let state = app.state::<crate::server::Shared>();
    let repair = state.lock().unwrap().live[0].repair.subscribe();
    for unreadable in [error_row("cYRIkd"), json!({ "ok": false, "status": 503 }), json!({ "ok": true, "body": "[[\"wrb.fr\",\"cYRIkd\",\"[]\"]]" })] {
        sim.answer_rpc("cYRIkd", unreadable);
        assert!(resolve_connector(&app, &title).await.is_err());
        assert!(!*repair.borrow());
    }
    let others = json!([[[["custom_mcp__77", "Another app"], "Another app", ""]], []]).to_string();
    sim.answer_rpc("cYRIkd", json!({ "ok": true, "body": json!([["wrb.fr", "cYRIkd", others]]).to_string() }));
    let said = resolve_connector(&app, &title).await.unwrap_err();
    assert!(said.contains("linking it again"), "{said}");
    assert!(*repair.borrow());
    // The next read finds the app once it is linked again.
    assert_eq!(resolve_connector(&app, &title).await.unwrap()[1], title);
    state.lock().unwrap().live[0].repair.send_replace(false);
}

#[tokio::test(start_paused = true)]
async fn a_failed_reply_names_the_button_it_shows() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let half = |last: Ev| { let mut d = Downlink::new(); Reply::Stream(vec![d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("Half")]), last]) };
    let status = |code| Downlink::new().status_error(code, "INTERNAL_x");
    let _sim = Sim::install(vec![half(Ev::Fail("NetworkError".into())), Reply::Stream(vec![Ev::Fail("NetworkError".into())]), half(status(13)), Reply::Stream(vec![status(13)])]);
    for button in ["press Continue", "press Try again", "Press Continue", "Press Try again"] {
        let res = run_turn_streaming(&app, ask(), None, |_| {}, || false).await.unwrap();
        let said = res.status_error.unwrap();
        assert!(said.contains(button) && !said.contains("INTERNAL"), "{button}: {said}");
        assert_eq!(res.usage_limit, None);
    }
}

#[tokio::test(start_paused = true)]
async fn an_upload_goes_on_after_a_dropped_part_and_stops_at_a_refused_one() {
    let _scene = sim::SCENARIO.lock().await;
    let app = sim::app();
    let sim = Sim::install(vec![]);
    let file = vec![7u8; 2 * UPLOAD_PART_BYTES + 5];
    let send = || async { upload_from(&app, "clip.mp4", "video/mp4", file.len() as u64, &mut std::io::Cursor::new(&file), |_| {}, || false).await };
    let busy = |status: u16| Ok(json!({ "ok": false, "stage": "upload_part", "status": status, "retry": true }));
    sim.fail_parts([busy(408), Err(super::super::NO_ANSWER.into()), busy(503)]);
    let done = send().await.unwrap();
    assert_eq!((sim.uploads()[0].bytes.len(), sim.uploads()[0].file_ref.clone()), (file.len(), done.file_ref));
    assert_eq!(sim.steps().iter().filter(|s| *s == "upload_part").count(), 3 + 3);

    sim.fail_parts(std::iter::repeat_with(|| busy(503)).take(20));
    let said = send().await.unwrap_err();
    assert!(said.starts_with("The file could not be uploaded to Gemini."), "{said}");
    assert_eq!(sim.steps().iter().filter(|s| *s == "upload_part").count(), 6 + 1 + UPLOAD_RETRIES as usize);
    sim.fail_parts([Ok(json!({ "ok": false, "stage": "upload_part", "status": 413 }))]);
    assert!(send().await.is_err());
    assert_eq!(sim.steps().iter().filter(|s| *s == "upload_part").count(), 7 + 6);
    assert_eq!(sim.uploads().len(), 1);
}
