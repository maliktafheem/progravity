//! Optional background note from the old Gemini conversation, over the hollow engine.
use super::*;

const LIMIT: Duration = Duration::from_secs(90);
// A snapshot is a paid Gemini prompt on the chat's longest context. Once sent, a queued message
// waits for it a little: notes take 12-14 s (ADR 0018 probe), and a cut-off snapshot spends the
// usage, saves nothing and is never tried again for that conversation.
#[cfg(not(test))]
const QUEUED_GRACE: Duration = Duration::from_secs(20);
/// Tests only: the turn scenarios wait out the grace (chat/scenarios.rs).
#[cfg(test)]
const QUEUED_GRACE: Duration = Duration::from_millis(300);
const MAX_BYTES: usize = 12_000;
const PROMPT: &str = "Prepare a short state snapshot for continuing this chat. Do not use tools. Return one fenced plain-text block with <state_snapshot> on its first line and </state_snapshot> on its last. Include sections for Goal, Constraints, Key knowledge, Artifact trail (paths and why they matter), Decisions and rejected approaches, Open questions, and Task state (completed, in progress, next). Keep exact identifiers and project-relative paths. Mark uncertainty. Omit credentials, account details and absolute paths. Keep the answer under 2,000 words.";

pub(super) struct Pending {
    chat: String,
    url: String,
    hollow_token: String,
    hollow_turn_index: u32,
    reply: String,
    turn: u64,
    choice: Option<Value>,
    project: PathBuf,
    permission: Permission,
}

pub(super) async fn manual(
    app: AppHandle,
    chat: String,
    page: Page,
    guard: Option<tokio::sync::MutexGuard<'static, ()>>,
) {
    let _guard = match guard {
        Some(guard) => guard,
        None => engine_lock(page).lock().await,
    };
    let Some(choice) = store::chat(&chat).and_then(|c| manual_choice(&c).ok()) else {
        // Unknown model for an existing conversation: the next reply makes the snapshot instead.
        log::add("chat: manual snapshot left for the next reply (the chat's model is not known)".into());
        interaction::wake_queue();
        return;
    };
    if let Some(pending) = reserve(&app, page, &chat, choice) {
        drive(&app, page, pending).await;
        if !interaction::has_queue() {
            read_usage_hollow(&app).await;
        }
    }
    interaction::wake_queue();
}

/// The choice a manual snapshot generates on: the chat's latest reply's, never the account
/// defaults in its place (repo review 2026-12-12). `Err` when a conversation exists but its
/// choice was never saved (a chat from before `turn_choice`).
fn manual_choice(chat: &store::Chat) -> Result<Option<Value>, ()> {
    match &chat.turn_choice {
        Some(v) if v["mode"].is_null() && v["level"].is_null() => Ok(None),
        Some(v) => Ok(Some(v.clone())),
        None if chat.url.is_some() => Err(()),
        None => Ok(None),
    }
}

/// Called with the engine guard held. A queued user turn must acquire the same guard before
/// building its handoff. Reserve in RUN as well so Stop, account switches and deletion see it.
pub(super) fn reserve(
    app: &AppHandle,
    page: Page,
    id: &str,
    choice: Option<Value>,
) -> Option<Pending> {
    let settings = crate::api::settings();
    // A message is already waiting: its send makes the handoff, so notes now would be cut off
    // (a paid prompt for nothing). Skipping leaves `snapshot_attempted` unset.
    if !settings.compact_snapshot || ready().is_err() || page.unavailable() || interaction::has_queue() {
        return None;
    }
    let mut runs = RUN.lock().unwrap();
    if runs[page.i()].is_some()
        || runs.iter().flatten().any(|r| r.chat == id)
        || RESTARTING.load(Ordering::Relaxed)
        || crate::relay::setup_running()
    {
        return None;
    }
    let c = store::chat(id)?;
    let url = c.url.as_ref()?.clone();
    let hollow_token = c.hollow_token.as_ref()?.clone();
    let reply = c.messages.last()?.id.clone();
    let account = crate::accounts::active_id(app);
    let due = c.compact_notes.is_some()
        || settings
            .compact_at
            .is_some_and(|n| crate::tokens::conversation(c.context_share().0) >= u64::from(n));
    if c.parent.is_some()
        || workspace_mutating(&c.project)
        || c.account_id != account
        || !due
        || !url.starts_with("/app/")
        || c.snapshot_attempted.as_ref() == Some(&url)
        || receipt::unresolved(&c).is_some()
    {
        return None;
    }
    let project = crate::files::workspace_root(&c.project, Some(id)).ok()?;
    let turn = NEXT_TURN.fetch_add(1, Ordering::Relaxed);
    let permission = c
        .messages
        .last()
        .and_then(|m| m.receipt.as_ref())
        .map_or(Permission::Plan, |r| r.mode);
    if let Err(e) = store::update_chat_atomic(id, |c| {
        c.snapshot_attempted = Some(url.clone());
        Ok(())
    }) {
        store_failed(app, &e);
        return None;
    }
    runs[page.i()] = Some(Run {
        harness: false,
        snapshot: true,
        turn,
        queued_id: None,
        project_id: c.project,
        project: project.clone(),
        chat: id.into(),
        msg: reply.clone(),
        tools: vec![],
        trace: Default::default(),
        stop: false,
        page_failed: false,
        sent: None,
        chosen: permission,
        permission,
        permission_version: 0,
        blocked: false,
        asks: vec![],
        results: vec![],
        choice: choice.clone(),
        seen: None,
        ever_sent: false,
        worker: None,
        gate: None,
        card_error: None,
        question_keys: Default::default(),
        has_input: false,
        steering: false,
    });
    refresh_awake(&runs);
    emit(app, id, turn, "running");
    interaction::queue_changed(app);
    Some(Pending {
        chat: id.into(),
        url,
        hollow_token,
        hollow_turn_index: c.hollow_turn_index,
        reply,
        turn,
        choice,
        project,
        permission,
    })
}

