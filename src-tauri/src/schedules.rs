//! Recurring turns owned by the app's existing FIFO queue.
use crate::{attach, chat::{self, NewTurn, Permission}, store};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::{Mutex, OnceLock}, time::Duration};
use tauri::{AppHandle, Emitter, Webview};

mod time;
pub(crate) use time::clock;

const MAX_SCHEDULES: usize = 32;
const MAX_RUN_HISTORY: usize = 20;
const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
const POLL: Duration = Duration::from_secs(30);

fn missed_slot(due: u64, now: u64) -> bool {
    now.saturating_sub(due) >= MINUTE
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduleCadence {
    Interval { minutes: u32 },
    Daily { hour: u8, minute: u8 },
    Weekly { weekday: u8, hour: u8, minute: u8 },
}

impl ScheduleCadence {
    fn valid(self) -> bool {
        match self {
            Self::Interval { minutes } => (15..=10_080).contains(&minutes),
            Self::Daily { hour, minute } => hour < 24 && minute < 60,
            Self::Weekly { weekday, hour, minute } => weekday < 7 && hour < 24 && minute < 60,
        }
    }

    fn next(self, now: u64) -> Result<u64, String> {
        if !self.valid() { return Err("Choose a valid schedule cadence.".into()); }
        if let Self::Interval { minutes } = self {
            return Ok(now.saturating_add(u64::from(minutes) * MINUTE));
        }
        next_calendar(self, now, time::to_local, time::to_utc).ok_or_else(|| "Could not calculate the next local run time.".into())
    }
}

fn next_calendar(
    cadence: ScheduleCadence, now: u64, local: impl Fn(u64) -> Option<u64>, utc: impl Fn(u64) -> Option<u64>,
) -> Option<u64> {
    let (weekday, hour, minute) = match cadence {
        ScheduleCadence::Daily { hour, minute } => (None, hour, minute),
        ScheduleCadence::Weekly { weekday, hour, minute } => (Some(u64::from(weekday)), hour, minute),
        ScheduleCadence::Interval { .. } => return None,
    };
    let today = local(now)? / DAY;
    (today..=today + 14).filter(|day| weekday.is_none_or(|weekday| (day + 4) % 7 == weekday))
        .find_map(|day| {
            let due = day * DAY + (u64::from(hour) * 60 + u64::from(minute)) * MINUTE;
            let at = utc(due)?;
            // Local wall-clock times in a daylight-saving gap have no matching instant.
            (at > now && local(at) == Some(due)).then_some(at)
        })
}

/// What a schedule starts: a turn in its chat, or a Harness² run on its task, for example overnight.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleKind {
    #[default]
    Turn,
    Harness,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ScheduleRun {
    at: u64,
    chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queued: Option<String>,
    /// The harness run a harness schedule started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness_run: Option<String>,
    status: String,
    error: Option<String>,
}

impl ScheduleRun {
    /// A run still waiting in a chat's queue: its chat and queued message.
    fn waiting(&self) -> Option<(String, String)> {
        (self.status == "queued").then(|| Some((self.chat.clone()?, self.queued.clone()?))).flatten()
    }

    fn tracks(&self, chat: &str, queued: &str) -> bool {
        self.chat.as_deref() == Some(chat) && self.queued.as_deref() == Some(queued)
            && matches!(self.status.as_str(), "queued" | "running")
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Schedule {
    id: String,
    project: String,
    name: String,
    prompt: String,
    #[serde(default)]
    kind: ScheduleKind,
    permission: Permission,
    cadence: ScheduleCadence,
    enabled: bool,
    #[serde(default)]
    last_run_at: Option<u64>,
    #[serde(default)]
    next_run_at: Option<u64>,
    #[serde(default)]
    last_chat: Option<String>,
    #[serde(default)]
    last_status: Option<String>,
    #[serde(default)]
    history: Vec<ScheduleRun>,
}

impl Schedule {
    /// Its runs still waiting in a chat's queue.
    fn waiting(&self) -> Vec<(String, String)> { self.history.iter().filter_map(ScheduleRun::waiting).collect() }

    fn push_run(&mut self, run: ScheduleRun) -> Result<(), String> {
        self.last_run_at = Some(run.at);
        if let Some(chat) = &run.chat { self.last_chat = Some(chat.clone()); }
        self.last_status = Some(run.status.clone());
        self.history.push(run);
        if self.history.len() > MAX_RUN_HISTORY {
            let expired = self.history.iter().position(|run| !matches!(run.status.as_str(), "queued" | "running"))
                .ok_or("The schedule has too many unfinished runs.")?;
            self.history.remove(expired);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct ScheduleInput {
    id: Option<String>,
    project: String,
    name: String,
    prompt: String,
    #[serde(default)]
    kind: ScheduleKind,
    permission: Permission,
    cadence: ScheduleCadence,
    enabled: bool,
}

struct State {
    path: PathBuf,
    rows: Vec<Schedule>,
    enabled: usize,
    /// Interval schedules that came due while the app was closed. Each still has its one late run to go.
    late: Vec<String>,
}

impl State {
    /// What to start now. A late run waits until Gemini is ready, since the app has only just started.
    fn due(&self, now: u64, ready: bool) -> Vec<String> {
        self.rows.iter().filter(|s| s.enabled && s.next_run_at.is_some_and(|at| at <= now) && (ready || !self.late.contains(&s.id)))
            .map(|s| s.id.clone()).collect()
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static MUTATIONS: Mutex<()> = Mutex::new(());
static STARTED: OnceLock<()> = OnceLock::new();

fn valid_rows(rows: &[Schedule]) -> bool {
    rows.len() <= MAX_SCHEDULES && rows.iter().all(|row| row.cadence.valid() && row.history.len() <= MAX_RUN_HISTORY)
}

/// At load: move every schedule that came due while the app was closed to its next time, and record the
/// run it missed, once however many times passed. An interval stays due and is returned: someone who
/// closes the app each day would otherwise never see "every 24 hours" run.
fn advance_missed(rows: &mut [Schedule], now: u64) -> Result<(bool, Vec<String>), String> {
    let (mut changed, mut late) = (false, vec![]);
    for schedule in rows.iter_mut().filter(|schedule| schedule.enabled && schedule.next_run_at.is_none_or(|at| at <= now)) {
        if schedule.next_run_at.is_some() && matches!(schedule.cadence, ScheduleCadence::Interval { .. }) {
            late.push(schedule.id.clone());
            continue;
        }
        let missed = schedule.next_run_at.replace(schedule.cadence.next(now)?);
        if let Some(at) = missed {
            schedule.push_run(ScheduleRun { at, chat: None, queued: None, harness_run: None, status: "skipped".into(),
                error: Some("Progravity was closed at this time.".into()) })?;
        }
        changed = true;
    }
    Ok((changed, late))
}

/// The next run of a schedule whose saved one lies beyond any it can have: it was saved while the
/// computer's clock was wrongly ahead, and the schedule would wait for that date.
fn beyond_next(schedule: &Schedule, now: u64) -> Option<u64> {
    let next = schedule.cadence.next(now).ok()?;
    (schedule.enabled && schedule.next_run_at.is_some_and(|at| at > next.saturating_add(MINUTE))).then_some(next)
}

fn correct_beyond(rows: &mut [Schedule], now: u64) -> bool {
    let mut changed = false;
    for schedule in rows {
        if let Some(next) = beyond_next(schedule, now) { schedule.next_run_at = Some(next); changed = true; }
    }
    changed
}

pub(crate) fn load(path: PathBuf) -> Result<(), String> {
    let _operation = MUTATIONS.lock().unwrap();
    let mut rows = store::load_critical::<Vec<Schedule>>(&path, |rows| valid_rows(rows))?.unwrap_or_default();
    let count = rows.len();
    rows.retain(|schedule| store::project(&schedule.project).is_some());
    let mut interrupted = false;
    for schedule in &mut rows {
        for run in &mut schedule.history {
            let queued = run.status == "queued" && run.queued.as_deref().zip(run.chat.as_deref()).is_some_and(|(id, chat)| {
                store::inspect_chats(|chats, _| chats.iter().any(|item| item.id == chat && item.input.has_queue_item(id)))
            });
            if run.status == "running" || (run.status == "queued" && !queued) {
                run.status = "interrupted".into();
                if schedule.last_run_at == Some(run.at) { schedule.last_status = Some(run.status.clone()); }
                interrupted = true;
            }
        }
        if schedule.enabled && validate_permission(schedule.permission).is_err() {
            schedule.enabled = false;
            schedule.next_run_at = None;
            schedule.last_status = Some("blocked".into());
            interrupted = true;
        }
    }
    let now = store::now();
    let (advanced, late) = advance_missed(&mut rows, now)?;
    if advanced | correct_beyond(&mut rows, now) || rows.len() != count || interrupted {
        store::save_critical(&path, &rows, |rows| valid_rows(rows))?;
    }
    let enabled = rows.iter().filter(|schedule| schedule.enabled).count();
    *STATE.lock().unwrap() = Some(State { path, rows, enabled, late });
    Ok(())
}

fn update<T>(apply: impl FnOnce(&mut Vec<Schedule>) -> Result<T, String>) -> Result<T, String> {
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut().ok_or("Schedules have not loaded.")?;
    let mut rows = state.rows.clone();
    let result = apply(&mut rows)?;
    store::save_critical(&state.path, &rows, |rows| valid_rows(rows))?;
    state.enabled = rows.iter().filter(|schedule| schedule.enabled).count();
    state.rows = rows;
    Ok(result)
}

fn row<'a>(rows: &'a mut [Schedule], id: &str) -> Result<&'a mut Schedule, String> {
    rows.iter_mut().find(|schedule| schedule.id == id).ok_or_else(|| "That schedule no longer exists.".into())
}

fn get(id: &str) -> Result<Schedule, String> {
    STATE.lock().unwrap().as_ref().and_then(|state| state.rows.iter().find(|schedule| schedule.id == id)).cloned()
        .ok_or_else(|| "That schedule no longer exists.".into())
}

fn validate_permission(permission: Permission) -> Result<(), String> {
    if permission == Permission::FullAccess {
        return Err("Schedules support Plan, Ask first, Accept edits, or Auto.".into());
    }
    Ok(())
}

pub(crate) fn check_dispatch(id: &str, chat: &str, queued: &str, permission: Permission) -> Result<(), String> {
    validate_permission(permission)?;
    let state = STATE.lock().unwrap();
    let allowed = state.as_ref().is_some_and(|state| state.rows.iter().any(|schedule| {
        schedule.id == id && schedule.enabled && permission.rank() <= schedule.permission.rank()
            && schedule.history.iter().any(|run| run.status == "queued" && run.tracks(chat, queued))
    }));
    if allowed { Ok(()) }
    else { Err("A scheduled message was not sent because its schedule was paused, deleted or changed. Remove it from the queue, or check Settings, Schedules.".into()) }
}

fn validate_input(input: &ScheduleInput) -> Result<(), String> {
    validate_permission(input.permission)?;
    if input.kind == ScheduleKind::Harness { crate::api::harness_only()?; }
    if store::project(&input.project).is_none() { return Err("Choose an existing project.".into()); }
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("Enter a schedule name of 1 to 80 characters on one line.".into());
    }
    if input.prompt.trim().is_empty() || input.prompt.len() > 4096 {
        return Err("Enter a schedule prompt of 1 to 4096 bytes.".into());
    }
    chat::interaction::check_queued_text(&input.prompt)?;
    if !input.cadence.valid() { return Err("Choose a valid schedule cadence.".into()); }
    Ok(())
}

fn changed(app: &AppHandle) {
    let _ = app.emit_to("main", "schedules-changed", ());
}

pub(crate) fn remove_project(project: &str) -> Result<(), String> {
    let _operation = MUTATIONS.lock().unwrap();
    if !STATE.lock().unwrap().as_ref().is_some_and(|state| state.rows.iter().any(|s| s.project == project)) { return Ok(()); }
    update(|rows| { rows.retain(|schedule| schedule.project != project); Ok(()) })?;
    if let Some(app) = chat::app() { changed(&app); }
    Ok(())
}

fn record(id: &str, next: u64, run: ScheduleRun) -> Result<Schedule, String> {
    update(|rows| {
        let schedule = row(rows, id)?;
        schedule.next_run_at = Some(next);
        schedule.push_run(run)?;
        Ok(schedule.clone())
    })
}

fn run(app: &AppHandle, id: &str, automatic: bool) -> Result<Schedule, String> {
    let _operation = MUTATIONS.lock().unwrap();
    let schedule = get(id)?;
    validate_permission(schedule.permission)?;
    let now = store::now();
    if !schedule.enabled { return Err("That schedule is paused.".into()); }
    // Whatever comes of this run, it is the one: the next counts from now.
    if let Some(state) = STATE.lock().unwrap().as_mut() {
        state.late.retain(|late| late != id);
    }
    if automatic && schedule.next_run_at.is_none_or(|at| at > now) { return Ok(schedule); }
    let next = schedule.cadence.next(now)?;
    if automatic && !matches!(schedule.cadence, ScheduleCadence::Interval { .. }) && schedule.next_run_at.is_some_and(|due| missed_slot(due, now)) {
        let saved = record(id, next, ScheduleRun { at: now, chat: None, queued: None, harness_run: None, status: "skipped".into(),
            error: Some("The scheduled time passed while the app was unavailable.".into()) })?;
        changed(app);
        return Ok(saved);
    }
    if schedule.kind == ScheduleKind::Harness {
        // A run the app refuses (another run is going, the project is gone) is recorded as skipped when
        // it was due, and returned as an error when the owner pressed Run now.
        let saved = match start_harness(app, &schedule) {
            Ok(run) => record(id, next, ScheduleRun { at: now, chat: None, queued: None, harness_run: Some(run),
                status: "started".into(), error: None })?,
            Err(error) if automatic => record(id, next, ScheduleRun { at: now, chat: None, queued: None,
                harness_run: None, status: "skipped".into(), error: Some(error) })?,
            Err(error) => return Err(error),
        };
        changed(app);
        return Ok(saved);
    }
    let turn = NewTurn { chat: None, project: schedule.project, text: schedule.prompt,
        files: vec![], media: vec![], mode: None, level: None, permission: schedule.permission, worker: None, confirmed_media: None, resend: None };
    let title = format!("[Schedule] {}", schedule.name);
    let mut admitted = false;
    let submitted = chat::enqueue_background(app, turn, Some(&title), None, schedule.last_chat.as_deref(),
        chat::interaction::BackgroundOrigin::Schedule(id.to_owned()), |queued| {
        admitted = true;
        let chat = queued["chat"].as_str().ok_or("The scheduled message did not enter the queue.")?;
        let queued = queued["queued"].as_str().ok_or("The scheduled message is missing its queue ID.")?;
        record(id, next, ScheduleRun { at: now, chat: Some(chat.into()), queued: Some(queued.into()), harness_run: None, status: "queued".into(), error: None })
    });
    let saved = match submitted {
        Err(error) if automatic && !admitted => record(id, next, ScheduleRun {
            at: now, chat: None, queued: None, harness_run: None, status: "skipped".into(), error: Some(error),
        })?,
        result => result?,
    };
    changed(app);
    Ok(saved)
}

/// Starts the schedule's harness run and returns its id. Runs on a blocking thread, so it waits here.
#[cfg(harness)]
fn start_harness(app: &AppHandle, schedule: &Schedule) -> Result<String, String> {
    let run = tauri::async_runtime::block_on(crate::harness::start(app, schedule.project.clone(), None,
        Some(schedule.prompt.clone())))?;
    Ok(run.id().to_owned())
}

#[cfg(not(harness))]
fn start_harness(_: &AppHandle, _: &Schedule) -> Result<String, String> {
    Err("This app has no Harness² runs.".into())
}

pub(crate) fn init(app: &AppHandle) {
    if STARTED.set(()).is_err() { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let ready = crate::startup::ready(&app);
            let (due, beyond) = {
                let state = STATE.lock().unwrap();
                let Some(state) = state.as_ref().filter(|state| state.enabled != 0) else { continue };
                let now = store::now();
                (state.due(now, ready), state.rows.iter().any(|s| beyond_next(s, now).is_some()))
            };
            if due.is_empty() && !beyond { continue; }
            let app = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                // The clock was set back while the app ran, often a moment after the computer started.
                if beyond {
                    let _operation = MUTATIONS.lock().unwrap();
                    if update(|rows| Ok(correct_beyond(rows, store::now()))).is_ok() { changed(&app); }
                }
                for id in due {
                    if run(&app, &id, true).is_err() {
                        crate::log::add("schedules: a due run could not be recorded".into());
                    }
                }
            }).await;
        }
    });
}

pub(crate) fn turn_status(chat: &str, queued: Option<&str>, status: &'static str) {
    let Some(queued) = queued else { return };
    let Some(app) = chat::app() else { return };
    if !STATE.lock().unwrap().as_ref().is_some_and(|state| state.rows.iter().any(|s| {
        s.history.iter().any(|run| run.tracks(chat, queued))
    })) { return; }
    let chat = chat.to_owned();
    let queued = queued.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = MUTATIONS.lock().unwrap();
        if update(|rows| {
            let mut modified = false;
            for schedule in rows {
                if let Some(run) = schedule.history.iter_mut().rev().find(|r| r.tracks(&chat, &queued))
                {
                    run.status = status.into();
                    if schedule.last_run_at == Some(run.at) { schedule.last_status = Some(status.into()); }
                    modified = true;
                }
            }
            Ok(modified)
        }).unwrap_or(false) { changed(&app); }
    });
}

