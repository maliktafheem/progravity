//! Local support report. Only explicitly selected scalars and codes reach the formatter.
use crate::{
    api::Settings,
    chat::Permission,
    log::{self, Event},
    server, startup,
};
use std::{fmt::Write, io, process::Stdio, time::Duration};
use tauri::{AppHandle, Manager, Webview};
use tokio::io::AsyncReadExt;

const REPORT_LIMIT: usize = 8 * 1024;

#[tauri::command]
pub async fn diagnostic_report(app: AppHandle, webview: Webview) -> Result<String, String> {
    crate::attach::main_only(&webview)?;
    let cloudflared = cloudflared(&app).await;
    let runtime = tauri::webview_version()
        .ok()
        .and_then(|text| version(text.split_ascii_whitespace().next()?));
    let mut report = format!(
        "Progravity {} ({})\nWindows version and build: {}\nWebView2 runtime: {}\ncloudflared: {}\n",
        env!("CARGO_PKG_VERSION"), env!("PROGRAVITY_BUILD_PROFILE"),
        windows_version().as_deref().unwrap_or("unknown"),
        runtime.as_deref().unwrap_or("unknown"), cloudflared,
    );
    let connection = app.try_state::<server::Shared>().map(|state| {
        let state = state.lock().unwrap();
        let entries_up = state.live.iter().filter(|e| e.origin.is_some()).count();
        Connection::from_saved(
            &state.saved,
            state.live.first().and_then(|entry| entry.relay_version),
            entries_up,
        )
    });
    let steps = startup::diagnostics(&app.state::<startup::Startup>());
    let mode = crate::chat::diagnostic_mode();
    let events = log::diagnostics();
    let settings = crate::api::loaded_settings();
    let crash = crate::crash::read_sanitized();
    let hollow_tail = read_hollow_log_tail();
    write_app_state(
        &mut report,
        connection,
        settings.as_ref(),
        &steps,
        mode,
        &events,
        crash.as_deref(),
        hollow_tail.as_deref(),
    );
    Ok(report)
}

struct Connection {
    stable: bool,
    relay_version: Option<u32>,
    accounts: usize,
    token_kept: bool,
    entries_linked: usize,
    entries_up: usize,
}

impl Connection {
    fn from_saved(saved: &server::Saved, relay_version: Option<u32>, entries_up: usize) -> Self {
        let entries_linked = saved
            .entries()
            .filter(|e| e.relay.as_ref().is_some_and(|r| r.linked.is_some()))
            .count();
        Self {
            stable: saved.entry(0).relay.is_some(),
            relay_version,
            accounts: saved.accounts().count(),
            token_kept: saved.relay_credential.is_some(),
            entries_linked,
            entries_up,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn write_app_state(
    report: &mut String,
    connection: Option<Connection>,
    settings: Option<&Settings>,
    steps: &[(startup::Step, startup::DiagnosticState, u128); 5],
    active_mode: Option<Permission>,
    events: &[(u64, Event)],
    last_crash: Option<&str>,
    hollow_tail: Option<&str>,
) {
    if let Some(connection) = connection {
        let kind = if connection.stable {
            "stable address"
        } else {
            "temporary address"
        };
        writeln!(
            report,
            "Connection: {kind}\nAccounts: {}\nEntries: {} linked, {} active (max {})",
            connection.accounts, connection.entries_linked, connection.entries_up, server::MAX_ENTRIES
        )
        .unwrap();
        writeln!(report, "Cloudflare token kept: {}", if connection.token_kept { "yes" } else { "no" }).unwrap();
        if connection.stable {
            let running = connection.relay_version.map(|n| n.to_string());
            writeln!(
                report,
                "Relay script: {} (shipped: {})",
                running.as_deref().unwrap_or("unknown"),
                crate::relay::VERSION
            )
            .unwrap();
        }
    } else {
        report.push_str("Connection: unknown\nAccounts: unknown\n");
    }
    report.push_str("\nStartup steps (last change in ms from startup or reset)\n");
    for (step, state, elapsed) in steps {
        writeln!(report, "{step:?}: {state:?} at {elapsed} ms").unwrap();
    }

    let mut turns = 0;
    let mut tools = 0;
    let mut failures = 0;
    let mut last_mode = None;
    for (_, event) in events {
        match *event {
            Event::Turn { mode, main, failed } => {
                turns += 1;
                failures += usize::from(failed);
                if main {
                    last_mode = Some(mode);
                }
            }
            Event::Tool { failed } => {
                tools += 1;
                failures += usize::from(failed);
            }
            _ => {}
        }
    }
    writeln!(
        report,
        "\nMain turn mode (active or last recent): {}",
        active_mode.or(last_mode).map_or("none", Permission::label)
    )
    .unwrap();
    if let Some(settings) = settings {
        let compact_at = settings
            .compact_at
            .filter(|n| (50_000..=900_000).contains(n));
        writeln!(report, "Settings: hardware acceleration={}, keep awake={}, after a reply={}, simultaneous subagents={}, automatic account switch={}",
            settings.hardware_acceleration, settings.keep_awake, settings.awake_after.map_or_else(|| "until it ends".into(), |m| format!("{m} min")), settings.subagents.clamp(1, crate::api::MAX_SUBAGENTS), settings.auto_switch_account).unwrap();
        writeln!(report, "Reply notifications={:?}, approval notifications={}, question notifications={}, context handoff tokens={}",
            settings.notifications.replies, settings.notifications.approvals, settings.notifications.questions,
            compact_at.map_or_else(|| "off".into(), |n| n.to_string())).unwrap();
    } else {
        report.push_str("Settings: unknown\n");
    }
    if let Some(crash) = last_crash.filter(|s| !s.is_empty()) {
        report.push_str("\nLast crash breadcrumb\n");
        report.push_str(crash);
        report.push('\n');
    }
    if let Some(tail) = hollow_tail.filter(|s| !s.is_empty()) {
        report.push_str("\nRecent engine log (sanitized)\n");
        report.push_str(tail);
    }
    writeln!(
        report,
        "\nRecent log counts: completed turns={turns}, tool calls={tools}, failures={failures}"
    )
    .unwrap();
    report.push_str("\nRecent app log (UTC, diagnostic codes)\n");
    append_log(report, events);
}

/// Read the last few allowlisted non-secret diagnostic lines from hollow.log (never raw errors,
/// URLs, paths, or tokens).
fn read_hollow_log_tail() -> Option<String> {
    let path = crate::store::data_dir().ok()?.join("hollow.log");
    let text = std::fs::read_to_string(path).ok()?;
    sanitize_hollow_tail(&text)
}

fn sanitize_hollow_tail(text: &str) -> Option<String> {
    let mut kept = Vec::new();
    for line in text.lines().rev() {
        let Some((ts, msg)) = line.split_once(' ') else { continue };
        if !ts.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'T' | b'Z' | b'.')) {
            continue;
        }
        let msg = msg.trim();
        let allowed = msg.starts_with("relay e")
            || msg.starts_with("crash: ")
            || msg.starts_with("update check ")
            || msg.starts_with("step ");
        if !allowed || msg.contains("http") || msg.contains(":\\") || msg.contains('/') || msg.contains('@') {
            continue;
        }
        let clean: String = msg
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '=' | '_' | '-' | '.' | ':' | '(' | ')'))
            .take(100)
            .collect();
        if clean.is_empty() { continue; }
        kept.push(format!("{ts} {clean}\n"));
        if kept.len() >= 10 { break; }
    }
    if kept.is_empty() { return None; }
    kept.reverse();
    Some(kept.concat())
}

