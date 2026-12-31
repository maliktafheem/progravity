//! Hollow-origin turn streaming loop, consent cards, and attachment MIME sniffing.
use super::*;

/// shape `interaction::prepare_card` and `card_args` expect.
/// Convert a hollow `ConsentCard` (`detail[4][0][12][34]`) into `(tool_name, card_json)` in the
pub(super) fn consent_card_to_value(card: &crate::gemini::protocol::ConsentCard, hop: u32) -> (String, Value) {
    let tool = card_tool(&card.prompt_text).unwrap_or_else(|| {
        card.prompt_text.split("**").nth(1).unwrap_or_default().trim().replace(' ', "_")
    });
    let mut args = Vec::new();
    if let Some(details) = card.details.as_deref() {
        for raw in details.lines() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("* ").or_else(|| line.strip_prefix("- ")) {
                args.push(rest.to_string());
            } else if let Some(last) = args.last_mut() {
                last.push('\n');
                last.push_str(raw);
            } else {
                args.push(line.to_string());
            }
        }
    }
    let val = json!({
        "instance": format!("hc-{hop}"),
        "tool": tool,
        "args": args,
    });
    (tool, val)
}

/// The advertised tool a card's sentence names. Gemini writes the name with spaces, in bold
/// ("Let Gemini use **ask user**?") or in quotes ("Let Gemini use "read file" from Progravity"),
/// and may write the title ("Ask the user"). The longest name or title that
/// appears as whole words wins. A question whose card was read as an ordinary tool was answered at
/// once and never shown (live 2026-12-15, installed 1.0.5).
pub(super) fn card_tool(text: &str) -> Option<String> {
    let words = |s: &str| {
        let spaced: String = s.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect();
        format!(" {} ", spaced.split_whitespace().collect::<Vec<_>>().join(" "))
    };
    let text = words(text);
    let mut best: Option<(usize, String)> = None;
    for tool in crate::tools::advertised().as_array()? {
        let Some(name) = tool["name"].as_str() else { continue };
        for label in [Some(name.replace('_', " ")), tool["title"].as_str().map(str::to_owned)].into_iter().flatten() {
            let label = words(&label);
            if label.trim().is_empty() || !text.contains(&label) { continue; }
            if best.as_ref().is_none_or(|(len, _)| label.len() > *len) {
                best = Some((label.len(), name.to_owned()));
            }
        }
    }
    best.map(|(_, name)| name)
}

/// The text that answers a Gemini consent card. Each answer is a new Gemini request that costs
/// usage like a prompt (measured 2026-12-12: four write cards cost about 2 points more than four
/// reads without cards), so an allowed ordinary tool gets "Always allow" when the card offers it
/// and Gemini stops asking for that tool on that entry. Owner-approved: the app's own gate (mode,
/// rules, entry ownership) still decides every call at the MCP server, and it already answered
/// every such card with Allow once. Interactive tools keep Allow once: their card is the wait. So
/// does a card whose tool the app cannot name: Always allow would let its calls skip the card.
pub(super) fn card_answer(allow: bool, once: bool, options: &[String]) -> &'static str {
    if !allow {
        "Don't allow"
    } else if !once && options.iter().any(|o| o == "Always allow") {
        "Always allow"
    } else {
        "Allow once"
    }
}

