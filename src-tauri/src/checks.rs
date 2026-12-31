//! Durable local evidence from the named-action command jobs.
use crate::{actions, attach, browse, files, git, store, tools};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tauri::{Emitter, Webview};

const HISTORY: usize = 50;
const STORE_LIMIT: u64 = 64 * 1024 * 1024;
const TAIL_LIMIT: usize = 64 * 1024;
// Tests get more room: the full suite loads the machine and git then misses 3 s (seen 2026-12-06).
const SNAPSHOT_TIME: Duration = Duration::from_secs(if cfg!(test) { 30 } else { 3 });
const SNAPSHOT_BYTES: u64 = 128 * 1024 * 1024;
const SNAPSHOT_FILES: usize = 20_000;
// Pending IDs distinguish jobs from the current process from jobs interrupted by a restart.
static STORE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
const MISSING: &str = "That check result is no longer available in this project.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Workspace {
    Git {
        head: Option<String>,
        fingerprint: String,
    },
    NoGit,
    Unavailable,
}

#[derive(Serialize, Deserialize)]
struct Tested {
    action_fingerprint: String,
    workspace: Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckState {
    Passed,
    Failed,
    Stopped,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopReason {
    Exited,
    Timeout,
    Stopped,
    FailedToStart,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Finished {
    pub(crate) ended_at: Option<u64>,
    pub(crate) exit_code: Option<i32>,
    pub(crate) stop_reason: StopReason,
    pub(crate) output_bytes: u64,
    pub(crate) output_tail: String,
    pub(crate) error: Option<String>,
}

impl Finished {
    fn bound_tail(&mut self) {
        if self.output_tail.len() > TAIL_LIMIT {
            let start = self
                .output_tail
                .ceil_char_boundary(self.output_tail.len() - TAIL_LIMIT);
            self.output_tail.drain(..start);
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Run {
    id: String,
    name: String,
    #[serde(default)]
    chat: Option<String>,
    program: String,
    args: Vec<String>,
    folder: String,
    started_at: u64,
    tested: Tested,
    invalidated: bool,
    finished: Option<Finished>,
}

#[derive(Clone)]
pub(crate) struct Pending {
    pub(crate) id: String,
    project: String,
    pub(crate) workspace: Workspace,
}

impl Run {
    fn state(&self) -> Option<CheckState> {
        let finish = self.finished.as_ref()?;
        Some(match finish.stop_reason {
            StopReason::Exited if self.invalidated => CheckState::Stale,
            StopReason::Exited if finish.exit_code == Some(0) => CheckState::Passed,
            StopReason::Exited | StopReason::FailedToStart => CheckState::Failed,
            StopReason::Stopped | StopReason::Timeout => CheckState::Stopped,
        })
    }

    fn recheck(&mut self, workspace: &Workspace, fingerprint: Option<&String>) -> bool {
        if self.invalidated
            || self
                .finished
                .as_ref()
                .is_none_or(|done| done.stop_reason != StopReason::Exited)
        {
            return false;
        }
        self.invalidated = *workspace == Workspace::Unavailable
            || *workspace != self.tested.workspace
            || fingerprint != Some(&self.tested.action_fingerprint);
        self.invalidated
    }

    fn summary(&self) -> Option<Value> {
        let finish = self.finished.as_ref()?;
        Some(json!({
            "id": self.id, "name": self.name, "chat": self.chat, "program": self.program, "args": self.args,
            "folder": self.folder, "started_at": self.started_at, "ended_at": finish.ended_at,
            "exit_code": finish.exit_code, "stop_reason": finish.stop_reason,
            "state": self.state(), "output_bytes": finish.output_bytes,
            // Git vouched for the tested files, and every list read compares them again, so a
            // listed pass still matches the files on disk (goal mode then needs no extra turn).
            "git": matches!(self.tested.workspace, Workspace::Git { .. }),
        }))
    }

    fn full(&self) -> Option<Value> {
        let finish = self.finished.as_ref()?;
        let mut view = self.summary()?;
        view["tested"] = json!(self.tested);
        view["output_tail"] = json!(finish.output_tail);
        view["error"] = json!(finish.error);
        Some(view)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Data(Vec<Run>);

impl Data {
    fn trim(&mut self) {
        let mut seen = HashSet::new();
        let mut completed = 0;
        self.0.retain(|row| {
            if row.finished.is_none() {
                return true;
            }
            completed += 1;
            let latest = seen.insert((row.chat.clone(), row.name.clone()));
            completed <= HISTORY || latest
        });
    }

    fn recover(&mut self, active: &HashSet<String>) -> bool {
        let mut changed = false;
        for run in self
            .0
            .iter_mut()
            .filter(|row| row.finished.is_none() && !active.contains(&row.id))
        {
            run.finished = Some(Finished {
                ended_at: None,
                exit_code: None,
                stop_reason: StopReason::Stopped,
                output_bytes: 0,
                output_tail: String::new(),
                error: Some("The app closed before this check's outcome was saved.".into()),
            });
            changed = true;
        }
        changed
    }

    fn invalidate(&mut self, matches: impl Fn(&Run) -> bool) -> bool {
        let mut changed = false;
        for row in &mut self.0 {
            if matches(row)
                && !row.invalidated
                && row
                    .finished
                    .as_ref()
                    .is_none_or(|done| done.stop_reason == StopReason::Exited)
            {
                row.invalidated = true;
                changed = true;
            }
        }
        changed
    }

    fn forget(&mut self, name: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|row| row.name != name);
        before != self.0.len()
    }
}

fn path(project: &str) -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Ok(dir) = TEST_DIR.try_with(PathBuf::clone) {
        return Ok(dir.join(format!("{project}.json")));
    }
    let key = URL_SAFE_NO_PAD.encode(Sha256::digest(project.as_bytes()));
    Ok(store::data_dir()?
        .join("check-results")
        .join(format!("{key}.json")))
}

#[cfg(test)]
tokio::task_local! { static TEST_DIR: PathBuf; }

fn load(path: &Path) -> Result<Data, String> {
    Ok(store::load_json(path, STORE_LIMIT)?.unwrap_or_else(Data::default))
}

fn save(path: &Path, data: &Data) -> Result<(), String> {
    let bytes = serde_json::to_vec(data).map_err(|_| "Could not encode check results.")?;
    if bytes.len() as u64 > STORE_LIMIT {
        return Err("Saved check results exceed the size limit.".into());
    }
    store::save_json::<Data>(path, &bytes, STORE_LIMIT)
}

fn event(project: &str) {
    if let Some(app) = crate::chat::app() {
        let _ = app.emit_to("main", "check-result", json!({ "project": project }));
    }
}

fn update<T>(
    project: &str,
    change: impl FnOnce(&mut Data, &mut HashSet<String>) -> (T, bool),
) -> Result<T, String> {
    let mut active = STORE.lock().unwrap();
    let path = path(project)?;
    let mut data = load(&path)?;
    let recovered = data.recover(&active);
    let (result, changed) = change(&mut data, &mut active);
    if recovered || changed {
        data.trim();
        if data.0.is_empty() {
            remove_store(&path)?;
        } else {
            save(&path, &data)?;
        }
    }
    drop(active);
    if recovered || changed {
        event(project);
    }
    Ok(result)
}

pub(crate) fn begin(
    (project, chat): (&str, Option<String>),
    name: &str,
    program: &Path,
    args: &[String],
    folder: &Path,
    action_fingerprint: String,
    workspace: Workspace,
) -> Result<Pending, String> {
    let id = store::new_id();
    let pending = Pending {
        project: project.into(),
        id: id.clone(),
        workspace: workspace.clone(),
    };
    let mut active = STORE.lock().unwrap();
    let path = path(project)?;
    let mut data = load(&path)?;
    let recovered = data.recover(&active);
    data.0.insert(
        0,
        Run {
            id: id.clone(),
            name: name.into(),
            chat,
            program: browse::display_path(program),
            args: args.to_vec(),
            folder: browse::display_path(folder),
            started_at: store::now(),
            tested: Tested {
                action_fingerprint,
                workspace,
            },
            invalidated: false,
            finished: None,
        },
    );
    data.trim();
    save(&path, &data)?;
    active.insert(id);
    drop(active);
    if recovered {
        event(project);
    }
    Ok(pending)
}

impl Pending {
    pub(crate) fn finish(
        self,
        mut finished: Finished,
        current: Option<Workspace>,
    ) -> Result<CheckState, String> {
        finished.bound_tail();
        let result = update(&self.project, |data, active| {
            active.remove(&self.id);
            let Some(row) = data.0.iter_mut().find(|row| row.id == self.id) else {
                return (None, false);
            };
            row.invalidated |= matches!(self.workspace, Workspace::Unavailable)
                || current.is_some_and(|current| current != self.workspace);
            row.finished = Some(finished);
            (row.state(), true)
        });
        // A failed read or write must not leave a phantom active ID.
        if result.is_err() {
            STORE.lock().unwrap().remove(&self.id);
        }
        result?.ok_or_else(|| MISSING.into())
    }
}

pub(crate) fn invalidate(project: &str, name: Option<&str>) -> Result<(), String> {
    update(project, |data, _| ((), data.invalidate(|row| name.is_none_or(|name| name == row.name))))
}

pub(crate) fn invalidate_workspace(project: &str, chat: Option<&str>) -> Result<(), String> {
    update(project, |data, _| ((), data.invalidate(|row| row.chat.as_deref() == chat)))
}

pub(crate) fn forget_action(project: &str, name: &str) -> Result<(), String> {
    update(project, |data, _| ((), data.forget(name)))
}

/// A deleted worktree chat's runs and their output go with it.
pub(crate) fn forget_chat(project: &str, chat: &str) -> Result<(), String> {
    update(project, |data, _| {
        let before = data.0.len();
        data.0.retain(|row| row.chat.as_deref() != Some(chat));
        ((), before != data.0.len())
    })
}

pub(crate) fn forget_project(project: &str) -> Result<(), String> {
    let guard = STORE.lock().unwrap();
    let path = path(project)?;
    remove_store(&path.with_extension("tmp"))?;
    remove_store(&path)?;
    drop(guard);
    event(project);
    Ok(())
}

fn remove_store(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Could not remove saved check results.".into()),
    }
}

pub(crate) async fn snapshot(root: &Path, budget: Duration) -> Workspace {
    let budget = budget.min(SNAPSHOT_TIME);
    let end = Instant::now() + budget;
    let snapshot = async {
        let Some(inputs) = git::check_inputs(root).await.ok()? else {
            return Some(Workspace::NoGit);
        };
        let root = root.to_owned();
        let head = inputs.head.clone();
        let fingerprint =
            tokio::task::spawn_blocking(move || digest_files(&root, &inputs, end))
                .await
                .ok()??;
        Some(Workspace::Git { head, fingerprint })
    };
    tokio::time::timeout(budget, snapshot)
        .await
        .ok()
        .flatten()
        .unwrap_or(Workspace::Unavailable)
}

/// The status text (with the index object IDs of changed entries) and the bytes of the files it lists
/// as changed or untracked, plus files Git was told not to check. A clean tracked file is not read.
fn digest_files(root: &Path, inputs: &git::CheckInputs, end: Instant) -> Option<String> {
    if [&inputs.status, &inputs.tagged].iter().any(|list| !list.is_empty() && !list.ends_with('\0')) {
        return None;
    }
    let mut files = BTreeSet::new();
    for record in inputs.status.split_terminator('\0') {
        // `1 XY sub mH mI mW hH hI path`, `u XY sub m1 m2 m3 mW h1 h2 h3 path`, `? path`; renames are off.
        let (sub, path) = match record.as_bytes().first()? {
            b'1' => { let f: Vec<_> = record.splitn(9, ' ').collect(); (*f.get(2)?, *f.get(8)?) }
            b'u' => { let f: Vec<_> = record.splitn(11, ' ').collect(); (*f.get(2)?, *f.get(10)?) }
            b'?' => ("N...", record.strip_prefix("? ")?),
            _ => return None,
        };
        // Submodules need a different snapshot contract.
        if !sub.starts_with('N') { return None; }
        // Status paths start at the work tree's top; the pathspec keeps them inside the project.
        files.insert(path.strip_prefix(inputs.prefix.as_str())?);
    }
    for record in inputs.tagged.split_terminator('\0') {
        let (tag, path) = record.split_once(' ')?;
        if tag.chars().any(|c| c.is_ascii_lowercase() || c == 'S') { files.insert(path); }
    }
    if files.len() > SNAPSHOT_FILES {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(Sha256::digest(inputs.status.as_bytes()));
    let mut bytes_left = SNAPSHOT_BYTES;
    let mut buffer = [0; 64 * 1024];
    for rel in files {
        if Instant::now() >= end
            || rel.is_empty()
            || rel.contains('\\')
            || rel.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return None;
        }
        hash.update((rel.len() as u64).to_le_bytes());
        hash.update(rel.as_bytes());
        if rel.contains(':') { return None; }
        let path = root.join(rel);
        let mut parent = root.to_owned();
        for part in rel.split('/').take(rel.matches('/').count()) {
            parent.push(part);
            match std::fs::symlink_metadata(&parent) {
                Ok(meta) => tools::check_link(&parent, &meta).ok()?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) => return None,
            }
        }
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => { hash.update([0]); continue; }
            Err(_) => return None,
        };
        // For protected, linked and oversized files, fingerprint metadata without reading their contents.
        if meta.len() > SNAPSHOT_BYTES || tools::check_rel(Path::new(rel), false).is_err() || tools::entry_metadata(&path).is_err() {
            hash.update([2]);
            hash.update(meta.len().to_le_bytes());
            hash.update(format!("{:?}{:?}", meta.modified().ok()?, meta.created().ok()));
            #[cfg(unix)]
            { use std::os::unix::fs::MetadataExt; hash.update(meta.ino().to_le_bytes()); }
            continue;
        }
        let (mut file, metadata) = tools::open_plain_file(&path, 1).ok()?;
        if metadata.len() > bytes_left { return None; }
        let mut contents = Sha256::new();
        loop {
            if Instant::now() >= end {
                return None;
            }
            let read = file.read(&mut buffer).ok()?;
            if read == 0 {
                break;
            }
            bytes_left = bytes_left.checked_sub(read as u64)?;
            contents.update(&buffer[..read]);
        }
        hash.update([1]);
        hash.update(contents.finalize());
    }
    Some(URL_SAFE_NO_PAD.encode(hash.finalize()))
}

async fn refresh(project: String, requested_chat: Option<String>, id: Option<String>) -> Result<Vec<Value>, String> {
    store::project(&project).ok_or("This project is no longer in the app.")?;
    let chat = if let Some(id) = &id {
        update(&project, |data, _| {
            (data.0.iter().find(|row| row.id == *id).map(|row| row.chat.clone()), false)
        })?.ok_or(MISSING)?
    } else {
        store::workspace(&project, requested_chat.as_deref())?.1
    };
    let in_scope = |row: &Run| row.chat == chat && id.as_ref().is_none_or(|id| row.id == *id);
    let (names, sampled) = update(&project, |data, _| {
        let names: HashSet<_> = data
            .0
            .iter()
            .filter(|row| in_scope(row))
            .filter(|row| {
                matches!(row.state(), Some(CheckState::Passed | CheckState::Failed))
                    && row
                        .finished
                        .as_ref()
                        .is_some_and(|done| done.stop_reason == StopReason::Exited)
            })
            .map(|row| row.name.clone())
            .collect();
        let sampled: HashSet<_> = data.0.iter().filter(|r| in_scope(r) && r.finished.is_some()).map(|r| r.id.clone()).collect();
        ((names, sampled), false)
    })?;
    let root = if names.is_empty() { None } else { workspace_root(&project, chat.as_deref()) };
    let workspace = match &root {
        Some(root) => snapshot(root, SNAPSHOT_TIME).await,
        None => Workspace::Unavailable,
    };
    let fingerprints = if let Some(root) = root {
        let actions_path = actions::path()?;
        let project = project.clone();
        tauri::async_runtime::spawn_blocking(move || actions::check_fingerprints(&actions_path, &project, &root, &names))
            .await
            .map_err(|_| "Could not refresh saved check results.")??
    } else {
        BTreeMap::new()
    };
    // Project removal can run during the snapshot. An empty store stays empty.
    update(&project, |data, _| {
        let mut changed = false;
        for row in data.0.iter_mut().filter(|row| in_scope(row) && sampled.contains(&row.id)) {
            changed |= row.recheck(&workspace, fingerprints.get(&row.name));
        }
        let mut seen = HashSet::new();
        let result = data
            .0
            .iter()
            .filter(|row| in_scope(row))
            .filter_map(|row| match &id {
                Some(_) => row.full(),
                None if row.finished.is_some() && seen.insert(&row.name) => row.summary(),
                None => None,
            })
            .collect();
        (result, changed)
    })
}

fn workspace_root(project: &str, chat: Option<&str>) -> Option<PathBuf> {
    let (workspace, current) = store::workspace(project, chat).ok()?;
    if current.as_deref() != chat { return None; }
    let root = files::workspace_root(project, chat).ok()?;
    // Plain roots are derived from the store directory, which need not have the Windows
    // verbatim prefix. files::workspace_root has checked its links and chat ownership.
    (chat.is_none() || workspace.plain || Path::new(&workspace.path) == root).then_some(root)
}

#[tauri::command]
pub async fn checks_list(webview: Webview, project: String, chat: Option<String>) -> Result<Vec<Value>, String> {
    attach::main_only(&webview)?;
    refresh(project, chat, None).await
}

/// The result of this check for the files as they are now, when it passed.
pub(crate) async fn passed(chat: &str, name: &str) -> Option<String> {
    let project = store::chat_project(chat)?;
    refresh(project, Some(chat.into()), None).await.ok()?.into_iter()
        .find(|run| run["name"] == name && run["state"] == "passed").and_then(|run| run["id"].as_str().map(str::to_owned))
}

#[tauri::command]
pub async fn check_get(webview: Webview, project: String, id: String) -> Result<Value, String> {
    attach::main_only(&webview)?;
    refresh(project, None, Some(id))
        .await?
        .pop()
        .ok_or_else(|| MISSING.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::tests::Fixture;
    use std::process::Command;

    fn completed(id: usize, name: &str, reason: StopReason, exit_code: Option<i32>) -> Run {
        Run {
            id: id.to_string(),
            name: name.into(),
            chat: None,
            program: "runner.exe".into(),
            args: vec!["test".into()],
            folder: ".".into(),
            started_at: id as u64,
            tested: Tested {
                action_fingerprint: "action".into(),
                workspace: Workspace::NoGit,
            },
            invalidated: false,
            finished: Some(Finished {
                ended_at: Some(id as u64 + 1),
                exit_code,
                stop_reason: reason,
                output_bytes: 0,
                output_tail: String::new(),
                error: None,
            }),
        }
    }

    #[test]
    fn a_summary_says_whether_git_vouched_for_the_tested_files() {
        let mut row = completed(1, "test", StopReason::Exited, Some(0));
        assert_eq!(row.summary().unwrap()["git"], false);
        row.tested.workspace = Workspace::Git { head: None, fingerprint: "f".into() };
        assert_eq!(row.summary().unwrap()["git"], true);
    }

    #[test]
    fn outcomes_and_app_edits_include_runs_still_active() {
        let mut pending = completed(6, "pending", StopReason::Exited, Some(0));
        let finished = pending.finished.take();
        let mut data = Data(vec![
            completed(1, "pass", StopReason::Exited, Some(0)),
            completed(2, "fail", StopReason::Exited, Some(1)),
            completed(3, "timeout", StopReason::Timeout, Some(0)),
            completed(4, "stop", StopReason::Stopped, None),
            completed(5, "spawn", StopReason::FailedToStart, None),
            pending,
        ]);
        let states = |data: &Data| data.0.iter().map(Run::state).collect::<Vec<_>>();
        use CheckState::*;
        assert_eq!(
            states(&data),
            [
                Some(Passed),
                Some(Failed),
                Some(Stopped),
                Some(Stopped),
                Some(Failed),
                None
            ]
        );
        assert!(data.invalidate(|_| true));
        assert!(!data.invalidate(|_| true));
        data.0[5].finished = finished;
        assert_eq!(
            states(&data),
            [
                Some(Stale),
                Some(Stale),
                Some(Stopped),
                Some(Stopped),
                Some(Failed),
                Some(Stale)
            ]
        );

        let mut pass = completed(7, "pass", StopReason::Exited, Some(0));
        assert!(!pass.recheck(&Workspace::NoGit, Some(&"action".into())));
        assert!(pass.recheck(&Workspace::NoGit, Some(&"changed input".into())));
        assert_eq!(pass.state(), Some(Stale));
    }

    #[test]
    fn history_and_tail_survive_round_trip() {
        let fixture = Fixture::new();
        let path = fixture.data.with_file_name("checks.json");
        let mut data = Data(
            (1..=HISTORY + 2)
                .rev()
                .map(|id| completed(id, "test", StopReason::Exited, Some(0)))
                .collect(),
        );
        data.0
            .push(completed(0, "lint", StopReason::Exited, Some(1)));
        let mut pending = completed(HISTORY + 3, "active", StopReason::Exited, None);
        pending.finished = None;
        data.0.insert(0, pending);
        let output = data.0[1].finished.as_mut().unwrap();
        output.output_tail = format!("{} C:\\Users\\owner", "€".repeat(TAIL_LIMIT));
        output.output_bytes = output.output_tail.len() as u64;
        output.bound_tail();
        data.trim();
        save(&path, &data).unwrap();

        let mut data = load(&path).unwrap();
        assert_eq!(data.0.len(), HISTORY + 2);
        assert_eq!(data.0.last().unwrap().name, "lint");
        assert!(!data.0.iter().any(|row| row.id == "1" || row.id == "2"));
        let local = data.0[1].full().unwrap();
        let tail = local["output_tail"].as_str().unwrap();
        assert!(tail.len() <= TAIL_LIMIT && tail.ends_with(r"C:\Users\owner"));
        assert!(data.0[1].summary().unwrap().get("output_tail").is_none());
        assert!(!data.recover(&HashSet::from([data.0[0].id.clone()])));
        assert!(data.recover(&HashSet::new()));
        assert_eq!(data.0[0].state(), Some(CheckState::Stopped));
        assert_eq!(data.0[0].summary().unwrap()["ended_at"], Value::Null);
    }

    #[tokio::test]
    async fn forgetting_actions_and_projects_cannot_resurrect_running_checks() {
        let fixture = Fixture::new();
        TEST_DIR
            .scope(fixture.root.clone(), async {
                let begin = |project| {
                    begin(
                        (project, None),
                        "test",
                        Path::new("runner.exe"),
                        &[],
                        &fixture.root,
                        "action".into(),
                        Workspace::NoGit,
                    )
                    .unwrap()
                };
                let finish = |pending: Pending| {
                    pending.finish(
                        completed(1, "test", StopReason::Exited, Some(0))
                            .finished
                            .unwrap(),
                        None,
                    )
                };
                let removed = begin("first");
                assert_eq!(finish(begin("second")).unwrap(), CheckState::Passed);
                forget_action("first", "test").unwrap();
                let replacement = begin("first");
                assert_eq!(finish(removed).unwrap_err(), MISSING);
                assert_eq!(load(&path("first").unwrap()).unwrap().0.len(), 1);
                forget_project("first").unwrap();
                assert_eq!(finish(replacement).unwrap_err(), MISSING);
                assert!(!path("first").unwrap().exists());
                assert_eq!(
                    load(&path("second").unwrap()).unwrap().0[0].state(),
                    Some(CheckState::Passed)
                );
            })
            .await;
    }

    #[test]
    fn a_project_removal_that_is_not_saved_keeps_its_check_results() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let project = store::add_project(dir.path().display().to_string()).id;
        TEST_DIR.sync_scope(dir.path().to_owned(), || {
            let results = path(&project).unwrap();
            fs::create_dir_all(results.parent().unwrap()).unwrap();
            fs::write(&results, "[]").unwrap();
            store::refuse_saves_for_test(&dir.path().join("chats.json"), true);
            assert!(store::remove_project(&project, || {}).is_err());
            assert!(store::project(&project).is_some() && results.is_file());
            store::refuse_saves_for_test(&dir.path().join("chats.json"), false);
            store::remove_project(&project, || {}).unwrap();
            assert!(store::project(&project).is_none() && !results.exists());
        });
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Current-thread test runtime serializes global TEST_STORE across test threads.
    async fn worktree_checks_refresh_using_their_action_inputs_and_keep_main_history() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = Fixture::new();
        let data = fixture.root.with_file_name("data");
        fs::create_dir(&data).unwrap();
        store::load(data.join("chats.json")).unwrap();
        let project = store::add_project(browse::display_path(&fixture.root)).id;
        let chat = store::new_id();
        let worktree = data.join("worktrees").join(&project).join(&chat);
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join(".git"), "gitdir: fixture").unwrap();
        let worktree = worktree.canonicalize().unwrap();
        let checkout_path = worktree.to_str().unwrap().to_owned();
        store::create_worktree_chat(
            chat.clone(), &project, "Check worktree", crate::accounts::DEFAULT,
            store::ChatWorktree {
                root: checkout_path.clone(), path: checkout_path, branch: "worktree".into(), base: String::new(),
                ..Default::default()
            },
        ).unwrap();
        actions::tests::seed_for(&fixture, &project);
        fs::copy(fixture.root.join("runner.exe"), worktree.join("runner.exe")).unwrap();
        fs::write(worktree.join("script.js"), "worktree version").unwrap();

        TEST_DIR.scope(data.clone(), actions::TEST_PATH.scope(fixture.data.clone(), async {
            let mut legacy = completed(1, "example", StopReason::Exited, Some(0));
            legacy.tested.action_fingerprint = actions::prepare(project.clone(), &fixture.root, "example")
                .unwrap().check_fingerprint();
            let mut old_json = json!([legacy]);
            old_json[0].as_object_mut().unwrap().remove("chat");
            fs::write(path(&project).unwrap(), serde_json::to_vec(&old_json).unwrap()).unwrap();

            let worktree_action = actions::prepare(project.clone(), &worktree, "example").unwrap();
            let pending = begin(
                (&project, Some(chat.clone())), "example", &worktree.join("runner.exe"), &[],
                &worktree, worktree_action.check_fingerprint(), Workspace::NoGit,
            ).unwrap();
            let id = pending.id.clone();
            let finished = completed(2, "example", StopReason::Exited, Some(0)).finished.unwrap();
            assert_eq!(pending.finish(finished, None).unwrap(), CheckState::Passed);

            let main = refresh(project.clone(), None, None).await.unwrap();
            assert_eq!(main.len(), 1);
            assert_eq!(main[0]["chat"], Value::Null);
            assert_eq!(main[0]["state"], "passed");
            let scoped = refresh(project.clone(), Some(chat.clone()), None).await.unwrap();
            assert_eq!(scoped.len(), 1);
            assert_eq!(scoped[0]["id"], id);
            assert_eq!(scoped[0]["chat"], chat);
            assert_eq!(scoped[0]["state"], "passed");

            fs::write(worktree.join("script.js"), "edited worktree version").unwrap();
            let detail = refresh(project.clone(), None, Some(id)).await.unwrap();
            assert_eq!(detail[0]["state"], "stale");
            assert_eq!(refresh(project.clone(), None, None).await.unwrap()[0]["state"], "passed");
        })).await;
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Current-thread test runtime serializes global TEST_STORE across test threads.
    async fn a_failed_action_save_leaves_its_check_history_alone() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = Fixture::new();
        let data = fixture.root.with_file_name("data");
        fs::create_dir(&data).unwrap();
        store::load(data.join("chats.json")).unwrap();
        let project = store::add_project(browse::display_path(&fixture.root)).id;
        actions::tests::seed_for(&fixture, &project);

        TEST_DIR.scope(data.clone(), actions::TEST_PATH.scope(fixture.data.clone(), async {
            save(&path(&project).unwrap(), &Data(vec![completed(1, "example", StopReason::Exited, Some(0))])).unwrap();
            let rows = || load(&path(&project).unwrap()).unwrap().0;
            let edited = actions::tests::timed_definition(100);

            // A directory where the actions store stages its save makes that save fail.
            let stage = fixture.data.with_extension("tmp");
            fs::create_dir(&stage).unwrap();
            assert!(actions::edit_action(&project, "example", edited.clone()).is_err());
            assert!(!rows()[0].invalidated, "a failed edit must not mark the passed check stale");
            assert!(actions::delete_action(&project, "example").is_err());
            assert_eq!(rows().len(), 1, "a failed delete must keep the action's check history");

            fs::remove_dir(&stage).unwrap();
            actions::edit_action(&project, "example", edited).unwrap();
            assert!(rows()[0].invalidated);
            actions::delete_action(&project, "example").unwrap();
            assert!(rows().is_empty());
        })).await;
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Current-thread test runtime serializes global TEST_STORE across test threads.
    async fn deleting_a_worktree_chat_forgets_its_check_runs() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = Fixture::new();
        let data = fixture.root.with_file_name("data");
        fs::create_dir(&data).unwrap();
        store::load(data.join("chats.json")).unwrap();
        let project = store::add_project(browse::display_path(&fixture.root)).id;
        let worktree_chat = |title: &str| {
            let chat = store::new_id();
            let checkout = data.join("worktrees").join(&project).join(&chat);
            fs::create_dir_all(&checkout).unwrap();
            fs::write(checkout.join(".git"), "gitdir: fixture").unwrap();
            let checkout = checkout.canonicalize().unwrap().to_str().unwrap().to_owned();
            store::create_worktree_chat(chat.clone(), &project, title, crate::accounts::DEFAULT,
                store::ChatWorktree { root: checkout.clone(), path: checkout, branch: title.into(), base: String::new(), ..Default::default() },
            ).unwrap();
            chat
        };
        let (gone, kept) = (worktree_chat("gone"), worktree_chat("kept"));

        // Test check files use the project id as their name. Keep chats.json separate.
        let checks = data.join("check-results");
        fs::create_dir(&checks).unwrap();
        TEST_DIR.scope(checks, async {
            let row = |id: usize, chat: Option<&String>| Run { chat: chat.cloned(),
                ..completed(id, "test", StopReason::Exited, Some(0)) };
            save(&path(&project).unwrap(), &Data(vec![row(1, Some(&gone)), row(2, Some(&kept)), row(3, None)])).unwrap();
            store::delete_chat(&gone).unwrap();
            let ids: Vec<_> = load(&path(&project).unwrap()).unwrap().0.into_iter().map(|row| row.id).collect();
            assert_eq!(ids, ["2", "3"], "the other chats keep their check runs");
            let plain = store::start_turn(None, &[], None, store::PLAIN, "plain", Default::default(), None).unwrap();
            let folder = store::chat_folder(&plain).unwrap().canonicalize().unwrap();
            assert_eq!(workspace_root(store::PLAIN, Some(&plain)), Some(folder));
            let runs = path(store::PLAIN).unwrap();
            save(&runs, &Data(vec![row(4, Some(&plain))])).unwrap();
            store::delete_chat(&plain).unwrap();
            assert!(!runs.exists(), "deleted plain chat output must not stay on disk");
        }).await;
    }

    #[tokio::test]
    async fn git_snapshot_tracks_file_bytes_even_when_status_stays_the_same() {
        let fixture = Fixture::new();
        let root = &fixture.root;
        let git = |args: &[&str]| {
            #[cfg(windows)]
        use std::os::windows::process::CommandExt;
            let mut command = Command::new("git");
            command
                .args(args)
                .current_dir(browse::display_path(root));
            #[cfg(windows)]
            command.creation_flags(0x0800_0000);
            let output = crate::shell::capture_process(&mut command).unwrap();
            assert!(output.status.success(), "git {args:?}: {:?}", output);
        };
        assert_eq!(snapshot(root, SNAPSHOT_TIME).await, Workspace::NoGit);
        git(&["init"]);
        fs::write(root.join(".env.example"), "a").unwrap();
        let protected = snapshot(root, SNAPSHOT_TIME).await;
        assert!(matches!(protected, Workspace::Git { .. }));
        fs::write(root.join(".env.example"), "changed").unwrap();
        assert_ne!(snapshot(root, SNAPSHOT_TIME).await, protected);
        fs::write(root.join("code.txt"), "v1").unwrap();
        git(&["add", "code.txt"]);
        git(&["update-index", "--assume-unchanged", "code.txt"]);
        let mut row = completed(1, "test", StopReason::Exited, Some(0));
        row.tested.workspace = snapshot(root, SNAPSHOT_TIME).await;
        assert!(matches!(
            row.tested.workspace,
            Workspace::Git { head: None, .. }
        ));
        fs::write(root.join("code.txt"), "v2").unwrap();
        let edited = snapshot(root, SNAPSHOT_TIME).await;
        assert!(matches!(edited, Workspace::Git { .. }), "{edited:?}");
        assert!(row.recheck(&edited, Some(&"action".into())));
        assert_eq!(row.state(), Some(CheckState::Stale));
        fs::write(root.join("new.txt"), "one").unwrap();
        let untracked = snapshot(root, SNAPSHOT_TIME).await;
        fs::write(root.join("new.txt"), "two").unwrap();
        assert_ne!(snapshot(root, SNAPSHOT_TIME).await, untracked);
        assert_eq!(snapshot(root, Duration::ZERO).await, Workspace::Unavailable);
        // A clean tracked file (known only through Git's status) and a project in a subfolder.
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/lib.txt"), "a").unwrap();
        git(&["add", "sub/lib.txt"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x"]);
        let sub = root.join("sub").canonicalize().unwrap();
        let (whole, part) = (snapshot(root, SNAPSHOT_TIME).await, snapshot(&sub, SNAPSHOT_TIME).await);
        assert!(matches!(&part, Workspace::Git { head: Some(_), .. }), "{part:?}");
        fs::write(root.join("sub/lib.txt"), "b").unwrap();
        assert_ne!(snapshot(root, SNAPSHOT_TIME).await, whole);
        let edited = snapshot(&sub, SNAPSHOT_TIME).await;
        assert!(matches!(&edited, Workspace::Git { .. }) && edited != part, "{edited:?}");
        fs::write(root.join("sub/lib.txt"), "a").unwrap();
        assert_eq!(snapshot(&sub, SNAPSHOT_TIME).await, part, "reverted to the tested bytes");
        fs::write(root.join("outside.txt"), "x").unwrap();
        assert_eq!(snapshot(&sub, SNAPSHOT_TIME).await, part, "a change outside the project folder");
    }
}