fn append_log(report: &mut String, events: &[(u64, Event)]) {
    let mut lines = Vec::new();
    let mut remaining = REPORT_LIMIT.saturating_sub(report.len());
    for &(ms, event) in events.iter().rev() {
        let code = match event {
            Event::Code(code) => format!("{code:?}"),
            Event::Startup(step, state) => format!("Startup {step:?} {state:?}"),
            Event::Fatal(reason) => format!("StartupFatal({reason:?})"),
            Event::Turn { failed, .. } => if failed { "TurnFailed" } else { "TurnFinished" }.into(),
            Event::Tool { failed } => if failed { "ToolFailed" } else { "ToolFinished" }.into(),
        };
        let line = format!("{} {code}\n", log::timestamp(ms));
        let Some(left) = remaining.checked_sub(line.len()) else {
            break;
        };
        remaining = left;
        lines.push(line);
    }
    for line in lines.iter().rev() {
        report.push_str(line);
    }
}

#[cfg(windows)]
fn windows_version() -> Option<String> {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    if unsafe { RtlGetVersion(&mut info) }.0 != 0 {
        return None;
    }
    Some(format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    ))
}

#[cfg(not(windows))]
fn windows_version() -> Option<String> {
    None
}

/// A bounded numeric version is the only part of external version output we can share.
fn version(text: &str) -> Option<String> {
    if text.len() > 23 {
        return None;
    } // Up to four five-digit components.
    let parts: Vec<u16> = text
        .split('.')
        .map(|part| {
            if part.is_empty() || part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        })
        .collect::<Option<_>>()?;
    (3..=4).contains(&parts.len()).then(|| {
        parts
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(".")
    })
}

fn cloudflared_version(output: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(output).ok()?;
    let value = text
        .strip_prefix("cloudflared version ")?
        .split_ascii_whitespace()
        .next()?;
    version(value)
}

