//! The work of one hidden run chat, and the files a run keeps between its steps.
//!
//! Layout under the run folder:
//! - `harness/`: the project's harness at the start (the base)
//! - `evidence/{rollouts,deliverables,replies}/<label>`: what each task run did
//! - `candidates/<label>/{harness/,notes.md}`: each edited harness that passed validation
//! - `<chat>/`: one chat's private workspace, deleted when its step ends
//! - `result/`: what the owner reviews once the run is done
use super::*;
use validate::Files;

const LIBRARY_CONTEXT: usize = 64 * 1024;
/// A task run's prompt template, in the run chat's folder next to `checkout/`.
pub(crate) const PROMPT_BESIDE_CHECKOUT: &str = "system-prompt.md";
pub(super) use crate::chat::USAGE_LIMIT;
/// Tools an editor may use: read and write inside its own folder.
const EDITOR_TOOLS: [&str; 9] = [
    "list_files",
    "read_file",
    "read_many_files",
    "glob",
    "grep_search",
    "edit_file",
    "write_file",
    "update_plan",
    "recall",
];
/// Tools the selector and reflector may use: read only.
const READER_TOOLS: [&str; 7] = [
    "list_files",
    "read_file",
    "read_many_files",
    "glob",
    "grep_search",
    "update_plan",
    "recall",
];
static ROLES: SyncMutex<BTreeMap<String, Job>> = SyncMutex::new(BTreeMap::new());

/// What a run chat whose role cannot be read is told: it gets no tools at all (fail closed).
const NO_ROLE: &str = "This session's role in the harness run could not be read, so it can use no tools.";

/// Refuse a tool that the chat's role does not allow. Task runs keep the run sandbox's tools; a
/// run chat whose role cannot be read gets none, and the app log says why.
pub(crate) fn role_refusal(chat: &str, tool: &str) -> Option<&'static str> {
    let cached = ROLES.lock().unwrap().get(chat).copied();
    let job = match cached.map_or_else(|| read_role(chat), Ok) {
        Ok(job) => job,
        Err(why) => {
            crate::log::add(format!("harness: run chat {chat} gets no tools: {why}"));
            return Some(NO_ROLE);
        }
    };
    match job {
        Job::Attempt(_) => None,
        Job::Edit(_) if EDITOR_TOOLS.contains(&tool) => None,
        Job::Edit(_) => Some("This session can only read and edit files in its own folder."),
        Job::Select | Job::Reflect if READER_TOOLS.contains(&tool) => None,
        Job::Select | Job::Reflect => Some("This session can only read files in its own folder."),
    }
}

/// The role a run recorded for `chat`, read from the run's state.
fn read_role(chat: &str) -> Result<Job, String> {
    let run = store::chat_harness(chat).ok_or("the chat names no harness run")?;
    let state = get(&run).map_err(|e| format!("run {run} could not be read ({e})"))?;
    state
        .jobs
        .get(chat)
        .copied()
        .ok_or_else(|| format!("run {run} records no role for it"))
}

#[derive(Clone)]
pub(super) enum Done {
    Attempt(Attempt),
    Edit(Edit),
    Select(Selection),
    Reflect(Reflected),
}

impl Done {
    pub(super) fn record(self, record: &mut Record, _chat: &str, job: Job) {
        match (self, job) {
            (Done::Attempt(attempt), Job::Attempt(label)) => {
                record.attempts.insert(label, attempt);
            }
            (Done::Edit(edit), Job::Edit(label)) => {
                record.edits.insert(label, edit);
            }
            (Done::Select(selection), Job::Select) => record.selection = Some(selection),
            (Done::Reflect(reflected), Job::Reflect) => record.reflection = Some(reflected),
            _ => {}
        }
    }
}

/// Record a failed chat. Base and selection failures end the run; the rest are evidence.
pub(super) fn failure(
    record: &mut Record,
    chat: &str,
    job: Job,
    error: String,
) -> Result<(), String> {
    match job {
        Job::Attempt(Label::Base) | Job::Select => return Err(error),
        Job::Attempt(label) => {
            record.attempts.insert(
                label,
                Attempt {
                    chat: Some(chat.into()),
                    same_as: None,
                    delivered: false,
                    error: Some(error),
                },
            );
        }
        Job::Edit(label) => {
            record.edits.insert(
                label,
                Edit {
                    chat: Some(chat.into()),
                    outcome: EditOutcome::Failed { error },
                    notes: String::new(),
                },
            );
        }
        Job::Reflect => {
            record.reflection = Some(Reflected {
                edits: String::new(),
                experience: None,
                error: Some(error),
            });
        }
    }
    Ok(())
}

fn candidate(dir: &Path, label: Label) -> PathBuf {
    match label {
        Label::Base => dir.join("harness"),
        _ => dir.join("candidates").join(label.name()).join("harness"),
    }
}

fn harness_files(dir: &Path, label: Label) -> Result<Files, String> {
    Ok(validate::collect(&candidate(dir, label))?.0)
}

pub(super) fn same_harness(dir: &Path, a: Label, b: Label) -> Result<bool, String> {
    Ok(harness_files(dir, a)? == harness_files(dir, b)?)
}

