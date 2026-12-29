//! Hollow-host and media checks through the debug bridge (`/experiment`).
//! Requires PROGRAVITY_EXPERIMENT.
use crate::gemini::hollow::{HollowTurnRequest, HOLLOW_LABEL};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

pub(crate) mod media;

pub fn enabled() -> bool {
    std::env::var_os("PROGRAVITY_EXPERIMENT").is_some()
}

/// Run a hollow-host or media check.
pub async fn act(app: &AppHandle, action: &str, body: &Value) -> Result<Value, String> {
    if !enabled() { return Err("PROGRAVITY_EXPERIMENT is not set".into()); }
    match action {
        "status" => Ok(json!({
            "hollow": app.get_webview_window(HOLLOW_LABEL).is_some(),
        })),
        "codes" => Ok(media::codes()),
        "hollow_open" => {
            crate::gemini::hollow::open(app).await?;
            Ok(json!({ "open": true }))
        }
        "hollow_close" => {
            let closed = crate::gemini::hollow::close(app).await?;
            Ok(json!({ "closed": closed }))
        }
        "hollow_bootstrap" => {
            crate::gemini::hollow::bootstrap(app).await
        }
        "hollow_status" => Ok(json!({
            "open": app.get_webview_window(HOLLOW_LABEL).is_some(),
        })),
        "hollow_turn" => {
            let req: HollowTurnRequest =
                serde_json::from_value(body.clone()).map_err(|e| format!("invalid hollow_turn body: {e}"))?;
            let bind_page: Option<bool> = serde_json::from_value(body["bindPage"].clone())
                .map_err(|e| format!("invalid hollow_turn body: {e}"))?;
            let res = crate::gemini::hollow::run_turn(app, req, bind_page).await?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "hollow_batchexecute" => {
            let rpc_id = body["rpcId"].as_str().ok_or("missing rpcId")?;
            let payload = body.get("payload").cloned().unwrap_or_else(|| json!([]));
            crate::gemini::hollow::batchexecute(
                app,
                rpc_id,
                payload,
                body["sourcePath"].as_str(),
                body["locale"].as_str(),
            )
            .await
        }
        "hollow_models" => {
            let models = crate::gemini::hollow::models(app).await?;
            Ok(json!({ "models": models }))
        }
        "hollow_models_menu" => {
            crate::gemini::hollow::models_menu(app, body["selected"].as_str()).await
        }
        "hollow_connectors" => {
            let apps = crate::gemini::hollow::connectors(app, body["locale"].as_str()).await?;
            Ok(json!({ "connectors": apps }))
        }
        "accounts" => serde_json::to_value(crate::accounts::snapshot(app)).map_err(|e| e.to_string()),
        "account_switch" => {
            crate::accounts::switch(app, body["id"].as_str().ok_or("missing id")?.to_string()).await?;
            serde_json::to_value(crate::accounts::snapshot(app)).map_err(|e| e.to_string())
        }
        "hollow_delete" => {
            crate::gemini::hollow::delete_conversation(app, body["path"].as_str().ok_or("missing path")?).await?;
            Ok(json!({ "deleted": true }))
        }
        "entries_hold" => {
            let n = body["count"].as_u64().ok_or("missing count")? as usize;
            crate::server::HOLD.store(n, std::sync::atomic::Ordering::Relaxed);
            crate::server::DEMAND.notify_one();
            Ok(json!({ "held": n }))
        }
        "entries_state" => {
            let state = app.state::<crate::server::Shared>();
            let entries = state.lock().unwrap().entries_state();
            Ok(json!({ "entries": entries }))
        }
        "hollow_usage" => {
            crate::gemini::hollow::usage(app).await
        }
        "hollow_botguard" => {
            crate::gemini::hollow::botguard_status(app).await
        }
        "hollow_config" => {
            Ok(crate::gemini::hollow::set_experiment_config(
                body["batchOfs01"].as_bool(),
            ))
        }
        "hollow_signed_in" => {
            let signed_in = crate::gemini::hollow::check_signed_in(app).await?;
            Ok(json!({ "signedIn": signed_in }))
        }
        "hollow_sleep" => {
            let idle_secs = body["idleSecs"].as_u64().unwrap_or(0);
            let slept = crate::gemini::hollow::sleep_if_idle(app, idle_secs).await?;
            Ok(json!({ "slept": slept }))
        }
        "hollow_look" => {
            use base64::Engine as _;
            let filename = body["filename"].as_str().unwrap_or("look.png");
            let mime = body["mime"].as_str().unwrap_or("image/png");
            let prompt = body["prompt"].as_str().ok_or("missing prompt")?;
            let bytes = if let Some(b64) = body["base64"].as_str() {
                base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|e| format!("invalid base64: {e}"))?
            } else if let Some(path) = body["path"].as_str() {
                std::fs::read(path).map_err(|e| format!("cannot read '{path}': {e}"))?
            } else {
                return Err("missing base64 or path".into());
            };
            let res = crate::gemini::hollow::look(
                app,
                filename,
                mime,
                &bytes,
                prompt,
                body["modeLabel"].as_str(),
                body["levelLabel"].as_str(),
            )
            .await?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "hollow_upload" => {
            use base64::Engine as _;
            let filename = body["filename"].as_str().unwrap_or("upload.bin");
            let mime = body["mime"].as_str().unwrap_or("application/octet-stream");
            let bytes = if let Some(b64) = body["base64"].as_str() {
                base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|e| format!("invalid base64: {e}"))?
            } else if let Some(path) = body["path"].as_str() {
                std::fs::read(path).map_err(|e| format!("cannot read '{path}': {e}"))?
            } else {
                return Err("missing base64 or path".into());
            };
            let len = bytes.len();
            let att = crate::gemini::hollow::upload_bytes(app, filename, mime, &bytes).await?;
            Ok(json!({
                "ok": true,
                "fileRef": att.file_ref,
                "filename": att.filename,
                "mime": att.mime,
                "bytes": len,
            }))
        }
        // Read-only: a research chat's plan or report state (research.rs).
        "research_read" => {
            let step = if body["plan"].as_bool() == Some(true) { "fetch_research_plan" } else { "fetch_research" };
            crate::gemini::hollow::run_step(app, step, json!({ "conversationId": body["conversationId"], "replyId": body["replyId"] })).await
        }
        "hollow_fetch_media" => {
            use base64::Engine as _;
            let url = body["url"].as_str().ok_or("missing url")?;
            let media = crate::gemini::hollow::fetch_media(app, url).await?;
            let raw = base64::engine::general_purpose::STANDARD
                .decode(&media.base64)
                .unwrap_or_default();
            let magic_png = raw.starts_with(b"\x89PNG\r\n\x1a\n");
            let magic_jpeg = raw.starts_with(&[0xff, 0xd8, 0xff]);
            let magic_webp = raw.len() >= 12 && &raw[..4] == b"RIFF" && &raw[8..12] == b"WEBP";
            let mut out = json!({
                "ok": media.ok,
                "status": media.status,
                "mime": media.mime,
                "bytes": media.bytes,
                "magicPng": magic_png,
                "magicJpeg": magic_jpeg,
                "magicWebp": magic_webp,
            });
            if body["includeBase64"].as_bool() == Some(true) {
                out["base64"] = json!(media.base64);
            }
            Ok(out)
        }
        _ => Err("unknown action".into()),
    }
}
