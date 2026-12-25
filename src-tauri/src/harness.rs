//! Persistent, single-run Harness² scheduler.
//! Base → Propose (INV, DOM) → Probe → Compose → Final → blind Select → Reflect → Done.
mod blind;
mod evidence;
mod jobs;
pub(crate) mod owner;
mod prompts;
#[cfg(test)]
mod release_checks;
mod reply;
mod validate;

use crate::{chat, git::run_snapshot, store};
pub(crate) use jobs::{role_refusal, PROMPT_BESIDE_CHECKOUT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex as SyncMutex,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Webview};
use tokio::sync::{Mutex, Notify};

const FILES: [&str; 4] = [
    "AGENTS.md",
    ".agents/skills",
    ".agents/agents",
    ".agents/rules",
];
static CONTROL: Mutex<()> = Mutex::const_new(());
static CHANGED: Notify = Notify::const_new();
/// Why a run's prompt is waiting to start (no free page, a page still connecting, the app
/// restarting), by run. Not saved: it lasts only while the step waits, and the panel shows it.
static WAITING: std::sync::Mutex<BTreeMap<String, String>> = std::sync::Mutex::new(BTreeMap::new());
static LAUNCH_FAILURES: SyncMutex<BTreeMap<String, String>> = SyncMutex::new(BTreeMap::new());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Stage {
    Base,
    Propose {
        /// Only H1 runs, which parked here, set a reason.
        #[serde(default)]
        reason: String,
    },
    Probe,
    Compose,
    Final,
    Select,
    Reflect,
    Done,
    Paused {
        reason: String,
        resume_at: Option<u64>,
    },
    Failed {
        error: String,
    },
    Stopped,
}

impl Stage {
    /// A stage the scheduler works on.
    fn active(&self) -> bool {
        matches!(
            self,
            Stage::Base
                | Stage::Propose { .. }
                | Stage::Probe
                | Stage::Compose
                | Stage::Final
                | Stage::Select
                | Stage::Reflect
        )
    }
}

/// The four outputs a run compares. `Final` is the composed harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Label {
    Base,
    Inv,
    Dom,
    Final,
}

impl Label {
    const ALL: [Label; 4] = [Label::Base, Label::Inv, Label::Dom, Label::Final];
    fn name(self) -> &'static str {
        match self {
            Label::Base => "base",
            Label::Inv => "inv",
            Label::Dom => "dom",
            Label::Final => "final",
        }
    }
    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.name() == name)
    }
}

