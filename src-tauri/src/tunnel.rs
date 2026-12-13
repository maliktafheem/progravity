//! Public HTTPS address for the local server via a Cloudflare quick tunnel (no account needed).
use crate::{log, startup::{self, Reason, Step}};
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

/// The bundled cloudflared (ADR 0017), by its exact path in every build: never one from PATH.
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
    startup::work(app, Step::Tools, "Starting the quick tunnel", 60);
    let mut cmd = command(app)?;
    let host = format!("127.0.0.1:{port}");
    cmd.args(["tunnel", "--no-autoupdate", "--url", &format!("http://{host}"), "--http-host-header", &host])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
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
    let find = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(i) = line.find("https://") {
                let url: String = line[i..].chars().take_while(|c| !c.is_whitespace() && *c != '|').collect();
                if url.ends_with(".trycloudflare.com") {
                    return Some((url, lines));
                }
            }
        }
        None
    };
    let (origin, mut rest) = tokio::time::timeout(Duration::from_secs(40), find).await
        .map_err(|_| Reason::TunnelUnavailable)?
        .ok_or(Reason::TunnelClosed)?;
    // The URL is printed before the tunnel is registered, and a new address can take a few more
    // seconds to answer. Google refuses an address it cannot reach ("The MCP server could not be
    // reached"), so wait for the registration and then for our own server to answer from outside.
    startup::work(app, Step::Tools, "Waiting for the quick tunnel to register", 60);
    let registered = async {
        while let Ok(Some(l)) = rest.next_line().await {
            if l.contains("Registered tunnel connection") { return true; }
        }
        false
    };
    let printed = t0.elapsed().as_secs_f32();
    let registered = tokio::time::timeout(Duration::from_secs(30), registered).await.unwrap_or(false);
    let after_register = t0.elapsed().as_secs_f32();
    startup::work(app, Step::Tools, "Checking the quick tunnel from outside", 60);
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
        log::add("tunnel: exited".into());
    });
    log::add(format!("tunnel ready: {origin}"));
    Ok((origin, exited))
}

/// True once `POST {origin}/mcp` gets our server's 401 through Cloudflare (not an edge error).
/// Uses the curl.exe that ships with Windows, so no HTTP client library is needed. DNS goes over
/// HTTPS to 1.1.1.1: Windows caches a "no such name" answer for minutes, so a lookup made a moment
/// before the new name exists would otherwise fail every retry (seen 2026-11-30).
async fn reachable(origin: &str) -> bool {
    for _ in 0..15 {
        let mut c = Command::new("curl");
        c.args(["-s", "-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{http_code}", "-X", "POST",
                "--max-time", "5", "--doh-url", "https://1.1.1.1/dns-query", &format!("{origin}/mcp")])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        c.creation_flags(0x0800_0000);
        if let Ok(child) = crate::shell::create_process(|| c.spawn()) {
            if child.wait_with_output().await.is_ok_and(|out| out.stdout == b"401") { return true; }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    false
}

pub fn stop() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        let _ = c.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