fn seed(run: &str, created: u64) -> u64 {
    run.bytes().fold(0xcbf2_9ce4_8422_2325 ^ created, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// Shuffle the delivered outputs into anonymous letters. Outputs with the same deliverable and
/// the same reply share a letter, so two runs that independently produced the same bytes need no
/// selector (usage study #3); each letter keeps every label that produced it. A change with a
/// different reply stays its own letter, even when both patches are empty. Labels that share a
/// run share its output, so the saved files are read only when two runs delivered.
pub(super) fn pool(
    record: &Record,
    run: &str,
    created: u64,
    output: impl Fn(Label) -> Result<Vec<u8>, String>,
) -> Result<Vec<blind::Letter>, String> {
    let delivered: Vec<(Label, Label)> = Label::ALL
        .into_iter()
        .map(|label| (label, record.source(label)))
        .filter(|(_, source)| record.attempts.get(source).is_some_and(|a| a.delivered))
        .collect();
    let mut sources: Vec<Label> = delivered.iter().map(|&(_, source)| source).collect();
    sources.sort();
    sources.dedup();
    let mut keys = BTreeMap::new();
    for &source in &sources {
        let key = if sources.len() > 1 {
            output(source)?
        } else {
            source.name().as_bytes().to_vec()
        };
        keys.insert(source, key);
    }
    let outputs: Vec<(String, Vec<u8>)> = delivered
        .iter()
        .map(|&(label, source)| (label.name().to_owned(), keys[&source].clone()))
        .collect();
    let mut letters = blind::pool(&outputs, seed(run, created));
    for letter in &mut letters {
        letter.labels.sort_by_key(|l| Label::parse(l));
    }
    Ok(letters)
}

/// What a run delivered, as one byte string: the patch's length, the patch, then the reply. An
/// unreadable file stops the pool rather than counting as an empty output.
pub(super) fn output(dir: &Path, source: Label) -> Result<Vec<u8>, String> {
    let read = |kind: &str| {
        fs::read(evidence(dir, kind, source)).map_err(|e| {
            format!("Could not read {}'s saved {kind}, so the outputs were not compared: {e}", source.name())
        })
    };
    let (patch, reply) = (read("deliverables")?, read("replies")?);
    let mut bytes = format!("{}\n", patch.len()).into_bytes();
    bytes.extend_from_slice(&patch);
    bytes.extend_from_slice(&reply);
    Ok(bytes)
}

/// Whether the files a recorded outcome stands for are on disk: a delivered run's three evidence
/// files, or a changed harness. A saved outcome without them is refused (usage study #2).
pub(super) fn backed(dir: &Path, record: &Record, job: Job) -> Result<(), String> {
    match job {
        Job::Attempt(label) => {
            let Some(attempt) = record.attempts.get(&label) else { return Ok(()) };
            if attempt.same_as.is_some() || !attempt.delivered {
                return Ok(());
            }
            for kind in ["rollouts", "replies", "deliverables"] {
                if !evidence(dir, kind, label).is_file() {
                    return Err(format!("{}'s saved {kind} is missing.", label.name()));
                }
            }
            Ok(())
        }
        Job::Edit(label) if record.changed(label) => match validate::collect(&candidate(dir, label)) {
            Ok((files, _)) if !files.is_empty() => Ok(()),
            Ok(_) => Err(format!("{}'s saved harness is missing.", label.name())),
            Err(e) => Err(format!("{}'s saved harness cannot be read: {e}", label.name())),
        },
        _ => Ok(()),
    }
}

/// Forget saved outcomes of `jobs` whose files are gone, so those jobs run again. Returns them.
pub(super) fn drop_unbacked(dir: &Path, record: &mut Record, jobs: &[Job]) -> Vec<(Job, String)> {
    let mut dropped = Vec::new();
    for &job in jobs {
        if let Err(why) = backed(dir, record, job) {
            match job {
                Job::Attempt(label) => {
                    record.attempts.remove(&label);
                }
                Job::Edit(label) => {
                    record.edits.remove(&label);
                }
                _ => {}
            }
            dropped.push((job, why));
        }
    }
    dropped
}

/// The harness offered with an output: the first label that produced it, Base when it is there.
/// Only a harness that passed validation can be offered.
pub(super) fn offered(record: &Record, labels: &[String]) -> Label {
    labels
        .iter()
        .filter_map(|l| Label::parse(l))
        .filter(|&l| l == Label::Base || record.changed(l))
        .min()
        .unwrap_or(Label::Base)
}

fn write_files(root: &Path, files: &Files) -> Result<(), String> {
    remove_directory(root)?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    for (path, bytes) in files {
        let target = root.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        store::write_atomic(&target, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    store::write_atomic(path, bytes).map_err(|e| e.to_string())
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    let parent = path.parent().ok_or("Missing library folder.")?.canonicalize().map_err(|e| e.to_string())?;
    let name = Path::new(path.file_name().ok_or("Missing library file name.")?);
    Ok(crate::agent_files::read_at(&parent, name, usize::MAX - 1, false)?.map(|file| file.text))
}

fn library_dir(project: &str) -> Result<PathBuf, String> {
    if !id(project) {
        return Err("Invalid project identifier.".into());
    }
    let path = root()?.join(project);
    directory(&path)?;
    let path = path.join("library");
    directory(&path)?;
    Ok(path)
}

/// The library shared by every project, for lessons about Progravity's own prompt, and the
/// proposals adopted prompt edits become (`~/.progravity/harness/_progravity/`). Its name is never
/// a project id, so run listing and project removal skip it.
pub(super) fn shared_library() -> Result<PathBuf, String> {
    let path = root()?.join("_progravity");
    directory(&path)?;
    Ok(path)
}

/// Progravity's tool descriptions, for editors to read: they reach every project too, but a run
/// cannot test an edit to them yet.
fn tool_reference() -> String {
    let mut text = String::from("# Progravity's tool descriptions (read only)\n\nGemini reads these with every conversation, in every project. A run cannot test an edit to them yet, so they are not on the harness surface: put an idea for one in your notes, marked \"not tested\".\n");
    for tool in crate::tools::advertised().as_array().into_iter().flatten() {
        let name = tool["name"].as_str().unwrap_or("");
        text.push_str(&format!("\n## {name}\n\n{}\n", tool["description"].as_str().unwrap_or("").trim()));
    }
    text
}

pub(super) fn library(project: &str) -> Result<(String, String), String> {
    let dir = library_dir(project)?;
    Ok((
        read_text(&dir.join("EXPERIENCE.md"))?.unwrap_or_default(),
        read_text(&dir.join("INDEX.md"))?.unwrap_or_default(),
    ))
}

/// The newest part of a library file, so a long library still fits an editor's context.
fn tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let start = text[start..].find("\n## ").map_or(start, |i| start + i + 1);
    format!("(Older entries left out.)\n\n{}", &text[start..])
}

fn evidence(dir: &Path, kind: &str, label: Label) -> PathBuf {
    let extension = if kind == "deliverables" { "diff" } else { "md" };
    dir.join("evidence")
        .join(kind)
        .join(format!("{}.{extension}", label.name()))
}

/// The files every editing or reading session gets under `context/`.
fn context(run: &Run, dir: &Path, root: &Path, working: bool) -> Result<(), String> {
    let context = root.join("context");
    write(&context.join("task.md"), run.task.as_bytes())?;
    for label in Label::ALL {
        for kind in ["rollouts", "deliverables"] {
            let source = evidence(dir, kind, label);
            if source.is_file() {
                let name = source.file_name().ok_or("Missing evidence name.")?;
                stage_evidence(
                    &context.join(kind).join(name),
                    &fs::read(&source).map_err(|e| e.to_string())?,
                )?;
            }
        }
    }
    let (experience, index) = library(&run.project)?;
    for (name, text) in [("EXPERIENCE.md", experience), ("INDEX.md", index)] {
        if !text.trim().is_empty() {
            write(
                &context.join("library").join(name),
                tail(&text, LIBRARY_CONTEXT).as_bytes(),
            )?;
        }
    }
    // Lessons about Progravity's own prompt, from runs on every project.
    if let Some(shared) = read_text(&shared_library()?.join("EXPERIENCE.md"))?.filter(|t| !t.trim().is_empty()) {
        write(&context.join("library").join("progravity").join("EXPERIENCE.md"), tail(&shared, LIBRARY_CONTEXT).as_bytes())?;
    }
    write(&context.join("progravity").join("tools.md"), tool_reference().as_bytes())?;
    fs::create_dir_all(context.join("library")).map_err(|e| e.to_string())?;
    library_entries(&run.project, &context.join("library"))?;
    let base = harness_files(dir, Label::Base)?;
    if working {
        write_files(&context.join("harness"), &base)?;
    }
    Ok(())
}

fn candidates(run: &Run, dir: &Path, root: &Path, labels: &[Label]) -> Result<(), String> {
    let context = root.join("context");
    write_files(
        &context.join("base_harness"),
        &harness_files(dir, Label::Base)?,
    )?;
    for &label in labels {
        let target = context.join("candidates").join(label.name());
        let Some(edit) = run.record.edits.get(&label) else {
            continue;
        };
        let status = match &edit.outcome {
            EditOutcome::Changed { changes } => format!(
                "Passed validation and was run{}. Files: {}.",
                match run.record.attempts.get(&label).and_then(|a| a.same_as) {
                    Some(same) => format!(
                        " (its harness equals `{}`, so that run is its run)",
                        same.name()
                    ),
                    None => String::new(),
                },
                changes
                    .iter()
                    .map(|c| format!("{} {}", c.status, c.path))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            EditOutcome::KeepBase => "KEEP_BASE: the editor left the harness unchanged.".into(),
            EditOutcome::Invalid { problems } => {
                format!("Dropped, failed validation:\n- {}", problems.join("\n- "))
            }
            EditOutcome::Failed { error } => format!("Dropped, the editor session failed: {error}"),
        };
        let notes = format!(
            "# Candidate `{}`\n\n{status}\n\n## Editor notes\n\n{}\n",
            label.name(),
            edit.notes.trim()
        );
        write(&target.join("notes.md"), notes.as_bytes())?;
        if run.record.changed(label) {
            let files = harness_files(dir, label)?;
            write_files(&target.join("harness"), &files)?;
            stage_evidence(&target.join("harness.diff"), harness_diff(&harness_files(dir, Label::Base)?, &files, label).as_bytes())?;
        }
    }
    Ok(())
}

/// A candidate harness against the base, as one unified diff (Harness²'s `pool/<label>/harness.diff`),
/// so a composer or reflector sees each edit without comparing folders file by file.
pub(super) fn harness_diff(base: &Files, candidate: &Files, label: Label) -> String {
    let paths: std::collections::BTreeSet<&String> = base.keys().chain(candidate.keys()).collect();
    let text = |files: &Files, path: &str| files.get(path).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    let mut out = String::new();
    for path in paths {
        let (old, new) = (text(base, path), text(candidate, path));
        if old == new {
            continue;
        }
        let from = if base.contains_key(path) { format!("base/{path}") } else { "/dev/null".into() };
        let to = if candidate.contains_key(path) { format!("{}/{path}", label.name()) } else { "/dev/null".into() };
        out.push_str(&similar::TextDiff::from_lines(&old, &new).unified_diff().context_radius(3).header(&from, &to).to_string());
    }
    out
}

fn selection_note(run: &Run) -> String {
    let record = &run.record;
    let mut text = String::from("# Selection\n\n");
    if let Some(selection) = &record.selection {
        text.push_str(&format!(
            "Chosen output: `{}` (harness offered to the owner: `{}`).\n\nSelector's reason:\n\n{}\n\n",
            selection.choice.name(),
            selection.harness.name(),
            selection.why.trim()
        ));
    }
    text.push_str("## Outputs\n\n");
    for letter in &record.pool {
        text.push_str(&format!(
            "- letter {}: {}\n",
            letter.id,
            letter.labels.join(", ")
        ));
    }
    for label in Label::ALL {
        if let Some(attempt) = record.attempts.get(&label) {
            let state = match (&attempt.same_as, &attempt.error, attempt.delivered) {
                (Some(same), _, _) => format!("not run; same harness as `{}`", same.name()),
                (None, Some(error), _) => format!("did not deliver: {error}"),
                (None, None, true) => "delivered".into(),
                (None, None, false) => "did not deliver".into(),
            };
            text.push_str(&format!("- `{}`: {state}\n", label.name()));
        }
    }
    text
}

/// A plain folder for an editing or reading session, registered as the chat's workspace.
fn session_folder(run: &Run, chat: &str, attempt: &Path, title: &str) -> Result<PathBuf, String> {
    let root = attempt.join("checkout");
    fs::create_dir(&root).map_err(|e| format!("Could not create the session folder: {e}"))?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = root
        .to_str()
        .ok_or("The session path is not Unicode.")?
        .to_owned();
    store::create_managed_chat(
        chat.to_owned(),
        &run.project,
        title,
        &run.account,
        store::ChatWorktree {
            root: path.clone(),
            path,
            branch: String::new(),
            base: run.base.clone(),
            ..Default::default()
        },
        Some(run.id.clone()),
    )?;
    Ok(root)
}

fn private_paths(run: &Run, dir: &Path, root: &Path) -> Vec<(String, String)> {
    let mut private = Vec::new();
    let mut add = |path: &Path, to: &str| {
        for text in [
            path.display().to_string(),
            crate::browse::display_path(path),
        ] {
            if !text.is_empty()
                && !private
                    .iter()
                    .any(|(from, _): &(String, String)| *from == text)
            {
                private.push((text, to.to_owned()));
            }
        }
    };
    add(root, ".");
    add(dir, "<run folder>");
    if let Ok(project) = crate::files::project_root(&run.project) {
        add(&project, "<project>");
    }
    if let Ok(data) = store::data_dir() {
        add(&data, "<app data>");
    }
    // Longest first, so a checkout inside the run folder is replaced before the folder.
    private.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    private
}

fn messages(chat: &str) -> Result<Vec<Value>, String> {
    let saved = store::chat(chat).ok_or("The run chat has no local transcript.")?;
    match serde_json::to_value(&saved.messages).map_err(|e| e.to_string())? {
        Value::Array(messages) => Ok(messages),
        _ => Err("Invalid transcript.".into()),
    }
}

fn repair_sent(messages: &[store::Message]) -> bool {
    messages.iter().any(|m| m.role == "user" && m.text.starts_with(prompts::REJECTION_HEADER))
}

#[test]
fn resuming_an_editor_preserves_its_repair_budget() {
    let mut message = store::Message { role: "gemini".into(), text: prompts::rejected(&[]), ..Default::default() };
    assert!(!repair_sent(std::slice::from_ref(&message)));
    message.role = "user".into();
    assert!(repair_sent(&[message]));
}

fn reply_text(chat: &str) -> Result<String, String> {
    let saved = store::chat(chat).ok_or("The session has no local transcript.")?;
    saved
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "gemini")
        .map(|m| evidence::answer(&m.text, &m.blocks))
        .ok_or("The session has no reply.".into())
}

/// Send one prompt and wait until its turn ends.
async fn turn(
    app: &AppHandle,
    run: &Run,
    chat: &str,
    stage: &Stage,
    text: String,
    note: String,
) -> Result<(), String> {
    // Whatever ends the wait below, the panel stops showing its reason.
    struct Waited<'a>(&'a AppHandle, &'a str);
    impl Drop for Waited<'_> {
        fn drop(&mut self) {
            super::note_waiting(self.0, self.1, None);
        }
    }
    let waited = Waited(app, &run.id);
    let started = loop {
        let _guard = CONTROL.lock().await;
        if get(&run.id)?.stage != *stage {
            return Err("The step was stopped.".into());
        }
        if crate::accounts::active_id(app) != run.account {
            let mut current = get(&run.id)?;
            current.resume = Some(stage.clone());
            current.stage = Stage::Paused {
                reason: "The active Gemini account changed.".into(),
                resume_at: None,
            };
            save(app, &current)?;
            return Err("The active Gemini account changed.".into());
        }
        let menu = chat::models();
        let wanted = run.model();
        let Some((mode, level)) = run_model(&menu, &wanted) else {
            let mut current = get(&run.id)?;
            current.resume = Some(stage.clone());
            current.stage = Stage::Paused { reason: wanted.missing(), resume_at: None };
            save(app, &current)?;
            return Err(wanted.missing());
        };
        let turn = chat::NewTurn {
            chat: Some(chat.to_owned()),
            project: run.project.clone(),
            text: text.clone(),
            files: vec![],
            media: vec![],
            mode: Some(mode.to_owned()),
            level: Some(level.to_owned()),
            permission: chat::Permission::FullAccess,
            worker: None,
            confirmed_media: None, resend: None,
        };
        match chat::start_turn(
            app,
            turn,
            chat::Pick::Harness(usize::from(crate::api::MAX_SUBAGENTS)),
        ) {
            Ok(started) => break started,
            Err(chat::Refused::Wait(why)) => super::note_waiting(app, &run.id, Some(why)),
            Err(chat::Refused::Fail(e)) => return Err(e),
        }
        drop(_guard);
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    drop(waited);
    chat::drive(app.clone(), started, Some(note)).await;
    crate::shell::stop_owned(chat);
    super::note_turn_usage(app, run).await;
    if let Some(error) = LAUNCH_FAILURES.lock().unwrap().remove(chat) {
        return Err(error);
    }
    let reply = store::chat(chat)
        .and_then(|c| c.messages.last().cloned())
        .ok_or("The run chat has no local transcript.")?;
    if let Some(error) = reply.error {
        // A provider limit can arrive below the configured ceilings. Schedule an automatic retry
        // using the observed reset time (or 15 min fallback) so the run is never stranded forever.
        if error.starts_with(USAGE_LIMIT) && check_turn_usage(app, chat).await.is_ok() {
            let now = store::now();
            let usage = chat::usage_get();
            let resume_at = [
                usage.pointer("/current/reset_at").and_then(Value::as_u64),
                usage.pointer("/weekly/reset_at").and_then(Value::as_u64),
            ]
            .into_iter()
            .flatten()
            .filter(|&t| t > now)
            .min()
            .unwrap_or(now.saturating_add(15 * 60 * 1000));
            pause_current(app, &run.id, error.clone(), Some(resume_at)).await?;
        }
        return Err(error);
    }
    if reply
        .receipt
        .is_none_or(|receipt| receipt.delivery != chat::receipt::Delivery::Delivered)
    {
        return Err("Gemini did not save a delivered reply.".into());
    }
    Ok(())
}

/// Run one job in its chat. With `resume`, the chat's last turn was cut off by Gemini's usage
/// limit: its folder is as the turn left it, so the job continues there with one short prompt
/// instead of starting over in a new chat (usage audit finding 8).
pub(super) async fn run_job(
    app: &AppHandle,
    run: &Run,
    chat: &str,
    job: Job,
    stage: &Stage,
    resume: bool,
) -> Result<Done, String> {
    ROLES.lock().unwrap().insert(chat.to_owned(), job);
    let result = work(app, run, chat, job, stage, resume).await;
    ROLES.lock().unwrap().remove(chat);
    result
}

/// The checkout of an editing, selecting or reflecting chat that already ran.
fn existing_checkout(attempt: &Path) -> Result<PathBuf, String> {
    attempt
        .join("checkout")
        .canonicalize()
        .map_err(|e| format!("The cut-off session's folder is gone: {e}"))
}

/// Read a selector or reflector answer. One in the wrong format gets one short follow-up in the
/// same chat asking for just the format (usage audit finding 3), so the run's earlier turns are
/// not lost to it; a second unreadable answer is the step's error. Never guesses. `ask` sends a
/// prompt in the chat and returns the new reply's text.
async fn read_answer<T, F, Fut>(
    chat: &str,
    reply: &str,
    parse: impl Fn(&str) -> Result<T, String>,
    repair: impl FnOnce(&str) -> String,
    ask: F,
) -> Result<T, String>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let first = match parse(reply) {
        Ok(answer) => return Ok(answer),
        Err(error) => error,
    };
    let reason = first.lines().next().unwrap_or_default().trim_end_matches(" Reply start:");
    crate::log::add(format!("harness: run chat {chat} answered in the wrong format, asking once more: {reason}"));
    let again = ask(repair(reason)).await?;
    parse(&again).map_err(|second| format!("{second}\n(Asked once more after: {reason})"))
}

/// Send `prompt` in a reviewing chat and return the reply's text.
async fn ask(app: &AppHandle, run: &Run, chat: &str, stage: &Stage, prompt: String) -> Result<String, String> {
    turn(app, run, chat, stage, prompt, prompts::REVIEW_NOTE.into()).await?;
    reply_text(chat)
}

async fn work(
    app: &AppHandle,
    run: &Run,
    chat: &str,
    job: Job,
    stage: &Stage,
    resume: bool,
) -> Result<Done, String> {
    let dir = run_dir(&run.project, &run.id)?;
    let attempt = dir.join(chat);
    if !resume {
        directory(&attempt)?;
    }
    match job {
        Job::Attempt(label) => {
            let snapshot = attempt.join("git");
            let (root, commit) = if resume {
                let saved: Workspace = serde_json::from_slice(
                    &fs::read(attempt.join("workspace.json"))
                        .map_err(|e| format!("The cut-off run's workspace is gone: {e}"))?,
                )
                .map_err(|e| e.to_string())?;
                let commit = store::chat_worktree(chat)
                    .map(|w| w.base)
                    .ok_or("The cut-off run chat has no checkout.")?;
                (saved.root, commit)
            } else {
                directory(&snapshot)?;
                directory(&attempt.join("temp"))?;
                // The prompt this run's first message uses (`agent_files::harness_message` reads it
                // beside the checkout, where the run's sandboxed commands cannot write).
                if let Some(template) = harness_files(&dir, label)?.get(validate::PROMPT_FILE) {
                    write(&attempt.join(PROMPT_BESIDE_CHECKOUT), template)?;
                }
                let title = format!("Harness {} run", label.name());
                let (root, base, source_git) = run_snapshot::worktree(
                    &run.project,
                    chat.to_owned(),
                    &run.id,
                    &run.account,
                    &run.base,
                    &snapshot,
                    &candidate(&dir, label),
                    &title,
                )
                .await?;
                store::write_atomic(
                    &attempt.join("workspace.json"),
                    &serde_json::to_vec(&Workspace {
                        root: root.clone(),
                        source_git,
                    })
                    .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                if label == Label::Base {
                    let _guard = CONTROL.lock().await;
                    let mut current = get(&run.id)?;
                    current.excluded_paths = base.excluded;
                    save(app, &current)?;
                }
                (root, base.commit)
            };
            let text = if resume { prompts::resume() } else { run.task.clone() };
            let turned = turn(app, run, chat, stage, text, prompts::task_note(&commit)).await;
            // Keep the evidence of a failed run too: the composer weighs runs that delivered nothing.
            let kept = keep_evidence(run, &dir, chat, label, &root, &snapshot).await;
            turned?;
            kept?;
            Ok(Done::Attempt(Attempt {
                chat: Some(chat.into()),
                same_as: None,
                delivered: true,
                error: None,
            }))
        }
        Job::Edit(label) => {
            let (root, mission) = if resume {
                (existing_checkout(&attempt)?, prompts::resume())
            } else {
                let title = match label {
                    Label::Final => "Harness composer".to_owned(),
                    other => format!("Harness {} editor", other.name()),
                };
                let root = session_folder(run, chat, &attempt, &title)?;
                context(run, &dir, &root, true)?;
                let mission = match label {
                    Label::Inv => prompts::propose(prompts::Dimension::Inv),
                    Label::Dom => prompts::propose(prompts::Dimension::Dom),
                    _ => {
                        candidates(run, &dir, &root, &[Label::Inv, Label::Dom])?;
                        prompts::compose()
                    }
                };
                (root, mission)
            };
            turn(app, run, chat, stage, mission, prompts::REVIEW_NOTE.into()).await?;
            let harness = root.join("context").join("harness");
            let done = harvest(&dir, chat, label, &harness, &reply_text(chat)?)?;
            // A candidate that broke a rule gets one more try in the same session, with its edits
            // still on disk (Harness² `recursion.STAGE_ATTEMPTS = 2`), instead of being dropped.
            let Done::Edit(Edit { outcome: EditOutcome::Invalid { problems }, .. }) = &done else {
                return Ok(done);
            };
            if resume && repair_sent(&store::chat(chat).ok_or("Missing editor transcript.")?.messages)
            {
                return Ok(done);
            }
            let fix = evidence::scrub(&prompts::rejected(problems), &private_paths(run, &dir, &root));
            turn(app, run, chat, stage, fix, prompts::REVIEW_NOTE.into()).await?;
            harvest(&dir, chat, label, &harness, &reply_text(chat)?)
        }
        Job::Select => {
            let mut ids = Vec::new();
            if resume {
                existing_checkout(&attempt)?;
                ids.extend(run.record.pool.iter().map(|letter| letter.id));
            } else {
                let snapshot = attempt.join("git");
                directory(&snapshot)?;
                let empty = attempt.join("empty");
                directory(&empty)?;
                let (root, _, _) = run_snapshot::worktree(
                    &run.project,
                    chat.to_owned(),
                    &run.id,
                    &run.account,
                    &run.base,
                    &snapshot,
                    &empty,
                    "Harness selector",
                )
                .await?;
                let select = root.join(".harness-select");
                write(&select.join("task.md"), run.task.as_bytes())?;
                for letter in &run.record.pool {
                    let label = letter
                        .labels
                        .first()
                        .and_then(|l| Label::parse(l))
                        .ok_or("Invalid output pool.")?;
                    let source = run.record.source(label);
                    select_candidate(&dir, &select.join("candidates").join(letter.id.to_string()), source)?;
                    ids.push(letter.id);
                }
            }
            let mission = if resume { prompts::resume() } else { prompts::select(&ids) };
            turn(app, run, chat, stage, mission, prompts::REVIEW_NOTE.into()).await?;
            let choice = read_answer(
                chat,
                &reply_text(chat)?,
                |text| reply::choice(text, &ids),
                |reason| prompts::repair_choice(&ids, reason),
                |prompt| ask(app, run, chat, stage, prompt),
            )
            .await?;
            let letter = run
                .record
                .pool
                .iter()
                .find(|l| l.id == choice.id)
                .ok_or("Unknown choice.")?;
            let label = letter
                .labels
                .first()
                .and_then(|l| Label::parse(l))
                .ok_or("Invalid output pool.")?;
            Ok(Done::Select(Selection {
                choice: label,
                why: choice.why,
                harness: offered(&run.record, &letter.labels),
                chat: Some(chat.into()),
            }))
        }
        Job::Reflect => {
            let mission = if resume {
                existing_checkout(&attempt)?;
                prompts::resume()
            } else {
                let root = session_folder(run, chat, &attempt, "Harness reflection")?;
                context(run, &dir, &root, false)?;
                candidates(run, &dir, &root, &[Label::Inv, Label::Dom, Label::Final])?;
                write(
                    &root.join("context").join("selection.md"),
                    selection_note(run).as_bytes(),
                )?;
                prompts::reflect()
            };
            turn(app, run, chat, stage, mission, prompts::REVIEW_NOTE.into()).await?;
            let reflection = read_answer(
                chat,
                &reply_text(chat)?,
                reply::reflection,
                prompts::repair_reflection,
                |prompt| ask(app, run, chat, stage, prompt),
            )
            .await?;
            Ok(Done::Reflect(Reflected {
                edits: reflection.edits,
                experience: reflection.experience,
                error: None,
            }))
        }
    }
}

async fn keep_evidence(
    run: &Run,
    dir: &Path,
    chat: &str,
    label: Label,
    root: &Path,
    snapshot: &Path,
) -> Result<(), String> {
    let private = private_paths(run, dir, root);
    let messages = messages(chat)?;
    let rollout = evidence::rollout(label.name(), &messages, &private);
    write(&evidence(dir, "rollouts", label), rollout.as_bytes())?;
    write(
        &evidence(dir, "replies", label),
        evidence::last_reply(&messages, &private).as_bytes(),
    )?;
    let diff = run_snapshot::deliverable(snapshot, root).await?;
    write(&evidence(dir, "deliverables", label), &diff)
}

/// Collect an editor's harness, validate it and keep it as a candidate.
fn harvest(
    dir: &Path,
    chat: &str,
    label: Label,
    harness: &Path,
    reply: &str,
) -> Result<Done, String> {
    let base = harness_files(dir, Label::Base)?;
    let mut notes = reply::notes(reply);
    let outcome = match validate::collect(harness) {
        Err(error) => EditOutcome::Invalid {
            problems: vec![error],
        },
        Ok((files, stray)) if files == base && stray.is_empty() => EditOutcome::KeepBase,
        Ok((mut files, stray)) => {
            let named = validate::autotrigger(&mut files, &base);
            if !named.is_empty() {
                notes.push_str(&format!(
                    "\n\n(The app added a trigger line to AGENTS.md for the skill{} {}, which AGENTS.md never named.)",
                    if named.len() == 1 { "" } else { "s" },
                    named.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")
                ));
            }
            match validate::check(&files, &base, &stray) {
                Err(problems) => EditOutcome::Invalid { problems },
                Ok(()) => {
                    write_files(&candidate(dir, label), &files)?;
                    EditOutcome::Changed {
                        changes: validate::changes(&base, &files),
                    }
                }
            }
        }
    };
    Ok(Done::Edit(Edit {
        chat: Some(chat.into()),
        outcome,
        notes,
    }))
}

/// `YYYY-MM-DD` in UTC for a time in milliseconds.
pub(super) fn date(ms: u64) -> String {
    let (year, month, day) = crate::files::office::civil((ms / 86_400_000) as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

fn append(path: &Path, text: &str) -> Result<(), String> {
    let mut existing = read_text(path)?.unwrap_or_default();
    if existing.contains(text) {
        return Ok(());
    }
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push_str(text);
    store::write_atomic(path, existing.as_bytes()).map_err(|e| e.to_string())
}

fn copy_output(dir: &Path, result: &Path, source: Label) -> Result<(), String> {
    let patch = fs::read(evidence(dir, "deliverables", source))
        .map_err(|e| format!("Could not read the chosen attempt's patch: {e}"))?;
    let reply = fs::read(evidence(dir, "replies", source))
        .map_err(|e| format!("Could not read the chosen attempt's reply: {e}"))?;
    write(&result.join("attempt.diff"), &patch)?;
    write(&result.join("reply.md"), &reply)
}

/// One candidate for the blind selector. An unreadable deliverable or reply stops the stage: an
/// empty stand-in would make a valid candidate lose before Gemini sees it (repo review 2026-12-12).
fn select_candidate(dir: &Path, folder: &Path, source: Label) -> Result<(), String> {
    for (kind, file) in [("deliverables", "changes.diff"), ("replies", "reply.md")] {
        let bytes = fs::read(evidence(dir, kind, source))
            .map_err(|e| format!("Could not read {}'s saved {kind}, so the selector was not asked: {e}", source.name()))?;
        stage_evidence(&folder.join(file), &bytes)?;
    }
    Ok(())
}

/// Stage one evidence file for a reading session: the exact bytes, and for a diff or a rollout
/// (a `.md` in a `rollouts` folder) over one part also `<name>.index.md` and `<name>.parts/`
/// (usage study #10). A reply is never split: it is cut at 48 KiB when saved.
fn stage_evidence(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write(path, bytes)?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or("Missing evidence name.")?;
    let rollout = path.parent().and_then(Path::file_name).is_some_and(|f| f == "rollouts");
    let Some((stem, extension)) = name.rsplit_once('.').filter(|(_, e)| *e == "diff" || (rollout && *e == "md")) else { return Ok(()) };
    let Some((index, parts)) = evidence::split_parts(name, bytes) else { return Ok(()) };
    let folder = path.with_file_name(format!("{stem}.parts"));
    let width = parts.len().to_string().len().max(2);
    for (i, part) in parts.iter().enumerate() {
        write(&folder.join(format!("{:0width$}.{extension}", i + 1)), part)?;
    }
    write(&path.with_file_name(format!("{stem}.index.md")), index.as_bytes())
}

#[test]
fn a_missing_candidate_stops_the_selector_instead_of_sending_it_empty() {
    let fixture = crate::test_dir::test_dir();
    let dir = fixture.path();
    let folder = dir.join("select").join("1");
    write(&evidence(dir, "deliverables", Label::Inv), b"diff").unwrap();
    let e = select_candidate(dir, &folder, Label::Inv).unwrap_err();
    assert!(e.contains("replies") && e.contains("selector was not asked"), "{e}");
    write(&evidence(dir, "replies", Label::Inv), b"").unwrap();
    select_candidate(dir, &folder, Label::Inv).unwrap();
    assert_eq!(fs::read(folder.join("changes.diff")).unwrap(), b"diff");
    assert_eq!(fs::read(folder.join("reply.md")).unwrap(), b"", "an empty saved reply is still a reply");
}

#[test]
fn missing_chosen_output_is_not_an_empty_attempt() {
    let fixture = crate::test_dir::test_dir();
    let dir = fixture.path();
    let result = dir.join("result");
    assert!(copy_output(dir, &result, Label::Base).is_err());
    write(&evidence(dir, "deliverables", Label::Base), b"").unwrap();
    assert!(copy_output(dir, &result, Label::Base).is_err());
    write(&evidence(dir, "replies", Label::Base), b"answer").unwrap();
    copy_output(dir, &result, Label::Base).unwrap();
    assert_eq!(fs::read(result.join("attempt.diff")).unwrap(), b"");
    assert_eq!(fs::read(result.join("reply.md")).unwrap(), b"answer");
}

/// Keep what the owner reviews, and add the round to the project's library.
pub(super) fn finish(run: &mut Run) -> Result<(), String> {
    let dir = run_dir(&run.project, &run.id)?;
    let selection = run
        .record
        .selection
        .clone()
        .ok_or("The run has no selection.")?;
    let result = dir.join("result");
    remove_directory(&result)?;
    directory(&result)?;
    let source = run.record.source(selection.choice);
    copy_output(&dir, &result, source)?;
    let base = harness_files(&dir, Label::Base)?;
    let chosen = harness_files(&dir, selection.harness)?;
    write_files(&result.join("base_harness"), &base)?;
    write_files(&result.join("harness"), &chosen)?;

    let library = library_dir(&run.project)?;
    let day = date(run.created_at);
    let reflection = run.record.reflection.clone();
    let private = private_paths(run, &dir, &dir);
    let clean = |s: &str| evidence::scrub(s, &private);
    let lesson = reflection.as_ref().and_then(|r| r.experience.as_ref());
    if let Some(lesson) = lesson {
        let entry = format!(
            "\n## {day} run {}\n\ncue: {}\nlesson: {}\nevidence: {}\nconfidence: {}\n",
            run.id,
            lesson.cue.trim(),
            lesson.lesson.trim(),
            lesson.evidence.trim(),
            lesson.confidence.trim()
        );
        let entry = clean(&entry);
        append(&library.join("EXPERIENCE.md"), &entry)?;
        // A lesson about Progravity's own prompt also goes to the library every project reads.
        if [&lesson.cue, &lesson.lesson].iter().any(|t| t.contains(validate::PROMPT_FILE)) {
            append(&shared_library()?.join("EXPERIENCE.md"), &entry)?;
        }
    }
    let changes = validate::changes(&base, &chosen);
    append(
        &library.join("INDEX.md"),
        &format!(
            "- {day} run {}: chose `{}`; {} harness file(s) offered; lesson: {}\n",
            run.id,
            selection.choice.name(),
            changes.len(),
            match (lesson, reflection.as_ref().and_then(|r| r.error.as_deref())) {
                (Some(lesson), _) => clean(lesson.cue.trim().lines().next().unwrap_or("")),
                (None, Some(_)) => "reflection failed".into(),
                (None, None) => "none".into(),
            }
        ),
    )?;
    if lesson.is_some() || !changes.is_empty() {
        let harnesses = library.join("harnesses");
        directory(&harnesses)?;
        let entry = harnesses.join(&run.id);
        directory(&entry)?;
        write_files(&entry.join("harness"), &chosen)?;
        let task = clean(&run.task);
        let record = clean(&entry_text(run, &day, &selection, &changes, &task));
        write(&entry.join("EXPERIENCE.md"), record.as_bytes())?;
    }
    Ok(())
}

/// One library entry's record, as Harness²'s `library.add` keeps it: the task, the harness the run
/// offered, why its output was chosen, what each edit did, and the lesson. Later editors read it
/// next to the full harness in `harness/`.
fn entry_text(run: &Run, day: &str, selection: &Selection, changes: &[validate::FileChange], task: &str) -> String {
    let task = task.trim().lines().next().unwrap_or("");
    let task: String = task.chars().take(200).collect();
    let mut text = format!(
        "# Run {} ({day})\n\n- task: {task}\n- chosen output: `{}`; harness offered: `{}`\n- harness changes: {}\n",
        run.id,
        selection.choice.name(),
        selection.harness.name(),
        if changes.is_empty() {
            "none".to_owned()
        } else {
            changes.iter().map(|c| format!("{} `{}`", c.status, c.path)).collect::<Vec<_>>().join(", ")
        }
    );
    if !selection.why.trim().is_empty() {
        text.push_str(&format!("\n## Why this was chosen\n\n{}\n", selection.why.trim()));
    }
    let reflection = run.record.reflection.as_ref();
    if let Some(edits) = reflection.map(|r| r.edits.trim()).filter(|e| !e.is_empty()) {
        text.push_str(&format!("\n## What each edit did\n\n{edits}\n"));
    }
    if let Some(lesson) = reflection.and_then(|r| r.experience.as_ref()) {
        text.push_str(&format!(
            "\n## Transferable lesson\n\n- cue: {}\n- lesson: {}\n- evidence: {}\n- confidence: {}\n",
            lesson.cue.trim(),
            lesson.lesson.trim(),
            lesson.evidence.trim(),
            lesson.confidence.trim()
        ));
    }
    text
}

/// The newest library entries an editor can open, each with its full harness.
const LIBRARY_ENTRIES: usize = 5;

/// Copy the newest library entries (record and harness) into a session's `context/library/`.
fn library_entries(project: &str, to: &Path) -> Result<(), String> {
    let from = library_dir(project)?.join("harnesses");
    match from.symlink_metadata() {
        Ok(meta) => crate::tools::check_link(&from, &meta).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    }
    let from = from.canonicalize().map_err(|e| e.to_string())?;
    let items = fs::read_dir(&from).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for item in items {
        let item = item.map_err(|e| e.to_string())?;
        let name = item.file_name().to_string_lossy().into_owned();
        let record = item.path().join("EXPERIENCE.md");
        if id(&name) && crate::tools::entry_metadata(&item.path())?.is_dir() && record.is_file() {
            let meta = crate::tools::entry_metadata(&record)?;
            if meta.len() > validate::FILE_LIMIT as u64 {
                return Err("The saved library record exceeds 256 KiB.".into());
            }
            let modified = meta.modified().map_err(|e| e.to_string())?;
            entries.push((modified, name));
        }
    }
    entries.sort_by(|a, b| b.cmp(a));
    for (_, name) in entries.into_iter().take(LIBRARY_ENTRIES) {
        let entry = from.join(&name);
        let target = to.join("harnesses").join(&name);
        let record = crate::agent_files::read_at(&entry, Path::new("EXPERIENCE.md"), validate::FILE_LIMIT, false)?
            .ok_or("The library entry disappeared.")?;
        write(&target.join("EXPERIENCE.md"), record.text.as_bytes())?;
        write_files(&target.join("harness"), &validate::collect(&entry.join("harness"))?.0)?;
    }
    Ok(())
}

/// Remove the files a finished run no longer needs. `result/` stays for the owner.
pub(super) fn clean_evidence(dir: &Path) -> Result<(), String> {
    remove_directory(&dir.join("evidence"))?;
    remove_directory(&dir.join("candidates"))
}

#[test]
fn dates_and_library_tails_are_plain() {
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(1_796_947_200_000), "2026-12-11");
    let text = format!("## a\n{}\n## b\nnew\n", "x".repeat(100));
    assert_eq!(tail(&text, 12), "(Older entries left out.)\n\n## b\nnew\n");
    assert_eq!(tail("short", 12), "short");
}

#[test]
fn roles_limit_tools_and_failures_end_only_base_or_selection() {
    ROLES
        .lock()
        .unwrap()
        .insert("Editor000001".into(), Job::Edit(Label::Inv));
    ROLES
        .lock()
        .unwrap()
        .insert("Select000001".into(), Job::Select);
    ROLES
        .lock()
        .unwrap()
        .insert("Attempt00001".into(), Job::Attempt(Label::Dom));
    assert!(role_refusal("Editor000001", "write_file").is_none());
    assert!(role_refusal("Editor000001", "exec_command").is_some());
    assert!(role_refusal("Editor000001", "web_fetch").is_some());
    assert!(role_refusal("Select000001", "read_file").is_none());
    assert!(role_refusal("Select000001", "write_file").is_some());
    assert!(role_refusal("Attempt00001", "exec_command").is_none());
    // A run chat whose role cannot be read gets no tools, not the task run's list.
    for tool in ["exec_command", "read_file", "write_file", "list_files", "recall"] {
        assert_eq!(role_refusal("Unknown00001", tool), Some(NO_ROLE), "{tool}");
    }
    assert!(read_role("Unknown00001").is_err());
    let mut record = Record::default();
    assert!(failure(&mut record, "c", Job::Attempt(Label::Base), "x".into()).is_err());
    assert!(failure(&mut record, "c", Job::Select, "x".into()).is_err());
    failure(&mut record, "c", Job::Attempt(Label::Inv), "x".into()).unwrap();
    failure(&mut record, "c", Job::Edit(Label::Dom), "x".into()).unwrap();
    assert!(!record.attempts[&Label::Inv].delivered);
    assert!(!record.changed(Label::Dom));
}

/// A delivered run's three evidence files, for tests.
#[cfg(test)]
pub(super) fn save_output(dir: &Path, label: Label, patch: &[u8], reply: &str) {
    write(&evidence(dir, "rollouts", label), b"# Run").unwrap();
    write(&evidence(dir, "deliverables", label), patch).unwrap();
    write(&evidence(dir, "replies", label), reply.as_bytes()).unwrap();
}

/// A changed candidate harness, for tests.
#[cfg(test)]
pub(super) fn save_candidate(dir: &Path, label: Label) {
    write(&candidate(dir, label).join("AGENTS.md"), b"# Changed").unwrap();
}

#[cfg(test)]
fn delivered(record: &mut Record, label: Label) {
    record.attempts.insert(label, Attempt { chat: Some(label.name().into()), delivered: true, ..Attempt::default() });
}

#[test]
fn outputs_pool_by_their_bytes_and_a_different_reply_stays_its_own_letter() {
    let fixture = crate::test_dir::test_dir();
    let dir = fixture.path();
    let changed = || Edit { chat: None, outcome: EditOutcome::Changed { changes: vec![] }, notes: String::new() };
    let mut record = Record::default();
    for label in [Label::Base, Label::Inv, Label::Dom] {
        delivered(&mut record, label);
    }
    record.edits.insert(Label::Inv, changed());
    record.edits.insert(Label::Dom, changed());
    record.attempts.insert(Label::Final, Attempt { same_as: Some(Label::Dom), ..Attempt::default() });
    save_output(dir, Label::Base, b"patch", "Done.");
    save_output(dir, Label::Inv, b"patch", "Done.");
    save_output(dir, Label::Dom, b"patch", "Done, and I ran the tests.");
    let letters = pool(&record, "run", 1, |l| output(dir, l)).unwrap();
    let mut groups: Vec<_> = letters.iter().map(|l| l.labels.clone()).collect();
    groups.sort();
    assert_eq!(groups, [vec!["base", "inv"], vec!["dom", "final"]], "mixed pool: one shared, one by reply");
    let shared = letters.iter().find(|l| l.labels[0] == "base").unwrap();
    assert_eq!(offered(&record, &shared.labels), Label::Base, "a shared output offers the base harness");
    let own = letters.iter().find(|l| l.labels[0] == "dom").unwrap();
    assert_eq!(offered(&record, &own.labels), Label::Dom);

    // Two answers with empty patches are still two outputs.
    save_output(dir, Label::Inv, b"", "The bug is in parse().");
    save_output(dir, Label::Base, b"", "There is no bug.");
    record.attempts.remove(&Label::Dom);
    record.attempts.remove(&Label::Final);
    assert_eq!(pool(&record, "run", 1, |l| output(dir, l)).unwrap().len(), 2);
    // The same answer from both is one output, so no selector is needed.
    save_output(dir, Label::Inv, b"", "There is no bug.");
    let one = pool(&record, "run", 1, |l| output(dir, l)).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].labels, ["base", "inv"], "every label that produced it is kept");
    // A missing file stops the pool instead of counting as an empty output.
    fs::remove_file(evidence(dir, "replies", Label::Inv)).unwrap();
    let e = pool(&record, "run", 1, |l| output(dir, l)).unwrap_err();
    assert!(e.contains("inv") && e.contains("not compared"), "{e}");
    // One run's output is never read: labels that share a run share its output.
    record.attempts.remove(&Label::Inv);
    record.attempts.insert(Label::Inv, Attempt { same_as: Some(Label::Base), ..Attempt::default() });
    assert_eq!(pool(&record, "run", 1, |_| Err("read".into())).unwrap().len(), 1);
}

#[test]
fn a_saved_outcome_without_its_files_is_refused_and_repeated() {
    let fixture = crate::test_dir::test_dir();
    let dir = fixture.path();
    let changed = || Edit { chat: None, outcome: EditOutcome::Changed { changes: vec![] }, notes: String::new() };
    let mut record = Record::default();
    record.edits.insert(Label::Inv, changed());
    record.edits.insert(Label::Dom, Edit { chat: None, outcome: EditOutcome::KeepBase, notes: String::new() });
    assert!(backed(dir, &record, Job::Edit(Label::Inv)).unwrap_err().contains("harness is missing"));
    assert!(backed(dir, &record, Job::Edit(Label::Dom)).is_ok(), "keeping the base needs no files");
    save_candidate(dir, Label::Inv);
    backed(dir, &record, Job::Edit(Label::Inv)).unwrap();
    delivered(&mut record, Label::Inv);
    save_output(dir, Label::Inv, b"patch", "Done.");
    backed(dir, &record, Job::Attempt(Label::Inv)).unwrap();
    fs::remove_file(evidence(dir, "rollouts", Label::Inv)).unwrap();
    let jobs = [Job::Attempt(Label::Inv), Job::Attempt(Label::Dom), Job::Edit(Label::Inv)];
    let dropped = drop_unbacked(dir, &mut record, &jobs);
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].0, Job::Attempt(Label::Inv));
    assert!(dropped[0].1.contains("rollouts"), "{:?}", dropped[0]);
    assert!(!record.attempts.contains_key(&Label::Inv), "the run is repeated");
    assert!(record.edits.contains_key(&Label::Inv), "a backed outcome is kept");
}

