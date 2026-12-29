//! Public HTTPS address for the local server via a Cloudflare quick tunnel (no account needed).
use crate::{log, startup::{self, Reason}};
use crate::gemini::hollow::append_hollow_log;
use tauri::{AppHandle, Manager};
use std::{path::{Path, PathBuf}, process::Stdio, sync::Mutex, time::Duration};
use tokio::{io::{AsyncBufReadExt, BufReader}, process::{Child, Command}};

static CHILD: Mutex<Option<Child>> = Mutex::new(None);

fn bundled_path(resource_dir: &Path) -> Result<PathBuf, &'static str> {
    if !resource_dir.is_absolute() {
        return Err("The app resource directory is not absolute");
    }
    Ok(resource_dir.join("bin").join("cloudflared.exe"))
}

/// The bundled cloudflared, by its exact path in every build: never one from PATH.
pub fn command(app: &AppHandle) -> Result<Command, Reason> {
    let resources = app.path().resource_dir().map_err(|_| Reason::CloudflaredMissing)?;
    let mut cmd = Command::new(bundled_path(&resources).map_err(|_| Reason::CloudflaredMissing)?);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    Ok(cmd)
}

/// Start cloudflared for `port`. Returns the public origin (https://<random>.trycloudflare.com)
/// and a task that finishes when cloudflared exits.
pub async fn start(app: &AppHandle, port: u16) -> Result<(String, tokio::task::JoinHandle<()>), Reason> {
    append_hollow_log("tunnel e1 connect");
    startup::work(app, startup::connection_step(app), "Getting a temporary address", 60);
    let mut cmd = command(app)?;
    let host = format!("127.0.0.1:{port}");
    cmd.args(["tunnel", "--no-autoupdate", "--url", &format!("http://{host}"), "--http-host-header", &host])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    // Without this a killed or crashed app leaves cloudflared running on Linux.
    // start runs on a tokio worker thread, which lives as long as the app.
    #[cfg(target_os = "linux")]
    unsafe { cmd.pre_exec(crate::shell::die_with_parent()); }
    let t0 = std::time::Instant::now();
    let mut child = crate::shell::create_process(|| cmd.spawn())
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Reason::CloudflaredMissing,
            _ => Reason::CloudflaredStartFailed,
        })?;
    // Without this a killed or crashed app leaves cloudflared running (fresh-user test 2026-12-13).
    #[cfg(windows)]
    if let Some(handle) = child.raw_handle() {
        if let Err(e) = crate::shell::end_with_app(handle) { log::add(format!("tunnel: job: {e}")); }
    }
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    *CHILD.lock().unwrap() = Some(child);
    // cloudflared's last lines before the address, in memory only, so a tunnel that closes or
    // never answers can say why. They are classified and dropped here, never logged or shown.
    let mut tail = Tail::default();
    let find = async {
        while let Ok(Some(line)) = lines.next_line().await {
            tail.push(&line);
            if let Some(i) = line.find("https://") {
                let url: String = line[i..].chars().take_while(|c| !c.is_whitespace() && *c != '|').collect();
                if url.ends_with(".trycloudflare.com") {
                    return Some((url, lines));
                }
            }
        }
        None
    };
    let found = tokio::time::timeout(Duration::from_secs(40), find).await;
    let (origin, mut rest) = match found {
        Ok(Some(found)) => found,
        Ok(None) => return Err(tail.classify().unwrap_or(Reason::TunnelClosed)),
        Err(_) => return Err(tail.classify().unwrap_or(Reason::TunnelUnavailable)),
    };
    drop(tail);
    // The URL is printed before the tunnel is registered, and a new address can take a few more
    // seconds to answer. Google refuses an address it cannot reach ("The MCP server could not be
    // reached"), so wait for the registration and then for our own server to answer from outside.
    startup::work(app, startup::connection_step(app), "Waiting for the temporary address", 60);
    let registered = async {
        while let Ok(Some(l)) = rest.next_line().await {
            if l.contains("Registered tunnel connection") { return true; }
        }
        false
    };
    let printed = t0.elapsed().as_secs_f32();
    let registered = tokio::time::timeout(Duration::from_secs(30), registered).await.unwrap_or(false);
    let after_register = t0.elapsed().as_secs_f32();
    startup::work(app, startup::connection_step(app), "Checking the temporary address from outside", 60);
    let reachable = reachable(&origin).await;
    // Outcomes with the times, so a failed step never reads like a measurement.
    log::add(format!(
        "tunnel: address after {printed:.1} s; {} after {after_register:.1} s; {} after {:.1} s",
        if registered { "registered" } else { "no registration seen" },
        if reachable { "reachable from outside" } else { "not reachable" },
        t0.elapsed().as_secs_f32()));
    if CHILD.lock().unwrap().as_mut().and_then(|child| child.try_wait().ok().flatten()).is_some() {
        return Err(Reason::TunnelClosed);
    }
    if !registered && !reachable { return Err(Reason::TunnelUnavailable); }
    // Keep draining stderr so the child never blocks; surface only errors.
    let exited = tokio::spawn(async move {
        while let Ok(Some(l)) = rest.next_line().await {
            if l.contains(" ERR ") { log::add("tunnel: cloudflared reported an error".into()); }
        }
        append_hollow_log("tunnel e1 drop");
    });
    append_hollow_log("tunnel e1 up");
    Ok((origin, exited))
}

