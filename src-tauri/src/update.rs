use std::{fs, path::{Path, PathBuf}, sync::Mutex, time::Duration};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterBuilder, UpdaterExt};

// Releases moved to the public code repository in v1.0.1 (owner 2026-12-13); v1.0.0 reads the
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
        self.candidate = None;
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

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Status, &'static str> {
    let updater = app.state::<Updater>();
    {
        let mut state = updater.0.lock().unwrap();
        // Send in the same order as the underlying state changes.
        let checking = state.begin_check()?;
        let _ = app.emit_to("main", "update-status", checking);
    }
    let candidate = check(&app).await;
    let mut state = updater.0.lock().unwrap();
    let status = match candidate {
        Ok(Some(update)) => {
            let available = Status::available(&update);
            state.candidate = Some(update);
            crate::log::add("update: available".into());
            available
        }
        Ok(None) => {
            crate::log::add("update: current".into());
            Status::Current
        }
        Err(reason) => failed(reason),
    };
    state.publish(&app, status.clone());
    Ok(status)
}

async fn check(app: &AppHandle) -> Result<Option<Update>, &'static str> {
    // A slow network took several seconds in a browser for latest.json and failed the 15 s check
    // (a tester's report, 2026-12-21). It runs in the background, so waiting longer costs nothing.
    let updater = builder(app, Duration::from_secs(45))
        .build().map_err(error_reason)?;
    let candidate = updater.check().await.map_err(error_reason)?;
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

fn builder(app: &AppHandle, timeout: Duration) -> UpdaterBuilder {
    app.updater_builder().timeout(timeout).configure_client(|client| client.https_only(true).connect_timeout(CONNECT_TIMEOUT))
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), &'static str> {
    let updater = app.state::<Updater>();
    let (_project, _restart, update) = {
        let mut state = updater.0.lock().unwrap();
        if state.status.in_progress() { return Err(BUSY); }
        let update = state.candidate.clone().ok_or("no_update")?;
        let project = PROJECT_WORK.try_write().map_err(|_| BUSY)?;
        let restart = crate::chat::reserve_update().map_err(|_| BUSY)?;
        state.publish(&app, Status::Downloading { percent: 0 });
        (project, restart, update)
    };
    let reason = download_and_install(&app, &updater, update).await
        .err().unwrap_or("unknown"); // A successful Windows handoff exits inside the plugin.
    updater.0.lock().unwrap().publish(&app, failed(reason));
    Err(reason)
}

async fn download_and_install(app: &AppHandle, updater: &Updater, mut update: Update) -> Result<(), &'static str> {
    update.timeout = Some(Duration::from_secs(180));
    let mut received = 0_u64;
    let bytes = update.download(|chunk, total| {
        received = received.saturating_add(chunk as u64);
        if let Some(total) = total.filter(|&size| size != 0) {
            let percent = (received.saturating_mul(100) / total).min(100) as u8;
            updater.0.lock().unwrap().publish(app, Status::Downloading { percent });
        }
    }, || {}).await.map_err(error_reason)?;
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

#[cfg(not(debug_assertions))]
pub fn schedule(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        loop {
            if crate::api::settings().update_check {
                let _ = update_check(app.clone()).await;
            }
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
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