/// Open an interactive UI card (`ask_user` / `exit_plan_mode` / `step_for_you`) from a hollow
/// consent card and wait until the user answers or dismisses before sending `"Allow once"` /
/// `"Don't allow"`. Returns `None` if the turn was stopped while waiting.
pub(super) async fn wait_for_interactive_card(page: Page, turn_id: u64, tool: &str, card: &Value) -> Option<bool> {
    loop {
        if !turn_active(turn_id) {
            return None;
        }
        let decision = {
            let _click = CARD_CLICK[page.i()].lock().await;
            let mut g = RUN.lock().unwrap();
            let r = g[page.i()].as_mut().filter(|r| r.turn == turn_id && !r.stop)?;
            match interaction::prepare_card(r, tool, card) {
                Ok(Some(allow)) => Some(allow),
                Ok(None) => None,
                Err(error) => {
                    crate::gemini::hollow::append_hollow_log("card open_failed");
                    r.card_error = Some(error);
                    Some(true)
                }
            }
        };
        if let Some(allow) = decision {
            return Some(allow);
        }
        tokio::select! {
            biased;
            _ = wait_for_stop(turn_id) => return None,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
    }
}

/// Execute a real app turn (`chat_send`, `chat_resend`, or `agents.rs` subagent) over the
/// hollow-origin `processSession` host without opening a real Gemini WebView2 page.
/// `follow_up`: a prompt the app sends by itself after the user's message (a retry).
/// `news`: what commands of the chat had to tell when the user's message went out. A retry keeps it.
#[expect(clippy::too_many_arguments, reason = "one turn's fixed inputs")]
pub(super) async fn turn_hollow(
    app: &AppHandle,
    page: Page,
    chat: &str,
    url: Option<String>,
    text: &str,
    files: &[attach::Attachment],
    choice: Option<&Value>,
    news: &mut Option<crate::shell::Completions>,
    follow_up: bool,
) -> Result<(Value, String), (Value, String)> {
    use crate::binding::HollowCapture;
    use crate::gemini::hollow::{self, HollowAttachment, HollowTurnRequest};
    use receipt::{Connector, Evidence, Journal};

    let fail = |e: String| (Value::Array(vec![]), e);
    let slot = page.i();
    let (turn_id, previous_tools, msg, request_prefix, mode, harness) = {
        let mut g = RUN.lock().unwrap();
        let r = g[slot].as_mut().ok_or_else(|| fail(STOPPED.into()))?;
        if r.stop { return Err(fail(STOPPED.into())); }
        r.gate = None;
        r.sent = None;
        r.trace.next_prompt();
        (r.turn, r.tools.len(), r.msg.clone(), (!r.harness && r.worker.is_none()).then(|| r.msg.clone()), r.permission, r.harness)
    };

    // A first message sent again in a new conversation, because the first one answered with a refusal.
    let fresh_retry = follow_up && url.is_none();
    let mut journal = Journal::new(app, chat, &msg, mode, text, url.as_deref());
    journal.attempt.tools_before = previous_tools;
    let tools_after_send = || RUN.lock().unwrap()[slot].as_ref().is_some_and(|r| r.tools.len() > previous_tools);
    let expected_uploads = if follow_up { None } else {
        store::chat(chat).and_then(|c| {
            let original = c.messages.last()?.receipt.as_ref()?.resend_of.as_deref()?;
            Some(c.messages.iter().find(|m| m.id == original)?.receipt.as_ref()?
                .original_attempt()?.attachment_sha256.clone())
        })
    };

    // Resolve model strictly from otAQ7b catalog (no silent fallbacks, no empty modelHexId).
    let mode_label = choice.and_then(|c| c["mode"].as_str());
    let level_label = choice.and_then(|c| c["level"].as_str());
    let catalog = or_stopped(turn_id, hollow::models(app)).await.map_err(fail)?;
    let (model_hex_id, model_mode, model_think) =
        crate::gemini::protocol::resolve_model_choice(&catalog, mode_label, level_label)
            .map_err(fail)?;
    let chosen_model_name = catalog
        .iter()
        .find(|m| m.hex_id == model_hex_id)
        .map(|m| m.name.clone())
        .unwrap_or_default();
    let chosen_level_name = catalog
        .iter()
        .find(|m| m.hex_id == model_hex_id)
        .and_then(|m| m.thinking_levels.iter().find(|l| l.id == model_think))
        .map(|l| l.label.clone())
        .unwrap_or_default();
    journal.model(&json!({ "mode": chosen_model_name, "level": chosen_level_name }));
    if let Some(r) = RUN.lock().unwrap()[slot].as_mut() {
        r.seen = Some((chosen_model_name.clone(), chosen_level_name.clone()));
    }
    // Harness runs keep usage limits of their own.
    if let Some(limit) = super::used_up().filter(|_| !harness) { return Err(fail(limit)); }

    // Resolve this slot's connected custom MCP app via cYRIkd.
    let entry_title = crate::server::title(app, page.entry());
    let connector_pair = or_stopped(turn_id, hollow::resolve_connector(app, &entry_title)).await.map_err(fail)?;
    if app.state::<crate::server::Shared>().lock().unwrap().other_connector(page.entry(), &connector_pair[0]) {
        or_stopped(turn_id, hollow::check_connector(app, page.entry(), &connector_pair, (&model_hex_id, model_mode, model_think))).await.map_err(fail)?;
    }
    journal.attempt.connector = Connector::Verified;

    // Upload attachments in-page via push.clients6.google.com/upload/.
    let uploads_meta: Vec<_> = files.iter().map(|f| (f.path.clone(), f.image, f.size)).collect();
    let file_tokens = tauri::async_runtime::spawn_blocking(move || {
        uploads_meta.iter().map(|(path, image, size)| crate::tokens::file(path, *image, *size)).sum::<u64>()
    });
    let mut hollow_attachments: Vec<HollowAttachment> = Vec::new();
    if !files.is_empty() {
        let input = files.to_vec();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let canceled = cancel.clone();
        let (hashes, guards) = tokio::select! {
            biased;
            _ = wait_for_stop(turn_id) => {
                cancel.store(true, Ordering::Relaxed);
                return Err(fail(STOPPED.into()));
            }
            result = tokio::task::spawn_blocking(move || receipt::fingerprint_uploads(&input, || canceled.load(Ordering::Relaxed))) =>
                result.map_err(|e| fail(e.to_string()))?.map_err(fail)?,
        };
        journal.attempt.attachment_sha256 = hashes;
        if expected_uploads.as_ref().is_some_and(|expected| *expected != journal.attempt.attachment_sha256) {
            return Err(fail("The attachments differ from the original message. Attach the original files before resending.".into()));
        }
        let stopped = || RUN.lock().unwrap()[slot].as_ref().is_none_or(|r| r.turn != turn_id || r.stop);
        // Each file is read part by part from the handle that was fingerprinted (it stays open,
        // shared for reading only), so a large video never sits in memory whole.
        for (f, mut guard) in files.iter().zip(guards) {
            if stopped() {
                return Err(fail(STOPPED.into()));
            }
            let size = guard.metadata()
                .map_err(|e| fail(format!("Could not read attachment '{}': {e}", f.name)))?.len();
            let status = |sent: u64| {
                // MB as the UI's `fileSize` writes them, so the line matches the file's chip.
                let mb = |b: u64| { let v = b as f64 / 1048576.0; if v < 10.0 { format!("{v:.1}") } else { format!("{v:.0}") } };
                let _ = app.emit("chat", json!({ "chat": chat, "turn": turn_id, "done": false, "blocks": [],
                    "wait": true, "status": format!("Uploading {}: {} of {} MB", f.name, mb(sent), mb(size)) }));
            };
            if hollow::upload_part_count(size) > 1 {
                status(0);
            }
            let mime = mime_of(&f.name, f.image, &mut guard)
                .map_err(|e| fail(format!("Could not read attachment '{}': {e}", f.name)))?;
            match hollow::upload_from(app, &f.name, mime, size, &mut guard, status, stopped).await {
                Ok(attachment) => hollow_attachments.push(attachment),
                Err(e) if e == hollow::UPLOAD_STOPPED || stopped() => return Err(fail(STOPPED.into())),
                Err(e) => return Err(fail(e)),
            }
        }
    }

    let permission = {
        let runs = RUN.lock().unwrap();
        runs[slot].as_ref().filter(|r| r.turn == turn_id && !r.stop)
            .map(|r| r.permission).ok_or_else(|| fail(STOPPED.into()))?
    };
    let mut prompt_text = format!("{} {text}", chat_mode_note(chat, permission, request_prefix.is_none()));
    // The last thing before the message goes out, so that no upload or wait lets a list get old again. A reply that
    // was cut off before must not call tools into this one.
    let quiet = async { hollow::aborted(page.entry(), url.as_deref()).await; crate::binding::takes_calls(page.entry()).await };
    // Sent while its entry is away, the message has no tools at Google, and Gemini answers that it has hit a limit
    // (live 2026-12-30: the relay dropped while Google read the list). So it waits for the entry, and a list that
    // Google could not read is asked for again.
    let ready = async {
        quiet.await;
        for round in 1.. {
            if !app.state::<crate::server::Shared>().lock().unwrap().connected(page.entry()) {
                let _ = app.emit("chat", json!({ "chat": chat, "turn": turn_id, "done": false, "blocks": [],
                    "wait": true, "status": format!("Waiting for {entry_title} to connect…") }));
            }
            wait_for_entry(app, page).await?;
            let dropped = hollow::freshen_tools(app, (&model_hex_id, model_mode, model_think)).await?;
            if !dropped.contains(&page.entry()) || round == 3 { break; }
        }
        wait_for_entry(app, page).await
    };
    tokio::select! {
        biased;
        _ = wait_for_stop(turn_id) => return Err(fail(STOPPED.into())),
        ready = ready => ready.map_err(fail)?,
    }
    if let Some(prefix) = request_prefix {
        prompt_text = format!("({} {prefix} followed by a dash and a fresh number for each card.) {prompt_text}", crate::store::CARD_KEY_NOTE);
    }
    // Asked again in the same conversation, Gemini has it already.
    let with_news = !follow_up || url.is_none();
    if !follow_up { *news = command_completions(turn_id, None); }
    if let Some(batch) = news.as_mut().filter(|_| with_news) { batch.untold(); }
    if let Some(notice) = news.as_ref().filter(|_| with_news).and_then(crate::shell::Completions::text) {
        prompt_text = format!("{notice}\n\n{prompt_text}");
    }
    let full_prompt = format!("@{entry_title} {} {prompt_text}", names_note(&connector_pair[0]));
    journal.typed(&full_prompt);
    journal.arm(permission, follow_up).map_err(fail)?;

    // Load conversation continuation state for follow-ups in the same conversation.
    let saved_chat = store::chat(chat);
    let initial_conv = url
        .as_deref()
        .and_then(|u| u.strip_prefix("/app/"))
        .filter(|h| !h.is_empty())
        .map(|h| format!("c_{h}"));
    let (initial_tok, base_turn_index) = if initial_conv.is_some() {
        saved_chat
            .as_ref()
            .map(|c| (c.hollow_token.clone(), c.hollow_turn_index))
            .unwrap_or((None, 0))
    } else {
        (None, 0)
    };

    #[cfg(harness)]
    if harness {
        if let Err(e) = crate::harness::check_turn_usage(app, chat).await {
            journal.evidence(Evidence::NotSent);
            return Err(fail(e));
        }
    }

    let stream_id = hollow::next_stream_id();
    let started = Instant::now();
    // Open and begin capture BEFORE publishing stream_id in HOLLOW_PAGE_SLOT so a concurrent
    // sibling tool call can never observe stream_id without its capture slot (false Gap).
    let capture = HollowCapture::open(stream_id, Some(page.entry()));
    capture.begin(started, url.as_deref());
    let first_try = {
        let mut g = RUN.lock().unwrap();
        let Some(r) = g[slot].as_mut().filter(|r| r.turn == turn_id && !r.stop) else {
            drop(g);
            capture.close(true);
            // Written down as on its way, but it never left.
            journal.evidence(Evidence::NotSent);
            return Err(fail(STOPPED.into()));
        };
        r.sent = Some(started);
        HOLLOW_PAGE_SLOT.lock().unwrap().insert(stream_id, page);
        !std::mem::replace(&mut r.ever_sent, true)
    };
    tokio::spawn(async { tokio::time::sleep(SPARE_AFTER).await; crate::server::DEMAND.notify_one(); });
    let soon = starts_soon(files.len(), full_prompt.len());

    let connector_id = connector_pair[0].clone();
    let mut req = HollowTurnRequest {
        prompt: full_prompt.clone(),
        model_hex_id,
        mode: model_mode,
        think: model_think,
        auth_user: 0,
        locale: None,
        tool_mentions: vec![connector_pair],
        conversation_id: initial_conv,
        continuation_token: initial_tok,
        turn_index: base_turn_index,
        temporary: false,
        attachments: hollow_attachments,
        timeout_secs: Some(240),
        first_secs: soon.then_some(FIRST_CONTENT_SECS),
        quiet_secs: (soon && first_try).then_some(QUIET_SECS),
        // Normal follow-ups start a fresh response (prsid = ""); only consent-card hops set parent_response_id.
        parent_response_id: None,
        batch_ofs01: None,
        media_tool: 0,
    };

    let mut cards_answered = 0u32;
    // Gemini's own searches over every reply of the turn (protocol.rs `WebFindings::merge`).
    let mut web_turn = crate::gemini::protocol::WebFindings::default();
    let mut last_res = None;
    let mut final_turn_index = base_turn_index;
    let mut stream_err = None;
    let mut stopped_between = false; // Stop while no stream ran: at a card, or before the next request
    let mut best_title: Option<String> = None;
    let mut best_conv_id: Option<String> = None;
    let mut best_reply_id: Option<String> = None;
    let mut best_model_name: Option<String> = None;
    let mut skills = false;
    // What the user should know about their Google account's part in this reply.
    let mut account_note: Option<String> = None;
    let mut best_token: Option<String> = None;
    let mut live_text = String::new();
    let mut live_blocks = json!([]);
    let mut live_dirty = false;
    let mut last_live_emit: Option<Instant> = None;
    let mut last_live_status: &str = "Thinking";
    let mut last_live_thought: Option<String> = None;
    let mut thinking = thought::Thinking::default();

    // Immediately transition UI out of "Sending" into "Thinking" as the stream opens.
    let _ = app.emit_to(
        "main",
        "chat",
        json!({ "chat": chat, "turn": turn_id, "done": false, "blocks": [], "status": "Thinking" }),
    );

    for hop in 0..64u32 {
        if RUN.lock().unwrap()[slot].as_ref().is_none_or(|r| r.turn != turn_id || r.stop) {
            stopped_between = true;
            break;
        }
        #[cfg(harness)]
        if harness && hop > 0 {
            if let Err(error) = crate::harness::check_turn_usage(app, chat).await {
                stream_err = Some(error);
                break;
            }
            if !turn_active(turn_id) { break; }
        }
        final_turn_index = req.turn_index;
        let hop_stream_id = format!("h{}", hollow::next_stream_id());
        thinking.over(); // after a card Gemini's new reply repeats its thoughts so far, but not what it said
        if hop > 0 {
            live_text.clear();
            if let Some(r) = RUN.lock().unwrap()[slot].as_mut().filter(|r| r.turn == turn_id) { r.trace.next_reply(); }
        }
        let run_fut = hollow::run_stream(
            app,
            &hop_stream_id,
            req.clone(),
            Some((capture, started)),
            |progress| {
                if let Some(reconnecting) = progress.reconnecting {
                    let _ = app.emit_to("main", "chat", json!({ "chat": chat, "turn": turn_id, "done": false, "reconnecting": reconnecting }));
                }
                if let Some(ref cid) = progress.conversation_id {
                    // Gemini answered this attempt: saved now, so an app closed mid-reply comes back as a
                    // cut-off reply with its conversation, not as "Delivery uncertain".
                    if best_conv_id.is_none() {
                        if let Some(hex) = cid.strip_prefix("c_").filter(|id| crate::binding::channel::is_hex_id(id)) {
                            let path = format!("/app/{hex}");
                            journal.attempt.conversation_path = Some(path.clone());
                            journal.evidence(Evidence::Reply);
                            if let Err(error) = store::update_chat_atomic(chat, |c| {
                                if harness { c.url = Some(path.clone()); } else { keep_address(c, &path, fresh_retry); }
                                Ok(())
                            }) {
                                store_failed(app, &error);
                            }
                        }
                    }
                    best_conv_id = Some(cid.clone());
                }
                if let Some(ref rid) = progress.reply_id {
                    best_reply_id = Some(rid.clone());
                }
                if let Some(ref ct) = progress.chat_title {
                    best_title = Some(ct.clone());
                }
                if let Some(ref mn) = progress.model_name {
                    best_model_name = Some(mn.clone());
                }
                if let Some(ref t) = progress.text {
                    live_text = t.clone();
                    live_dirty = true;
                }
                if !progress.generated_images.is_empty() {
                    if let Some(r) = RUN.lock().unwrap()[slot].as_mut().filter(|r| r.turn == turn_id) {
                        r.generated = progress.generated_images.clone();
                    }
                }
                if progress.text.is_some() || progress.thoughts.is_some() || (progress.done && live_dirty) {
                    let writing_hint = progress.text.is_some() && !live_text.trim().is_empty();
                    let status_hint = if writing_hint { "Writing" } else { "Thinking" };
                    let cadence_due = progress.done
                        || status_hint != last_live_status
                        || last_live_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(33));
                    // Skip O(N^2) Markdown re-parsing and RUN lock on intermediate text deltas
                    // between 33 ms ticks unless a thought headline or status transition is possible.
                    if !cadence_due && (writing_hint || progress.thoughts.is_none()) {
                        return;
                    }
                    let text_changed = live_dirty && (cadence_due || progress.text.is_some());
                    if text_changed {
                        live_blocks = if !live_text.is_empty() {
                            crate::gemini::blocks::markdown_to_blocks(&live_text)
                        } else {
                            json!([])
                        };
                        live_dirty = false;
                    }
                    // The text between steps goes in the fold as it streams, not only once the reply ends.
                    let ((shown, segments), steps) = RUN.lock().unwrap()[slot].as_mut().filter(|r| r.turn == turn_id).map_or(((json!([]), None), 0), |r| {
                        if text_changed {
                            r.trace.set_live(&live_blocks);
                        }
                        (r.trace.live_text().unwrap_or((json!([]), None)), r.tools.len())
                    });
                    // Without new text Gemini thinks, also between two steps.
                    let writing = text_changed && live_blocks.as_array().is_some_and(|b| !b.is_empty());
                    let thought = thinking.read(progress.thoughts.as_deref().unwrap_or_default(), steps);
                    let thought = if writing { thinking.over(); None } else { thought };
                    let status = if writing { "Writing" } else { "Thinking" };
                    // Coalesce rapid frame bursts to ~33 ms (~30 Hz), while emitting immediately on
                    // status or thought headline transitions, done, or first frame.
                    let status_changed = status != last_live_status;
                    let thought_changed = thought != last_live_thought;
                    let should_emit = progress.done
                        || status_changed
                        || thought_changed
                        || last_live_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(33));
                    if should_emit {
                        last_live_emit = Some(Instant::now());
                        last_live_status = status;
                        last_live_thought = thought.clone();
                        let _ = app.emit_to(
                            "main",
                            "chat",
                            json!({
                                "chat": chat,
                                "turn": turn_id,
                                "done": false,
                                "blocks": shown,
                                "status": status,
                                "segments": segments,
                                "thought": thought,
                            }),
                        );
                    }
                }
            },
            || {
                let busy = HOLLOW_IN_FLIGHT.lock().unwrap().contains_key(&stream_id)
                    || IN_FLIGHT[slot].load(Ordering::SeqCst) != 0;
                let runs = RUN.lock().unwrap();
                let r = runs[slot].as_ref().filter(|r| r.turn == turn_id && !r.stop)?;
                Some(hollow::TurnActivity { steps: r.tools.len(), busy, check_history: !harness })
            },
        );
        let mut cancelled_by_stop = false;
        let mut res = tokio::select! {
            biased;
            _ = wait_for_stop(turn_id) => {
                cancelled_by_stop = true;
                Ok(crate::gemini::hollow::HollowTurnResult {
                    history: None,
                    partial: None,
                    ok: false,
                    stopped: true,
                    done: false,
                    uplink_sent: true,
                    text: live_text.clone(),
                    thoughts: String::new(),
                    generated_images: Vec::new(),
                    web: Default::default(),
                    conversation_id: best_conv_id.clone(),
                    reply_id: None,
                    continuation_token: best_token.clone(),
                    consent_card: None,
                    model_name: best_model_name.clone(),
                    chat_title: best_title.clone(),
                    linked_connectors: Vec::new(),
                    tool_calls: Vec::new(),
                    skills: false,
                    announced_entries: Vec::new(),
                    status_error: None,
                    usage_limit: None,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                })
            }
            r = run_fut => r,
            () = keep_text(page, turn_id) => unreachable!(),
        };
        if cancelled_by_stop {
            log::add(format!("hollow: stop cancelled turn {turn_id}, closing stream {hop_stream_id}"));
            // A Stop before the page posted the message: Gemini never got it, so its delivery is no question.
            let posted = hollow::close_stream(app, &hop_stream_id).await.unwrap_or(true);
            if let Ok(stopped) = &mut res { stopped.uplink_sent = posted || hop > 0 || best_conv_id.is_some(); }
            log::add(format!("hollow: stop closed stream {hop_stream_id} for turn {turn_id}"));
        }
        match res {
            Ok(turn_res) => {
                if let Some(ref ct) = turn_res.chat_title { best_title = Some(ct.clone()); }
                if let Some(ref cid) = turn_res.conversation_id { best_conv_id = Some(cid.clone()); }
                if let Some(ref rid) = turn_res.reply_id { best_reply_id = Some(rid.clone()); }
                if let Some(ref mn) = turn_res.model_name { best_model_name = Some(mn.clone()); }
                skills |= turn_res.skills;
                web_turn.merge(&turn_res.web);
                if let Some(ref tk) = turn_res.continuation_token { best_token = Some(tk.clone()); }
                if turn_res.stopped {
                    last_res = Some(turn_res);
                    break;
                }
                let maybe_card = turn_res.consent_card.clone();
                let conv = best_conv_id.clone();
                let tok = best_token.clone();
                last_res = Some(turn_res);
                if let (Some(card), Some(cid), Some(ctok)) = (maybe_card, conv, tok) {
                    if card.entry_title == entry_title {
                        let (card_tool_name, card_val) = consent_card_to_value(&card, hop);
                        let interactive = interaction::TOOLS.contains(&card_tool_name.as_str());
                        let named = card_tool(&card.prompt_text).unwrap_or_else(|| "unknown".into());
                        hollow::append_hollow_log(&format!("card tool={named} interactive={interactive} options={}", card.options.len()));
                        let allow = if harness && (harness_refusal(&card_tool_name, &Value::Null).is_some()
                            || crate::harness::role_refusal(chat, &card_tool_name).is_some()) {
                            false
                        } else if interactive {
                            match wait_for_interactive_card(page, turn_id, &card_tool_name, &card_val).await {
                                Some(allow) => allow,
                                None => {
                                    stopped_between = true;
                                    break;
                                }
                            }
                        } else {
                            true
                        };
                        cards_answered += 1;
                        let known = named != "unknown";
                        req.prompt = card_answer(allow, interactive || !known, &card.options).into();
                        req.tool_mentions.clear();
                        req.attachments.clear();
                        req.conversation_id = Some(cid);
                        req.continuation_token = Some(ctok);
                        if let Some(ref rid) = last_res.as_ref().and_then(|r| r.reply_id.clone()) { req.parent_response_id = Some(rid.clone()); }
                        req.turn_index = base_turn_index + hop + 1;
                        continue;
                    } else {
                        // Gemini chose another Progravity entry for the call (live 2026-12-15, every
                        // generate_video in some runs). "Don't allow" made it give up ("Ok, I left
                        // everything the same."). Allowed once, the call reaches that entry's server,
                        // which refuses it, runs nothing, and names this turn's connector
                        // (server.rs refusal_text), so Gemini calls again through it.
                        // Any other app of the Google account has no such server: nobody here could check what
                        // it does, so it gets a no, and the user reads why.
                        let ours = crate::server::is_ours(app, &card.entry_title);
                        hollow::append_hollow_log(if ours { "card other_entry" } else { "card foreign" });
                        if !ours {
                            account_note = Some(format!("Gemini wanted to use \u{201c}{}\u{201d}, another app connected to your Google account. Progravity said no, because it can only check its own tools.",
                                card.entry_title.chars().take(80).collect::<String>()));
                        }
                        cards_answered += 1;
                        req.prompt = card_answer(ours, true, &card.options).into();
                        req.tool_mentions.clear();
                        req.attachments.clear();
                        req.conversation_id = Some(cid);
                        req.continuation_token = Some(ctok);
                        if let Some(ref rid) = last_res.as_ref().and_then(|r| r.reply_id.clone()) { req.parent_response_id = Some(rid.clone()); }
                        req.turn_index = base_turn_index + hop + 1;
                        continue;
                    }
                }
                break;
            }
            Err(e) => {
                stream_err = Some(e);
                break;
            }
        }
    }

    // Post-hop grace window if an "Allow once" hop closed empty before Gemini sent the MCP call.
    let empty_after_allow = cards_answered > 0
        && last_res.as_ref().is_some_and(|r| {
            r.text.is_empty() && r.consent_card.is_none() && r.status_error.is_none()
        });
    if empty_after_allow {
        let grace_deadline = Instant::now() + Duration::from_secs(10);
        let initial_tools = RUN.lock().unwrap()[slot].as_ref().map_or(0, |r| r.tools.len());
        while Instant::now() < grace_deadline {
            let in_flight = HOLLOW_IN_FLIGHT.lock().unwrap().get(&stream_id).copied().unwrap_or(0);
            let now_tools = RUN.lock().unwrap()[slot].as_ref().map_or(0, |r| r.tools.len());
            if in_flight > 0 || now_tools > initial_tools || !turn_active(turn_id) {
                stopped_between |= !turn_active(turn_id);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    // Drain any in-flight MCP tool call bound to this hollow stream before closing.
    let drain_deadline = Instant::now() + Duration::from_secs(10);
    while HOLLOW_IN_FLIGHT.lock().unwrap().get(&stream_id).copied().unwrap_or(0) > 0
        && Instant::now() < drain_deadline
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Remove stream_id from HOLLOW_PAGE_SLOT BEFORE closing its capture so a concurrent
    // sibling lookup never sees stream_id without its slot.
    {
        let mut runs = RUN.lock().unwrap();
        if let Some(r) = runs[slot].as_mut().filter(|r| r.turn == turn_id) { r.sent = None; }
        HOLLOW_PAGE_SLOT.lock().unwrap().remove(&stream_id);
        // Publish the debt before a call on another entry can pass admission.
        let mode = runs[slot].as_ref().filter(|r| r.turn == turn_id).map_or(Permission::Plan, |r| r.permission);
        capture.close_in(stream_err.is_none() && last_res.as_ref().is_some_and(|r| r.done), mode);
    }


    // Count prompt + attachment tokens off the Tokio async worker.
    let prompt_for_tokens = full_prompt.clone();
    let prompt_text_tokens = tokio::task::spawn_blocking(move || crate::tokens::text(&prompt_for_tokens))
        .await
        .unwrap_or(0);
    let prompt_tokens = prompt_text_tokens + file_tokens.await.unwrap_or(0);
    let _ = store::add_tokens(chat, &msg, prompt_tokens);

    if let Some(err) = stream_err {
        // Only a conversation this attempt saw counts as evidence. The chat's earlier one (`url`)
        // is kept for inspection: a rejected or silent follow-up is not delivered (repo review 2026-12-12).
        let seen_path = best_conv_id
            .as_deref()
            .and_then(|c| c.strip_prefix("c_"))
            .map(|h| format!("/app/{h}"));
        let partial_path = seen_path.clone().or(url).unwrap_or_default();
        let any_sent = last_res.as_ref().is_some_and(|r| r.uplink_sent) || seen_path.is_some() || tools_after_send();
        if any_sent {
            journal.attempt.conversation_path = (!partial_path.is_empty()).then_some(partial_path.clone());
            let worked = tools_after_send();
            if seen_path.is_some() || worked {
                journal.evidence(if worked { Evidence::Tool } else { Evidence::Reply });
                save_continuation(chat, "conversation link", |c| {
                    if !partial_path.is_empty() { keep_address(c, &partial_path, fresh_retry); }
                    if worked { c.hollow_token = None; }
                    if let Some(title) = best_title.as_deref() { c.save_gemini_title(title); }
                    Ok(())
                });
            } else {
                journal.evidence(Evidence::Pending);
            }
        } else {
            journal.evidence(Evidence::Rejected);
        }
        return Err((crate::gemini::blocks::markdown_to_blocks(&live_text), err));
    }
    let Some(mut res) = last_res else {
        journal.evidence(Evidence::NotSent);
        return Err(fail(if stopped_between { STOPPED } else { "Hollow turn produced no result." }.into()));
    };
    res.stopped |= stopped_between;
    // A previous card can have visible prose. It does not belong to this
    // reply and must not decide whether this hop's history can be checked.
    let hop_was_empty = res.text.is_empty();
    // The hop after consent can fail without repeating text streamed before the card.
    if (!res.ok || res.stopped) && res.text.is_empty() { res.text = live_text; }
    let mut saved_images: Vec<String> = Vec::new();
    // The images generate_image made in this reply show in its answer too: the work fold closes
    // when the reply ends, and save_image finds them there.
    let made: Vec<String> = RUN.lock().unwrap()[slot].as_ref().filter(|r| r.turn == turn_id).map(|r| tools::generated_media(&r.tools)).unwrap_or_default();
    for url in res.generated_images.iter().take(if harness { 0 } else { 4 }) {
        let saved = match hollow::fetch_media(app, url).await {
            Ok(media) => {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.decode(&media.base64).ok()
                    .and_then(|raw| crate::vision::preview::save_generated(chat, &raw))
            }
            Err(e) => { log::add(format!("hollow: generated image fetch skipped: {e}")); None }
        };
        // None keeps its place, so the reply says so there and the next image does not move up.
        saved_images.push(saved.unwrap_or_default());
    }
    // After Gemini's own images, whose placeholders count from 0; these join at the end.
    saved_images.extend(made);
    // The marks belong to this reply's own text: its claims are cited where they stand.
    let blocks = crate::gemini::blocks::markdown_to_blocks_with_images(&crate::gemini::blocks::cite(&res.text, &res.web.citations), &saved_images);
    let conv_path = best_conv_id
        .as_deref()
        .or(res.conversation_id.as_deref())
        .and_then(|c| c.strip_prefix("c_"))
        .map(|h| format!("/app/{h}"))
        .or(url)
        .unwrap_or_default();

    // As above: the chat's earlier conversation is no proof that this attempt arrived.
    let seen_conversation = best_conv_id.is_some() || res.conversation_id.is_some();
    let worked = tools_after_send();
    // The app named in the message is the one that answers here.
    if worked { app.state::<crate::server::Shared>().lock().unwrap().own_connector(page.entry(), &connector_id); }
    let has_delivery_proof = res.ok || !res.text.is_empty() || worked || seen_conversation;
    if res.uplink_sent {
        journal.attempt.conversation_path = (!conv_path.is_empty()).then_some(conv_path.clone());
        if has_delivery_proof {
            journal.evidence(if worked { Evidence::Tool } else { Evidence::Reply });
            // At the usage limit Gemini did not work with it.
            if let Some(batch) = news.as_mut().filter(|_| with_news && res.usage_limit.is_none()) { batch.delivered(); }
        } else if res.usage_limit.is_some() {
            // Gemini refused it at the limit: that is an answer, not an unknown delivery.
            journal.evidence(Evidence::Rejected);
        } else {
            journal.evidence(Evidence::Pending);
        }
    } else {
        journal.evidence(Evidence::Rejected);
    }

    // Save known conversation URL even on Stop so the user can check or continue the chat.
    if !conv_path.is_empty() && (res.stopped || !res.ok) {
        save_continuation(chat, "conversation link", |c| {
            keep_address(c, &conv_path, fresh_retry);
            // A text-only drop can retry in place with the partial text. The
            // old token does not cover tool results from an interrupted hop.
            if worked && res.usage_limit.is_none() {
                c.hollow_token = None;
            }
            if let Some(title) = best_title.as_deref() { c.save_gemini_title(title); }
            Ok(())
        });
    }

    if let Some(limit) = res.usage_limit {
        if let Some(r) = RUN.lock().unwrap()[slot].as_mut().filter(|r| r.turn == turn_id && r.tools.is_empty()) {
            r.ever_sent = false;
        }
        return Err((blocks, format!("{USAGE_LIMIT}{limit}")));
    }
    if res.stopped {
        return Err((blocks, STOPPED.into()));
    }
    let observed_model = best_model_name.as_deref().or(res.model_name.as_deref());
    if !chosen_model_name.is_empty() {
        if let Some(got) = observed_model {
            if !got.to_lowercase().starts_with(&chosen_model_name.to_lowercase())
                && !chosen_model_name.eq_ignore_ascii_case("Auto")
            {
                // Google's way of going on once the usage is used up.
                if got.to_lowercase().contains("flash-lite") {
                    account_note.get_or_insert(format!("Gemini answered this with {got}, not with {chosen_model_name}. It does that when the usage of an account is used up."));
                }
                // Only noted: one reply's model says nothing about the account's access (see
                // `hollow::fetch_catalog`).
                log::add(format!("chat: {chosen_model_name} chosen, Gemini answered with {got}"));
            }
        }
    }
    if !res.ok {
        let interrupted = (res.uplink_sent && !res.done && res.status_error.is_none())
            || res.status_error.as_deref().is_some_and(hollow::broke_off);
        if interrupted && !harness && res.consent_card.is_none() && saved_images.is_empty() {
            let rid = res.reply_id.as_deref();
            let prior = saved_chat.as_ref().and_then(|c| c.hollow_reply_id.as_deref());
            let current = rid.is_some() && rid != prior && rid != req.parent_response_id.as_deref();
            let original = (rid.is_none() && page.is_main() && cards_answered == 0).then_some(full_prompt.as_str());
            if let Some(cid) = res.conversation_id.as_deref().filter(|_| current || original.is_some()) {
                let partial = if hop_was_empty { "" } else { res.partial.as_deref().unwrap_or(&res.text) };
                let saved = match res.history {
                    Some(saved) => saved,
                    None => tokio::select! {
                        biased;
                        _ = wait_for_stop(turn_id) => return Err((blocks, STOPPED.into())),
                        answer = hollow::saved_reply(app, cid, rid, original, partial) => answer,
                    },
                };
                match saved {
                    hollow::SavedReply::Answer(text) => {
                        // History proves the answer, not a new continuation token.
                        if !worked {
                            save_continuation(chat, "recovered answer", |c| { c.hollow_token = None; Ok(()) });
                        }
                        if let Some(r) = RUN.lock().unwrap()[slot].as_mut().filter(|r| r.turn == turn_id) {
                            r.trace.recovered_answer = true;
                        }
                        return Ok((crate::gemini::blocks::markdown_to_blocks(&text), conv_path));
                    }
                    hollow::SavedReply::Unfinished(1..) | hollow::SavedReply::Card => return Err((blocks,
                        hollow::UNFINISHED.into())),
                    hollow::SavedReply::Unsupported => return Err((blocks,
                        "Gemini saved a reply that Progravity could not display. Check the conversation in Gemini before continuing.".into())),
                    _ => {}
                }
            }
        }
        return Err((
            blocks,
            res.status_error.unwrap_or_else(|| "Gemini did not finish the reply.".into()),
        ));
    }

    // Persist continuation token, latest reply id, next turn index, Gemini auto-title, and full model+level label.
    let next_turn_index = final_turn_index.saturating_add(1);
    save_continuation(chat, "continuation", |c| {
        if let Some(tok) = best_token.as_ref().or(res.continuation_token.as_ref()) {
            c.hollow_token = Some(tok.clone());
        }
        if let Some(rid) = best_reply_id.as_ref().or(res.reply_id.as_ref()) {
            c.hollow_reply_id = Some(rid.clone());
        }
        c.hollow_turn_index = next_turn_index;
        c.turn_choice = Some(json!({
            "mode": choice.and_then(|v| v.get("mode")).cloned().unwrap_or(Value::Null),
            "level": choice.and_then(|v| v.get("level")).cloned().unwrap_or(Value::Null),
        }));
        if let Some(title) = best_title.as_deref().or(res.chat_title.as_deref()) {
            c.save_gemini_title(title);
        }
        let label_model = observed_model.or_else(|| (!chosen_model_name.is_empty()).then_some(chosen_model_name.as_str()));
        if let Some(m) = label_model {
            let full_model = if !chosen_level_name.is_empty()
                && !m.to_lowercase().contains(&chosen_level_name.to_lowercase())
            {
                format!("{m} {chosen_level_name}")
            } else {
                m.to_string()
            };
            if let Ok(reply) = c.reply(&msg) {
                reply.mode = Some(format!("{full_model} · {}", permission.label()));
            }
        }
        if skills {
            if let Ok(reply) = c.reply(&msg) { reply.skills = true; }
        }
        if let (Some(note), Ok(reply)) = (account_note, c.reply(&msg)) {
            reply.account_note = Some(reply.account_note.take().map_or_else(|| note.clone(), |before| format!("{before} {note}")));
        }
        if !web_turn.is_empty() {
            if let Ok(reply) = c.reply(&msg) {
                reply.sources = web_turn.sources.clone();
                reply.searched = web_turn.searched.clone();
                reply.searches = web_turn.searches;
            }
        }
        Ok(())
    });

    Ok((blocks, conv_path))
}

/// The first conversation a chat's reply shows is the chat's own. A retry that starts a new one on
/// purpose (`replace`) moves the chat there, where the work is, without the old one's continuation.
pub(super) fn keep_address(c: &mut store::Chat, path: &str, replace: bool) {
    if c.url.is_some() {
        if !replace || c.url.as_deref() == Some(path) { return; }
        c.starts_over();
    }
    c.url = Some(path.into());
}

/// Where the next turn continues. An atomic save rolls the change back when the file cannot be
/// written, so a later transcript save would keep the old token and the next turn would branch
/// from an earlier reply (repo review 2026-12-12). Keep it in memory, so the next successful save
/// writes it, and log the failed write.
pub(super) fn save_continuation(chat: &str, what: &str, f: impl FnOnce(&mut store::Chat) -> Result<(), String>) {
    if let Err(e) = store::update_chat(chat, f) {
        log::add(format!("chat: the {what} was kept in memory but not saved yet: {e}"));
    }
}

/// The type Gemini is told a file has, by its extension, as a browser would name it. A file
/// sent as `application/octet-stream` reaches Gemini but cannot be opened ("could not be opened
/// in this message", a 269 MB MP4 on 2026-12-14), so every kind Gemini takes is named here:
/// images, video, audio, documents, spreadsheets, and text and code.
pub(crate) fn mime_for_attachment(name: &str, image: bool) -> &'static str {
    let ext = std::path::Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "mp4" => "video/mp4",
        "m4v" => "video/x-m4v",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "mpeg" | "mpg" => "video/mpeg",
        "3gp" => "video/3gpp",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" => "audio/mp4",
        "aif" | "aiff" => "audio/aiff",
        "pdf" => "application/pdf",
        "doc" | "dot" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "dotx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "rtf" => "application/rtf",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "xml" => "text/xml",
        "txt" | "md" | "log" | "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx"
        | "py" | "rs" | "go" | "java" | "kt" | "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "rb" | "php" | "swift" | "sql"
        | "sh" | "ps1" | "bat" | "r" | "m" | "ipynb" | "tex" => "text/plain",
        _ if image => "image/png",
        _ => "application/octet-stream",
    }
}