#[tauri::command]
pub fn schedules_list(webview: Webview, project: Option<String>) -> Result<Vec<Schedule>, String> {
    attach::main_only(&webview)?;
    let guard = STATE.lock().unwrap();
    let state = guard.as_ref().ok_or("Schedules have not loaded.")?;
    Ok(state.rows.iter().filter(|s| project.as_ref().is_none_or(|project| *project == s.project)).cloned().collect())
}

/// A schedule in an export (portable.rs): what it does, not what it did.
#[derive(Deserialize, Serialize)]
pub(crate) struct Portable { project: String, name: String, prompt: String, permission: Permission, cadence: ScheduleCadence }

pub(crate) fn portable() -> Vec<Portable> {
    STATE.lock().unwrap().as_ref().into_iter().flat_map(|state| &state.rows).filter(|s| s.kind == ScheduleKind::Turn).map(|s| Portable {
        project: s.project.clone(), name: s.name.clone(), prompt: s.prompt.clone(), permission: s.permission, cadence: s.cadence }).collect()
}

/// Add the schedules of an export, all of them paused. `project` says where one of its projects went.
/// Returns how many came in: not those that are here already, and none that cannot be made here.
pub(crate) fn import<'a>(rows: Vec<serde_json::Value>, project: impl Fn(&str) -> Option<&'a str>) -> Result<usize, String> {
    let mut added = 0;
    for row in rows {
        let Ok(row) = serde_json::from_value::<Portable>(row) else { continue };
        let Some(project) = project(&row.project) else { continue };
        let input = ScheduleInput { id: None, project: project.into(), name: row.name, prompt: row.prompt, kind: ScheduleKind::Turn,
            permission: row.permission, cadence: row.cadence, enabled: false };
        let known = STATE.lock().unwrap().as_ref().ok_or("Schedules have not loaded.")?.rows.iter()
            .any(|s| s.project == input.project && s.name == input.name && s.prompt == input.prompt);
        if !known && upsert(input).is_ok() { added += 1; }
    }
    if added > 0 { if let Some(app) = chat::app() { changed(&app); } }
    Ok(added)
}

