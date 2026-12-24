use std::{fs, path::{Path, PathBuf}, sync::Mutex, time::Duration};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterBuilder, UpdaterExt};

// Releases moved to the public code repository in v1.0.1; v1.0.0 reads the
// old `progravity-releases`, which carries v1.0.1 as a bridge (scripts/release-manifest.mjs).
const RELEASES: &str = "https://github.com/maliktafheem/progravity/releases/download";
const BUSY: &str = "busy";
pub const BROWSER_ARG: &str = "--wait-for-browser=";
static INSTALLER_CACHE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available { version: String, notes: Option<String>, date: Option<String> },
    Downloading { percent: u8 },
    Ready,
    Failed { reason: &'static str },
}

impl Status {
    fn in_progress(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading { .. } | Self::Ready)
    }

    fn available(update: &Update) -> Self {
        Self::Available {
            version: update.version.clone(),
            notes: update.body.clone(),
            date: update.raw_json["pub_date"].as_str().map(str::to_owned),
        }
    }
}

#[derive(Default)]
struct State {
    status: Status,
    candidate: Option<Update>,
    /// The candidate's installer, downloaded and verified while the app got busy: Restart to update
    /// then does not download it again.
    downloaded: Option<Vec<u8>>,
}

impl State {
    fn begin_check(&mut self) -> Result<Status, &'static str> {
        if self.status.in_progress() { return Err(BUSY); }
        // The candidate stays until the answer comes: a check that fails must not take a found update away.
        self.status = Status::Checking;
        Ok(self.status.clone())
    }

    fn publish(&mut self, app: &AppHandle, status: Status) {
        if self.status != status {
            self.status = status;
            let _ = app.emit_to("main", "update-status", &self.status);
        }
    }
}

/// What a check leaves: the update it found or none, and after a failure the one an earlier check found.
fn settle<T>(found: Result<Option<T>, &'static str>, earlier: Option<T>) -> (Option<T>, Option<&'static str>) {
    match found {
        Ok(update) => (update, None),
        Err(reason) => (earlier, Some(reason)),
    }
}

#[derive(Default)]
pub struct Updater(Mutex<State>);

// Shell commands and run_action use chat admission. Git commit and push also run from the UI.
static PROJECT_WORK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

pub fn project_work() -> Result<tokio::sync::RwLockReadGuard<'static, ()>, String> {
    PROJECT_WORK.try_read().map_err(|_| "Wait for the app update to finish.".into())
}

#[tauri::command]
pub fn update_status(updater: tauri::State<'_, Updater>) -> Status {
    updater.0.lock().unwrap().status.clone()
}

/// Release notes are Markdown, shown as replies are.
#[tauri::command]
pub fn update_notes(text: String) -> serde_json::Value { crate::gemini::blocks::markdown_to_blocks(&text) }

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Status, &'static str> {
    run_check(&app).await.map(|(status, _)| status)
}

/// Check now. The second value says whether the check itself worked.
async fn run_check(app: &AppHandle) -> Result<(Status, bool), &'static str> {
    let updater = app.state::<Updater>();
    {
        let mut state = updater.0.lock().unwrap();
        // Send in the same order as the underlying state changes.
        let checking = state.begin_check()?;
        let _ = app.emit_to("main", "update-status", checking);
    }
    let started = std::time::Instant::now();
    let found = check(app).await;
    if let Err(reason) = &found {
        crate::gemini::hollow::append_hollow_log(&format!("update check failed={reason} ms={}", started.elapsed().as_millis()));
    }
    let mut state = updater.0.lock().unwrap();
    let earlier = state.candidate.take();
    let known = earlier.as_ref().map(|update| update.version.clone());
    let (candidate, error) = settle(found, earlier);
    if candidate.as_ref().map(|update| &update.version) != known.as_ref() { state.downloaded = None; }
    let status = match (&candidate, error) {
        (Some(update), None) => { crate::log::add("update: available".into()); Status::available(update) }
        (Some(update), Some(reason)) => { failed(reason); Status::available(update) }
        (None, None) => { crate::log::add("update: current".into()); Status::Current }
        (None, Some(reason)) => failed(reason),
    };
    state.candidate = candidate;
    state.publish(app, status.clone());
    Ok((status, error.is_none()))
}