/// The last few stderr lines of a cloudflared that has not printed its address yet. Memory only.
#[derive(Default)]
struct Tail(std::collections::VecDeque<String>);

impl Tail {
    const LINES: usize = 8;
    const LINE_BYTES: usize = 512;

    fn push(&mut self, line: &str) {
        if self.0.len() == Self::LINES { self.0.pop_front(); }
        let mut end = line.len().min(Self::LINE_BYTES);
        while !line.is_char_boundary(end) { end -= 1; }
        self.0.push_back(line[..end].to_owned());
    }

    fn classify(&self) -> Option<Reason> {
        classify(self.0.iter().map(String::as_str))
    }
}

/// Why cloudflared gave up before printing its address, from its last stderr lines, or None when
/// they do not say. Wording from cloudflared 2026.12.0 (the pinned version),
/// `cmd/cloudflared/tunnel/quick_tunnel.go`: a refused request prints "quick tunnel provisioning
/// failed with status 429" (`decodeQuickTunnelProvisioningResponse`); older versions failed to
/// parse Cloudflare's "error code: 1015" page; a request that never got an answer prints "failed
/// to request quick Tunnel: " and Go's network error (`RunQuickTunnel`), for example "dial tcp:
/// lookup api.trycloudflare.com: no such host" or, on Windows, "connectex: …".
fn classify<'a>(lines: impl Iterator<Item = &'a str> + Clone) -> Option<Reason> {
    let lower = |l: &str| l.to_ascii_lowercase();
    let limited = lines.clone().map(lower).any(|l| {
        l.contains("status 429") || l.contains("too many requests") || l.contains("error code: 1015")
            || (l.contains("429") && (l.contains("quick tunnel") || l.contains("trycloudflare")))
    });
    if limited { return Some(Reason::TunnelRateLimited); }
    const OFFLINE: [&str; 9] = [
        "no such host", "network is unreachable", "i/o timeout", "connection refused",
        "server misbehaving", "temporary failure in name resolution", "actively refused it",
        "unreachable network", "unreachable host",
    ];
    let offline = lines.map(lower).any(|l| OFFLINE.iter().any(|needle| l.contains(needle)));
    offline.then_some(Reason::TunnelNoNetwork)
}

/// True once `POST {origin}/mcp` gets our server's 401 through Cloudflare (not an edge error).
/// Uses native WinHTTP first (respects system proxies, no subprocess/PATH hijack), falling back to
/// Windows' absolute System32 `curl.exe` with DoH only when OS DNS negative-caching delays a brand-new
/// `*.trycloudflare.com` hostname.
async fn reachable(origin: &str) -> bool {
    tokio::time::timeout(Duration::from_secs(30), reachable_inner(origin)).await.unwrap_or(false)
}