#[test]
fn an_oversized_diff_is_staged_with_an_index_and_exact_parts_and_its_last_defect_is_found() {
    let fixture = crate::test_dir::test_dir();
    let dir = fixture.path();
    // About 300 KiB over 50 files, with the deciding defect in the last file's last hunk.
    let mut diff = String::new();
    for n in 0..50 {
        diff.push_str(&format!("diff --git a/src/f{n}.rs b/src/f{n}.rs\n--- a/src/f{n}.rs\n+++ b/src/f{n}.rs\n@@ -1,1 +1,100 @@\n"));
        for line in 0..100 {
            diff.push_str(&format!("+    let value_{line} = compute({n}, {line}); // ünïcode padding text\n"));
        }
    }
    diff.push_str("+    let total = values.iter().sum::<u32>() / count; // DEFECT: count can be 0\n");
    let bytes = diff.as_bytes();
    assert!((290 * 1024..320 * 1024).contains(&bytes.len()), "{}", bytes.len());
    let path = dir.join("deliverables").join("inv.diff");
    stage_evidence(&path, bytes).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes, "the exact full bytes stay");
    let index = fs::read_to_string(dir.join("deliverables").join("inv.index.md")).unwrap();
    assert!(index.len() < 16 * 1024, "the index is small: {}", index.len());
    let parts_dir = dir.join("deliverables").join("inv.parts");
    let mut names: Vec<_> = fs::read_dir(&parts_dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    let mut joined = Vec::new();
    for name in &names {
        let part = fs::read(parts_dir.join(name)).unwrap();
        assert!(part.len() <= evidence::DIFF_PART && String::from_utf8(part.clone()).is_ok(), "{name}");
        joined.extend_from_slice(&part);
    }
    assert_eq!(joined, bytes, "joined, the parts are the exact diff");
    // The index names the last file and the part that holds its lines, and that part has the defect.
    let total = diff.lines().count();
    let last = index.lines().find(|l| l.contains("a/src/f49.rs")).unwrap();
    assert!(last.contains(&format!("–{total} ")), "{last}");
    let part = last.split("(part ").nth(1).unwrap().split(')').next().unwrap();
    let text = fs::read_to_string(parts_dir.join(format!("{part}.diff"))).unwrap();
    assert!(text.ends_with("// DEFECT: count can be 0\n"));
    let range = index.lines().find(|l| l.contains(&format!("inv.parts/{part}.diff"))).unwrap();
    let first: usize = range.split("lines ").nth(1).unwrap().split('–').next().unwrap().parse().unwrap();
    let before: usize = names.iter().take_while(|n| !n.starts_with(part)).map(|n| fs::read_to_string(parts_dir.join(n)).unwrap().lines().count()).sum();
    assert_eq!(first, before + 1, "the line numbers in the index are the full diff's");
    // A diff that fits one read gets no index or parts, and a reply is never split.
    let small = dir.join("small").join("base.diff");
    stage_evidence(&small, b"diff --git a/x b/x\n").unwrap();
    assert!(!dir.join("small").join("base.index.md").exists() && !dir.join("small").join("base.parts").exists());
    stage_evidence(&dir.join("small").join("reply.md"), bytes).unwrap();
    assert!(!dir.join("small").join("reply.parts").exists());
}