async fn check(app: &AppHandle) -> Result<Option<Update>, &'static str> {
    // A slow network took several seconds in a browser for latest.json and failed the 15 s check
    // (a tester's report, 2026-12-21). It runs in the background, so waiting longer costs nothing.
    let updater = builder(app.updater_builder(), Duration::from_secs(45))
        .build().map_err(error_reason)?;
    let candidate = updater.check().await.map_err(|error| match error {
        Error::Reqwest(e) if e.is_timeout() => "check_timeout",
        other => error_reason(other),
    })?;
    if let Some(update) = &candidate {
        let version = &update.version;
        let expected = format!("{RELEASES}/v{version}/Progravity_{version}_x64-setup.exe");
        let expected = url::Url::parse(&expected).map_err(|_| "unknown")?;
        if update.download_url != expected { return Err("unknown"); }
    }
    Ok(candidate)
}

/// GitHub sends the download to a host with four addresses, and some networks cannot reach one of them
/// (seen 2026-12-15: 185.199.109.133 dropped every packet). Without a connect timeout the request waits on
/// that address until the whole check times out; with one, each address gets its share (20 s over four
/// addresses is 5 s each, enough for a slow but working path) and the next is tried.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// A slow line may take as long as it needs while bytes keep coming. The installer is about 22 MB, so the
/// old limit of three minutes for all of it failed every try below 1 Mbit/s, each from the start.
const IDLE_TIMEOUT: Duration = if cfg!(test) { Duration::from_millis(600) } else { Duration::from_secs(60) };
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);

/// Only over HTTPS (tests download from a server on this computer).
fn builder(builder: UpdaterBuilder, timeout: Duration) -> UpdaterBuilder {
    builder.timeout(timeout).configure_client(|client| client.https_only(!cfg!(test)).connect_timeout(CONNECT_TIMEOUT).read_timeout(IDLE_TIMEOUT))
}

/// Keep turns, looks, commands and Git work out while the app is replaced. Refused while any runs.
fn reserve_app() -> Result<(tokio::sync::RwLockWriteGuard<'static, ()>, crate::chat::Restart), &'static str> {
    let project = PROJECT_WORK.try_write().map_err(|_| BUSY)?;
    Ok((project, crate::chat::reserve_update().map_err(|_| BUSY)?))
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), &'static str> {
    let updater = app.state::<Updater>();
    let update = {
        let mut state = updater.0.lock().unwrap();
        if state.status.in_progress() { return Err(BUSY); }
        let update = state.candidate.clone().ok_or("no_update")?;
        // Only a look: the app stays usable during the download, and is checked again before the install.
        drop(reserve_app()?);
        state.publish(&app, Status::Downloading { percent: 0 });
        update
    };
    let reason = download_and_install(&app, &updater, update).await
        .err().unwrap_or("unknown"); // A successful Windows handoff exits inside the plugin.
    let mut state = updater.0.lock().unwrap();
    let status = match &state.candidate {
        // Work began during the download. The update waits, already downloaded.
        Some(update) if reason == BUSY => Status::available(update),
        _ => failed(reason),
    };
    state.publish(&app, status);
    Err(reason)
}

/// The whole installer, its signature and version checked by the plugin (which checks them again at the install).
async fn download(update: &mut Update, mut progress: impl FnMut(u8)) -> Result<Vec<u8>, &'static str> {
    update.timeout = Some(DOWNLOAD_TIMEOUT);
    let mut received = 0_u64;
    update.download(|chunk, total| {
        received = received.saturating_add(chunk as u64);
        if let Some(total) = total.filter(|&size| size != 0) {
            progress((received.saturating_mul(100) / total).min(100) as u8);
        }
    }, || {}).await.map_err(|error| match error {
        Error::Reqwest(e) if e.is_timeout() => "download_timeout",
        other => error_reason(other),
    })
}