pub(super) async fn drive(app: &AppHandle, page: Page, pending: Pending) {
    let deadline = tokio::time::Instant::now() + LIMIT;
    let stream_id = format!("hs{}", crate::gemini::hollow::next_stream_id());
    let mut sent_stream = false;
    let mut visible = Value::Null;
    let result = tokio::select! {
        biased;
        _ = wait_for_stop(pending.turn) => Err("stopped"),
        _ = expires(deadline, QUEUED_GRACE, interaction::has_queue) => Err("timed_out"),
        result = capture(app, page, &pending, &stream_id, &mut sent_stream, &mut visible) => result,
    };
    if sent_stream && result.is_err() {
        if let Some(run) = RUN.lock().unwrap()[page.i()].as_mut() {
            run.sent = None;
        }
        crate::gemini::hollow::close_stream(app, &stream_id).await;
    }
    if !visible.is_null() {
        let count = count_reply(&visible).await;
        if let Err(e) = store::add_tokens(&pending.chat, &pending.reply, count) {
            store_failed(app, &e);
        }
        let _ = app.emit("context", json!({ "chat": pending.chat }));
    }
    let status = match result {
        Ok(text) => {
            let scrub = crate::shell::history_scrubber(&pending.project);
            let text = bounded(&scrub(&text));
            let runs = RUN.lock().unwrap();
            if runs[page.i()]
                .as_ref()
                .is_none_or(|r| r.turn != pending.turn || r.stop)
            {
                drop(runs);
                finish(app, page, pending, "stopped");
                return;
            }
            let saved = store::update_chat_atomic(&pending.chat, |c| {
                if c.url.as_deref() != Some(&pending.url)
                    || c.messages.last().is_none_or(|m| m.id != pending.reply)
                {
                    return Err("Snapshot conversation changed.".into());
                }
                c.compact_snapshot = Some(handoff::Snapshot {
                    url: pending.url.clone(),
                    text,
                });
                Ok(())
            });
            if let Err(e) = saved {
                store_failed(app, &e);
                "unavailable"
            } else {
                "saved"
            }
        }
        Err(status) => status,
    };
    finish(app, page, pending, status);
}

async fn expires(deadline: tokio::time::Instant, grace: Duration, queued: impl Fn() -> bool) {
    loop {
        if queued() {
            tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + grace)).await;
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + Duration::from_millis(100)),
        )
        .await;
    }
}

fn emit(app: &AppHandle, chat: &str, turn: u64, status: &str) {
    let _ = app.emit_to(
        "main",
        "compact-snapshot",
        json!({ "chat": chat, "turn": turn, "status": status }),
    );
}

fn finish(app: &AppHandle, page: Page, pending: Pending, status: &str) {
    let mut runs = RUN.lock().unwrap();
    if runs[page.i()]
        .as_ref()
        .is_some_and(|r| r.turn == pending.turn)
    {
        runs[page.i()] = None;
    }
    refresh_awake(&runs);
    STOP_SIGNAL.notify_waiters();
    log::record(log::Event::Turn {
        mode: pending.permission,
        main: page.is_main(),
        failed: status != "saved",
    });
    emit(app, &pending.chat, pending.turn, status);
    interaction::queue_changed(app);
}