#[test]
fn one_overlong_line_is_split_inside_the_part_limit() {
    assert_eq!(evidence::DIFF_PART, 64 * 1024, "the prompts name 64 KiB");
    let line = format!("diff --git a/min.js b/min.js\n+{}\n", "é".repeat(evidence::DIFF_PART));
    let (index, parts) = evidence::split_parts("final.diff", line.as_bytes()).unwrap();
    assert!(parts.len() >= 2 && parts.iter().all(|p| p.len() <= evidence::DIFF_PART));
    assert!(parts.iter().all(|p| std::str::from_utf8(p).is_ok()), "never split inside a character");
    assert_eq!(parts.concat(), line.as_bytes());
    assert!(index.contains("lines 1–2"), "{index}");
}

#[cfg(test)]
mod format_repair {
    use super::*;
    use std::cell::RefCell;

    /// Usage audit finding 3: a malformed answer leads to exactly one repair prompt, then success
    /// or the step's error; a well-formed one to none. The prompt carries the app's reason only.
    #[tokio::test]
    async fn a_malformed_answer_gets_exactly_one_repair_prompt() {
        let ids = ['A', 'B'];
        let asked = RefCell::new(Vec::<String>::new());
        let answer = |again: &'static str| {
            let asked = &asked;
            move |prompt: String| {
                asked.borrow_mut().push(prompt);
                async move { Ok(again.to_owned()) }
            }
        };
        let choice = |text: &str| reply::choice(text, &ids);
        let repair = |reason: &str| prompts::repair_choice(&ids, reason);