async fn reachable_inner(origin: &str) -> bool {
    #[cfg(windows)]
    let url = format!("{origin}/mcp");
    let host = origin.strip_prefix("https://").unwrap_or(origin).split('/').next().unwrap_or("");
    #[cfg(windows)]
    let sys_curl = std::env::var_os("SystemRoot")
        .map(|r| std::path::PathBuf::from(r).join("System32").join("curl.exe"))
        .filter(|p| p.is_file());
    for attempt in 0..16 {
        // On Windows, try System32 curl.exe with DoH first on attempts 0..2 so querying a brand-new
        // trycloudflare subdomain before propagation never negatively poisons the OS DNS cache.
        #[cfg(windows)]
        if let Some(curl) = &sys_curl {
            let mut c = Command::new(curl);
            c.args(["-s", "-o", "NUL", "-w", "%{http_code}", "-X", "POST",
                    "--max-time", "5", "--doh-url", "https://1.1.1.1/dns-query", &url])
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
                .creation_flags(0x0800_0000)
                .kill_on_drop(true);
            if let Ok(child) = crate::shell::create_process(|| c.spawn()) {
                if tokio::time::timeout(Duration::from_secs(6), child.wait_with_output()).await
                    .is_ok_and(|res| res.is_ok_and(|out| out.stdout == b"401"))
                {
                    return true;
                }
            }
        }
        // Native WinHTTP respects corporate proxies and works when DoH to 1.1.1.1 is blocked.
        if !host.is_empty() && (cfg!(not(windows)) || attempt >= 1) {
            let h = host.to_owned();
            if let Ok(Ok(Ok((status, _)))) = tokio::time::timeout(
                Duration::from_secs(6),
                tokio::task::spawn_blocking(move || crate::winhttp::request("POST", &h, "/mcp", "", &[])),
            ).await {
                if status == 401 { return true; }
            }
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    false
}

/// Seconds before the automatic retry after `reason`: a rate limit gets a minute, so retries do
/// not keep Cloudflare's limit going.
pub fn retry_pause(reason: Reason) -> u64 {
    if reason == Reason::TunnelRateLimited { 60 } else { 15 }
}

pub fn running() -> bool {
    CHILD.lock().unwrap().as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
}

pub fn stop() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        let _ = c.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tunnel_that_closed_early_says_why_from_cloudflareds_last_lines() {
        let says = |lines: &[&str]| classify(lines.iter().copied());
        let ts = "2026-12-13T09:14:29Z";
        assert_eq!(says(&[
            &format!("{ts} INF Requesting new quick Tunnel on trycloudflare.com..."),
            &format!("{ts} ERR Error unmarshaling QuickTunnel response: error=\"quick tunnel provisioning failed with status 429\""),
        ]), Some(Reason::TunnelRateLimited));
        assert_eq!(says(&[&format!(r#"{ts} ERR failed to request quick Tunnel: 429 Too Many Requests"#)]), Some(Reason::TunnelRateLimited));
        assert_eq!(says(&[&format!(r#"{ts} ERR failed to unmarshal quick Tunnel: invalid character 'e' looking for beginning of value (error code: 1015)"#)]), Some(Reason::TunnelRateLimited));
        for offline in [
            r#"failed to request quick Tunnel: Post "https://api.trycloudflare.com/tunnel": dial tcp: lookup api.trycloudflare.com: no such host"#,
            r#"failed to request quick Tunnel: Post "https://api.trycloudflare.com/tunnel": dial tcp 104.16.230.132:443: i/o timeout"#,
            r#"failed to request quick Tunnel: Post "https://api.trycloudflare.com/tunnel": dial tcp 104.16.230.132:443: connectex: No connection could be made because the target machine actively refused it."#,
            r#"failed to request quick Tunnel: Post "https://api.trycloudflare.com/tunnel": dial tcp 104.16.230.132:443: connectex: A socket operation was attempted to an unreachable network."#,
            r#"failed to request quick Tunnel: Post "https://api.trycloudflare.com/tunnel": dial tcp: connect: network is unreachable"#,
            r#"dial tcp: lookup api.trycloudflare.com on 127.0.0.53:53: server misbehaving"#,
        ] {
            assert_eq!(says(&[&format!("{ts} ERR {offline}")]), Some(Reason::TunnelNoNetwork), "{offline}");
        }
        // A rate limit wins over a network word on an earlier line.
        assert_eq!(says(&["dial tcp: i/o timeout", "quick tunnel provisioning failed with status 429"]), Some(Reason::TunnelRateLimited));
        // Anything else keeps the caller's reason; a 429 in a timestamp or port alone is not a limit.
        assert_eq!(says(&[&format!("{ts} INF Thank you for trying Cloudflare Tunnel."), "quick tunnel provisioning failed with status 500"]), None);
        assert_eq!(says(&["2026-12-13T14:29:00Z INF Version 2026.12.0", "listening on 127.0.0.1:4290"]), None);
        assert_eq!(says(&[]), None);
    }

    #[test]
    fn the_tail_keeps_only_the_last_short_lines() {
        let mut tail = Tail::default();
        tail.push("failed to request quick Tunnel: dial tcp: lookup api.trycloudflare.com: no such host");
        for n in 0..Tail::LINES { tail.push(&format!("line {n}")); }
        assert_eq!(tail.0.len(), Tail::LINES);
        assert_eq!(tail.classify(), None, "the oldest line was dropped");
        tail.push(&"é".repeat(Tail::LINE_BYTES));
        assert!(tail.0.back().unwrap().len() <= Tail::LINE_BYTES, "cut on a character boundary");
    }

    #[test]
    fn the_new_tunnel_reasons_retry_with_plain_text_and_stable_codes() {
        for (reason, code, says) in [
            (Reason::TunnelRateLimited, "tunnel_rate_limited", "no new temporary address"),
            (Reason::TunnelNoNetwork, "tunnel_no_network", "could not reach Cloudflare"),
        ] {
            assert!(reason.retryable());
            assert!(reason.detail().contains(says));
            assert_eq!(serde_json::to_value(reason).unwrap(), code);
            let state = format!("{:?}", startup::DiagnosticState::Failed(reason));
            assert!(!state.contains(' ') && state.starts_with("Failed(Tunnel"), "diagnostics carry the code only: {state}");
        }
        assert_eq!(retry_pause(Reason::TunnelRateLimited), 60);
        assert_eq!(retry_pause(Reason::TunnelNoNetwork), 15);
        assert_eq!(retry_pause(Reason::TunnelClosed), 15);
    }

    #[cfg(windows)]
    #[test]
    fn resolves_cloudflared_from_the_app_resources() {
        for resources in [r"C:\work tree\target\debug", r"C:\Program Files\Progravity"] {
            assert_eq!(
                bundled_path(Path::new(resources)),
                Ok(PathBuf::from(format!(r"{resources}\bin\cloudflared.exe")))
            );
        }
        assert!(bundled_path(Path::new("relative")).is_err());
    }
}