async fn download_and_install(app: &AppHandle, updater: &Updater, mut update: Update) -> Result<(), &'static str> {
    let kept = updater.0.lock().unwrap().downloaded.take();
    let bytes = match kept {
        Some(bytes) => bytes,
        None => download(&mut update, |percent| updater.0.lock().unwrap().publish(app, Status::Downloading { percent })).await?,
    };
    let _reserved = match reserve_app() {
        Ok(reserved) => reserved,
        Err(busy) => {
            updater.0.lock().unwrap().downloaded = Some(bytes);
            return Err(busy);
        }
    };
    updater.0.lock().unwrap().publish(app, Status::Ready);
    #[cfg(windows)]
    let browser = crate::gemini::browser_restart_identity(app).await.map_err(|_| "restart")?;
    #[cfg(not(windows))]
    let browser = String::new();
    let update = app.updater_builder()
        // NSIS relaunches through RunAsUser. Pass the browser identity as an argument, since
        // that process need not inherit our environment. Forward only this internal argument.
        .restart_after_install(false)
        .installer_args(["/R".into(), "/ARGS".into(), format!("{BROWSER_ARG}{browser}")])
        // NSIS needs the helper executable released. Leave windows and staged attachments
        // usable if Windows refuses to launch the installer.
        .on_before_exit(crate::tunnel::stop)
        .build().map_err(error_reason)?
        .restore_update(update.raw_json).map_err(error_reason)?.ok_or("no_update")?;
    tauri::async_runtime::spawn_blocking(move || {
        // Normal quit relies on saves made as changes happen. Retry saving the in-memory chat
        // state here, so a previous disk error cannot turn an update into lost chat data.
        crate::store::save_chats().map_err(|_| "save")?;
        let _cache = INSTALLER_CACHE.lock().unwrap();
        let directory = cache_path()?;
        clear_cache(&directory)?;
        fs::create_dir(&directory).map_err(|_| "installer")?;
        let shell_path = PathBuf::from(crate::browse::display_path(&directory));
        if tempfile::env::override_temp_dir(&shell_path).is_err_and(|path| path != shell_path) {
            return Err("installer");
        }
        crate::log::add("update: launching installer".into());
        let result = update.install(bytes).map_err(error_reason);
        // The plugin exits on success. If Windows refused the handoff, clear the staging area now.
        if clear_cache(&directory).is_err() { crate::log::add("update: cache cleanup failed".into()); }
        result
    }).await.map_err(|_| "unknown")?
}

fn cache_path() -> Result<PathBuf, &'static str> {
    let root = crate::store::data_dir().map_err(|_| "installer")?;
    let meta = root.symlink_metadata().map_err(|_| "installer")?;
    crate::tools::check_link(&root, &meta).map_err(|_| "installer")?;
    Ok(root.canonicalize().map_err(|_| "installer")?.join("update-cache"))
}

fn clear_cache(directory: &Path) -> Result<(), &'static str> {
    match directory.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {
            crate::tools::check_link(directory, &meta).map_err(|_| "installer")?;
            fs::remove_dir_all(directory).map_err(|_| "installer")
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err("installer"),
    }
}

pub fn schedule_cleanup() {
    tauri::async_runtime::spawn(async {
        // A freshly relaunched app can start before the NSIS process releases its executable.
        tokio::time::sleep(Duration::from_secs(15)).await;
        let _ = tauri::async_runtime::spawn_blocking(|| {
            if let Ok(_cache) = INSTALLER_CACHE.try_lock() {
                if cache_path().and_then(|path| clear_cache(&path)).is_err() {
                    crate::log::add("update: cache cleanup failed".into());
                }
            }
        }).await;
    });
}

fn error_reason(error: Error) -> &'static str {
    match error {
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. } | Error::MissingSignedVersion => "signature",
        Error::Reqwest(e) if e.is_connect() || e.is_timeout() || e.is_body() => "offline",
        Error::Io(_) | Error::InvalidUpdaterFormat => "installer",
        // No release at the address (before the first release, or the releases page is down).
        Error::ReleaseNotFound => "not_found",
        _ => "unknown",
    }
}

fn failed(reason: &'static str) -> Status {
    crate::log::add(format!("update: {reason}"));
    Status::Failed { reason }
}

/// How long the next automatic check waits: a day, or less after a failed one, since the Wi-Fi may only
/// come up after the app started. `failures` counts the failed checks in a row.
#[cfg(any(test, not(debug_assertions)))]
fn next_check(failures: &mut usize, worked: bool) -> Duration {
    const AGAIN: [u64; 3] = [5, 30, 120];
    let again = if worked { None } else { AGAIN.get(*failures) };
    *failures = if again.is_some() { *failures + 1 } else { 0 };
    Duration::from_secs(again.map_or(24 * 60, |minutes| *minutes) * 60)
}