async fn capture(
    app: &AppHandle,
    page: Page,
    pending: &Pending,
    stream_id: &str,
    sent_stream: &mut bool,
    visible: &mut Value,
) -> Result<String, &'static str> {
    let hex = pending
        .url
        .strip_prefix("/app/")
        .filter(|h| crate::binding::channel::is_hex_id(h))
        .ok_or("unavailable")?;
    let models = crate::gemini::hollow::models(app)
        .await
        .map_err(|_| "unavailable")?;
    let mode_label = pending
        .choice
        .as_ref()
        .and_then(|c| c["mode"].as_str())
        .filter(|s| !s.is_empty());
    let level_label = pending
        .choice
        .as_ref()
        .and_then(|c| c["level"].as_str())
        .filter(|s| !s.is_empty());
    let (model_hex_id, mode, think) =
        crate::gemini::protocol::resolve_model_choice(&models, mode_label, level_label)
            .map_err(|_| "unavailable")?;

    let prompt_tokens = crate::tokens::prompt(PROMPT);
    {
        let mut runs = RUN.lock().unwrap();
        let run = runs[page.i()]
            .as_mut()
            .filter(|r| r.turn == pending.turn && !r.stop)
            .ok_or("stopped")?;
        store::add_tokens(&pending.chat, &pending.reply, prompt_tokens)
            .map_err(|_| "unavailable")?;
        run.sent = Some(Instant::now());
    }
    let _ = app.emit("context", json!({ "chat": pending.chat }));
    *sent_stream = true;

    let req = crate::gemini::hollow::HollowTurnRequest {
        prompt: PROMPT.into(),
        model_hex_id,
        mode,
        think,
        conversation_id: Some(format!("c_{hex}")),
        continuation_token: Some(pending.hollow_token.clone()),
        // Snapshot is a new user turn (prsid = ""), not a consent-card hop.
        parent_response_id: None,
        turn_index: pending.hollow_turn_index,
        ..Default::default()
    };
    let turn = pending.turn;
    let res = crate::gemini::hollow::run_turn_streaming_with_id(
        app,
        stream_id,
        req,
        None,
        |_| {},
        move || !turn_active(turn),
    )
    .await
    .map_err(|_| "unavailable")?;

    if !res.text.is_empty() {
        *visible = crate::gemini::blocks::markdown_to_blocks(&res.text);
    }
    if !res.ok || res.text.is_empty() {
        return Err("unavailable");
    }
    note(&res.text).ok_or("unavailable")
}

fn note(text: &str) -> Option<String> {
    let (_, body) = text.split_once("<state_snapshot>")?;
    let (body, _) = body.split_once("</state_snapshot>")?;
    let body = body.trim();
    (!body.is_empty()).then(|| bounded(body))
}

fn bounded(body: &str) -> String {
    if body.len() <= MAX_BYTES {
        return body.to_owned();
    }
    format!(
        "{}\n[Snapshot truncated.]",
        &body[..body.floor_char_boundary(MAX_BYTES - 32)]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_snapshot_uses_the_chats_own_model_choice() {
        let chat = |choice: Option<Value>, url: Option<&str>| -> store::Chat {
            serde_json::from_value(json!({ "id": "c", "project": "p", "title": "t", "updated": 0, "messages": [],
                "url": url, "turn_choice": choice })).unwrap()
        };
        let neon = json!({ "mode": "4 Neon", "level": "High" });
        assert_eq!(manual_choice(&chat(Some(neon.clone()), Some("/app/abc"))), Ok(Some(neon)));
        let defaults = json!({ "mode": null, "level": null });
        assert_eq!(manual_choice(&chat(Some(defaults), Some("/app/abc"))), Ok(None), "the account defaults, as that turn used");
        assert_eq!(manual_choice(&chat(None, Some("/app/abc"))), Err(()), "an unknown choice never falls back to the defaults");
        assert_eq!(manual_choice(&chat(None, None)), Ok(None));
    }

    #[tokio::test]
    async fn queued_message_shortens_snapshot_deadline() {
        let now = tokio::time::Instant::now();
        tokio::time::timeout(
            Duration::from_secs(1),
            expires(now + LIMIT, Duration::from_millis(20), || true),
        )
        .await
        .expect("queued work need not wait for the snapshot deadline");
        assert!(now.elapsed() >= Duration::from_millis(20));
        let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
        expires(deadline, QUEUED_GRACE, || false).await;
        assert!(tokio::time::Instant::now() >= deadline);
        assert!(note("<state_snapshot>Incomplete").is_none());
        let text = format!(
            "<state_snapshot>{}</state_snapshot>",
            "漢".repeat(MAX_BYTES)
        );
        let note = note(&text).unwrap();
        assert!(note.len() <= MAX_BYTES && note.ends_with("[Snapshot truncated.]"));
    }
}