/// What one hidden chat of a run does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "label", rename_all = "snake_case")]
pub(crate) enum Job {
    /// Run the task under the label's harness (Base, the probes and Final).
    Attempt(Label),
    /// Edit a harness: INV and DOM propose, `Final` composes.
    Edit(Label),
    Select,
    Reflect,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Attempt {
    pub chat: Option<String>,
    /// Not run, because its harness is the same as this label's.
    pub same_as: Option<Label>,
    pub delivered: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum EditOutcome {
    Changed { changes: Vec<validate::FileChange> },
    KeepBase,
    Invalid { problems: Vec<String> },
    Failed { error: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Edit {
    pub chat: Option<String>,
    pub outcome: EditOutcome,
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Selection {
    pub choice: Label,
    pub why: String,
    /// The harness offered to the owner: the chosen output's label, or Base for none.
    pub harness: Label,
    pub chat: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reflected {
    pub edits: String,
    pub experience: Option<reply::Experience>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    #[serde(default)]
    pub attempts: BTreeMap<Label, Attempt>,
    #[serde(default)]
    pub edits: BTreeMap<Label, Edit>,
    /// The anonymous output letters the selector saw.
    #[serde(default)]
    pub pool: Vec<blind::Letter>,
    #[serde(default)]
    pub selection: Option<Selection>,
    #[serde(default)]
    pub reflection: Option<Reflected>,
    /// Harness files the owner adopted into the project.
    #[serde(default)]
    pub adopted: Vec<String>,
    /// `applied` or `discarded`, once the owner decides about the chosen attempt.
    #[serde(default)]
    pub attempt: Option<String>,
}

impl Record {
    /// The label whose run produced this label's output.
    fn source(&self, mut label: Label) -> Label {
        for _ in 0..4 {
            match self.attempts.get(&label).and_then(|a| a.same_as) {
                Some(next) => label = next,
                None => break,
            }
        }
        label
    }
    fn changed(&self, label: Label) -> bool {
        matches!(
            self.edits.get(&label).map(|e| &e.outcome),
            Some(EditOutcome::Changed { .. })
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Run {
    id: String,
    project: String,
    account: String,
    task: String,
    base: String,
    stage: Stage,
    in_flight: bool,
    interrupted: u8,
    chats: Vec<String>,
    conversations: Vec<String>,
    deleted: Vec<String>,
    #[serde(default)]
    cleanup_after: u64,
    #[serde(default)]
    local_cleaned: bool,
    excluded_paths: Vec<String>,
    created_at: u64,
    /// The stage a pause interrupted.
    #[serde(default)]
    resume: Option<Stage>,
    #[serde(default)]
    jobs: BTreeMap<String, Job>,
    #[serde(default)]
    record: Record,
    /// Steps of the current stage tried again after Gemini answered only with its own error.
    #[serde(default)]
    gemini_retries: u8,
    /// Run chats whose turn Gemini's usage limit cut off, with their job. When the paused stage
    /// resumes, each continues in its own chat instead of starting over (usage audit finding 8).
    #[serde(default)]
    limited: BTreeMap<String, Job>,
    /// The model and level every chat of the run uses, from Settings when the run starts, so one
    /// run never mixes models. Runs saved before this field use the current setting: no model name
    /// is written in the code, and the old fixed one ("4 Neon") no longer exists in Gemini's list.
    #[serde(default)]
    model: Option<RunModel>,
    /// Gemini's usage readings before and after each of the run's prompts, so the run can show
    /// what it used (the shares of the 5-hour window and the week, in percent).
    #[serde(default)]
    usage: Vec<UsagePoint>,
    /// Why the step's prompt has not started yet, for the panel. Never saved (`WAITING`).
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    waiting: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct UsagePoint {
    pub at: u64,
    pub current: u8,
    pub weekly: u8,
}

/// The most usage readings a run keeps: two per prompt, for far more prompts than a run sends.
const USAGE_POINTS: usize = 200;

/// Keep one usage reading on the run, unless it repeats the last one.
async fn note_usage(app: &AppHandle, id: &str, usage: &Value) {
    let read = |pool: &str| usage[pool]["used"].as_u64().filter(|v| *v <= 100).map(|v| v as u8);
    let (Some(current), Some(weekly)) = (read("current"), read("weekly")) else { return };
    let _guard = CONTROL.lock().await;
    let Ok(mut run) = get(id) else { return };
    let point = UsagePoint { at: store::now(), current, weekly };
    if run.usage.last().is_some_and(|last| (last.current, last.weekly) == (current, weekly)) {
        return;
    }
    if run.usage.len() >= USAGE_POINTS {
        run.usage.remove(0);
    }
    run.usage.push(point);
    if let Err(error) = save(app, &run) {
        crate::log::add(format!("harness: could not save run {id}'s usage reading: {error}"));
    }
}

/// Read Gemini's usage after a run's turn and keep it on the run.
pub(crate) async fn note_turn_usage(app: &AppHandle, run: &Run) {
    let _profile = crate::accounts::PROFILE_OPERATION.read().await;
    if crate::accounts::active_id(app) != run.account {
        return;
    }
    if let Ok(usage) = crate::gemini::hollow::usage(app).await {
        note_usage(app, &run.id, &usage).await;
    }
}

/// A Gemini model and thinking level by name, as the owner chose them in Settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunModel {
    pub model: String,
    pub level: String,
}

impl RunModel {
    fn from_settings() -> Self {
        let settings = crate::api::settings();
        RunModel { model: settings.harness_model, level: settings.harness_level }
    }
    /// Why a step cannot start when the account does not offer this model.
    pub(crate) fn missing(&self) -> String {
        format!("Check that the run account offers {} {}.", self.model, self.level)
    }
}

impl Run {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn model(&self) -> RunModel {
        self.model.clone().unwrap_or_else(RunModel::from_settings)
    }
    fn terminal(&self) -> bool {
        matches!(
            self.stage,
            Stage::Done | Stage::Failed { .. } | Stage::Stopped
        )
    }
    fn recover(&mut self) {
        if self.in_flight && !self.terminal() {
            self.in_flight = false;
            if self.chats.is_empty() {
                self.stage = Stage::Failed {
                    error: "Harness staging was interrupted.".into(),
                };
            } else if self.interrupted == 0 {
                self.interrupted = 1;
            } else {
                self.stage = Stage::Failed {
                    error: "The run was interrupted again after restarting.".into(),
                };
            }
        }
    }
}

fn id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn valid(run: &Run, project: &str, name: &str) -> bool {
    run.project == project
        && run.id == name
        && id(name)
        && id(project)
        && run.chats.iter().all(|chat| id(chat))
        && run.jobs.keys().all(|chat| run.chats.contains(chat))
        && run.interrupted <= 1
        && matches!(run.base.len(), 40 | 64)
        && run.base.bytes().all(|b| b.is_ascii_hexdigit())
        && !run.task.trim().is_empty()
        && run.task.len() <= 32 * 1024
}

fn directory(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.to_string()),
    }
    if crate::tools::entry_metadata(path)?.is_dir() {
        Ok(())
    } else {
        Err("Expected an app-owned directory.".into())
    }
}

#[cfg(test)]
static TEST_ROOT: SyncMutex<Option<PathBuf>> = SyncMutex::new(None);
#[cfg(test)]
static TEST_ROOT_USE: SyncMutex<()> = SyncMutex::new(());

/// Point the harness folder at a test folder for as long as the guard lives, so run files never
/// reach the real profile. Tests that use it run one at a time.
#[cfg(test)]
pub(crate) struct TestRoot {
    _one_at_a_time: std::sync::MutexGuard<'static, ()>,
    _folder: crate::test_dir::TestDir,
}

/// How many runs a project has on disk, for tests outside this module.
#[cfg(test)]
pub(crate) fn run_count(project: &str) -> usize {
    read_runs(Some(project)).map_or(0, |runs| runs.len())
}

#[cfg(test)]
pub(crate) fn test_root() -> TestRoot {
    let guard = TEST_ROOT_USE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = crate::test_dir::test_dir();
    *TEST_ROOT.lock().unwrap() = Some(dir.path().join("data"));
    TestRoot { _one_at_a_time: guard, _folder: dir }
}

#[cfg(test)]
impl Drop for TestRoot {
    fn drop(&mut self) {
        *TEST_ROOT.lock().unwrap() = None;
    }
}

fn root() -> Result<PathBuf, String> {
    #[cfg(test)]
    let data = match TEST_ROOT.lock().unwrap().clone() {
        Some(data) => {
            fs::create_dir_all(&data).map_err(|e| e.to_string())?;
            data
        }
        None => store::data_dir()?,
    };
    #[cfg(not(test))]
    let data = store::data_dir()?;
    let path = data.join("harness");
    directory(&path)?;
    Ok(path)
}

pub(crate) fn run_dir(project: &str, run: &str) -> Result<PathBuf, String> {
    if !id(project) || !id(run) {
        return Err("Invalid harness run identifier.".into());
    }
    let root = root()?;
    let project = root.join(project);
    let runs = project.join("runs");
    let path = runs.join(run);
    for path in [&project, &runs, &path] {
        directory(path)?;
    }
    Ok(path)
}

pub(crate) fn checkout_relative(project: &str, run: &str, chat: &str) -> Option<PathBuf> {
    if [project, run, chat].into_iter().all(id) {
        Some(
            Path::new("harness")
                .join(project)
                .join("runs")
                .join(run)
                .join(chat)
                .join("checkout"),
        )
    } else {
        None
    }
}

fn read_runs(filter: Option<&str>) -> Result<Vec<Run>, String> {
    let mut runs = Vec::new();
    let entries = |p: &Path| fs::read_dir(p).map_err(|e| e.to_string());
    for project in entries(&root()?)? {
        let project = project.map_err(|e| e.to_string())?;
        let pid = project.file_name().to_string_lossy().into_owned();
        if !id(&pid) || filter.is_some_and(|f| f != pid) {
            continue;
        }
        crate::tools::entry_metadata(&project.path())?;
        let path = project.path().join("runs");
        if !path.exists() {
            continue;
        }
        crate::tools::entry_metadata(&path)?;
        for item in entries(&path)? {
            let item = item.map_err(|e| e.to_string())?;
            let rid = item.file_name().to_string_lossy().into_owned();
            if !id(&rid) {
                continue;
            }
            crate::tools::entry_metadata(&item.path())?;
            if let Some(run) =
                store::load_critical(&item.path().join("run.json"), |r| valid(r, &pid, &rid))?
            {
                RUN_PROJECTS.lock().unwrap().insert(run.id.clone(), run.project.clone());
                runs.push(run);
            }
        }
    }
    runs.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    Ok(runs)
}

static RUN_PROJECTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn get(run: &str) -> Result<Run, String> {
    if let Some(project) = RUN_PROJECTS.lock().unwrap().get(run).cloned() {
        if id(&project) && id(run) {
            if let Ok(path) = run_dir(&project, run) {
                if let Ok(Some(found)) = store::load_critical(&path.join("run.json"), |r| valid(r, &project, run)) {
                    return Ok(found);
                }
            }
        }
    }
    read_runs(None)?
        .into_iter()
        .find(|r| r.id == run)
        .ok_or("Unknown harness run.".into())
}

/// The run's conversations still on Gemini.
fn undeleted(run: &Run) -> Vec<String> {
    conversations(run).into_iter().filter(|path| !run.deleted.contains(path)).collect()
}

fn unfinished(run: &Run) -> bool {
    !run.terminal() || run.in_flight || !undeleted(run).is_empty()
}

/// Run folders to delete with the project, and Gemini conversations to delete with it. With
/// developer mode off nothing advances or shows a run, so an unfinished one goes too instead of
/// holding the project for good.
pub(crate) async fn reserve_project_removal(
    project: &str,
    developer: bool,
) -> Result<(tokio::sync::MutexGuard<'static, ()>, Vec<PathBuf>, Vec<String>), String> {
    let guard = CONTROL.lock().await;
    let mut results = Vec::new();
    let mut left = Vec::new();
    for run in read_runs(Some(project))? {
        if developer && unfinished(&run) {
            return Err(
                "Finish the harness run and its Gemini cleanup before removing the project.".into(),
            );
        }
        left.extend(undeleted(&run));
        if !run.local_cleaned {
            clean_local(&run)?;
        }
        reserve_result(&run_dir(&run.project, &run.id)?, &mut results)?;
    }
    // Then the rest of its Harness² folder (run records, library): a project added again gets a
    // new id, so nothing would read them, and they stayed on disk for good.
    let folder = root()?.join(project);
    if id(project) && folder.exists() {
        results.push(folder);
    }
    Ok((guard, results, left))
}

fn reserve_result(dir: &Path, results: &mut Vec<PathBuf>) -> Result<(), String> {
    // Another run, a dirty worktree or a failed store save may still veto removal.
    let path = dir.join("result");
    match path.symlink_metadata() {
        Ok(meta) => {
            crate::tools::check_link(&path, &meta).map_err(|e| e.to_string())?;
            results.push(path);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    Ok(())
}

pub(crate) fn remove_results(results: Vec<PathBuf>) {
    for path in results {
        if let Err(error) = remove_directory(&path) {
            crate::log::add(format!("harness: could not remove a deleted project's result ({error})"));
        }
    }
}

#[test]
fn aborted_project_removal_leaves_the_review_copy_intact() {
    let fixture = crate::test_dir::test_dir();
    let result = fixture.path().join("result");
    fs::create_dir(&result).unwrap();
    let patch = result.join("attempt.diff");
    fs::write(&patch, "review").unwrap();
    let mut pending = Vec::new();
    reserve_result(fixture.path(), &mut pending).unwrap();
    drop(pending); // Another worktree failed the clean check.
    assert_eq!(fs::read_to_string(&patch).unwrap(), "review");
    let mut pending = Vec::new();
    reserve_result(fixture.path(), &mut pending).unwrap();
    remove_results(pending);
    assert!(!result.exists());
}

/// With developer mode off, the account's unfinished runs end here: without the account nothing can
/// go on or delete their conversations.
pub(crate) async fn reserve_account_removal(
    app: &AppHandle,
    account: &str,
    developer: bool,
) -> Result<tokio::sync::MutexGuard<'static, ()>, String> {
    let guard = CONTROL.lock().await;
    let runs = read_runs(None)?.into_iter().filter(|run| run.account == account && unfinished(run));
    for mut run in runs {
        if developer {
            return Err("Stop the harness run and finish its Gemini cleanup before removing its Google account.".into());
        }
        if !run.terminal() { run.stage = Stage::Stopped; }
        run.in_flight = false;
        run.deleted = conversations(&run);
        save(app, &run)?;
    }
    Ok(guard)
}

fn save(app: &AppHandle, run: &Run) -> Result<(), String> {
    RUN_PROJECTS.lock().unwrap().insert(run.id.clone(), run.project.clone());
    let path = run_dir(&run.project, &run.id)?.join("run.json");
    let mut run = run.clone();
    run.waiting = None;
    store::save_critical_with_backup(&path, &run, |r| valid(r, &run.project, &run.id), true)?;
    let _ = app.emit_to("main", "harness-run", with_waiting(run));
    CHANGED.notify_one();
    Ok(())
}

/// The run as the UI sees it: with why its step is waiting, if it is.
fn with_waiting(mut run: Run) -> Run {
    run.waiting = WAITING.lock().unwrap().get(&run.id).cloned();
    run
}

/// Record (or clear, with `None`) why a run's prompt waits, and tell the UI when it changes.
pub(crate) fn note_waiting(app: &AppHandle, id: &str, reason: Option<String>) {
    let changed = {
        let mut waiting = WAITING.lock().unwrap();
        match reason {
            Some(reason) => waiting.insert(id.to_owned(), reason.clone()).as_ref() != Some(&reason),
            None => waiting.remove(id).is_some(),
        }
    };
    if changed {
        if let Ok(run) = get(id) {
            let _ = app.emit_to("main", "harness-run", with_waiting(run));
        }
    }
}

fn copy_harness(from: &Path, to: &Path, relative: &Path) -> Result<(), String> {
    let src = from.join(relative);
    let dst = to.join(relative);
    match src.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
        Ok(_) => {}
    }
    let src = crate::tools::resolve_at(from, relative, false)?;
    let metadata = crate::tools::entry_metadata(&src)?;
    if metadata.is_file() {
        let parent = relative.parent().ok_or("Missing harness parent.")?;
        let mut dir = to.to_owned();
        for part in parent {
            dir.push(part);
            directory(&dir)?;
        }
        let file = crate::tools::open_verified(&src, fs::File::options().read(true))
            .map_err(|e| e.to_string())?;
        let mut text = Vec::new();
        file.take(256 * 1024 + 1)
            .read_to_end(&mut text)
            .map_err(|e| e.to_string())?;
        if text.len() > 256 * 1024 {
            return Err("A harness file exceeds 256 KiB.".into());
        }
        return store::write_atomic(&dst, &text).map_err(|e| e.to_string());
    }
    if !metadata.is_dir() {
        return Err("Unsupported harness file type.".into());
    }
    for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if crate::tools::blocked_context_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        copy_harness(from, to, &relative.join(entry.file_name()))?;
    }
    Ok(())
}

pub(crate) fn install_harness(source: &Path, root: &Path) -> Result<(), String> {
    for relative in FILES {
        let path = root.join(relative);
        if let Ok(metadata) = path.symlink_metadata() {
            crate::tools::resolve_at(root, Path::new(relative), false)?;
            if metadata.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
            .map_err(|e| e.to_string())?;
        }
        copy_harness(source, root, Path::new(relative))?;
    }
    Ok(())
}

fn usage_gate(usage: &Value, now: u64, current: u8, weekly: u8) -> Result<Option<u64>, String> {
    if !(1..=100).contains(&current) || !(1..=100).contains(&weekly) {
        return Err("Harness usage settings are out of range.".into());
    }
    let mut resets = None;
    for (pool, ceiling) in [("current", current), ("weekly", weekly)] {
        let used = usage[pool]["used"]
            .as_u64()
            .filter(|v| *v <= 100)
            .ok_or_else(|| format!("Gemini did not report usable {pool} usage."))?;
        if used >= u64::from(ceiling) {
            let reset = usage[pool]["reset_at"]
                .as_u64()
                .filter(|v| *v > now)
                .ok_or_else(|| format!("Gemini did not report the {pool} reset time."))?;
            resets = Some(resets.map_or(reset, |old: u64| old.max(reset)));
        }
    }
    Ok(resets)
}

/// Why and until when a run pauses before a prompt. Usage Gemini reported incompletely (above
/// the limit without a reset time, seen live 2026-12-12 at 93 %) is read again in a minute, like
/// a failed read, rather than leaving the run paused until the owner resumes it.
fn usage_pause(gate: Result<Option<u64>, String>, now: u64) -> Option<(String, Option<u64>)> {
    match gate {
        Ok(None) => None,
        Ok(Some(reset)) => Some(("Gemini usage is above the run limit.".into(), Some(reset))),
        Err(error) => Some((error, Some(now + 60_000))),
    }
}

#[tauri::command]
pub(crate) async fn harness_run_start(
    app: AppHandle,
    webview: Webview,
    project: String,
    chat: Option<String>,
    task: Option<String>,
) -> Result<Run, String> {
    crate::attach::main_only(&webview)?;
    crate::api::harness_only()?;
    start(&app, project, chat, task).await
}

/// Starts a run on the project's task: from the owner's start dialog, or from a schedule the owner set up.
pub(crate) async fn start(
    app: &AppHandle,
    project: String,
    chat: Option<String>,
    task: Option<String>,
) -> Result<Run, String> {
    // The command and the scheduler both start here.
    crate::api::harness_only()?;
    let _guard = CONTROL.lock().await;
    if read_runs(None)?
        .iter()
        .any(|r| !r.terminal() || r.in_flight)
    {
        return Err("Stop or finish the current harness run first.".into());
    }
    let root = crate::files::project_root(&project)?;
    let source = chat
        .as_deref()
        .map(|id| store::chat(id).filter(|c| c.project == project && c.harness_run.is_none()))
        .map(|c| c.ok_or("Choose a regular chat in this project."))
        .transpose()?;
    let task = task
        .or_else(|| {
            source.as_ref().and_then(|c| {
                c.messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "user")
                    .map(|m| m.text.clone())
            })
        })
        .filter(|t| !t.trim().is_empty() && t.len() <= 32 * 1024)
        .ok_or("Supply a task of up to 32 KiB.")?;
    let base = run_snapshot::base(&root).await?;
    let mut run = Run {
        id: store::new_id(),
        project,
        account: crate::accounts::active_id(app),
        task,
        base,
        stage: Stage::Base,
        in_flight: true,
        interrupted: 0,
        chats: vec![],
        conversations: vec![],
        deleted: vec![],
        cleanup_after: 0,
        local_cleaned: false,
        excluded_paths: vec![],
        created_at: store::now(),
        resume: None,
        jobs: BTreeMap::new(),
        record: Record::default(),
        gemini_retries: 0,
        limited: BTreeMap::new(),
        model: Some(RunModel::from_settings()),
        usage: vec![],
        waiting: None,
    };
    save(app, &run)?;
    let result = (|| {
        let source = run_dir(&run.project, &run.id)?.join("harness");
        directory(&source)?;
        for relative in FILES {
            copy_harness(&root, &source, Path::new(relative))?;
        }
        // Progravity's own prompt as shipped, beside the project's files: runs may edit it too.
        let prompt = source.join(validate::PROMPT_FILE);
        directory(prompt.parent().ok_or("Missing prompt folder.")?)?;
        store::write_atomic(&prompt, crate::prompt::TEMPLATE.as_bytes()).map_err(|e| e.to_string())?;
        Ok::<_, String>(())
    })();
    run.in_flight = false;
    if let Err(error) = &result {
        run.stage = Stage::Failed {
            error: error.clone(),
        };
    }
    save(app, &run)?;
    result?;
    Ok(run)
}

#[tauri::command]
pub(crate) async fn harness_run_list(
    webview: Webview,
    project: String,
) -> Result<Vec<Run>, String> {
    crate::attach::main_only(&webview)?;
    crate::api::harness_only()?;
    if !id(&project) {
        return Err("Invalid project identifier.".into());
    }
    Ok(read_runs(Some(&project))?.into_iter().map(with_waiting).collect())
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Pause,
    Resume,
    Stop,
}

async fn change(
    app: &AppHandle,
    webview: &Webview,
    id: &str,
    action: Action,
) -> Result<Run, String> {
    crate::attach::main_only(webview)?;
    crate::api::harness_only()?;
    let _guard = CONTROL.lock().await;
    let mut run = get(id)?;
    if run.terminal() {
        return Err("The harness run has ended.".into());
    }
    match action {
        Action::Resume => {
            if !matches!(run.stage, Stage::Paused { .. }) {
                return Err("Only a paused harness run can resume.".into());
            }
            if run.in_flight {
                return Err("Wait for the interrupted step to stop.".into());
            }
            run.stage = run.resume.take().unwrap_or(Stage::Base);
            if let Stage::Propose { reason } = &mut run.stage {
                reason.clear();
            }
        }
        Action::Pause => {
            if run.stage.active() {
                run.resume = Some(run.stage.clone());
            }
            run.stage = Stage::Paused {
                reason: "Paused by the owner.".into(),
                resume_at: None,
            };
        }
        Action::Stop => run.stage = Stage::Stopped,
    }
    save(app, &run)?;
    if action != Action::Resume {
        for chat in &run.chats {
            if let Some(turn) = chat::running_turn(chat) {
                chat::chat_stop(Some(turn));
            }
        }
    }
    Ok(run)
}

#[tauri::command]
pub(crate) async fn harness_run_pause(
    app: AppHandle,
    webview: Webview,
    run: String,
) -> Result<Run, String> {
    change(&app, &webview, &run, Action::Pause).await
}

#[tauri::command]
pub(crate) async fn harness_run_resume(
    app: AppHandle,
    webview: Webview,
    run: String,
) -> Result<Run, String> {
    change(&app, &webview, &run, Action::Resume).await
}

#[tauri::command]
pub(crate) async fn harness_run_stop(
    app: AppHandle,
    webview: Webview,
    run: String,
) -> Result<Run, String> {
    change(&app, &webview, &run, Action::Stop).await
}

pub(crate) fn init(app: &AppHandle) {
    // Without the developer switch, no saved run resumes or cleans up in the background.
    if !crate::api::developer() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if let Err(e) = tick(&app).await {
                crate::log::add(format!("harness: {e}"));
            }
            tokio::select! {
                _ = CHANGED.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            }
        }
    });
}

fn due(stage: &Stage) -> bool {
    matches!(stage, Stage::Paused { resume_at: Some(t), .. } if store::now() >= *t)
}

async fn tick(app: &AppHandle) -> Result<(), String> {
    let runs = {
        // This scheduler runs one step at a time. A durable in-flight marker here
        // is from an interruption or a failed completion save.
        let _guard = CONTROL.lock().await;
        let mut runs = read_runs(None)?;
        for run in &mut runs {
            if run.in_flight {
                run.recover();
                if !run.terminal() {
                    forget_unbacked(run);
                }
                if let Err(error) = purge_attempts(run) {
                    if !run.terminal() {
                        run.stage = Stage::Failed { error };
                    }
                }
                run.in_flight = false;
                save(app, run)?;
            }
        }
        runs
    };
    for run in runs {
        if run.terminal() {
            if let Err(error) = cleanup(app, run).await {
                crate::log::add(format!("harness cleanup: {error}"));
            }
        } else if !run.in_flight && (run.stage.active() || due(&run.stage)) {
            step(app, run).await?;
        }
    }
    Ok(())
}

/// The chats this stage still needs. Outputs that need no turn are recorded by `advance`.
fn pending(run: &Run, stage: &Stage) -> Result<Vec<Job>, String> {
    let record = &run.record;
    let missing = |label: Label| !record.attempts.contains_key(&label);
    Ok(match stage {
        Stage::Base => [Job::Attempt(Label::Base)]
            .into_iter()
            .filter(|_| missing(Label::Base))
            .collect(),
        Stage::Propose { .. } => {
            if missing(Label::Base) {
                return Err(
                    "This run started before harness editing was built. Start a new run.".into(),
                );
            }
            [Label::Inv, Label::Dom]
                .into_iter()
                .filter(|l| !record.edits.contains_key(l))
                .map(Job::Edit)
                .collect()
        }
        Stage::Probe => [Label::Inv, Label::Dom]
            .into_iter()
            .filter(|l| missing(*l))
            .map(Job::Attempt)
            .collect(),
        Stage::Compose => [Job::Edit(Label::Final)]
            .into_iter()
            .filter(|_| !record.edits.contains_key(&Label::Final))
            .collect(),
        Stage::Final => [Job::Attempt(Label::Final)]
            .into_iter()
            .filter(|_| missing(Label::Final))
            .collect(),
        Stage::Select => [Job::Select]
            .into_iter()
            .filter(|_| record.selection.is_none())
            .collect(),
        Stage::Reflect => [Job::Reflect]
            .into_iter()
            .filter(|_| record.reflection.is_none())
            .collect(),
        _ => vec![],
    })
}

/// Record what needs no turn and move to the next stage. Runs under `CONTROL`.
fn advance(run: &mut Run, stage: &Stage) -> Result<Stage, String> {
    let record = &mut run.record;
    Ok(match stage {
        Stage::Base => Stage::Propose {
            reason: String::new(),
        },
        Stage::Propose { .. } => {
            for label in [Label::Inv, Label::Dom] {
                if record.attempts.contains_key(&label) {
                    continue;
                }
                let same_as = if !record.changed(label) {
                    Some(Label::Base)
                } else if label == Label::Dom
                    && record.changed(Label::Inv)
                    && jobs::same_harness(&run_dir(&run.project, &run.id)?, Label::Inv, Label::Dom)?
                {
                    Some(Label::Inv)
                } else {
                    None
                };
                if let Some(same_as) = same_as {
                    record.attempts.insert(
                        label,
                        Attempt {
                            same_as: Some(same_as),
                            ..Attempt::default()
                        },
                    );
                }
            }
            Stage::Probe
        }
        Stage::Probe => {
            if !record.changed(Label::Inv) && !record.changed(Label::Dom) {
                record.edits.entry(Label::Final).or_insert(Edit {
                    chat: None,
                    outcome: EditOutcome::KeepBase,
                    notes: "Neither editor changed the harness, so nothing was composed.".into(),
                });
            }
            Stage::Compose
        }
        Stage::Compose => {
            if !record.attempts.contains_key(&Label::Final) {
                let mut same_as = (!record.changed(Label::Final)).then_some(Label::Base);
                for label in [Label::Inv, Label::Dom] {
                    if same_as.is_none()
                        && record.changed(label)
                        && jobs::same_harness(
                            &run_dir(&run.project, &run.id)?,
                            label,
                            Label::Final,
                        )?
                    {
                        same_as = Some(label);
                    }
                }
                if let Some(same_as) = same_as {
                    record.attempts.insert(
                        Label::Final,
                        Attempt {
                            same_as: Some(same_as),
                            ..Attempt::default()
                        },
                    );
                }
            }
            Stage::Final
        }
        Stage::Final => {
            let dir = || run_dir(&run.project, &run.id);
            record.pool = jobs::pool(record, &run.id, run.created_at, |source| {
                jobs::output(&dir()?, source)
            })?;
            match record.pool.as_slice() {
                [] => return Err("No run delivered an output to choose from.".into()),
                [only] => {
                    let choice = only
                        .labels
                        .first()
                        .and_then(|l| Label::parse(l))
                        .ok_or("Invalid output pool.")?;
                    record.selection = Some(Selection {
                        choice,
                        why: "Every run that delivered produced the same output, so no selection turn was needed.".into(),
                        harness: jobs::offered(record, &only.labels),
                        chat: None,
                    });
                }
                _ => {}
            }
            Stage::Select
        }
        Stage::Select => {
            if nothing_to_reflect(record) {
                // Both editors kept the base harness: the edit table is "none" and a lesson needs
                // a contrast, so a reflection turn has nothing to say (live 2026-12-12: "lesson:
                // none"). Record that here and save the turn. Failed or invalid edits
                // still get a reflection.
                record.reflection.get_or_insert(Reflected {
                    edits: "None: both editors kept the base harness.".into(),
                    experience: None,
                    error: None,
                });
            }
            Stage::Reflect
        }
        Stage::Reflect => {
            jobs::finish(run)?;
            Stage::Done
        }
        other => other.clone(),
    })
}

/// Every job a stage can run, whether or not it still needs to.
fn stage_jobs(stage: &Stage) -> Vec<Job> {
    match stage {
        Stage::Base => vec![Job::Attempt(Label::Base)],
        Stage::Propose { .. } => vec![Job::Edit(Label::Inv), Job::Edit(Label::Dom)],
        Stage::Probe => vec![Job::Attempt(Label::Inv), Job::Attempt(Label::Dom)],
        Stage::Compose => vec![Job::Edit(Label::Final)],
        Stage::Final => vec![Job::Attempt(Label::Final)],
        Stage::Select => vec![Job::Select],
        Stage::Reflect => vec![Job::Reflect],
        _ => vec![],
    }
}

/// After an interruption, refuse a saved outcome of the interrupted stage whose files are gone:
/// that job runs again instead of the run going on with partial evidence (usage study #2).
fn forget_unbacked(run: &mut Run) {
    let stage = match &run.stage {
        Stage::Paused { .. } => run.resume.clone().unwrap_or(Stage::Base),
        other => other.clone(),
    };
    let dir = match run_dir(&run.project, &run.id) {
        Ok(dir) => dir,
        Err(error) => {
            run.stage = Stage::Failed { error };
            return;
        }
    };
    for (job, why) in jobs::drop_unbacked(&dir, &mut run.record, &stage_jobs(&stage)) {
        crate::log::add(format!("harness: run {} repeats {job:?}: {why}", run.id));
    }
}

/// Save one finished job at once, under the run lock, so an interruption later in the stage
/// does not repeat it (usage study #2). A job whose files are missing counts as failed. The run
/// stays in flight; the end of the step records the same outcome again and moves on.
async fn checkpoint(
    app: &AppHandle,
    run: &str,
    stage: &Stage,
    chat: &str,
    job: Job,
    result: Result<jobs::Done, String>,
) -> Result<jobs::Done, String> {
    let done = result?;
    let _guard = CONTROL.lock().await;
    // Only missing files fail the job. A run that cannot be read now is saved at the end of the
    // step, as before.
    let (mut current, dir) = match get(run).and_then(|r| Ok((run_dir(&r.project, &r.id)?, r))) {
        Ok((dir, current)) => (current, dir),
        Err(error) => {
            crate::log::add(format!("harness: no early save of run {run} after {job:?}: {error}"));
            return Ok(done);
        }
    };
    if !current.in_flight || !(current.stage == *stage || matches!(current.stage, Stage::Paused { .. })) {
        return Ok(done);
    }
    done.clone().record(&mut current.record, chat, job);
    jobs::backed(&dir, &current.record, job)?;
    if let Err(error) = save(app, &current) {
        crate::log::add(format!("harness: could not save run {run} after {job:?}: {error}"));
    }
    Ok(done)
}

async fn step(app: &AppHandle, mut run: Run) -> Result<(), String> {
    let account = crate::accounts::active_id(app);
    if crate::connect::current() != "connected" {
        return Ok(());
    }
    if account != run.account {
        return pause_current(
            app,
            &run.id,
            "The active Gemini account changed.".into(),
            None,
        )
        .await;
    }
    let stage = match &run.stage {
        Stage::Paused { .. } => run.resume.clone().unwrap_or(Stage::Base),
        other => other.clone(),
    };
    let needed = match pending(&run, &stage) {
        Ok(needed) => needed,
        Err(error) => {
            let _guard = CONTROL.lock().await;
            let mut current = get(&run.id)?;
            if current.stage == run.stage {
                current.stage = Stage::Failed { error };
                save(app, &current)?;
            }
            return Ok(());
        }
    };
    let model = if needed.is_empty() {
        None
    } else {
        if run_model(&chat::models(), &run.model()).is_none() {
            return pause_current(app, &run.id, run.model().missing(), None).await;
        }
        Some(())
    };
    let assigned: Vec<(String, Job, bool)>;
    {
        let _guard = CONTROL.lock().await;
        let mut current = get(&run.id)?;
        if current.stage != run.stage || current.in_flight {
            return Ok(());
        }
        if current.stage != stage {
            current.resume = None;
            current.interrupted = 0;
        }
        current.stage = stage.clone();
        let (jobs, dropped) = assign(&mut current, &needed);
        assigned = jobs;
        current.in_flight = !assigned.is_empty();
        save(app, &current)?;
        for chat in &dropped {
            if let Err(error) = purge_attempt(&current, chat) {
                crate::log::add(format!("harness: could not remove the cut-off chat {chat}'s folder: {error}"));
            }
        }
        run = current;
    }
    let mut results = Vec::new();
    if model.is_some() {
        let spawn = |(chat, job, resume): &(String, Job, bool)| {
            let (app, run, chat, job, stage, resume) =
                (app.clone(), run.clone(), chat.clone(), *job, stage.clone(), *resume);
            tauri::async_runtime::spawn(async move {
                let result = jobs::run_job(&app, &run, &chat, job, &stage, resume).await;
                checkpoint(&app, &run.id, &stage, &chat, job, result).await
            })
        };
        let joined = |result: Result<Result<jobs::Done, String>, _>| {
            result.unwrap_or_else(|_| Err("A run step ended unexpectedly.".to_owned()))
        };
        // Side by side where this app may run subagents at once, else one after another.
        if crate::agents::enabled() {
            let handles: Vec<_> = assigned.iter().map(spawn).collect();
            for handle in handles {
                results.push(joined(handle.await));
            }
        } else {
            for job in &assigned {
                results.push(joined(spawn(job).await));
            }
        }
    }
    let _guard = CONTROL.lock().await;
    let mut current = get(&run.id)?;
    current.in_flight = false;
    let same = current.stage == stage;
    let resumable = same || matches!(current.stage, Stage::Paused { .. });
    let mut fatal = None;
    let mut retry = false;
    for ((chat, job, _), result) in assigned.iter().zip(results) {
        match result {
            Ok(done) if resumable => done.record(&mut current.record, chat, *job),
            Ok(_) => {}
            Err(error) if same && gemini_retry(&error, current.gemini_retries) => retry = true,
            Err(error) if same => match jobs::failure(&mut current.record, chat, *job, error) {
                Ok(()) => {}
                Err(error) => fatal = fatal.or(Some(error)),
            },
            // The limit paused the run: keep the chat and its folder to continue in.
            Err(error) if cut_by_limit(&current, &error) => {
                current.limited.insert(chat.clone(), *job);
            }
            Err(_) => {}
        }
    }
    if same {
        current.stage = if crate::accounts::active_id(app) != current.account {
            current.resume = Some(stage.clone());
            Stage::Paused {
                reason: "The active Gemini account changed.".into(),
                resume_at: None,
            }
        } else if let Some(error) = fatal {
            Stage::Failed { error }
        } else if retry {
            retry_later(&mut current, &stage, store::now())
        } else if pending(&current, &stage).map_or(true, |left| left.is_empty()) {
            match advance(&mut current, &stage) {
                Ok(next) => {
                    if next != stage {
                        current.interrupted = 0;
                        current.gemini_retries = 0;
                    }
                    next
                }
                Err(error) => Stage::Failed { error },
            }
        } else {
            stage.clone()
        };
    }
    current.conversations = conversations(&current);
    for (chat, _, _) in &assigned {
        if current.limited.contains_key(chat) {
            continue;
        }
        if let Err(error) = purge_attempt(&run, chat) {
            if !current.terminal() {
                current.stage = Stage::Failed { error };
            }
        }
    }
    save(app, &current)
}

/// The chats for a stage's `needed` jobs, each with whether it continues a chat that Gemini's
/// usage limit cut off. A cut-off chat is reused for its job; one whose job is no longer needed
/// is forgotten and returned, so its folder can go. Every other job gets a new chat.
fn assign(run: &mut Run, needed: &[Job]) -> (Vec<(String, Job, bool)>, Vec<String>) {
    let mut limited = std::mem::take(&mut run.limited);
    let mut assigned = Vec::new();
    for &job in needed {
        let resumed = limited.iter().find(|(_, j)| **j == job).map(|(chat, _)| chat.clone());
        match resumed {
            Some(chat) => {
                limited.remove(&chat);
                assigned.push((chat, job, true));
            }
            None => {
                let chat = store::new_id();
                run.chats.push(chat.clone());
                run.jobs.insert(chat.clone(), job);
                assigned.push((chat, job, false));
            }
        }
    }
    (assigned, limited.into_keys().collect())
}

/// Whether a step's error is Gemini's usage limit cutting its turn off while the run paused for
/// it (`jobs::turn` pauses the run first). Then the stage resumes the chat rather than redoing it.
fn cut_by_limit(run: &Run, error: &str) -> bool {
    error.starts_with(jobs::USAGE_LIMIT) && matches!(run.stage, Stage::Paused { .. })
}

#[test]
fn a_chat_cut_off_by_the_usage_limit_is_continued_and_only_its_job_reuses_it() {
    let mut run = test_run();
    run.stage = Stage::Paused { reason: "Gemini usage limit: 5 PM".into(), resume_at: None };
    assert!(cut_by_limit(&run, "Gemini usage limit: 5 PM"));
    assert!(!cut_by_limit(&run, "The step was stopped."), "only the limit keeps a chat");
    let mut active = test_run();
    active.stage = Stage::Select;
    assert!(!cut_by_limit(&active, "Gemini usage limit: 5 PM"), "no pause, so the error is the step's failure");

    let propose = [Job::Edit(Label::Inv), Job::Edit(Label::Dom)];
    run.chats = vec!["Chat00000001".into(), "Chat00000002".into()];
    run.jobs.insert("Chat00000002".into(), Job::Edit(Label::Dom));
    run.limited.insert("Chat00000002".into(), Job::Edit(Label::Dom));
    let (assigned, dropped) = assign(&mut run, &propose);
    assert!(dropped.is_empty());
    assert_eq!(assigned.len(), 2);
    assert!(!assigned[0].2 && assigned[0].1 == Job::Edit(Label::Inv) && assigned[0].0 != "Chat00000002", "INV starts a new chat");
    assert_eq!(assigned[1], ("Chat00000002".to_owned(), Job::Edit(Label::Dom), true), "DOM continues its own chat");
    assert_eq!(run.chats.len(), 3, "only the new chat is added");
    assert!(run.limited.is_empty(), "a continued chat is never continued twice");

    // A cut-off chat whose job is no longer needed is forgotten and its folder can go.
    run.limited.insert("Chat00000002".into(), Job::Edit(Label::Dom));
    let (assigned, dropped) = assign(&mut run, &[Job::Select]);
    assert_eq!(dropped, ["Chat00000002"]);
    assert!(!assigned[0].2 && run.limited.is_empty());
    // A run saved before this field existed still loads.
    let mut saved = serde_json::to_value(test_run()).unwrap();
    saved.as_object_mut().unwrap().remove("limited");
    assert!(serde_json::from_value::<Run>(saved).unwrap().limited.is_empty());
}

fn nothing_to_reflect(record: &Record) -> bool {
    [Label::Inv, Label::Dom].iter().all(|label| {
        matches!(record.edits.get(label).map(|e| &e.outcome), Some(EditOutcome::KeepBase))
    })
}

#[test]
fn reflection_is_skipped_only_when_both_editors_kept_the_base() {
    let keep = || Edit { chat: None, outcome: EditOutcome::KeepBase, notes: String::new() };
    let mut run = test_run();
    run.record.edits.insert(Label::Inv, keep());
    run.record.edits.insert(Label::Dom, keep());
    assert_eq!(advance(&mut run, &Stage::Select).unwrap(), Stage::Reflect);
    assert!(run.record.reflection.as_ref().is_some_and(|r| r.experience.is_none() && r.error.is_none()));
    assert!(pending(&run, &Stage::Reflect).unwrap().is_empty(), "no reflection turn");
    let mut failed = test_run();
    failed.record.edits.insert(Label::Inv, keep());
    failed.record.edits.insert(Label::Dom, Edit { chat: None, outcome: EditOutcome::Failed { error: "x".into() }, notes: String::new() });
    assert_eq!(advance(&mut failed, &Stage::Select).unwrap(), Stage::Reflect);
    assert!(failed.record.reflection.is_none());
    assert_eq!(pending(&failed, &Stage::Reflect).unwrap().len(), 1, "a failed editor still gets a reflection");
}

/// How often a stage's steps are tried again after Gemini answered only with its own error. Seen
/// live 2026-12-12: 4 Neon High answered every prompt that way for a while after a usage reset,
/// and the run lost the selection after spending most of a 5-hour window.
const GEMINI_RETRIES: u8 = 2;
const GEMINI_RETRY_AFTER: u64 = 15 * 60_000;

fn gemini_retry(error: &str, retries: u8) -> bool {
    error == crate::chat::GEMINI_GAVE_UP && retries < GEMINI_RETRIES
}

/// Pause the run and try the stage's unfinished steps again later; nothing was recorded for them.
fn retry_later(run: &mut Run, stage: &Stage, now: u64) -> Stage {
    run.gemini_retries += 1;
    run.resume = Some(stage.clone());
    Stage::Paused {
        reason: "Gemini answered with an error, so the run tries this step again in 15 minutes.".into(),
        resume_at: Some(now + GEMINI_RETRY_AFTER),
    }
}

#[test]
fn a_gemini_error_answer_pauses_and_retries_twice_then_counts_as_a_failure() {
    let mut run = test_run();
    assert!(gemini_retry(crate::chat::GEMINI_GAVE_UP, run.gemini_retries));
    assert!(!gemini_retry("The sandbox could not start.", 0), "other errors keep their handling");
    let paused = retry_later(&mut run, &Stage::Select, 10);
    assert!(matches!(paused, Stage::Paused { resume_at: Some(t), .. } if t == 10 + GEMINI_RETRY_AFTER));
    assert!(run.resume == Some(Stage::Select));
    retry_later(&mut run, &Stage::Select, 10);
    assert!(!gemini_retry(crate::chat::GEMINI_GAVE_UP, run.gemini_retries), "a third error is a failure");
}

/// Call immediately before a Gemini stream sends a prompt, including consent replies.
pub(crate) async fn check_turn_usage(app: &AppHandle, chat: &str) -> Result<(), String> {
    let saved = store::chat(chat).ok_or("The harness chat disappeared.")?;
    let id = saved.harness_run.ok_or("The harness run disappeared.")?;
    let _profile = crate::accounts::PROFILE_OPERATION.read().await;
    let blocked = if crate::accounts::active_id(app) != saved.account_id {
        Some(("The active Gemini account changed.".into(), None))
    } else {
        let settings = crate::api::settings();
        match crate::gemini::hollow::usage(app).await {
            Ok(usage) => {
                note_usage(app, &id, &usage).await;
                let now = store::now();
                usage_pause(
                    usage_gate(&usage, now, settings.harness_window, settings.harness_weekly),
                    now,
                )
            }
            Err(_) => Some((
                "Could not verify Gemini usage.".into(),
                Some(store::now() + 60_000),
            )),
        }
    };
    if let Some((reason, reset)) = blocked {
        pause_current(app, &id, reason.clone(), reset).await?;
        return Err(reason);
    }
    Ok(())
}

async fn pause_current(
    app: &AppHandle,
    id: &str,
    reason: String,
    resume_at: Option<u64>,
) -> Result<(), String> {
    let _guard = CONTROL.lock().await;
    let mut run = get(id)?;
    if run.stage.active() || due(&run.stage) {
        if run.stage.active() {
            run.resume = Some(run.stage.clone());
        }
        run.stage = Stage::Paused { reason, resume_at };
        save(app, &run)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Workspace {
    pub root: PathBuf,
    pub source_git: Vec<PathBuf>,
}

fn paths(chat: &store::Row) -> impl Iterator<Item = &str> {
    chat.conversations().chain(&chat.tried).map(String::as_str)
}

/// The run's model and level as Gemini's live menu spells them, when the account offers both.
/// Matched by name, ignoring case; the names come from the owner's setting, never from code.
pub(crate) fn run_model<'a>(menu: &'a Value, wanted: &RunModel) -> Option<(&'a str, &'a str)> {
    let same = |v: &Value, name: &str| v["label"].as_str().is_some_and(|l| l.trim().eq_ignore_ascii_case(name.trim()));
    // The menu marks an unavailable model with a reason string (`limited`), not `true`.
    let model = menu["modes"].as_array()?.iter().find(|m| same(m, &wanted.model) && !limited(m))?;
    let level = model["levels"].as_array()?.iter().find(|l| same(l, &wanted.level))?;
    Some((model["label"].as_str()?, level["label"].as_str()?))
}

/// A menu model the account cannot use: `gemini::protocol` sets `limited` to the reason shown.
fn limited(model: &Value) -> bool {
    !matches!(model.get("limited"), None | Some(Value::Null) | Some(Value::Bool(false)))
}

#[test]
fn the_run_model_comes_from_the_setting_and_an_unavailable_one_fails_the_preflight() {
    let helium = RunModel { model: "Helium".into(), level: "High".into() };
    let menu = |limited: Value| serde_json::json!({ "modes": [
        { "label": "Neon", "levels": [{ "label": "High" }] },
        { "label": "Helium", "limited": limited, "levels": [{ "label": "Low" }, { "label": "High" }] },
    ] });
    assert_eq!(run_model(&menu(Value::Null), &helium), Some(("Helium", "High")));
    let spelled = RunModel { model: " helium ".into(), level: "HIGH".into() };
    assert_eq!(run_model(&menu(Value::Null), &spelled), Some(("Helium", "High")), "Gemini's spelling is sent");
    assert_eq!(run_model(&menu(serde_json::json!("Not available on this account")), &helium), None, "the menu's reason string, as protocol.rs writes it");
    assert_eq!(run_model(&menu(serde_json::json!(true)), &helium), None);
    assert_eq!(run_model(&menu(Value::Null), &RunModel { model: "Helium".into(), level: "Medium".into() }), None, "no other level instead");
    assert_eq!(run_model(&menu(Value::Null), &RunModel { model: "4 Neon".into(), level: "High".into() }), None, "a renamed model is not guessed");
    assert_eq!(helium.missing(), "Check that the run account offers Helium High.");
    use crate::gemini::protocol::{models_menu, ModelOption, ThinkingLevel};
    let option = |available| ModelOption {
        hex_id: "1".into(),
        name: "Helium".into(),
        subtitle: String::new(),
        mode: 3,
        available,
        thinking_levels: vec![ThinkingLevel { id: 2, label: "High".into(), subtitle: String::new() }],
    };
    assert_eq!(run_model(&models_menu(&[option(false)], None), &helium), None, "the real menu for an unavailable model");
    assert_eq!(run_model(&models_menu(&[option(true)], None), &helium), Some(("Helium", "High")));
    // A run keeps the model it started with; one saved before the field uses the setting.
    let mut run = test_run();
    run.model = Some(RunModel { model: "Neon".into(), level: "High".into() });
    assert_eq!(run.model().model, "Neon");
    let mut saved = serde_json::to_value(test_run()).unwrap();
    saved.as_object_mut().unwrap().remove("model");
    assert!(serde_json::from_value::<Run>(saved).unwrap().model.is_none());
}

fn owned_conversations(run: &Run, chats: &[store::Row]) -> Vec<String> {
    let is_owned = |chat: &store::Row| {
        chat.project == run.project
            && chat.harness_run.as_deref() == Some(&run.id)
            && run.chats.contains(&chat.id)
    };
    let mut paths_owned = std::collections::BTreeSet::new();
    let mut paths_other = std::collections::BTreeSet::new();
    for chat in chats.iter().filter(|c| c.account_id == run.account) {
        if is_owned(chat) {
            paths_owned.extend(
                paths(chat)
                    .filter(|p| {
                        p.strip_prefix("/app/")
                            .is_some_and(crate::binding::channel::is_hex_id)
                    })
                    .map(str::to_ascii_lowercase),
            );
        } else {
            paths_other.extend(paths(chat).map(str::to_ascii_lowercase));
        }
    }
    paths_owned
        .into_iter()
        .filter(|path| !paths_other.contains(path))
        .collect()
}

fn conversations(run: &Run) -> Vec<String> {
    store::inspect_chats(|chats, _| owned_conversations(run, chats))
}

fn remove_directory(path: &Path) -> Result<(), String> {
    match path.symlink_metadata() {
        Ok(metadata) => {
            crate::tools::check_link(path, &metadata).map_err(|e| e.to_string())?;
            fs::remove_dir_all(path).map_err(|e| e.to_string())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn purge_attempt(run: &Run, chat: &str) -> Result<(), String> {
    remove_directory(&run_dir(&run.project, &run.id)?.join(chat))
}

fn purge_attempts(run: &Run) -> Result<(), String> {
    for chat in &run.chats {
        purge_attempt(run, chat)?;
    }
    Ok(())
}

fn clean_local(run: &Run) -> Result<(), String> {
    purge_attempts(run)?;
    let dir = run_dir(&run.project, &run.id)?;
    jobs::clean_evidence(&dir)?;
    remove_directory(&dir.join("harness"))
}

fn cleanup_update(mut latest: Run, progress: &Run) -> Run {
    // Only the scheduler advances cleanup. Owner decisions can change between ticks
    // and while a remote deletion is in progress.
    latest.local_cleaned = progress.local_cleaned;
    latest.conversations.clone_from(&progress.conversations);
    latest.deleted.clone_from(&progress.deleted);
    latest.cleanup_after = progress.cleanup_after;
    latest
}

// Caller holds CONTROL for this read and save, never across a network request.
fn save_cleanup(app: &AppHandle, progress: &Run) -> Result<(), String> {
    let path = run_dir(&progress.project, &progress.id)?.join("run.json");
    let latest = store::load_critical(&path, |r| valid(r, &progress.project, &progress.id))?
        .ok_or("The harness run disappeared.")?;
    save(app, &cleanup_update(latest, progress))
}

#[test]
fn cleanup_preserves_review_decisions_made_while_deleting_a_conversation() {
    let mut saved = test_run();
    saved.stage = Stage::Done;
    let mut progress = saved.clone();
    saved.record.attempt = Some("applied".into());
    saved.record.adopted.push("AGENTS.md".into());
    progress.local_cleaned = true;
    progress.deleted.push("/app/1234".into());
    let updated = cleanup_update(saved, &progress);
    assert_eq!(updated.record.attempt.as_deref(), Some("applied"));
    assert_eq!(updated.record.adopted, ["AGENTS.md"]);
    assert!(updated.local_cleaned);
    assert_eq!(updated.deleted, progress.deleted);
}

async fn cleanup(app: &AppHandle, mut run: Run) -> Result<(), String> {
    if run.in_flight {
        return Ok(());
    }
    if !run.local_cleaned {
        let _guard = CONTROL.lock().await;
        clean_local(&run)?;
        run.local_cleaned = true;
        run.conversations = conversations(&run);
        save_cleanup(app, &run)?;
    }
    let owned = conversations(&run);
    if owned.iter().all(|path| run.deleted.contains(path)) {
        return release_transcripts(&run);
    }
    if crate::accounts::active_id(app) != run.account || store::now() < run.cleanup_after {
        return Ok(());
    }
    let _profile = crate::accounts::PROFILE_OPERATION.read().await;
    if crate::accounts::active_id(app) != run.account || crate::connect::current() != "connected" {
        return Ok(());
    }
    for path in owned {
        if !run.deleted.contains(&path) && conversations(&run).contains(&path) {
            let deleted = crate::gemini::hollow::delete_failed_attempt(app, &path).await;
            let _guard = CONTROL.lock().await;
            if let Err(e) = deleted {
                run.cleanup_after = store::now() + 300_000;
                save_cleanup(app, &run)?;
                return Err(e);
            }
            run.deleted.push(path);
            save_cleanup(app, &run)?;
        }
    }
    release_transcripts(&run)
}

fn release_transcripts(run: &Run) -> Result<(), String> {
    // Keep the records pinned until all known run conversations have been handled.
    if conversations(run)
        .iter()
        .any(|path| !run.deleted.contains(path))
    {
        return Ok(());
    }
    for id in &run.chats {
        if store::chat_worktree(id).is_some() {
            store::set_chat_worktree(id, None)?;
        }
    }
    Ok(())
}

pub(crate) fn sandbox_error(chat: &str) -> Option<String> {
    LAUNCH_FAILURES.lock().unwrap().get(chat).cloned()
}

pub(crate) fn sandbox_failed(chat: String, error: String) {
    let Some(app) = chat::app() else {
        return;
    };
    LAUNCH_FAILURES
        .lock()
        .unwrap()
        .entry(chat.clone())
        .or_insert_with(|| error.clone());
    tauri::async_runtime::spawn(async move {
        let _guard = CONTROL.lock().await;
        let mut stop_chats = vec![chat.clone()];
        if let Some(id) = store::chat_harness(&chat) {
            if let Ok(mut run) = get(&id) {
                stop_chats.extend(run.chats.iter().cloned());
                if !run.terminal() {
                    run.stage = Stage::Failed { error };
                    if let Err(e) = save(&app, &run) {
                        crate::log::add(format!("harness sandbox: {e}"));
                    }
                }
            }
        }
        for c in stop_chats {
            if let Some(turn) = chat::running_turn(&c) {
                chat::chat_stop(Some(turn));
            }
        }
    });
}

#[test]
fn guard_respects_both_limits_and_requires_a_reset() {
    use serde_json::json;
    let mut usage = json!({"current":{"used":69,"reset_at":10},"weekly":{"used":79,"reset_at":20}});
    assert_eq!(usage_gate(&usage, 0, 70, 80), Ok(None));
    usage["current"]["used"] = json!(70);
    assert_eq!(usage_gate(&usage, 0, 70, 80), Ok(Some(10)));
    usage["weekly"]["used"] = json!(80);
    assert_eq!(usage_gate(&usage, 0, 70, 80), Ok(Some(20)));
    assert!(usage_gate(&usage, 20, 70, 80).is_err());
    // Above the limit with no reset time (live, 93 %): pause, and read usage again in a minute.
    let unknown = json!({"current":{"used":93,"reset_at":null},"weekly":{"used":10,"reset_at":50}});
    let (reason, resume) = usage_pause(usage_gate(&unknown, 5, 90, 95), 5).unwrap();
    assert_eq!(reason, "Gemini did not report the current reset time.");
    assert_eq!(resume, Some(60_005));
    assert_eq!(usage_pause(Ok(Some(40)), 5), Some(("Gemini usage is above the run limit.".into(), Some(40))));
    assert_eq!(usage_pause(Ok(None), 5), None);
}

#[test]
fn restart_reruns_base_once_and_never_reopens_a_terminated_run() {
    let mut run = test_run();
    run.in_flight = true;
    run.recover();
    assert_eq!(run.interrupted, 1);
    assert!(!run.in_flight);
    assert_eq!(run.stage, Stage::Base);
    run.in_flight = true;
    run.recover();
    assert!(matches!(run.stage, Stage::Failed { .. }));
    run.stage = Stage::Stopped;
    run.recover();
    assert_eq!(run.stage, Stage::Stopped);
    let mut staging = test_run();
    staging.chats.clear();
    staging.in_flight = true;
    staging.recover();
    assert!(matches!(staging.stage, Stage::Failed { .. }));
}

#[cfg(test)]
fn test_run() -> Run {
    Run {
        id: "Run000000001".into(),
        project: "Project00001".into(),
        account: "account".into(),
        task: "task".into(),
        base: "0".repeat(40),
        stage: Stage::Base,
        in_flight: false,
        interrupted: 0,
        chats: vec!["Chat00000001".into()],
        conversations: vec![],
        deleted: vec![],
        cleanup_after: 0,
        local_cleaned: false,
        excluded_paths: vec![],
        created_at: 1,
        resume: None,
        jobs: BTreeMap::new(),
        record: Record::default(),
        gemini_retries: 0,
        limited: BTreeMap::new(),
        model: None,
        usage: vec![],
        waiting: None,
    }
}

#[test]
fn hidden_attempt_uses_only_its_run_checkout_and_cleanup_preserves_owner_files() {
    let _store = store::TEST_STORE.lock().unwrap();
    let fixture = crate::test_dir::test_dir();
    let root = fixture.path().canonicalize().unwrap();
    store::load(root.join("chats.json")).unwrap();
    let project = store::add_project(root.join("owner").display().to_string());
    let mut run = test_run();
    run.project = project.id.clone();
    let chat = &run.chats[0];
    let workspace = root.join(checkout_relative(&run.project, &run.id, chat).unwrap());
    let attempt = workspace.parent().unwrap().to_owned();
    fs::create_dir_all(&workspace).unwrap();
    let workspace = workspace.canonicalize().unwrap();
    let path = workspace.to_str().unwrap().to_owned();
    let worktree = store::ChatWorktree {
        root: path.clone(),
        path,
        branch: String::new(),
        base: run.base.clone(),
        ..Default::default()
    };
    store::create_managed_chat(
        chat.clone(),
        &run.project,
        "Hidden Base",
        &run.account,
        worktree.clone(),
        Some(run.id.clone()),
    )
    .unwrap();
    assert_eq!(
        crate::files::workspace_root(&run.project, Some(chat)).unwrap(),
        workspace
    );
    assert!(store::chat_summaries(Some("Hidden")).is_empty());
    assert!(crate::api::chat_get(chat.clone()).is_err());
    assert!(store::organize_chat(chat, |_| Ok(())).is_err());

    let owner = root.join("worktrees").join(&run.project).join(chat);
    fs::create_dir_all(&owner).unwrap();
    let owner_path = owner.to_str().unwrap().to_owned();
    store::set_chat_worktree(
        chat,
        Some(store::ChatWorktree {
            root: owner_path.clone(),
            path: owner_path,
            ..worktree
        }),
    )
    .unwrap();
    assert!(crate::files::workspace_root(&run.project, Some(chat)).is_err());
    remove_directory(&attempt).unwrap();
    assert!(!attempt.exists());
    assert!(owner.is_dir());
}

#[test]
fn history_cleanup_excludes_owner_and_other_account_conversations() {
    use serde_json::json;
    let mut run = test_run();
    let make = |id: &str, account: &str, run: Option<&str>, url: &str| -> store::Row {
        store::Row::of(&serde_json::from_value::<store::Chat>(
            json!({"id":id,"project":"Project00001","title":"t","account_id":account,
            "harness_run":run,"url":url,"updated":1,"messages":[]}),
        )
        .unwrap())
    };
    let owned = "/app/aaaabbbb";
    let unrelated = "/app/ccccdddd";
    let chats = [
        make(&run.chats[0], "account", Some(&run.id), owned),
        make("Chat00000002", "account", None, unrelated),
        make("Chat00000003", "other", Some(&run.id), "/app/ffffaaaa"),
    ];
    run.conversations.push(unrelated.into());
    assert_eq!(owned_conversations(&run, &chats), [owned]);
    let mut chats = chats.to_vec();
    chats.push(make("Chat00000004", "account", None, "/app/AAAABBBB"));
    assert!(owned_conversations(&run, &chats).is_empty());
}

#[cfg(test)]
fn delivered_base(run: &mut Run) {
    run.record.attempts.insert(
        Label::Base,
        Attempt {
            chat: Some(run.chats[0].clone()),
            same_as: None,
            delivered: true,
            error: None,
        },
    );
}

#[cfg(test)]
fn edit(outcome: EditOutcome) -> Edit {
    Edit {
        chat: None,
        outcome,
        notes: String::new(),
    }
}

#[test]
fn editors_that_keep_the_base_skip_probes_composer_and_selector() {
    let mut run = test_run();
    delivered_base(&mut run);
    let propose = Stage::Propose {
        reason: String::new(),
    };
    assert_eq!(
        pending(&run, &propose).unwrap(),
        [Job::Edit(Label::Inv), Job::Edit(Label::Dom)]
    );
    run.record
        .edits
        .insert(Label::Inv, edit(EditOutcome::KeepBase));
    run.record.edits.insert(
        Label::Dom,
        edit(EditOutcome::Invalid {
            problems: vec!["x".into()],
        }),
    );
    assert!(pending(&run, &propose).unwrap().is_empty());
    let mut stage = propose;
    for expected in [Stage::Probe, Stage::Compose, Stage::Final, Stage::Select] {
        assert!(
            pending(&run, &stage).unwrap().is_empty(),
            "{stage:?} needs no turn"
        );
        stage = advance(&mut run, &stage).unwrap();
        assert_eq!(stage, expected);
    }
    let selection = run.record.selection.clone().unwrap();
    assert_eq!(
        (selection.choice, selection.harness, selection.chat),
        (Label::Base, Label::Base, None)
    );
    assert_eq!(run.record.pool.len(), 1);
    assert!(pending(&run, &Stage::Select).unwrap().is_empty());
    assert_eq!(advance(&mut run, &Stage::Select).unwrap(), Stage::Reflect);
    assert_eq!(pending(&run, &Stage::Reflect).unwrap(), [Job::Reflect]);
}

#[test]
fn a_changed_candidate_is_probed_and_a_probe_that_delivered_nothing_is_never_offered() {
    let mut run = test_run();
    delivered_base(&mut run);
    run.record
        .edits
        .insert(Label::Inv, edit(EditOutcome::Changed { changes: vec![] }));
    run.record.edits.insert(
        Label::Dom,
        edit(EditOutcome::Failed {
            error: "limit".into(),
        }),
    );
    let propose = Stage::Propose {
        reason: String::new(),
    };
    assert_eq!(advance(&mut run, &propose).unwrap(), Stage::Probe);
    assert_eq!(
        pending(&run, &Stage::Probe).unwrap(),
        [Job::Attempt(Label::Inv)]
    );
    assert_eq!(run.record.source(Label::Dom), Label::Base);
    jobs::failure(
        &mut run.record,
        "Chat00000002",
        Job::Attempt(Label::Inv),
        "no reply".into(),
    )
    .unwrap();
    assert_eq!(advance(&mut run, &Stage::Probe).unwrap(), Stage::Compose);
    assert_eq!(
        pending(&run, &Stage::Compose).unwrap(),
        [Job::Edit(Label::Final)]
    );
    run.record
        .edits
        .insert(Label::Final, edit(EditOutcome::KeepBase));
    assert_eq!(advance(&mut run, &Stage::Compose).unwrap(), Stage::Final);
    assert!(pending(&run, &Stage::Final).unwrap().is_empty());
    assert_eq!(advance(&mut run, &Stage::Final).unwrap(), Stage::Select);
    let pool = &run.record.pool;
    assert_eq!(pool.len(), 1);
    assert_eq!(pool[0].labels, ["base", "dom", "final"]);
    assert_eq!(run.record.selection.as_ref().unwrap().harness, Label::Base);
}

#[test]
fn two_outputs_go_to_the_blind_selector_and_base_failure_ends_the_run() {
    let _root = test_root();
    let mut run = test_run();
    delivered_base(&mut run);
    let dir = run_dir(&run.project, &run.id).unwrap();
    jobs::save_output(&dir, Label::Base, b"base patch", "Done.");
    jobs::save_output(&dir, Label::Inv, b"inv patch", "Done.");
    run.record
        .edits
        .insert(Label::Inv, edit(EditOutcome::Changed { changes: vec![] }));
    run.record.attempts.insert(
        Label::Inv,
        Attempt {
            chat: Some("Chat00000002".into()),
            delivered: true,
            ..Attempt::default()
        },
    );
    run.record.attempts.insert(
        Label::Dom,
        Attempt {
            same_as: Some(Label::Base),
            ..Attempt::default()
        },
    );
    run.record.attempts.insert(
        Label::Final,
        Attempt {
            same_as: Some(Label::Inv),
            ..Attempt::default()
        },
    );
    assert_eq!(advance(&mut run, &Stage::Final).unwrap(), Stage::Select);
    assert_eq!(run.record.pool.len(), 2);
    assert!(run.record.selection.is_none());
    assert_eq!(pending(&run, &Stage::Select).unwrap(), [Job::Select]);
    let inv = run
        .record
        .pool
        .iter()
        .find(|l| l.labels.contains(&"inv".to_owned()))
        .unwrap();
    assert_eq!(inv.labels, ["inv", "final"]);
    assert_eq!(jobs::offered(&run.record, &inv.labels), Label::Inv);
    // A label without a validated harness is never offered, even alone in its letter.
    assert_eq!(jobs::offered(&run.record, &["dom".to_owned()]), Label::Base);
    let mut record = Record::default();
    assert!(jobs::failure(&mut record, "c", Job::Attempt(Label::Base), "x".into()).is_err());
}

#[test]
fn parked_h1_runs_load_and_fail_plainly_and_a_paused_stage_is_due_only_with_a_resume_time() {
    let mut run = test_run();
    let mut json = serde_json::to_value(&run).unwrap();
    for field in ["resume", "jobs", "record"] {
        json.as_object_mut().unwrap().remove(field);
    }
    json["stage"] = serde_json::json!({"kind": "propose", "reason": "next step not built yet"});
    let parked: Run = serde_json::from_value(json).unwrap();
    assert!(parked.stage.active());
    assert!(pending(&parked, &parked.stage)
        .unwrap_err()
        .contains("Start a new run"));
    delivered_base(&mut run);
    let text = serde_json::to_string(&run.record).unwrap();
    assert!(text.contains(r#""base":{"#), "{text}");
    assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), run.record);
    assert!(!Stage::Paused {
        reason: String::new(),
        resume_at: None
    }
    .active());
    assert!(due(&Stage::Paused {
        reason: String::new(),
        resume_at: Some(1)
    }));
    assert!(!due(&Stage::Paused {
        reason: String::new(),
        resume_at: None
    }));
}

#[test]
fn two_runs_with_the_same_bytes_need_no_selector_and_keep_every_label() {
    let _root = test_root();
    let mut run = test_run();
    delivered_base(&mut run);
    run.record.edits.insert(Label::Inv, edit(EditOutcome::Changed { changes: vec![] }));
    run.record.attempts.insert(Label::Inv, Attempt { chat: Some("Chat00000002".into()), delivered: true, ..Attempt::default() });
    run.record.attempts.insert(Label::Dom, Attempt { same_as: Some(Label::Base), ..Attempt::default() });
    run.record.attempts.insert(Label::Final, Attempt { same_as: Some(Label::Inv), ..Attempt::default() });
    let dir = run_dir(&run.project, &run.id).unwrap();
    jobs::save_output(&dir, Label::Base, b"same patch", "Done.");
    jobs::save_output(&dir, Label::Inv, b"same patch", "Done.");
    assert_eq!(advance(&mut run, &Stage::Final).unwrap(), Stage::Select);
    assert_eq!(run.record.pool.len(), 1);
    assert_eq!(run.record.pool[0].labels, ["base", "inv", "dom", "final"]);
    let selection = run.record.selection.clone().unwrap();
    assert_eq!((selection.choice, selection.harness, selection.chat), (Label::Base, Label::Base, None));
    assert!(pending(&run, &Stage::Select).unwrap().is_empty(), "no selector job");
}

/// Usage study #2: a finished sibling is saved at once, a restart runs only the unfinished one,
/// and a saved outcome whose files are gone is refused and run again.
#[tokio::test]
async fn an_interrupted_stage_keeps_its_finished_job_and_refuses_one_without_files() {
    let _root = test_root();
    let app = crate::gemini::sim::app();
    let mut run = test_run();
    delivered_base(&mut run);
    let propose = Stage::Propose { reason: String::new() };
    run.stage = propose.clone();
    run.chats = vec!["Chat00000001".into(), "Chat00000002".into(), "Chat00000003".into()];
    run.jobs.insert("Chat00000002".into(), Job::Edit(Label::Inv));
    run.jobs.insert("Chat00000003".into(), Job::Edit(Label::Dom));
    run.in_flight = true;
    save(&app, &run).unwrap();
    let dir = run_dir(&run.project, &run.id).unwrap();
    let inv = || jobs::Done::Edit(edit(EditOutcome::Changed { changes: vec![] }));

    // INV finished without its harness on disk: refused, and nothing is saved.
    let e = checkpoint(&app, &run.id, &propose, "Chat00000002", Job::Edit(Label::Inv), Ok(inv())).await.err().unwrap();
    assert!(e.contains("harness is missing"), "{e}");
    assert!(!get(&run.id).unwrap().record.edits.contains_key(&Label::Inv));
    // With its files, INV is saved at once and the run stays in flight while DOM works.
    jobs::save_candidate(&dir, Label::Inv);
    checkpoint(&app, &run.id, &propose, "Chat00000002", Job::Edit(Label::Inv), Ok(inv())).await.unwrap();
    let saved = get(&run.id).unwrap();
    assert!(saved.in_flight && saved.record.changed(Label::Inv));
    // A failure is not saved early: the end of the step records it.
    let failed = checkpoint(&app, &run.id, &propose, "Chat00000003", Job::Edit(Label::Dom), Err("x".into())).await;
    assert!(failed.is_err() && !get(&run.id).unwrap().record.edits.contains_key(&Label::Dom));

    // The app stops during DOM. The restart repeats only DOM, within the interruption cap.
    let mut restarted = get(&run.id).unwrap();
    restarted.recover();
    forget_unbacked(&mut restarted);
    assert_eq!(restarted.interrupted, 1);
    assert_eq!(restarted.stage, propose);
    assert_eq!(pending(&restarted, &propose).unwrap(), [Job::Edit(Label::Dom)]);
    // A second interruption still fails the run.
    let mut twice = restarted.clone();
    twice.in_flight = true;
    twice.recover();
    assert!(matches!(twice.stage, Stage::Failed { .. }));

    // The same restart with INV's harness gone refuses the saved outcome and runs INV again.
    remove_directory(&dir.join("candidates")).unwrap();
    let mut lost = get(&run.id).unwrap();
    lost.recover();
    forget_unbacked(&mut lost);
    assert_eq!(pending(&lost, &propose).unwrap(), [Job::Edit(Label::Inv), Job::Edit(Label::Dom)]);

    // A checkpoint for a stage the run has left records nothing.
    let mut moved = get(&run.id).unwrap();
    moved.stage = Stage::Stopped;
    save(&app, &moved).unwrap();
    jobs::save_candidate(&dir, Label::Dom);
    let dom = jobs::Done::Edit(edit(EditOutcome::Changed { changes: vec![] }));
    checkpoint(&app, &run.id, &propose, "Chat00000003", Job::Edit(Label::Dom), Ok(dom)).await.unwrap();
    assert!(!get(&run.id).unwrap().record.edits.contains_key(&Label::Dom));
}