        let fixed = read_answer("Chat00000001", "I prefer B.", choice, repair, answer("<why>B</why>\n```choice\nB\n```")).await;
        assert_eq!(fixed.unwrap().id, 'B');
        assert_eq!(asked.borrow().len(), 1);
        assert!(asked.borrow()[0].contains("could not read your answer: The selector did not name exactly one candidate."), "{:?}", asked.borrow());
        assert!(!asked.borrow()[0].contains("I prefer B"), "Gemini's own text is never sent back");

        asked.borrow_mut().clear();
        let ok = read_answer("Chat00000001", "```choice\nA\n```", choice, repair, answer("unused")).await;
        assert_eq!(ok.unwrap().id, 'A');
        assert!(asked.borrow().is_empty(), "a readable answer needs no repair");

        let twice = read_answer("Chat00000001", "```choice\nC\n```", choice, repair, answer("Still C.")).await;
        let error = twice.err().unwrap();
        assert!(error.contains("exactly one candidate") && error.contains("Asked once more after: The selector named a candidate that was not offered."), "{error}");
        assert_eq!(asked.borrow().len(), 1, "never a third prompt and never a guess");

        asked.borrow_mut().clear();
        let reflection = read_answer("Chat00000001", "Here is my analysis.\nNO_ENTRY", reply::reflection, prompts::repair_reflection,
            answer("<edits>\nnone\n</edits>\nNO_ENTRY")).await.unwrap();
        assert_eq!(reflection.edits, "none");
        assert!(asked.borrow()[0].starts_with("The app could not read your answer: The reflection has no <edits> block. Keep"), "{:?}", asked.borrow());