/// Save a new or edited schedule, with the runs it still has waiting that the edit makes unsendable:
/// a paused schedule or a lower permission fails `check_dispatch` when the run's turn comes.
fn upsert(input: ScheduleInput) -> Result<(Schedule, Vec<(String, String)>), String> {
    let _operation = MUTATIONS.lock().unwrap();
    validate_input(&input)?;
    let due = input.enabled.then(|| input.cadence.next(store::now())).transpose()?;
    update(|rows| {
        let mut next = if let Some(id) = &input.id { row(rows, id)?.clone() } else {
            if rows.len() >= MAX_SCHEDULES { return Err(format!("Create up to {MAX_SCHEDULES} schedules.")); }
            Schedule { id: store::new_id(), project: input.project.clone(), name: String::new(), prompt: String::new(),
                kind: input.kind, permission: input.permission, cadence: input.cadence, enabled: input.enabled, last_run_at: None,
                next_run_at: due, last_chat: None, last_status: None, history: vec![] }
        };
        let moved = next.project != input.project || next.kind != input.kind;
        let replaced = moved || next.prompt != input.prompt;
        let refused = replaced || !input.enabled || input.permission.rank() < next.permission.rank();
        let waiting = if input.id.is_some() && refused { next.waiting() } else { vec![] };
        // Invalidate queued work in the same transaction, before withdrawal can race dispatch.
        if moved { next.last_chat = None; }
        if refused {
            for run in &mut next.history {
                if run.status == "queued" {
                    run.status = "cancelled".into();
                    if next.last_run_at == Some(run.at) { next.last_status = Some(run.status.clone()); }
                }
            }
        }
        next.project = input.project;
        next.name = input.name.trim().into();
        next.prompt = input.prompt;
        next.kind = input.kind;
        next.permission = input.permission;
        if next.cadence != input.cadence || next.enabled != input.enabled {
            next.next_run_at = due;
        }
        next.cadence = input.cadence;
        next.enabled = input.enabled;
        if let Some(id) = input.id { *row(rows, &id)? = next.clone(); }
        else { rows.push(next.clone()); }
        Ok((next, waiting))
    })
}