async fn cloudflared(app: &AppHandle) -> String {
    let Ok(mut command) = crate::tunnel::command(app) else { return "unavailable".into() };
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let child = crate::shell::create_process(|| command.spawn());
    let mut child = match child {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return "unavailable".into(),
        Err(_) => return "unknown (could not start)".into(),
    };
    let output = tokio::time::timeout(Duration::from_secs(2), async {
        let mut bytes = Vec::new();
        child
            .stdout
            .take()?
            .take(256)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        child.wait().await.ok()?.success().then_some(())?;
        cloudflared_version(&bytes)
    })
    .await;
    match output {
        Ok(Some(version)) => format!("available ({version})"),
        _ => "available (version unknown)".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Code;
    use serde_json::json;

    #[test]
    fn report_selects_only_allowed_settings_connection_state_and_codes() {
        let saved: server::Saved = serde_json::from_value(json!({
            "client_id": "private-client-id",
            "client_secret": "private-client-secret",
            "refresh_hashes": ["private-refresh-token"],
            "access_hashes": [["private-access-token", 1]],
            "recovery_hash": "private-recovery-token",
            "relay_credential": { "token": "private-cloudflare-token", "account": "private-cloudflare-account" },
            "relay": {
                "origin": "https://relay.private-subdomain.workers.dev",
                "secret": "private-relay-secret",
                "linked": "https://relay.private-subdomain.workers.dev/mcp",
                "title": "private relay title"
            },
            "account": {
                "id": "private-account-id",
                "label": "private account label",
                "googleName": "Private Google Name",
                "googleEmail": "worker@private.test",
                "createdAt": 0, "lastUsedAt": 0
            }
        }))
        .unwrap();
        let settings = Settings {
            keep_awake: false,
            ..Settings::default()
        };
        let steps = [
            (startup::Step::Connection, startup::DiagnosticState::Done, 50),
            (startup::Step::Engine, startup::DiagnosticState::Done, 100),
            (
                startup::Step::Signin,
                startup::DiagnosticState::NeedsUser(startup::Reason::SignInRequired),
                200,
            ),
            (startup::Step::Tools, startup::DiagnosticState::Failed(startup::Reason::TunnelClosed), 300),
            (startup::Step::Models, startup::DiagnosticState::Waiting, 0),
        ];
        let events = [
            (1, Event::Code(Code::StoreRestored)),
            (
                2,
                Event::Startup(startup::Step::Tools, startup::DiagnosticState::Failed(startup::Reason::TunnelClosed)),
            ),
            (
                3,
                Event::Turn {
                    mode: Permission::Ask,
                    main: true,
                    failed: false,
                },
            ),
            (4, Event::Tool { failed: true }),
        ];
        let mut report = String::new();
        write_app_state(
            &mut report,
            Some(Connection::from_saved(&saved, Some(2), 1)),
            Some(&settings),
            &steps,
            None,
            &events,
            Some("kind=panic\nversion=1.4.0\nlocation=chat.rs:10:2"),
            sanitize_hollow_tail("2026-12-29T00:00:00Z relay e1 drop why=heartbeat_timeout\n2026-12-29T00:00:01Z private https://secret.example/x\n").as_deref(),
        );
        for expected in [
            "Connection: stable address",
            "Accounts: 1",
            "Entries: 1 linked, 1 active (max 16)",
            "Relay script: 2",
            "Cloudflare token kept: yes",
            "NeedsUser(SignInRequired) at 200 ms",
            "Main turn mode (active or last recent): Ask first",
            "keep awake=false",
            "kind=panic",
            "relay e1 drop why=heartbeat_timeout",
            "completed turns=1, tool calls=1, failures=1",
            "StoreRestored",
            "Startup Tools Failed(TunnelClosed)",
        ] {
            assert!(report.contains(expected), "missing {expected}");
        }
        for secret in [
            "private",
            "worker@private.test",
            "Private Google Name",
            "workers.dev",
            "secret.example",
        ] {
            assert!(!report.contains(secret));
        }
    }

    #[test]
    fn version_probes_keep_only_numeric_versions() {
        #[cfg(windows)]
        assert!(windows_version().is_some_and(|build| version(&build).is_some()));
        assert_eq!(version("145.0.3800.99").as_deref(), Some("145.0.3800.99"));
        assert_eq!(
            cloudflared_version(b"cloudflared version 2026.12.0 (built private-data)\r\n")
                .as_deref(),
            Some("2026.12.0")
        );
        for invalid in [
            "145.0.3800.99/private",
            "145.0.3800.99@private.test",
            "1.2.3.4.5",
            "000000.2.3",
        ] {
            assert_eq!(version(invalid), None);
        }
        assert_eq!(cloudflared_version(b"arbitrary command stdout"), None);
    }

    #[test]
    fn log_tail_keeps_newest_complete_lines_within_byte_limit() {
        let mut report = "Header\n".to_owned();
        let mut events = vec![(1, Event::Fatal(startup::Reason::SavedStateLocked)); 399];
        events.push((2, Event::Code(Code::PageRecoveryFailed)));
        let steps = startup::diagnostics(&startup::Startup::new(0));
        write_app_state(&mut report, None, None, &steps, None, &events, None, None);
        assert!(report.len() <= REPORT_LIMIT);
        assert!(report.starts_with("Header\n"));
        assert!(report.contains("Connection: unknown\nAccounts: unknown\n"));
        assert!(report.contains("Settings: unknown\n"));
        assert!(report.ends_with("00:00:00.002 PageRecoveryFailed\n"));
        assert!(report.matches("StartupFatal").count() < 399);
    }
}
