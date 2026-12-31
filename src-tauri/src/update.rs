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
}

impl State {
    fn begin_check(&mut self) -> Result<Status, &'static str> {
        if self.status.in_progress() { return Err(BUSY); }
        // The candidate stays until the answer comes: a check that fails must not take a found update away.
        self.status = Status::Checking;
        Ok(self.status.clone())
    }

    /// Takes in what a check found, and returns why it failed.
    fn settled(&mut self, found: Result<Option<Update>, &'static str>) -> Option<&'static str> {
        let earlier = self.candidate.take();
        let (candidate, error) = settle(found, earlier);
        self.candidate = candidate;
        error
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
    let updater = app.state::<Updater>();
    {
        let mut state = updater.0.lock().unwrap();
        // Send in the same order as the underlying state changes.
        let checking = state.begin_check()?;
        let _ = app.emit_to("main", "update-status", checking);
    }
    let found = check(&app).await;
    if let Err(reason) = &found { failed(reason); }
    let mut state = updater.0.lock().unwrap();
    let error = state.settled(found);
    let status = match (&state.candidate, error) {
        (Some(update), _) => Status::available(update),
        (None, None) => Status::Current,
        (None, Some(reason)) => Status::Failed { reason },
    };
    state.publish(&app, status.clone());
    Ok(status)
}

/// A check the app makes by itself. It never shows as one, so an update that is offered stays in view meanwhile, and a
/// failure changes only a status that had nothing better to say. Returns the check's own result and a version that is
/// news: found now, and not by an earlier check.
async fn check_quietly(app: &AppHandle) -> (Result<(), &'static str>, Option<String>) {
    let updater = app.state::<Updater>();
    let found = check(app).await;
    let mut state = updater.0.lock().unwrap();
    // The user started a check or the installation meanwhile: theirs counts.
    if state.status.in_progress() { return (Ok(()), None); }
    let known = state.candidate.as_ref().map(|update| update.version.clone());
    let error = state.settled(found);
    let version = state.candidate.as_ref().map(|update| update.version.clone());
    let status = after_quiet(&state.status, state.candidate.as_ref().map(Status::available), error);
    state.publish(app, status);
    (error.map_or(Ok(()), Err), version.filter(|v| known.as_ref() != Some(v)))
}

fn after_quiet(now: &Status, available: Option<Status>, error: Option<&'static str>) -> Status {
    match (available, error) {
        (Some(available), _) => available,
        (None, None) => Status::Current,
        (None, Some(reason)) if matches!(now, Status::Idle | Status::Failed { .. }) => Status::Failed { reason },
        (None, Some(_)) => now.clone(),
    }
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
    let bytes = download(&mut update, |percent| updater.0.lock().unwrap().publish(app, Status::Downloading { percent })).await?;
    let _reserved = match reserve_app() {
        Ok(reserved) => reserved,
        Err(busy) => {
            // Drop the ~22 MB installer buffer instead of pinning it in RAM indefinitely while busy.
            drop(bytes);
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
        // NSIS needs the helper executable released and all state/sessions cleanly closed.
        .on_before_exit(|| {
            crate::store::close();
            crate::terminal::close_all();
            crate::mcp_client::shutdown_all();
            #[cfg(windows)]
            crate::local_bridge::shutdown();
            crate::awake::exit();
            crate::attach::cleanup();
            crate::tunnel::stop();
        })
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
        // The plugin exits on success. If Windows refused the handoff, clear the staged files
        // while keeping the directory itself because tempfile::env::override_temp_dir points here.
        if clear_cache_contents(&directory).is_err() { crate::log::add("update: cache cleanup failed".into()); }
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

fn clear_cache_contents(directory: &Path) -> Result<(), &'static str> {
    let meta = directory.symlink_metadata().map_err(|_| "installer")?;
    if !meta.is_dir() { return Err("installer"); }
    crate::tools::check_link(directory, &meta).map_err(|_| "installer")?;
    for entry in fs::read_dir(directory).map_err(|_| "installer")? {
        let entry = entry.map_err(|_| "installer")?;
        let path = entry.path();
        let meta = path.symlink_metadata().map_err(|_| "installer")?;
        if meta.is_dir() && crate::tools::check_link(&path, &meta).is_ok() {
            fs::remove_dir_all(&path).map_err(|_| "installer")?;
        } else {
            fs::remove_file(&path).map_err(|_| "installer")?;
        }
    }
    Ok(())
}

// The installer renames running clients. Windows lets us remove the old image after
// the last client closes, which can be later than the first restart after an update.
#[cfg(windows)]
fn clear_old_clients(folder: &Path) {
    let Ok(files) = fs::read_dir(folder) else { return };
    for file in files.flatten() {
        let name = file.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_prefix("progravity-cli.old-ns"))
            .and_then(|s| s.strip_suffix(".tmp.exe")) else { continue };
        if id.len() == 5 && id.bytes().all(|c| c.is_ascii_alphanumeric()) && file.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(file.path());
        }
    }
}

pub fn schedule_cleanup() {
    tauri::async_runtime::spawn(async {
        // A freshly relaunched app can start before the NSIS process releases its executable.
        tokio::time::sleep(Duration::from_secs(15)).await;
        let _ = tauri::async_runtime::spawn_blocking(|| {
            #[cfg(windows)]
            if let Ok(exe) = std::env::current_exe() {
                if let Some(folder) = exe.parent().filter(|dir| dir.join("uninstall.exe").is_file()) { clear_old_clients(folder); }
            }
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

/// The app looks for a new version this often while it runs. A check reads one small file from GitHub's download
/// servers. It has no push, so this is how soon after a release the user hears of it.
const EVERY: u64 = 15 * 60 * 1000;
/// Sooner when the user comes back to the window, and after a failed check, since the Wi-Fi may only come up later.
const SOON: u64 = 5 * 60 * 1000;

/// Whether an automatic check is due, by the clock: the computer may have slept since the last one.
fn due(last: Option<(u64, bool)>, came_back: bool, now: u64) -> bool {
    let Some((at, worked)) = last else { return true };
    now < at || now - at >= if came_back || !worked { SOON } else { EVERY }
}

static CAME_BACK: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// The user came back to the window.
pub fn came_back() { CAME_BACK.notify_one(); }

/// Release builds only: a development build is no release that an update could follow.
pub fn schedule(app: AppHandle) {
    if cfg!(debug_assertions) { return; }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        // Before the first run's Continue nothing reaches the internet.
        while !crate::api::settings().privacy_accepted { tokio::time::sleep(Duration::from_secs(30)).await; }
        let (mut last, mut came_back) = (None, false);
        loop {
            if crate::api::settings().update_check && due(last, came_back, crate::store::now()) {
                let (result, news) = check_quietly(&app).await;
                match result {
                    Err(reason) if last.is_none_or(|(_, worked)| worked) => {
                        // Once for a row of them, or a day offline would fill the log.
                        crate::gemini::hollow::append_hollow_log(&format!("update check failed={reason}"));
                        failed(reason);
                    }
                    Ok(()) if last.is_none_or(|(_, worked)| !worked) => crate::log::add("update: checked".into()),
                    _ => {}
                }
                last = Some((crate::store::now(), result.is_ok()));
                if let Some(version) = news {
                    crate::log::add("update: available".into());
                    crate::notifications::show_update(&app, &version);
                }
            }
            came_back = tokio::select! {
                () = CAME_BACK.notified() => true,
                () = tokio::time::sleep(Duration::from_secs(60)) => false,
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn only_retired_cli_images_are_removed_after_their_last_user_leaves() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let retired = dir.path().join("progravity-cli.old-nsh1234.tmp.exe");
        let other = dir.path().join("progravity-cli.old-backup.exe");
        fs::write(&other, "").unwrap();
        let locked = fs::OpenOptions::new().create_new(true).write(true).share_mode(0).open(&retired).unwrap();
        clear_old_clients(dir.path());
        assert!(retired.exists());
        drop(locked);
        clear_old_clients(dir.path());
        assert!(other.exists() && !retired.exists());
    }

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
    fn the_app_looks_again_within_minutes_however_long_it_runs() {
        const MINUTE: u64 = 60 * 1000;
        let at = 1_000 * MINUTE;
        assert!(due(None, false, at), "at the start");
        for (worked, came_back, minutes, expected) in [(true, false, 14, false), (true, false, 15, true), (true, true, 4, false), (true, true, 5, true), (false, false, 4, false), (false, false, 5, true)] {
            assert_eq!(due(Some((at, worked)), came_back, at + minutes * MINUTE), expected, "{worked} {came_back} {minutes}");
        }
        assert!(due(Some((at, true)), false, at + 9 * 60 * MINUTE), "after a night asleep");
        assert!(due(Some((at, true)), false, at - MINUTE), "the clock was set back");
    }

    #[test]
    fn a_check_by_itself_shows_only_what_it_changes() {
        let found = || Some(Status::Available { version: "2.0".into(), notes: None, date: None });
        assert_eq!(after_quiet(&Status::Idle, found(), None), found().unwrap());
        assert_eq!(after_quiet(&found().unwrap(), found(), Some("offline")), found().unwrap(), "one that was found stays");
        assert_eq!(after_quiet(&Status::Idle, None, Some("offline")), Status::Failed { reason: "offline" });
        assert_eq!(after_quiet(&Status::Current, None, Some("offline")), Status::Current);
        assert_eq!(after_quiet(&Status::Failed { reason: "offline" }, None, None), Status::Current);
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