        // The repair turn itself failing (a stop, a limit) is that error.
        let failed = read_answer("Chat00000001", "no block", reply::reflection, prompts::repair_reflection,
            |_| async { Err::<String, _>("The step was stopped.".to_owned()) }).await;
        assert_eq!(failed.err().unwrap(), "The step was stopped.");
    }

    /// Task 35 (c): a reflection still without its `<edits>` block after the one repair prompt
    /// fails only the reflection: the run finishes, `EXPERIENCE.md` gets nothing, and the error
    /// keeps the reply's start (the reflector's chat is deleted with the run).
    #[tokio::test]
    async fn a_reflection_without_edits_after_the_repair_finishes_the_run_without_a_lesson() {
        let error = read_answer("Chat00000001", "Here is my analysis.\nNO_ENTRY", reply::reflection,
            prompts::repair_reflection, |_| async { Ok::<_, String>("Still my analysis, no block.\nNO_ENTRY".to_owned()) })
            .await.err().unwrap();
        assert!(error.starts_with("The reflection has no <edits> block. Reply start:\nStill my analysis, no block."), "{error}");
        assert!(error.ends_with("(Asked once more after: The reflection has no <edits> block.)"), "{error}");

        let _root = test_root();
        let mut run = test_run();
        delivered_base(&mut run);
        failure(&mut run.record, "Chat00000001", Job::Reflect, error.clone()).unwrap();
        let reflection = run.record.reflection.clone().unwrap();
        assert_eq!((reflection.edits.as_str(), reflection.experience.is_none()), ("", true));
        assert_eq!(reflection.error.as_deref(), Some(error.as_str()));
        run.record.selection = Some(Selection { choice: Label::Base, why: String::new(), harness: Label::Base, chat: None });
        let dir = run_dir(&run.project, &run.id).unwrap();
        save_output(&dir, Label::Base, b"patch", "Done.");
        write(&candidate(&dir, Label::Base).join("AGENTS.md"), b"# Base").unwrap();
        let library = library_dir(&run.project).unwrap();
        write(&library.join("EXPERIENCE.md"), b"# Lessons\n").unwrap();

        finish(&mut run).unwrap();
        assert_eq!(fs::read(library.join("EXPERIENCE.md")).unwrap(), b"# Lessons\n", "no lesson is appended");
        let index = String::from_utf8(fs::read(library.join("INDEX.md")).unwrap()).unwrap();
        assert!(index.ends_with(&format!("run {}: chose `base`; 0 harness file(s) offered; lesson: reflection failed\n", run.id)), "{index}");
        assert_eq!(fs::read(dir.join("result").join("attempt.diff")).unwrap(), b"patch", "the owner still gets the result");
    }

    /// The library keeps what Harness²'s `library.add` keeps: the chosen harness in full, why it
    /// was chosen, what each edit did and the lesson; later editors open the newest entries, a
    /// lesson about Progravity's own prompt reaches every project's editors, and the composer
    /// gets each candidate as one diff.
    #[test]
    fn a_finished_run_leaves_a_full_library_entry_that_later_editors_read() {
        let _root = test_root();
        let mut run = test_run();
        delivered_base(&mut run);
        let dir = run_dir(&run.project, &run.id).unwrap();
        save_output(&dir, Label::Base, b"patch", "Done.");
        write(&candidate(&dir, Label::Base).join("AGENTS.md"), b"# Base\n").unwrap();
        write(&candidate(&dir, Label::Base).join(validate::PROMPT_FILE), crate::prompt::TEMPLATE.as_bytes()).unwrap();
        save_candidate(&dir, Label::Inv);
        write(&candidate(&dir, Label::Inv).join(validate::PROMPT_FILE), crate::prompt::TEMPLATE.as_bytes()).unwrap();
        let changes = validate::changes(&harness_files(&dir, Label::Base).unwrap(), &harness_files(&dir, Label::Inv).unwrap());
        run.record.edits.insert(Label::Inv, Edit { chat: None, outcome: EditOutcome::Changed { changes }, notes: "kept -> AGENTS.md".into() });
        run.record.attempts.insert(Label::Inv, Attempt { same_as: Some(Label::Base), ..Attempt::default() });
        run.record.selection = Some(Selection { choice: Label::Base, why: "A did all of it.".into(), harness: Label::Inv, chat: None });
        run.record.reflection = Some(Reflected {
            edits: "component: AGENTS.md\nverdict: confounded".into(),
            experience: Some(reply::Experience {
                cue: "a run that never ran the tests".into(),
                lesson: "add a test line to progravity/system-prompt.md".into(),
                evidence: format!("edit record 1 in {}", dir.display()),
                confidence: "low".into(),
            }),
            error: None,
        });
        finish(&mut run).unwrap();
        let entry = library_dir(&run.project).unwrap().join("harnesses").join(&run.id);
        finish(&mut run).unwrap();
        let index = fs::read_to_string(library_dir(&run.project).unwrap().join("INDEX.md")).unwrap();
        assert_eq!(index.matches(&run.id).count(), 1);
        let record = fs::read_to_string(entry.join("EXPERIENCE.md")).unwrap();
        for part in ["- task: task", "harness offered: `inv`", "changed `AGENTS.md`", "## Why this was chosen\n\nA did all of it.", "## What each edit did\n\ncomponent: AGENTS.md", "- lesson: add a test line"] {
            assert!(record.contains(part), "{part}: {record}");
        }
        assert_eq!(fs::read(entry.join("harness").join("AGENTS.md")).unwrap(), b"# Changed");
        let shared = fs::read_to_string(shared_library().unwrap().join("EXPERIENCE.md")).unwrap();
        assert!(!shared.contains(&dir.display().to_string()));
        assert!(!record.contains(&dir.display().to_string()));
        assert!(shared.contains("lesson: add a test line to progravity/system-prompt.md"), "{shared}");

        // The next run's editor sees the entry with its harness, the shared lesson and the tools.
        let mut next = test_run();
        next.id = "Run000000002".into();
        delivered_base(&mut next);
        let next_dir = run_dir(&next.project, &next.id).unwrap();
        write(&candidate(&next_dir, Label::Base).join("AGENTS.md"), b"# Base\n").unwrap();
        let session = crate::test_dir::test_dir();
        context(&next, &next_dir, session.path(), true).unwrap();
        let library = session.path().join("context").join("library");
        assert!(fs::read_to_string(library.join("harnesses").join(&run.id).join("EXPERIENCE.md")).unwrap().contains("Why this was chosen"));
        assert_eq!(fs::read(library.join("harnesses").join(&run.id).join("harness").join("AGENTS.md")).unwrap(), b"# Changed");
        assert!(fs::read_to_string(library.join("progravity").join("EXPERIENCE.md")).unwrap().contains("add a test line"));
        write(&entry.join("EXPERIENCE.md"), &vec![b'x'; validate::FILE_LIMIT + 1]).unwrap();
        assert!(library_entries(&run.project, &library).unwrap_err().contains("256 KiB"));
        let tools = fs::read_to_string(session.path().join("context").join("progravity").join("tools.md")).unwrap();
        assert!(tools.contains("## exec_command") && tools.contains("not tested"), "{tools}");

        // The composer's candidate folder holds the diff against the base.
        let composer = crate::test_dir::test_dir();
        candidates(&run, &dir, composer.path(), &[Label::Inv]).unwrap();
        let diff = fs::read_to_string(composer.path().join("context/candidates/inv/harness.diff")).unwrap();
        assert!(diff.contains("--- base/AGENTS.md") && diff.contains("+++ inv/AGENTS.md") && diff.contains("-# Base") && diff.contains("+# Changed"), "{diff}");
        assert!(!diff.contains("system-prompt"), "an unchanged file is not in the diff");
    }

    /// A rollout over one part is staged with an index and parts, like a large diff.
    #[test]
    fn a_long_rollout_is_staged_in_parts() {
        let dir = crate::test_dir::test_dir();
        let text = format!("# Run `base`\n\n## Gemini turn 1\n{}\n## Gemini turn 2\nEND\n", "line\n".repeat(30_000));
        stage_evidence(&dir.path().join("rollouts").join("base.md"), text.as_bytes()).unwrap();
        let index = fs::read_to_string(dir.path().join("rollouts/base.index.md")).unwrap();
        assert!(index.contains("base.parts/01.md") && index.contains("Gemini turn 2"), "{index}");
        let mut joined = Vec::new();
        for part in 1..=3 {
            if let Ok(bytes) = fs::read(dir.path().join(format!("rollouts/base.parts/{part:02}.md"))) { joined.extend(bytes); }
        }
        assert_eq!(joined, text.as_bytes());
        stage_evidence(&dir.path().join("replies").join("short.md"), b"short").unwrap();
        assert!(!dir.path().join("replies/short.index.md").exists());
    }
}

