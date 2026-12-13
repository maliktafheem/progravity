//! Developer-only loopback bridge to drive the hidden Gemini engine from a shell.
//! Enabled only when PROGRAVITY_DEV_BRIDGE_TOKEN is set (debug builds only).
use axum::{extract::State, http::{HeaderMap, StatusCode}, routing::post, Json, Router};
use serde_json::{json, Value};
use tauri::AppHandle;

#[derive(Clone)]
struct Ctx { app: AppHandle, token: String }

pub fn start(app: AppHandle) {
    let Ok(token) = std::env::var("PROGRAVITY_DEV_BRIDGE_TOKEN") else { return };
    if token.len() < 24 { eprintln!("dev bridge: token too short"); return; }
    tauri::async_runtime::spawn(async move {
        let ctx = Ctx { app, token };
        let router = Router::new()
            .route("/eval", post(eval))
            .route("/visible", post(visible))
            .route("/log", axum::routing::get(get_log))
            .route("/cdp", post(raw_cdp))
            .route("/click", post(click))
            .route("/page", post(page))
            .route("/restart", post(restart));
        let router = router.route("/experiment", post(experiment));
        let router = router.with_state(ctx);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:47321").await.expect("dev bridge bind");
        eprintln!("dev bridge on 127.0.0.1:47321");
        axum::serve(listener, router).await.ok();
    });
}

fn authorized(ctx: &Ctx, headers: &HeaderMap) -> bool {
    headers.get("x-token").and_then(|v| v.to_str().ok()) == Some(ctx.token.as_str())
}

async fn eval(State(ctx): State<Ctx>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({"error": "token"}))); }
    let expr = body.get("expression").and_then(|v| v.as_str()).unwrap_or("").to_string();
    match crate::gemini::eval(&ctx.app, expr, None).await {
        Ok(v) => (StatusCode::OK, Json(json!({"value": v}))),
        Err(e) => (StatusCode::OK, Json(json!({"error": e}))),
    }
}

async fn raw_cdp(State(ctx): State<Ctx>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({}))); }
    let method = body.get("method").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let params = body.get("params").cloned().unwrap_or(json!({}));
    let window = body.get("window").and_then(|v| v.as_str()).unwrap_or("gemini");
    match crate::gemini::cdp_in(&ctx.app, window, method, params).await {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => (StatusCode::OK, Json(json!({ "error": e }))),
    }
}

async fn click(State(ctx): State<Ctx>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({}))); }
    let (x, y) = (body["x"].as_f64().unwrap_or(0.0), body["y"].as_f64().unwrap_or(0.0));
    match crate::gemini::click_at(&ctx.app, x, y).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => (StatusCode::OK, Json(json!({ "error": e }))),
    }
}

async fn get_log(State(ctx): State<Ctx>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({}))); }
    (StatusCode::OK, Json(json!(crate::log::snapshot())))
}

/// The engine page's state, for memory measurements: {"state": "active" | "hidden" | "low" | "suspended"}.
async fn page(State(ctx): State<Ctx>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    use crate::gemini::PageState;
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({}))); }
    let state = match body["state"].as_str() {
        Some("active") => PageState::Active, Some("hidden") => PageState::Hidden,
        Some("low") => PageState::Low, Some("suspended") => PageState::Suspended,
        _ => return (StatusCode::OK, Json(json!({ "error": "unknown state" }))),
    };
    (StatusCode::OK, Json(match crate::gemini::set_page_state(&ctx.app, state).await {
        Ok(()) => json!({ "ok": true }), Err(e) => json!({ "error": e }),
    }))
}

/// Restart as Settings does (the UI's window cannot be driven without a DevTools port, and that
/// port's environment variable would give both instances the same browser arguments).
async fn restart(State(ctx): State<Ctx>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({}))); }
    (StatusCode::OK, Json(match crate::api::app_restart(ctx.app.clone()).await {
        Ok(()) => json!({ "ok": true }), Err(e) => json!({ "error": e }),
    }))
}

/// Actions for the hollow-host and media experiments (PROGRAVITY_EXPERIMENT).
async fn experiment(State(ctx): State<Ctx>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    if !authorized(&ctx, &headers) { return (StatusCode::FORBIDDEN, Json(json!({}))); }
    let action = body["action"].as_str().unwrap_or("");
    (StatusCode::OK, Json(crate::experiment::act(&ctx.app, action, &body).await.unwrap_or_else(|e| json!({ "error": e }))))
}

async fn visible(State(ctx): State<Ctx>, headers: HeaderMap, Json(body): Json<Value>) -> StatusCode {
    if !authorized(&ctx, &headers) { return StatusCode::FORBIDDEN; }
    let v = body.get("visible").and_then(|v| v.as_bool()).unwrap_or(false);
    let _ = crate::gemini::open(&ctx.app, v).await;
    StatusCode::NO_CONTENT
}