#[cfg(not(debug_assertions))]
pub fn schedule(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        // Before the first run's Continue nothing reaches the internet.
        while !crate::api::settings().privacy_accepted { tokio::time::sleep(Duration::from_secs(30)).await; }
        let mut failures = 0;
        loop {
            let worked = !crate::api::settings().update_check || run_check(&app).await.is_ok_and(|(_, worked)| worked);
            tokio::time::sleep(next_check(&mut failures, worked)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_starts_from_idle_or_failure_and_refuses_overlapping_work() {
        let mut state = State::default();
        assert_eq!(state.status, Status::Idle);
        assert_eq!(state.begin_check(), Ok(Status::Checking));
        assert_eq!(state.begin_check(), Err(BUSY));
        for status in [Status::Downloading { percent: 50 }, Status::Ready] {
            state.status = status.clone();
            assert_eq!(state.begin_check(), Err(BUSY));
            assert_eq!(state.status, status);
        }
        state.status = Status::Failed { reason: "offline" };
        assert_eq!(state.begin_check(), Ok(Status::Checking));
        assert_eq!(serde_json::to_value(state.status).unwrap(), serde_json::json!({"state": "checking"}));
    }

    #[test]
    fn a_failed_check_keeps_the_update_found_before() {
        assert_eq!(settle(Ok(Some("2.0")), Some("1.9")), (Some("2.0"), None));
        assert_eq!(settle(Ok(None), Some("1.9")), (None, None), "a withdrawn release is no longer offered");
        assert_eq!(settle(Err("offline"), Some("1.9")), (Some("1.9"), Some("offline")));
        assert_eq!(settle::<&str>(Err("offline"), None), (None, Some("offline")));
    }

    #[test]
    fn a_failed_automatic_check_is_tried_again_the_same_day() {
        let minutes = |failures: &mut usize, worked| next_check(failures, worked).as_secs() / 60;
        let mut failures = 0;
        assert_eq!(minutes(&mut failures, true), 24 * 60);
        assert_eq!([(); 5].map(|()| minutes(&mut failures, false)), [5, 30, 120, 24 * 60, 5], "three tries, then the next day");
        assert_eq!(minutes(&mut failures, true), 24 * 60);
        assert_eq!(minutes(&mut failures, false), 5, "a check that worked starts over");
    }

    /// A server on this computer sends the installer in pieces with `pause` between them, and stops
    /// answering after `sent` of them.
    async fn download_from(pause: Duration, sent: usize) -> (Result<Vec<u8>, &'static str>, u8) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        const PIECES: usize = 6;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/setup.exe", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await.unwrap();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", PIECES * 4).as_bytes()).await.unwrap();
            for _ in 0..sent {
                tokio::time::sleep(pause).await;
                socket.write_all(b"part").await.unwrap();
            }
            std::future::pending::<()>().await;
        });
        let app = crate::gemini::sim::app();
        app.plugin(tauri_plugin_updater::Builder::new().build()).unwrap();
        let updater = builder(app.updater_builder(), Duration::from_secs(1)).target("test").no_proxy()
            .endpoints(vec!["https://127.0.0.1:1/latest.json".parse().unwrap()]).unwrap().build().unwrap();
        // As in the app, a check comes first: the plugin prepares TLS there. Nothing listens on that port.
        assert!(updater.check().await.is_err());
        let mut update = updater
            .restore_update(serde_json::json!({ "version": "99.0.0", "platforms": { "test": { "url": url, "signature": "bm90IGEgc2lnbmF0dXJl" } } }))
            .unwrap().unwrap();
        let mut percent = 0;
        let result = download(&mut update, |p| percent = p).await;
        server.abort();
        (result, percent)
    }

    #[tokio::test]
    async fn a_slow_download_goes_on_while_bytes_come_and_is_never_taken_unsigned() {
        // Longer than the idle limit in all, never between two pieces. All of it came, and the wrong
        // signature refused it.
        assert_eq!(download_from(Duration::from_millis(250), 6).await, (Err("signature"), 100));
        let started = std::time::Instant::now();
        assert_eq!(download_from(Duration::from_millis(20), 3).await, (Err("download_timeout"), 50));
        assert!(started.elapsed() < Duration::from_secs(5), "a line that went quiet ends the download");
    }

    #[test]
    fn install_and_project_work_are_exclusive() {
        let work = project_work().unwrap();
        assert!(PROJECT_WORK.try_write().is_err());
        drop(work);
        let install = PROJECT_WORK.try_write().unwrap();
        assert!(project_work().is_err());
        drop(install);
        assert!(project_work().is_ok());
    }

    #[test]
    fn automatic_checks_default_on_and_respect_saved_settings() {
        let old: crate::api::Settings = serde_json::from_str("{}").unwrap();
        assert!(old.update_check);
        let disabled: crate::api::Settings = serde_json::from_str(r#"{"updateCheck":false}"#).unwrap();
        assert!(!disabled.update_check);
    }
}