/// The type Gemini is told an open file has: by its name, or, when the name says nothing (Dockerfile,
/// .svelte, .diff, no extension at all), plain text if it starts as text. `file` is back at its start.
pub(crate) fn mime_of(name: &str, image: bool, file: &mut (impl std::io::Read + std::io::Seek)) -> std::io::Result<&'static str> {
    use std::io::Read;
    let mime = mime_for_attachment(name, image);
    if mime != "application/octet-stream" { return Ok(mime); }
    let mut start = Vec::with_capacity(TEXT_SAMPLE);
    file.rewind()?;
    file.by_ref().take(TEXT_SAMPLE as u64).read_to_end(&mut start)?;
    file.rewind()?;
    Ok(if starts_as_text(&start) { "text/plain" } else { mime })
}

pub(super) const TEXT_SAMPLE: usize = 8 * 1024;

/// Whether a file's first bytes are text: UTF-8 without a zero byte. The last character may be cut.
pub(super) fn starts_as_text(start: &[u8]) -> bool {
    !start.is_empty() && !start.contains(&0)
        && std::str::from_utf8(start).map_or_else(|e| e.error_len().is_none() && start.len() == TEXT_SAMPLE, |_| true)
}

#[cfg(test)]
#[test]
pub(super) fn a_file_whose_name_says_nothing_goes_as_text_when_it_is_text() {
    use std::io::{Cursor, Read};
    let mime = |name: &str, bytes: &[u8]| {
        let mut file = Cursor::new(bytes.to_vec());
        let mime = mime_of(name, false, &mut file).unwrap();
        let mut rest = vec![];
        file.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, bytes, "the upload still starts at the first byte");
        mime
    };
    for name in ["Dockerfile", "App.svelte", "fix.diff", "log.jsonl", "Cargo.lock", "LICENSE"] {
        assert_eq!(mime(name, b"FROM node:22\n"), "text/plain", "{name}");
        assert_eq!(crate::gemini::hollow::file_kind("text/plain", name), 3, "{name}");
    }
    let cut = format!("{}\u{e9}", "x".repeat(TEXT_SAMPLE - 1));
    assert_eq!(mime("notes", cut.as_bytes()), "text/plain", "the sample ends inside a character");
    assert_eq!(mime("blob", b"PK\x03\x04\0\0"), "application/octet-stream");
    assert_eq!(mime("blob", b"\xff\xfe\xfd"), "application/octet-stream");
    assert_eq!(mime("empty", b""), "application/octet-stream");
    assert_eq!(mime("clip.mp4", b"text"), "video/mp4", "a known name decides");
}

#[cfg(test)]
#[test]
pub(super) fn every_kind_of_file_gemini_takes_is_sent_with_its_type() {
    for (name, mime) in [
        ("clip.MP4", "video/mp4"), ("a.mov", "video/quicktime"), ("a.webm", "video/webm"), ("song.mp3", "audio/mpeg"),
        ("memo.m4a", "audio/mp4"), ("photo.HEIC", "image/heic"), ("scan.bmp", "image/bmp"), ("report.pdf", "application/pdf"),
        ("notes.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        ("sheet.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"), ("data.csv", "text/csv"),
        ("main.py", "text/plain"), ("lib.rs", "text/plain"), ("README.md", "text/plain"), ("blob.bin", "application/octet-stream"),
    ] {
        assert_eq!(mime_for_attachment(name, false), mime, "{name}");
    }
    assert_eq!(mime_for_attachment("pasted", true), "image/png", "a pasted image without a known extension");
}