#[cfg(test)]
mod account_change {
    use super::*;

    /// Task 35 (a): the active Gemini account changes during a run. A turn about to start parks
    /// the run and sends nothing, and the run's next step pauses instead of going on.
    #[tokio::test]
    async fn an_account_change_pauses_the_run_and_never_sends_on_the_other_account() {
        let _scenario = crate::gemini::sim::SCENARIO.lock().await;
        let _root = test_root();
        let app = crate::gemini::sim::app();
        let sim = crate::gemini::sim::Sim::install(vec![]);
        crate::connect::status(&app, "connected");
        let mut run = test_run();
        assert_ne!(crate::accounts::active_id(&app), run.account, "the run started on another account");
        let changed = Stage::Paused { reason: "The active Gemini account changed.".into(), resume_at: None };

        run.stage = Stage::Base;
        save(&app, &run).unwrap();
        let error = turn(&app, &run, "Chat00000001", &Stage::Base, "prompt".into(), String::new()).await.unwrap_err();
        assert_eq!(error, "The active Gemini account changed.");
        let parked = get(&run.id).unwrap();
        assert_eq!(parked.stage, changed);
        assert!(parked.resume == Some(Stage::Base), "Resume picks the step up again");

        let propose = Stage::Propose { reason: String::new() };
        run.stage = propose.clone();
        save(&app, &run).unwrap();
        step(&app, run.clone()).await.unwrap();
        let paused = get(&run.id).unwrap();
        assert_eq!(paused.stage, changed);
        assert!(paused.resume == Some(propose));
        assert!(sim.sends().is_empty(), "nothing reaches Gemini on the other account");
    }
}