#[tauri::command]
pub fn schedule_upsert(app: AppHandle, webview: Webview, input: ScheduleInput) -> Result<Schedule, String> {
    attach::main_only(&webview)?;
    schedule_edit(&app, input)
}

fn schedule_edit(app: &AppHandle, input: ScheduleInput) -> Result<Schedule, String> {
    let (saved, waiting) = upsert(input)?;
    // As Pause and Delete do: a waiting run the edit makes unsendable would be refused when its turn
    // came, and the refusal pauses every chat's queue.
    withdraw(waiting);
    changed(app);
    Ok(saved)
}

#[tauri::command]
pub fn schedule_delete(app: AppHandle, webview: Webview, id: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    let _operation = MUTATIONS.lock().unwrap();
    let waiting = update(|rows| {
        let waiting = rows.iter().find(|s| s.id == id).map(Schedule::waiting).unwrap_or_default();
        rows.retain(|schedule| schedule.id != id);
        Ok(waiting)
    })?;
    withdraw(waiting);
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn schedule_toggle(app: AppHandle, webview: Webview, id: String, enabled: bool) -> Result<Schedule, String> {
    attach::main_only(&webview)?;
    let _operation = MUTATIONS.lock().unwrap();
    let saved = update(|rows| {
        let schedule = row(rows, &id)?;
        if enabled { validate_permission(schedule.permission)?; }
        if schedule.enabled != enabled {
            schedule.next_run_at = enabled.then(|| schedule.cadence.next(store::now())).transpose()?;
            schedule.enabled = enabled;
        }
        Ok(schedule.clone())
    })?;
    // A paused schedule's run that is still waiting goes too: left in the queue, it would be refused when
    // its turn came and hold every other message behind it (seen live 2026-12-15).
    if !enabled { withdraw(saved.waiting()); }
    changed(&app);
    Ok(saved)
}

/// Take a schedule's waiting runs out of their chats' queues; each is then recorded as cancelled.
fn withdraw(waiting: Vec<(String, String)>) {
    for (chat, queued) in waiting {
        if let Err(error) = chat::interaction::remove_queued(&chat, &queued) {
            crate::log::add(format!("schedules: a waiting run was not removed ({error})"));
        }
    }
}

#[tauri::command]
pub async fn schedule_run_now(app: AppHandle, webview: Webview, id: String) -> Result<Schedule, String> {
    attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || run(&app, &id, false)).await
        .map_err(|_| "Could not start the scheduled run.")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn run_history_matches_the_scheduled_queue_item() {
        let mut run = ScheduleRun { at: 0, chat: Some("chat".into()), queued: Some("scheduled".into()),
            harness_run: None, status: "queued".into(), error: None };
        assert!(!run.tracks("chat", "manual"));
        assert!(run.tracks("chat", "scheduled"));
        run.status = "finished".into();
        assert!(!run.tracks("chat", "scheduled"));
    }

    #[test]
    fn pausing_withdraws_only_runs_still_waiting_in_a_queue() {
        let run = |status: &str, chat: Option<&str>| ScheduleRun { at: 0, chat: chat.map(Into::into),
            queued: Some("q".into()), harness_run: None, status: status.into(), error: None };
        assert_eq!(run("queued", Some("chat")).waiting(), Some(("chat".into(), "q".into())));
        // One already sending stays (Stop is the way to end it), and so do finished and harness runs.
        assert_eq!(run("running", Some("chat")).waiting(), None);
        assert_eq!(run("finished", Some("chat")).waiting(), None);
        assert_eq!(run("queued", None).waiting(), None);
    }

    #[test]
    fn saved_schedules_without_a_kind_stay_turns() {
        let saved = r#"{"id":"s","project":"p","name":"n","prompt":"Run tests","permission":"plan",
            "cadence":{"type":"interval","minutes":60},"enabled":true}"#;
        let schedule: Schedule = serde_json::from_str(saved).unwrap();
        assert_eq!(schedule.kind, ScheduleKind::Turn);
        let harness: ScheduleKind = serde_json::from_str("\"harness\"").unwrap();
        assert_eq!(harness, ScheduleKind::Harness);
        assert!(serde_json::from_str::<ScheduleKind>("\"other\"").is_err());
        let run = ScheduleRun { at: 1, chat: None, queued: None, harness_run: Some("r".into()), status: "started".into(), error: None };
        assert!(!run.tracks("", ""), "a harness run is not a queued turn");
        assert!(serde_json::to_string(&run).unwrap().contains("\"harness_run\":\"r\""));
    }

    #[test]
    fn cadence_rolls_over_and_skips_missing_local_times() {
        let identity = Some;
        let daily = ScheduleCadence::Daily { hour: 2, minute: 30 };
        let weekly = ScheduleCadence::Weekly { weekday: 0, hour: 2, minute: 30 };
        let at = 150 * MINUTE;
        assert_eq!(ScheduleCadence::Interval { minutes: 15 }.next(100), Ok(900_100));
        assert_eq!(next_calendar(daily, DAY + at, identity, identity), Some(2 * DAY + at));
        assert_eq!(next_calendar(weekly, 3 * DAY + at, identity, identity), Some(10 * DAY + at));
        let gap = |instant| Some(if instant == DAY + at { instant + 60 * MINUTE } else { instant });
        assert_eq!(next_calendar(daily, DAY, identity, gap), Some(2 * DAY + at));
        assert!(daily.next(store::now()).unwrap() > store::now());
        assert!(!missed_slot(at, at + MINUTE - 1));
        assert!(missed_slot(at, at + MINUTE));
    }

    fn saved(cadence: Value, next: Option<u64>) -> Schedule {
        serde_json::from_value(json!({ "id": "s", "project": "p", "name": "n", "prompt": "Run tests", "permission": "plan",
            "cadence": cadence, "enabled": true, "next_run_at": next })).unwrap()
    }

    #[test]
    fn a_run_missed_while_the_app_was_closed_is_in_the_history_once() {
        let now = store::now();
        let daily = json!({ "type": "daily", "hour": 9, "minute": 0 });
        let week_ago = now - 7 * DAY;
        let mut rows = vec![saved(daily.clone(), Some(week_ago)), saved(daily.clone(), None), saved(daily.clone(), Some(now + MINUTE / 2))];
        assert_eq!(advance_missed(&mut rows, now).unwrap(), (true, vec![]));
        let next = rows[0].cadence.next(now).unwrap();
        assert_eq!((rows[0].next_run_at, rows[0].last_run_at, rows[0].last_status.as_deref()), (Some(next), Some(week_ago), Some("skipped")));
        assert_eq!(rows[0].history.len(), 1, "seven missed days are one entry");
        assert_eq!(rows[0].history[0].error.as_deref(), Some("Progravity was closed at this time."));
        assert!(rows[1].history.is_empty() && rows[1].next_run_at == Some(next), "a new schedule missed nothing");
        assert!(rows[2].history.is_empty() && rows[2].next_run_at == Some(now + MINUTE / 2));
        // The list stays bounded for a schedule that is missed every day.
        for _ in 0..30 { rows[0].next_run_at = Some(week_ago); advance_missed(&mut rows, now).unwrap(); }
        assert!(valid_rows(&rows) && rows[0].history.len() == MAX_RUN_HISTORY);
    }

    #[test]
    fn a_next_run_saved_with_the_clock_wrongly_ahead_is_corrected() {
        let now = store::now();
        let hourly = json!({ "type": "interval", "minutes": 60 });
        let daily = json!({ "type": "daily", "hour": 9, "minute": 0 });
        let years = now + 3 * 365 * DAY;
        let due = saved(daily.clone(), None).cadence.next(now).unwrap();
        let mut rows = vec![saved(hourly.clone(), Some(years)), saved(daily.clone(), Some(years)),
            saved(hourly.clone(), Some(now + 60 * MINUTE)), saved(daily, Some(due)), saved(hourly.clone(), Some(now + 60 * MINUTE + 5_000)), saved(hourly, Some(years))];
        rows[5].enabled = false;
        assert!(correct_beyond(&mut rows, now));
        assert_eq!(rows.iter().map(|r| r.next_run_at.unwrap()).collect::<Vec<_>>(),
            [now + 60 * MINUTE, due, now + 60 * MINUTE, due, now + 60 * MINUTE + 5_000, years], "a few seconds of clock correction change nothing");
        assert!(rows.iter().all(|r| r.history.is_empty()));
        assert!(!correct_beyond(&mut rows, now));
    }

    #[test]
    fn validates_recovers_and_prunes_schedule_storage() {
        let _test = store::TEST_STORE.lock().unwrap();
        let data = crate::test_dir::test_dir();
        let path = data.path().join("schedules.json");
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::add_project(data.path().display().to_string());
        load(path.clone()).unwrap();
        let input = |prompt: &str, cadence| ScheduleInput { id: None, project: project.id.clone(),
            name: "Review changes".into(), prompt: prompt.into(), kind: ScheduleKind::Turn, permission: Permission::Plan, cadence, enabled: true };
        let interval = ScheduleCadence::Interval { minutes: 15 };
        assert!(upsert(input("/imagine a sketch", interval)).is_err());
        assert!(upsert(input("/video a walk", interval)).is_err());
        assert!(upsert(input("/music a calm loop", interval)).is_err());
        assert!(upsert(input("/deepresearch toml crates", interval)).is_err());
        assert!(upsert(input("Review changes", ScheduleCadence::Interval { minutes: 14 })).is_err());
        let mut elevated = input("Review changes", interval);
        elevated.permission = Permission::FullAccess;
        assert!(upsert(elevated).is_err());
        let mut unknown = input("Review changes", interval);
        unknown.project = "unknown".into();
        assert!(upsert(unknown).is_err());
        let schedule = upsert(input("Review changes", interval)).unwrap().0;
        assert!(check_dispatch(&schedule.id, "queued-chat", "pending", Permission::Plan).is_err());
        update(|rows| {
            rows[0].history.push(ScheduleRun { at: 1, chat: Some("queued-chat".into()), queued: Some("pending".into()), harness_run: None,
                status: "queued".into(), error: None });
            Ok(())
        }).unwrap();
        assert!(check_dispatch(&schedule.id, "queued-chat", "pending", Permission::Plan).is_ok());
        assert!(check_dispatch(&schedule.id, "queued-chat", "pending", Permission::Auto).is_err());
        update(|rows| { rows[0].history.clear(); Ok(()) }).unwrap();
        update(|rows| { rows[0].next_run_at = Some(1); Ok(()) }).unwrap();
        std::fs::write(&path, b"broken JSON").unwrap();
        load(path.clone()).unwrap();
        let recovered = get(&schedule.id).unwrap();
        assert!(recovered.next_run_at.unwrap() > store::now());
        assert!(recovered.history.is_empty());
        update(|rows| { rows[0].permission = Permission::FullAccess; Ok(()) }).unwrap();
        load(path).unwrap();
        let elevated = get(&schedule.id).unwrap();
        assert!(!elevated.enabled && elevated.next_run_at.is_none());
        assert_eq!(elevated.last_status.as_deref(), Some("blocked"));
        store::remove_project(&project.id, || {
            // Harness control must be released after the project disappears, before
            // touching schedules. A scheduled start can already be waiting for it.
            assert!(store::project(&project.id).is_none());
            assert!(get(&schedule.id).is_ok());
        }).unwrap();
        assert!(get(&schedule.id).is_err());
        *STATE.lock().unwrap() = None;
    }

    /// The owner edits a schedule whose run still waits in a chat's queue. An edit that pauses it or
    /// lowers its permission must take that run out, as Pause and Delete do: left there, it is refused
    /// when its turn comes and the refusal pauses every chat's queue. A rename leaves it waiting.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::await_holding_lock)] // TEST_STORE is held across the test, as in the scenarios.
    async fn an_edit_that_pauses_or_lowers_a_waiting_run_takes_it_out_of_the_queue() {
        let _scenario = crate::gemini::sim::SCENARIO.lock().await;
        let _runs = crate::chat::tests::RUNS.lock().await;
        let _test = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let app = crate::gemini::sim::app();
        let data = crate::test_dir::test_dir();
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::add_project(data.path().display().to_string());
        load(data.path().join("schedules.json")).unwrap();
        crate::connect::status(&app, "connected");
        let _sim = crate::gemini::sim::Sim::install(vec![]);
        chat::models_get(app.clone()).await.unwrap();
        let input = |id: Option<&str>, name: &str, permission, enabled| ScheduleInput { id: id.map(Into::into),
            project: project.id.clone(), name: name.into(), prompt: "Review changes".into(), kind: ScheduleKind::Turn,
            permission, cadence: ScheduleCadence::Interval { minutes: 15 }, enabled };
        let waiting = |id: &str| {
            let schedule = get(id).unwrap();
            let in_queue = schedule.waiting().into_iter().filter(|(chat, queued)| store::chat(chat)
                .is_some_and(|chat| chat.input.has_queue_item(queued))).count();
            (schedule.waiting().len(), in_queue)
        };

        for (name, permission, enabled, gone) in [
            ("Renamed", Permission::Auto, true, false),
            ("Rewritten", Permission::Auto, true, true),
            ("Moved", Permission::Auto, true, true),
            ("Lowered", Permission::Plan, true, true),
            ("Paused", Permission::Auto, false, true),
        ] {
            let schedule = upsert(input(None, "Nightly", Permission::Auto, true)).unwrap().0;
            run(&app, &schedule.id, false).unwrap();
            assert_eq!(waiting(&schedule.id), (1, 1), "the run waits in its chat's queue");
            let mut edited = input(Some(&schedule.id), name, permission, enabled);
            if name == "Rewritten" { edited.prompt = "Check formatting".into(); }
            if name == "Moved" {
                let other = data.path().join("other");
                std::fs::create_dir(&other).unwrap();
                edited.project = store::add_project(other.display().to_string()).id;
            }
            let saved = schedule_edit(&app, edited).unwrap();
            if name == "Moved" { assert!(saved.last_chat.is_none()); }
            let (chat, queued) = get(&schedule.id).unwrap().history.last().map(|run| (run.chat.clone().unwrap(), run.queued.clone().unwrap())).unwrap();
            if gone {
                assert!(check_dispatch(&schedule.id, &chat, &queued, Permission::Auto).is_err());
                assert_eq!(waiting(&schedule.id).1, 0, "{name}: the waiting run left the queue");
                assert!(!store::chat(&chat).unwrap().input.has_queue(), "{name}");
            } else {
                assert_eq!(waiting(&schedule.id), (1, 1), "{name}: a rename keeps the waiting run");
                assert!(check_dispatch(&schedule.id, &chat, &queued, Permission::Auto).is_ok(), "{name}: it can still go");
                chat::interaction::remove_queued(&chat, &queued).unwrap();
            }
        }
        crate::connect::status(&app, "");
        *STATE.lock().unwrap() = None;
    }

    /// "Every 24 hours" for someone who opens the app at 9:05 each day: the run that came due while the
    /// app was closed goes once, when Gemini is ready, and the next one counts from then.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::await_holding_lock)] // TEST_STORE is held across the test, as in the scenarios.
    async fn an_interval_that_came_due_while_the_app_was_closed_runs_once() {
        let _scenario = crate::gemini::sim::SCENARIO.lock().await;
        let _runs = crate::chat::tests::RUNS.lock().await;
        let _test = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let app = crate::gemini::sim::app();
        let data = crate::test_dir::test_dir();
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::add_project(data.path().display().to_string());
        let path = data.path().join("schedules.json");
        load(path.clone()).unwrap();
        crate::connect::status(&app, "connected");
        let _sim = crate::gemini::sim::Sim::install(vec![]);
        chat::models_get(app.clone()).await.unwrap();
        let add = |name: &str, cadence| upsert(ScheduleInput { id: None, project: project.id.clone(), name: name.into(),
            prompt: "Review changes".into(), kind: ScheduleKind::Turn, permission: Permission::Plan, cadence, enabled: true }).unwrap().0.id;
        let interval = add("Every day", ScheduleCadence::Interval { minutes: 24 * 60 });
        let daily = add("At nine", ScheduleCadence::Daily { hour: 9, minute: 0 });
        let days_ago = store::now() - 3 * DAY;
        update(|rows| { rows.iter_mut().for_each(|s| s.next_run_at = Some(days_ago)); Ok(()) }).unwrap();

        load(path.clone()).unwrap();
        let due = |ready| STATE.lock().unwrap().as_ref().unwrap().due(store::now(), ready);
        assert!(due(false).is_empty(), "not before Gemini is ready");
        assert_eq!(due(true), std::slice::from_ref(&interval));
        assert_eq!(get(&daily).unwrap().last_status.as_deref(), Some("skipped"), "a time of day is not made up later");
        load(path).unwrap();
        assert_eq!(due(true), std::slice::from_ref(&interval), "closed again before it was ready: still due");

        let saved = run(&app, &interval, true).unwrap();
        assert_eq!((saved.last_status.as_deref(), saved.history.len()), (Some("queued"), 1), "three missed days are one run");
        assert!(saved.next_run_at.unwrap() > store::now() + DAY - MINUTE);
        assert!(due(true).is_empty());
        assert_eq!(run(&app, &interval, true).unwrap().history.len(), 1);
        for (chat, queued) in get(&interval).unwrap().waiting() {
            chat::interaction::remove_queued(&chat, &queued).unwrap();
        }
        // Sleeping through three intervals also gives one run.
        update(|rows| {
            let schedule = row(rows, &interval)?;
            schedule.history.last_mut().unwrap().status = "stopped".into();
            schedule.next_run_at = Some(days_ago);
            Ok(())
        }).unwrap();
        assert_eq!(due(true), std::slice::from_ref(&interval));
        assert_eq!(run(&app, &interval, true).unwrap().last_status.as_deref(), Some("queued"));
        assert!(due(true).is_empty());
        for (chat, queued) in get(&interval).unwrap().waiting() { chat::interaction::remove_queued(&chat, &queued).unwrap(); }
        crate::connect::status(&app, "");
        *STATE.lock().unwrap() = None;
    }

    /// The race the edit above cannot catch: the schedule is paused after its run reached the head
    /// of the queue but before the run was withdrawn. The refusal withdraws that run and leaves the
    /// queue running, instead of failing it and pausing every chat's queue.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::await_holding_lock)] // TEST_STORE is held across the test, as in the scenarios.
    async fn a_run_its_schedule_refuses_at_dispatch_is_withdrawn_without_pausing_the_queue() {
        let _scenario = crate::gemini::sim::SCENARIO.lock().await;
        let _runs = crate::chat::tests::RUNS.lock().await;
        let _test = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let app = crate::gemini::sim::app();
        let data = crate::test_dir::test_dir();
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::add_project(data.path().display().to_string());
        load(data.path().join("schedules.json")).unwrap();
        crate::connect::status(&app, "connected");
        let _sim = crate::gemini::sim::Sim::install(vec![]);
        chat::models_get(app.clone()).await.unwrap();
        let schedule = upsert(ScheduleInput { id: None, project: project.id.clone(), name: "Nightly".into(),
            prompt: "Review changes".into(), kind: ScheduleKind::Turn, permission: Permission::Auto,
            cadence: ScheduleCadence::Interval { minutes: 15 }, enabled: true }).unwrap().0;
        run(&app, &schedule.id, false).unwrap();
        let (chat, _) = get(&schedule.id).unwrap().waiting().pop().unwrap();
        // Paused in the schedule store only: the Pause button's withdrawal has not run yet.
        update(|rows| { row(rows, &schedule.id)?.enabled = false; Ok(()) }).unwrap();

        assert_eq!(chat::interaction::dispatch_head(&app), Some(false), "the queue goes on to its next message");
        assert!(!store::chat(&chat).unwrap().input.has_queue(), "the refused run left the queue");
        assert!(store::inspect_chats(|_, pause| pause.is_none()), "no chat's queue is paused");
        crate::connect::status(&app, "");
        *STATE.lock().unwrap() = None;
    }

    /// A scheduled start races the removal of its project, and both operations settle.
    /// The scheduled start holds the schedule lock while it waits for harness control, and the
    /// removal holds harness control until the project is gone, then needs the schedule lock.
    #[cfg(harness)]
    #[test]
    fn a_scheduled_harness_start_racing_project_removal_settles_both() {
        use std::{sync::mpsc, time::{Duration, Instant}};
        let _test = store::TEST_STORE.lock().unwrap_or_else(|e| e.into_inner());
        let _root = crate::harness::test_root();
        let app = crate::gemini::sim::app();
        let data = crate::test_dir::test_dir();
        store::load(data.path().join("chats.json")).unwrap();
        load(data.path().join("schedules.json")).unwrap();
        let project = |name: &str| {
            let repo = data.path().join(name);
            std::fs::create_dir(&repo).unwrap();
            for args in [&["init", "-q"][..], &["commit", "-q", "--allow-empty", "-m", "start"]] {
                let ok = std::process::Command::new("git")
                    .args(["-c", "user.name=Release Check", "-c", "user.email=check@example.invalid"])
                    .args(args).current_dir(&repo).status().unwrap().success();
                assert!(ok, "git {args:?}");
            }
            store::add_project(crate::browse::display_path(&repo.canonicalize().unwrap()))
        };
        let due = |project: &store::Project| {
            let schedule = upsert(ScheduleInput { id: None, project: project.id.clone(), name: "Tune nightly".into(),
                prompt: "Tidy the README.".into(), kind: ScheduleKind::Harness, permission: Permission::Plan,
                cadence: ScheduleCadence::Interval { minutes: 15 }, enabled: true }).unwrap().0;
            update(|rows| { row(rows, &schedule.id)?.next_run_at = Some(store::now()); Ok(()) }).unwrap();
            schedule.id
        };

        // The removal holds harness control first; the scheduled start waits for it.
        let gone = project("gone");
        let schedule = due(&gone);
        let (guard, results, _) = tauri::async_runtime::block_on(crate::harness::reserve_project_removal(&gone.id, true)).unwrap();
        let (started_tx, started) = mpsc::channel();
        let (app2, id) = (app.clone(), schedule.clone());
        std::thread::spawn(move || started_tx.send(run(&app2, &id, true)).unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        while MUTATIONS.try_lock().is_ok() {
            assert!(Instant::now() < deadline, "the scheduled start never began");
            std::thread::sleep(Duration::from_millis(5));
        }
        let (removed_tx, removed) = mpsc::channel();
        let id = gone.id.clone();
        std::thread::spawn(move || {
            removed_tx.send(store::remove_project(&id, move || {
                crate::harness::remove_results(results);
                drop(guard);
            })).unwrap()
        });
        removed.recv_timeout(Duration::from_secs(20)).expect("the removal settles").unwrap();
        let skipped = started.recv_timeout(Duration::from_secs(20)).expect("the scheduled start settles").unwrap();
        assert_eq!(skipped.last_status.as_deref(), Some("skipped"));
        let last = skipped.history.last().unwrap();
        assert!(last.harness_run.is_none() && last.status == "skipped", "{:?}", last.error);
        assert_eq!(last.error.as_deref(), Some("This project is no longer in the app."), "the start saw the removal");
        assert_eq!(crate::harness::run_count(&gone.id), 0, "no run for a removed project");
        assert!(get(&schedule).is_err(), "the removal took the schedule with it");

        // The scheduled start goes first: the removal is refused and both settle.
        let kept = project("kept");
        let schedule = due(&kept);
        let started = run(&app, &schedule, true).unwrap();
        assert_eq!(started.last_status.as_deref(), Some("started"));
        let refused = tauri::async_runtime::block_on(crate::harness::reserve_project_removal(&kept.id, true)).err().unwrap();
        assert!(refused.contains("Finish the harness run"), "{refused}");
        assert_eq!(crate::harness::run_count(&kept.id), 1);
        assert!(store::project(&kept.id).is_some() && get(&schedule).is_ok());
        *STATE.lock().unwrap() = None;
    }
}
