//! Durable user questions and input that arrives while the engine is busy.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const TOOLS: [&str; 3] = ["ask_user", "exit_plan_mode", "step_for_you"];
const QUEUE_LIMIT: usize = 20;
const PLAN_LIMIT: usize = 32 * 1024;
const TEXT_LIMIT: usize = handoff::FORK_PREAMBLE_BYTES;
/// Files Gemini asked to see (view_media) that go with one message: Gemini's upload limit.
const MEDIA_LIMIT: usize = attach::MAX_FILES;
pub(crate) const MEDIA_ROOT_ONLY: &str = "attach is available only in the root chat. Call view_media with a question instead, or name the file in your result so the parent chat can attach it.";

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Input {
    #[serde(serialize_with = "saved_queue")]
    queue: Vec<Queued>,
    steering: Vec<Queued>,
    paused: Option<String>,
    #[serde(default, deserialize_with = "saved_request")]
    request: Option<Request>,
    #[serde(skip)]
    ready_answer: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Queued {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    confirmed_media: Option<String>,
    id: String,
    #[serde(default)]
    order: u64,
    text: String,
    #[serde(deserialize_with = "saved_kind")]
    kind: Kind,
    config: Config,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "saved_origin")]
    background: Option<BackgroundOrigin>,
    /// Media: the project files Gemini asked to see, relative to the project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<attach::QueuedFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    /// The app answered for the user, who was away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    away: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BackgroundOrigin {
    Bridge,
    Schedule(String),
    /// Background work has news and Gemini goes on by itself (chat/wake.rs). Never saved.
    Wake(Vec<wake::News>),
}

/// A wake lives in memory, like the news it brings: nothing goes on by itself after a restart, and no older
/// version finds an origin it cannot read.
fn saved_queue<S: serde::Serializer>(queue: &[Queued], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(queue.iter().filter(|q| q.wake().is_none()))
}

// What a newer version may have saved (`store::word_or`). A card this version cannot draw was not
// answered, and a message of an unknown kind waits as text in the paused queue. One of an unknown origin
// is no message the user wrote: no schedule has this id, so it is refused when its turn comes.
fn saved_request<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Request>, D::Error> { store::word_or(d, None) }
fn saved_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Kind, D::Error> { store::word_or(d, Kind::Message) }
fn saved_origin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<BackgroundOrigin>, D::Error> {
    store::word_or(d, Some(BackgroundOrigin::Schedule(String::new())))
}

static NEXT_ITEM: AtomicU64 = AtomicU64::new(1);

impl Queued {
    fn new(text: String, kind: Kind, config: Config) -> Self {
        Self {
            id: store::new_id(), order: NEXT_ITEM.fetch_add(1, Ordering::Relaxed), text,
            kind, config, confirmed_media: None, background: None, files: vec![], attachments: vec![], mentions: vec![], account: None, away: false,
        }
    }

    /// The user wrote it, or answered with it.
    fn is_users(&self) -> bool { self.background.is_none() && self.kind != Kind::Media && !self.away }

    fn wake(&self) -> Option<&[wake::News]> {
        match &self.background { Some(BackgroundOrigin::Wake(news)) => Some(news), _ => None }
    }

    fn check_bridge_permission(&self, (enabled, full_access): (bool, bool)) -> Result<(), String> {
        if matches!(self.background, Some(BackgroundOrigin::Bridge))
            && (!enabled || (self.config.permission == Some(Permission::FullAccess) && !full_access))
        {
            return Err("A message from the local bridge was not sent because the bridge was turned off or no longer allows its mode. Remove it from the queue, or check Settings.".into());
        }
        Ok(())
    }

}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Message,
    Steer,
    Answer,
    /// Files Gemini asked to see; they go with the next message (view_media).
    Media,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Config {
    pub(super) mode: Option<String>,
    pub(super) level: Option<String>,
    #[serde(default, deserialize_with = "queued_permission")]
    pub(crate) permission: Option<Permission>,
}

/// Why a queue waits after a start.
pub(crate) const RESTARTED: &str = "The app restarted. Press Continue to send what waits.";

impl Config {
    /// In this mode at most, with the chat's own model.
    pub(super) fn strict(permission: Permission) -> Self { Self { permission: Some(permission), ..Default::default() } }

    /// For work the app starts later by itself: as the chat is set now, and never in Full access, because what
    /// starts it brings text of other people.
    pub(crate) fn of(mode: Option<String>, level: Option<String>, permission: Option<Permission>) -> Self {
        let most = Permission::Auto;
        Self { mode, level, permission: Some(permission.map_or(Permission::Ask, |p| if p.rank() > most.rank() { most } else { p })) }
    }
}

fn queued_permission<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Permission>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

impl From<&Run> for Config {
    fn from(run: &Run) -> Self {
        let choice = run.choice.as_ref();
        let field = |name: &str| choice.and_then(|c| c[name].as_str()).map(str::to_owned);
        let (mode, level) = run.seen.as_ref().filter(|(mode, _)| !mode.is_empty()).map_or_else(
            || (field("mode"), field("level")),
            |(mode, level)| (Some(mode.clone()), (!level.is_empty()).then(|| level.clone())),
        );
        Self { mode, level, permission: Some(run.permission) }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Request {
    id: String,
    reply: String,
    config: Config,
    #[serde(default)]
    staged: Option<Decision>,
    /// When the recommended choice counts without an answer. Never saved: after a restart the question waits.
    #[serde(skip)]
    away_at: Option<u64>,
    #[serde(flatten)]
    prompt: Prompt,
}

/// How long a question waits for the user before the recommended choice counts, if the user allows that in Settings.
const AWAY_MS: u64 = if cfg!(test) { 300 } else { 10 * 60_000 };
const RECOMMENDED: &str = "(recommended)";

/// The recommended choice of each question. None when one of them has none, so only the user can answer.
fn recommended(questions: &[Question]) -> Option<Vec<Answer>> {
    questions.iter().map(|q| {
        let i = q.options.iter().position(|o| o.label.trim_end().to_ascii_lowercase().ends_with(RECOMMENDED))?;
        Some(Answer { options: vec![i], other: None })
    }).collect()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Prompt {
    Question { questions: Vec<Question> },
    Plan { plan: String },
    Step { step: ManualStep, folder: Option<String> },
    /// Subagents that start when the user says so (agents/proposal.rs). It never holds a call of Gemini's.
    Agents { agents: Vec<agents::proposal::Planned> },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManualStep {
    command: String,
    workdir: String,
    expected_files: Vec<String>,
}

impl ManualStep {
    fn folder(&self, root: &std::path::Path) -> Result<String, String> {
        use std::path::{Component, Path};
        tools::check_workspace_root(root)?;
        let folder = tools::resolve_at(root, Path::new(&self.workdir), false)?;
        if !folder.is_dir() { return Err("The step's workdir is not a folder.".into()); }
        let ignores = crate::agent_files::ProjectIgnores::new(root);
        ignores.check(&folder, true)?;
        for name in &self.expected_files {
            let rel = Path::new(name);
            if !rel.components().any(|c| matches!(c, Component::Normal(_)))
                || rel.components().any(|c| !matches!(c, Component::CurDir | Component::Normal(_))) {
                return Err("Use file paths relative to the step's workdir.".into());
            }
            let file = tools::resolve_at(root, &Path::new(&self.workdir).join(rel), true)?;
            if file.is_dir() { return Err("The step's expected files must be files.".into()); }
            ignores.check(&file, false)?;
            if file.exists() { tools::open_verified(&file, std::fs::File::options().read(true)).map_err(|e| e.to_string())?; }
        }
        Ok(crate::browse::display_path(&folder))
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Question {
    header: String,
    question: String,
    options: Vec<Choice>,
    #[serde(default)]
    multi_select: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    label: String,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    #[serde(default)]
    options: Vec<usize>,
    other: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Decision {
    result: Value,
    permission: Option<Permission>,
}

pub(super) struct Gate {
    card: Value,
    key: String,
    tool: String,
    request: String,
    prompt: Prompt,
    answer: Option<Decision>,
    dismiss: bool,
    issued: Option<Instant>,
}

impl Input {
    /// Whether two inputs serialize to the same persisted queue/request state (ignoring in-memory wakes and ready answers).
    pub(crate) fn lists_as(&self, other: &Self) -> bool {
        self.paused == other.paused
            && self.request == other.request
            && self.steering == other.steering
            && self.queue.iter().filter(|q| q.wake().is_none()).eq(other.queue.iter().filter(|q| q.wake().is_none()))
    }

    /// A question, plan or step the user has not decided yet.
    pub fn waits(&self) -> bool {
        self.request.as_ref().is_some_and(|r| r.staged.is_none())
    }

    /// The user's answer to a question waits for its turn.
    pub(crate) fn answered(&self) -> bool { self.queue.iter().any(|q| q.kind == Kind::Answer) }

    /// A list of subagents waits for the user's Start.
    pub(crate) fn proposes_agents(&self) -> bool { self.request.as_ref().is_some_and(|r| matches!(r.prompt, Prompt::Agents { .. })) }

    pub(super) fn is_user_message(&self, queued: Option<&str>) -> bool {
        queued.is_none_or(|id| self.queue.iter().any(|item| item.id == id && matches!(item.kind, Kind::Message | Kind::Steer)))
    }

    /// Only a message the user wrote may take output waiting in the composer.
    pub(crate) fn takes_shell_output(&self, queued: Option<&str>) -> bool {
        queued.is_none_or(|id| self.queue.iter().any(|item| item.id == id && item.background.is_none()
            && matches!(item.kind, Kind::Message | Kind::Steer)))
    }

    pub fn has_pending(&self) -> bool {
        self.request.is_some() || !self.queue.is_empty() || !self.steering.is_empty()
    }

    pub fn check_move(&self) -> Result<(), String> {
        if self.has_queue() || self.request.as_ref().is_some_and(|r| r.staged.is_some()) {
            return Err("Resolve the queued messages and files before moving this chat.".into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn can_dispatch(&self) -> bool {
        self.queue.first().is_some_and(|q| self.paused.is_none() || self.ready_answer.as_ref() == Some(&q.id))
    }

    pub fn claim(&mut self, id: &str) -> Result<(), String> {
        let index = self.queue.iter().position(|q| q.id == id)
            .filter(|_| self.paused.is_none() || self.ready_answer.as_deref() == Some(id))
            .ok_or("That queued message changed.")?;
        self.queue.remove(index);
        if self.ready_answer.as_deref() == Some(id) {
            self.ready_answer = None;
        }
        self.clear_empty_pause();
        Ok(())
    }

    pub fn has_queue(&self) -> bool { !self.queue.is_empty() || !self.steering.is_empty() }

    /// Messages of the user wait here. One of another app waits only while that app is there.
    pub(super) fn waits_here(&self) -> bool {
        !self.steering.is_empty() || self.queue.iter().any(|q| !matches!(q.background, Some(BackgroundOrigin::Bridge | BackgroundOrigin::Wake(_))))
    }

    /// The wake waiting in the queue: what it says and how it goes.
    pub(super) fn waiting_wake(&self) -> Option<(&[wake::News], &Config)> {
        self.queue.iter().find_map(|q| Some((q.wake()?, &q.config)))
    }

    /// Something of the user's waits here, or a schedule's run, a bridge turn or a goal's step: the next message
    /// that goes out takes the news along.
    pub(crate) fn has_other_work(&self) -> bool { self.queue.iter().any(|q| q.wake().is_none()) || !self.steering.is_empty() }

    /// Put `wake` in the queue, in the place of the one that waits there; None takes it out.
    pub(super) fn set_wake(&mut self, wake: Option<(Vec<wake::News>, Config, String, bool)>) {
        let at = self.queue.iter().position(|q| q.wake().is_some());
        let Some((news, config, account, seen)) = wake else {
            if let Some(i) = at { self.queue.remove(i); }
            return self.clear_empty_pause();
        };
        let mut item = Queued::new(wake::message(&news, seen), Kind::Message, config);
        item.attachments = news.iter().flat_map(|n| n.files.clone()).collect();
        item.background = Some(BackgroundOrigin::Wake(news));
        item.account = Some(account);
        match at {
            Some(i) => { item.id = self.queue[i].id.clone(); item.order = self.queue[i].order; self.queue[i] = item; }
            None => self.queue.push(item),
        }
    }

    /// What the queued message `id` says if it is a wake.
    pub(super) fn wake_of(&self, id: Option<&str>) -> Option<&[wake::News]> {
        self.queue.iter().find(|q| Some(q.id.as_str()) == id)?.wake()
    }

    /// For the window: with the wake that waits, which a saved chat leaves out.
    pub(crate) fn shown(&self) -> Value {
        let mut input = json!(self);
        input["queue"] = json!(self.queue);
        if let Some(at) = self.request.as_ref().and_then(|r| r.away_at) { input["request"]["away_at"] = json!(at); }
        expose_step(&mut input);
        input
    }
    pub(crate) fn places(&self) -> Vec<(&str, u64)> { self.queue.iter().chain(&self.steering).map(|q| (q.id.as_str(), q.order)).collect() }
    pub(crate) fn has_queue_item(&self, id: &str) -> bool { self.queue.iter().any(|item| item.id == id) }
    /// The queued messages' IDs (a schedule's run or a local bridge turn waits on one).
    pub(crate) fn queued_ids(&self) -> impl Iterator<Item = &str> { self.queue.iter().map(|item| item.id.as_str()) }

    pub fn queued_files(&self) -> impl Iterator<Item = &attach::QueuedFile> {
        self.queue.iter().chain(&self.steering).flat_map(|q| &q.attachments)
    }

    pub fn paused(&self) -> Option<&str> { self.paused.as_deref() }

    /// The chat goes to the bin. What waited in its queue went with it (`store::bin_chat` returns it);
    /// a question or plan the user has not answered stays for when the chat comes back.
    pub(crate) fn clear_queue(&mut self) {
        *self = Self { request: self.request.take().filter(|r| r.staged.is_none()), ..Default::default() };
    }

    /// The chat works in another folder now: a step the user was to run names the old one.
    pub(crate) fn folder_gone(&mut self) {
        self.request.take_if(|r| matches!(r.prompt, Prompt::Step { .. }));
    }
    /// Tests only: the queued messages' text, in order, then the steering not yet delivered.
    #[cfg(test)]
    pub(crate) fn queued_texts(&self) -> (Vec<String>, Vec<String>) {
        let texts = |items: &[Queued]| items.iter().map(|q| q.text.clone()).collect();
        (texts(&self.queue), texts(&self.steering))
    }
    /// Tests only: queue a plain message and return its ID.
    #[cfg(test)]
    pub(crate) fn queue_for_test(&mut self, text: &str) -> String {
        let item = Queued::new(text.into(), Kind::Message, Config { mode: Some("Model".into()), level: None, permission: Some(Permission::Ask) });
        let id = item.id.clone();
        self.queue.push(item);
        id
    }

    pub fn resume(&mut self) { self.paused = None; }

    pub fn restore_order(chats: &mut [store::Chat]) {
        let items = |c: &store::Chat| c.input.queue.iter().chain(&c.input.steering).map(|q| q.order).max();
        // Legacy items had no cross-chat order. Keep each chat's saved order and use oldest chat first.
        let newest = chats.iter().filter_map(items).max().unwrap_or(0);
        NEXT_ITEM.fetch_max(newest.saturating_add(1), Ordering::Relaxed);
        let mut legacy: Vec<_> = chats.iter_mut().collect();
        legacy.sort_by(|a, b| (a.updated, &a.id).cmp(&(b.updated, &b.id)));
        for chat in legacy {
            for item in chat.input.queue.iter_mut().chain(&mut chat.input.steering) {
                if item.order == 0 { item.order = NEXT_ITEM.fetch_add(1, Ordering::Relaxed); }
            }
        }
    }

    /// Go on counting after what waits in the saved chats.
    pub(crate) fn go_on_after(chats: &[store::Row]) {
        let newest = chats.iter().flat_map(|c| c.input.queue.iter().chain(&c.input.steering)).map(|q| q.order).max().unwrap_or(0);
        NEXT_ITEM.fetch_max(newest.saturating_add(1), Ordering::Relaxed);
    }

    /// The id and text of all that waits to be sent.
    pub(crate) fn said(&self) -> impl Iterator<Item = (&str, &str)> { self.queue.iter().chain(&self.steering).map(|q| (q.id.as_str(), q.text.as_str())) }

    /// The user chose a mode for the chat: nothing they left waiting in it goes in a looser one, and no wake
    /// does. A schedule's or the local bridge's message keeps its own.
    pub(super) fn hold_to(&mut self, mode: Permission) {
        let waiting = self.queue.iter_mut().chain(&mut self.steering)
            .filter(|q| q.background.is_none() || q.wake().is_some()).map(|q| &mut q.config);
        for config in waiting.chain(self.request.iter_mut().map(|r| &mut r.config)) {
            config.permission = config.permission.map(|p| if p.rank() > mode.rank() { mode } else { p });
        }
    }

    fn clear_empty_pause(&mut self) {
        if self.queue.is_empty() && self.steering.is_empty() {
            self.paused = None;
        }
    }

    pub fn interrupt(&mut self) {
        if self.has_pending() {
            self.finish(Some(RESTARTED));
        }
    }

    pub(crate) fn finish(&mut self, pause: Option<&str>) {
        if let Some(mut request) = self.request.take() {
            if let Some(decision) = request.staged.take() {
                self.queue_answer(request, decision, false);
            } else {
                self.request = Some(request);
            }
        }
        if !self.steering.is_empty() {
            self.queue.append(&mut self.steering);
            self.queue.sort_by_key(|q| q.order);
        }
        if let Some(reason) = pause.filter(|_| !self.queue.is_empty()) {
            self.paused = Some(reason.into());
            self.ready_answer = None;
        }
    }

    fn queue_answer(&mut self, request: Request, decision: Decision, send_while_paused: bool) {
        let i = if send_while_paused { 0 } else { self.queue.len() };
        let permission = decision.permission.or(request.config.permission);
        let config = Config { permission, ..request.config };
        let context = match request.prompt {
            Prompt::Plan { plan } => format!("Plan submitted for approval:\n{plan}\n\n"),
            Prompt::Question { .. } | Prompt::Agents { .. } => String::new(),
            Prompt::Step { step, folder } => format!("Manual step request:\n{}\n\n", json!({ "step": step, "folder": folder })),
        };
        let text = format!("{context}{ANSWERS}\n{}", decision.result);
        if send_while_paused { self.ready_answer = Some(request.id.clone()); }
        let mut item = Queued::new(text, Kind::Answer, config);
        item.away = decision.result["away"] == true;
        item.id = request.id;
        self.queue.insert(i, item);
    }
}

fn bounded(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max
}

/// The call sends the steps as a string array. Gemini's card shows that array as compact JSON
/// rendered as Markdown, so code spans and escapes are gone and the JSON may not parse: there the
/// steps are read between the `","` separators. A JSON string argument made Gemini's model run
/// the value on into its next call (live), so the plan is never one string.
fn plan_steps(value: &Value) -> Option<Vec<String>> {
    let steps: Vec<String> = match value {
        Value::Array(items) => items.iter().map(|v| v.as_str().map(|s| s.trim().to_owned())).collect::<Option<_>>()?,
        // The card shows the array as JSON text: decode it, so an escaped quote reads as a quote
        // (2026-12-14: a plan showed \"Start Here\"). Text that is not valid JSON is split by hand.
        Value::String(text) if serde_json::from_str::<Vec<String>>(text.trim()).is_ok() =>
            serde_json::from_str::<Vec<String>>(text.trim()).ok()?.into_iter().map(|s| s.trim().to_owned()).collect(),
        Value::String(text) => {
            let inner = text.trim().strip_prefix('[')?.strip_suffix(']')?.trim();
            inner.strip_prefix('"')?.strip_suffix('"')?.split("\",").enumerate()
                .map(|(i, s)| if i == 0 { Some(s) } else { s.trim_start().strip_prefix('"') })
                .map(|s| s.map(|s| s.trim().to_owned()))
                .collect::<Option<_>>()?
        }
        _ => return None,
    };
    ((1..=50).contains(&steps.len()) && steps.iter().all(|s| !s.is_empty())).then_some(steps)
}

#[test]
fn a_plan_card_decodes_escaped_quotes_and_still_splits_text_that_is_not_json() {
    let text = |s: &str| plan_steps(&json!(s)).unwrap();
    assert_eq!(text(r#"["Write a README with \"Start Here\" links", "Verify"]"#), ["Write a README with \"Start Here\" links", "Verify"]);
    assert_eq!(text(r#"["a, b", "c"]"#), ["a, b", "c"]);
    // Not valid JSON (a stray backslash): split by hand as before.
    assert_eq!(text(r#"["C:\Users path", "next"]"#), [r"C:\Users path", "next"]);
}

impl Prompt {
    /// Is this call's prompt the one its card showed? A plan's card lost its Markdown, so a plan
    /// matches on letters and digits (the key already ties the call to the card). Questions match
    /// exactly: their JSON sits in a code span that keeps it literal.
    fn shown_on(&self, card: &Self) -> bool {
        let words = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        match (self, card) {
            (Self::Plan { plan }, Self::Plan { plan: shown }) => words(plan) == words(shown),
            (Self::Step { step, .. }, Self::Step { step: shown, .. }) => step == shown,
            _ => self == card,
        }
    }

    fn parse(tool: &str, args: Value) -> Result<Self, String> {
        if tool == TOOLS[1] {
            let steps = args.as_object().filter(|o| o.len() == 1).and_then(|o| o.get("plan")).and_then(plan_steps)
                .ok_or("Provide plan as an array of 1 to 50 non-empty step strings.")?;
            let plan = steps.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n");
            if !bounded(&plan, PLAN_LIMIT) {
                return Err("Provide a plan of up to 32 KiB.".into());
            }
            return Ok(Self::Plan { plan });
        }
        let (field, kind) = if tool == TOOLS[2] { ("step", "step") } else { ("questions", "question") };
        let raw = args
            .as_object()
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get(field))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Expected a single {field} text argument."))?;
        let raw = raw.trim();
        if raw.len() > 128 * 1024 || raw.contains(['\r', '\n']) {
            return Err("Use compact JSON on one line for this card.".into());
        }
        // Markdown inline code preserves the JSON. The card's textContent omits the fence.
        let payload = if raw.starts_with('`') {
            let ticks = raw.bytes().take_while(|&b| b == b'`').count();
            raw.get(ticks..raw.len().saturating_sub(ticks))
                .filter(|_| raw[raw.len() - ticks..].bytes().all(|b| b == b'`'))
                .ok_or("The card's inline code fence is incomplete.")?
                .trim()
        } else {
            raw
        };
        let data: Value =
            serde_json::from_str(payload).map_err(|_| format!("Could not read {field} as compact JSON."))?;
        let mut value = json!({ "kind": kind });
        value[field] = data;
        let prompt: Self = serde_json::from_value(value).map_err(|_| format!("Invalid {tool} payload."))?;
        match &prompt {
            Self::Question { questions } => {
                if !(1..=4).contains(&questions.len()) {
                    return Err("Provide one to four questions.".into());
                }
                for q in questions {
                    if q.header.trim().is_empty() || q.header.chars().count() > 16 || !bounded(&q.question, 2048) {
                        return Err("Each question needs a header of at most 16 characters and a question of at most 2048 bytes.".into());
                    }
                    if !(2..=4).contains(&q.options.len()) {
                        return Err("Provide two to four options per question. The app adds Other.".into());
                    }
                    for (i, option) in q.options.iter().enumerate() {
                        let label = option.label.trim();
                        if !bounded(label, 120)
                            || label.eq_ignore_ascii_case("other")
                            || q.options[..i].iter().any(|o| o.label.trim().eq_ignore_ascii_case(label))
                            || option.description.as_ref().is_some_and(|d| d.len() > 500)
                        {
                            return Err("Use unique option labels (up to 120 bytes) and descriptions of up to 500 bytes. Other is reserved.".into());
                        }
                    }
                }
            }
            Self::Plan { .. } | Self::Agents { .. } => {}
            Self::Step { step, .. } => {
                if !bounded(&step.command, 8192) || step.command.chars().any(char::is_control) {
                    return Err("Provide one exact command on one line, up to 8192 bytes.".into());
                }
                if step.workdir.len() > 1024 || step.workdir.chars().any(char::is_control)
                    || step.expected_files.len() > 20 || step.expected_files.iter().any(|file| {
                        !bounded(file, 1024) || file.chars().any(char::is_control)
                    }) {
                    return Err("Provide a workdir and up to 20 expected file paths, each up to 1024 bytes.".into());
                }
            }
        }
        Ok(prompt)
    }
}

/// Keep the question/plan field readable by clients that predate manual steps.
fn expose_step(input: &mut Value) {
    let step = (input["request"]["kind"] == "step").then(|| input["request"].take());
    input["step_request"] = json!(step);
    for key in ["queue", "steering"] {
        if let Some(items) = input[key].as_array_mut() {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                item.remove("order");
                item.remove("account");
                if let Some(files) = item.remove("attachments") {
                    item.insert("attachment_names".into(), json!(files.as_array().into_iter().flatten()
                        .map(|f| std::path::Path::new(f["path"].as_str().unwrap_or_default())
                            .file_name().and_then(|n| n.to_str()).unwrap_or("Attachment")).collect::<Vec<_>>()));
                }
            }
        }
    }
}

/// Tests only: Gemini's question as an open card leaves it.
#[cfg(test)]
pub(super) fn ask_for_test(input: &mut Input, request: Value) { input.request = Some(serde_json::from_value(request).unwrap()); }

pub(super) fn emit_input(app: &AppHandle, chat: &str, input: &Input) {
    let _ = app.emit("chat-input", json!({ "chat": chat, "input": input.shown() }));
}

fn update<T>(chat: &str, f: impl FnOnce(&mut store::Chat) -> Result<T, String>) -> Result<T, String> {
    let (result, input, waiting_changed) = store::update_chat_atomic(chat, |c| {
        let waited = c.input.waits();
        let result = f(c)?;
        Ok((result, c.input.clone(), waited != c.input.waits()))
    })?;
    if let Some(app) = app() {
        emit_input(&app, chat, &input);
        if waiting_changed { attention_changed(&app); }
        wake_queue(); // an answer or a dismissal can let a wake go, or carry its news
    }
    Ok(result)
}

pub(super) fn prepare_card(r: &mut Run, tool: &str, card: &Value) -> Result<Option<bool>, String> {
    if r.worker.is_some() {
        return Err(format!("{tool} is available only in the root chat."));
    }
    if tool == TOOLS[1] && r.permission != Permission::Plan {
        return Err("exit_plan_mode is available only in Plan mode.".into());
    }
    if let Some(gate) = r.gate.as_mut().filter(|g| g.card == *card) {
        if gate.issued.is_some_and(|at| at.elapsed() >= GRANT_LIFE) {
            r.gate = None;
            return Err("Gemini did not claim the answered card. Its answer will follow this turn.".into());
        }
        if gate.dismiss {
            return Ok(Some(false));
        }
        if gate.answer.is_some() && gate.issued.is_none() {
            // The request can arrive before the consent continuation finishes.
            r.question_keys.insert(gate.key.clone());
            gate.issued = Some(Instant::now());
            return Ok(Some(true));
        }
        return Ok(None);
    }
    if r.gate.as_ref().and_then(|g| g.issued).is_some_and(|t| t.elapsed() < GRANT_LIFE) {
        return Ok(None); // Leave the next card untouched until the previous call claims its grant.
    }
    if card["instance"].as_str().is_none_or(str::is_empty) {
        return Err("Gemini's confirmation card has no element identity.".into());
    }
    r.gate = None;
    let mut args = card_args(card).ok_or("Could not read Gemini's confirmation card.")?;
    let key = take_key(&mut args)?;
    if !key.strip_prefix(&r.msg).and_then(|s| s.strip_prefix('-')).is_some_and(|s|
        !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_digit())) || r.question_keys.contains(&key) {
        return Err("Use this reply's key prefix and a fresh number for each card.".into());
    }
    let mut prompt = Prompt::parse(tool, args)?;
    if let Prompt::Step { step, folder } = &mut prompt {
        *folder = Some(step.folder(&r.project)?);
    }
    let id = store::new_id();
    let request = Request {
        id: id.clone(),
        reply: r.msg.clone(),
        config: Config::from(&*r),
        staged: None,
        away_at: match &prompt {
            Prompt::Question { questions } if crate::api::settings().away_answers && recommended(questions).is_some() => Some(store::now() + AWAY_MS),
            _ => None,
        },
        prompt: prompt.clone(),
    };
    update(&r.chat, |c| {
        if c.input.queue.len() + c.input.steering.len() > QUEUE_LIMIT {
            return Err("Remove a queued message before opening another request.".into());
        }
        // An unanswered request of an earlier reply gives way: Gemini asks something newer now.
        if c.input.request.as_ref().is_some_and(|p| p.staged.is_some()) {
            return Err("The earlier card closed after you answered. Its answer will follow this turn.".into());
        }
        c.input.request = Some(request);
        Ok(())
    })?;
    r.has_input = true;
    r.card_error = None;
    r.gate = Some(Gate {
        card: card.clone(),
        key,
        tool: tool.into(),
        request: id,
        prompt,
        answer: None,
        dismiss: false,
        issued: None,
    });
    if let Some(app) = app() {
        use crate::notifications::{self, Event};
        let event = match tool {
            "exit_plan_mode" => Event::Plan,
            "step_for_you" => Event::Step,
            _ => Event::Question,
        };
        notifications::show(&app, &r.chat, event);
    }
    Ok(None)
}

/// Show the user the subagents that the reply of `turn` proposes. Returns the request's id.
pub(crate) fn offer_agents(turn: u64, agents: Vec<agents::proposal::Planned>) -> Result<String, String> {
    let mut runs = RUN.lock().unwrap();
    let r = runs.iter_mut().flatten().find(|r| r.turn == turn && !r.stop).ok_or(STOPPED)?;
    if r.gate.is_some() { return Err("Another question of this reply waits for the user. Propose the subagents after it.".into()); }
    let id = store::new_id();
    let request = Request { id: id.clone(), reply: r.msg.clone(), config: Config::from(&*r), staged: None, away_at: None, prompt: Prompt::Agents { agents } };
    update(&r.chat, |c| {
        if c.input.request.as_ref().is_some_and(|p| p.staged.is_some()) { return Err("The user's last answer is still on its way. Propose the subagents after it.".into()); }
        // A list or question from before gives way, as for a new card.
        c.input.request = Some(request);
        Ok(())
    })?;
    r.has_input = true;
    if let Some(app) = app() { crate::notifications::show(&app, &r.chat, crate::notifications::Event::Plan); }
    Ok(id)
}

/// The user decided about the list `id`: `act` starts what they kept, in the mode the chat has now. When it fails the
/// list stays open. Returns the reply that proposed it, and how that reply was asked for.
pub(crate) fn settle_agents(chat: &str, id: &str, act: impl FnOnce(&[agents::proposal::Planned], &Config, Permission) -> Result<(), String>) -> Result<(String, Config), String> {
    let _runs = RUN.lock().unwrap(); // two clicks are one
    let request = open_request(chat, id)?;
    let Prompt::Agents { agents } = &request.prompt else { return Err("That request is not a list of subagents.".into()) };
    let mode = store::chat(chat).and_then(|c| c.permission).or(request.config.permission).unwrap_or(Permission::Ask);
    let asked = Config { permission: Some(mode), ..request.config.clone() };
    update(chat, |c| { c.input.request = None; Ok(()) })?;
    if let Err(e) = act(agents, &asked, mode) {
        let request = request.clone();
        update(chat, |c| { c.input.request.get_or_insert(request); Ok(()) })?;
        return Err(e);
    }
    Ok((request.reply, asked))
}

fn take_key(args: &mut Value) -> Result<String, String> {
    args.as_object_mut().and_then(|o| o.remove("key"))
        .and_then(|v| v.as_str().map(str::to_owned)).ok_or_else(|| "The request key is missing.".into())
}

pub async fn call(admit: Admit, tool: &str, args: Value) -> Result<Value, String> {
    if admit.dest.worker.is_some() {
        return Err(format!("{tool} is available only in the root chat. Ask the parent chat to handle it."));
    }
    let arrived = admit.deadline - ANSWER_WINDOW;
    let page = {
        let mut runs = RUN.lock().unwrap();
        let page = Page::all().find(|p| runs[p.i()].as_ref().is_some_and(|r| {
            r.turn == admit.dest.turn && !r.stop && r.gate.as_ref().is_some_and(|g|
                g.tool == tool && args["key"] == g.key && g.issued.is_some_and(|at| arrived >= at))
        }));
        match page {
            Some(page) => page,
            // A card the app could not open was allowed without a grant: report why.
            None => return Err(runs.iter_mut().flatten().find(|r| r.turn == admit.dest.turn)
                .and_then(|r| r.card_error.take())
                .unwrap_or_else(|| "There is no matching user decision for this confirmation card.".into())),
        }
    };
    // The request can arrive before DevTools reports a failed or replaced click.
    let _clicks = tokio::time::timeout_at(admit.deadline.into(), async {
        if tool != TOOLS[1] {
            vec![CARD_CLICK[page.i()].lock().await]
        } else {
            lock_card_clicks().await
        }
    }).await
        .map_err(|_| "The confirmation click could not be verified before the call expired.")?;
    if Instant::now() >= admit.deadline { return Err("The tool call expired.".into()); }
    consume(&mut RUN.lock().unwrap(), admit.dest.turn, tool, args, arrived)
}

fn consume(runs: &mut [Option<Run>; PAGES], turn: u64, tool: &str, mut args: Value, arrived: Instant) -> Result<Value, String> {
    let r = runs.iter_mut().flatten().find(|r| r.turn == turn && !r.stop).ok_or(STOPPED)?;
    if tool == TOOLS[1] && r.permission != Permission::Plan {
        return Err("exit_plan_mode is available only in Plan mode.".into());
    }
    let key = take_key(&mut args)?;
    let gate = r
        .gate
        .take_if(|g| g.key == key && g.tool == tool && g.issued.is_some_and(|at| arrived >= at))
        .filter(|g| g.issued.is_some_and(|t| t.elapsed() < GRANT_LIFE))
        .ok_or("There is no matching user decision for this confirmation card.")?;
    let answer = gate.answer.ok_or("The card has no user decision.")?;
    let refusal = if !Prompt::parse(tool, args).is_ok_and(|p| p.shown_on(&gate.prompt)) {
        Some("The tool arguments differ from the confirmation card. The user decision was not used.")
    } else {
        None
    };
    if let Some(reason) = refusal {
        // A refused approval must not switch modes later through the automatic follow-up.
        update(&r.chat, |c| {
            if let Some(p) = c.input.request.as_mut().filter(|p| p.id == gate.request) {
                p.staged = None;
            }
            Ok(())
        })?;
        return Err(reason.into());
    }
    let chat = r.chat.clone();
    update(&chat, |c| {
        if c.input.request.as_ref().is_none_or(|p| p.id != gate.request) {
            return Err("That request is no longer open.".into());
        }
        c.input.request = None;
        c.reply(&r.msg)?.user_responses.push(answer.result.clone());
        Ok(())
    })?;
    if let Some(permission) = answer.permission {
        set_permission_locked(runs, turn, permission)?;
        if let Some(app) = app() {
            let _ = app.emit("chat-permission", json!({ "chat": chat, "turn": turn, "permission": permission }));
        }
    }
    Ok(answer.result)
}

fn question_result(questions: &[Question], answers: Vec<Answer>) -> Result<Value, String> {
    if questions.len() != answers.len() {
        return Err("Answer every question in order.".into());
    }
    let mut results = vec![];
    for (q, a) in questions.iter().zip(answers) {
        let count = a.options.len() + usize::from(a.other.is_some());
        if count == 0
            || (!q.multi_select && count > 1)
            || a.other.as_ref().is_some_and(|s| !bounded(s, 2048))
            || a.options.iter().enumerate().any(|(i, n)| *n >= q.options.len() || a.options[..i].contains(n))
        {
            return Err("Choose valid options or enter an Other answer of up to 2048 bytes.".into());
        }
        let selected: Vec<_> = a.options.into_iter().map(|i| &q.options[i].label).collect();
        results.push(json!({ "question": q.question, "selected": selected, "other": a.other }));
    }
    Ok(json!({ "status": "answered", "answers": results }))
}

#[tauri::command(async)]
pub fn chat_answer(
    webview: tauri::Webview,
    chat: String,
    request_id: String,
    answers: Vec<Answer>,
) -> Result<Value, String> {
    attach::main_only(&webview)?;
    answer_question(&chat, &request_id, answers).map(|delivery| json!({ "delivery": delivery }))
}

/// Also for a program on the local bridge, which passes on what the user chose there.
pub(crate) fn answer_question(chat: &str, request_id: &str, answers: Vec<Answer>) -> Result<&'static str, String> {
    let mut runs = RUN.lock().unwrap();
    let request = open_request(chat, request_id)?;
    let Prompt::Question { questions } = &request.prompt else {
        return Err("That request is not a question.".into());
    };
    let result = question_result(questions, answers)?;
    resolve(&mut runs, chat, request, result, None)
}

/// Questions whose time is up get the recommended choice, if the user allows that. Returns when to look again.
/// A chat the user stopped or paused, or whose app is gone, waits for them.
fn answer_for_away() -> Option<tokio::time::Instant> {
    let open: Vec<_> = store::inspect_chats(|chats, pause| chats.iter()
        .filter(|c| !c.archived && chat_paused(chats, pause, &c.id).is_none())
        .filter_map(|c| c.input.request.as_ref().filter(|r| r.staged.is_none()).and_then(|r| Some((c.id.clone(), r.clone(), r.away_at?)))).collect());
    let mut next = None;
    for (chat, request, at) in open {
        let Prompt::Question { questions } = &request.prompt else { continue };
        if !crate::api::settings().away_answers || wake::waits_for_user(&chat) { continue; }
        let left = at.saturating_sub(store::now());
        if left > 0 {
            next = Some(next.map_or(left, |n: u64| n.min(left)));
            continue;
        }
        let Some(mut result) = recommended(questions).and_then(|answers| question_result(questions, answers).ok()) else { continue };
        result["away"] = json!(true);
        result["note"] = json!("The user did not answer in time, so the app took the choices you recommended. Go on with them, and say in your answer what was decided this way.");
        let mut runs = RUN.lock().unwrap();
        if open_request(&chat, &request.id).is_err() { continue; } // the user was faster
        if let Err(e) = resolve(&mut runs, &chat, request, result, None) { crate::log::add(format!("question: the recommended choice was not taken ({e})")); }
    }
    next.map(|left| tokio::time::Instant::now() + Duration::from_millis(left))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepDecision {
    Done,
    Skip,
}

#[tauri::command(async)]
pub fn chat_step_decide(
    webview: tauri::Webview, chat: String, request_id: String, decision: StepDecision,
) -> Result<Value, String> {
    attach::main_only(&webview)?;
    let mut runs = RUN.lock().unwrap();
    let delivery = decide_step(&mut runs, &chat, &request_id, decision)?;
    Ok(json!({ "delivery": delivery }))
}

/// Also for the app the chat is in, which shows the step there.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn settle_step(chat: &str, request_id: &str, done: bool) -> Result<(), String> {
    decide_step(&mut RUN.lock().unwrap(), chat, request_id, if done { StepDecision::Done } else { StepDecision::Skip }).map(|_| ())
}

fn decide_step(runs: &mut [Option<Run>; PAGES], chat: &str, request_id: &str, decision: StepDecision) -> Result<&'static str, String> {
    let request = open_request(chat, request_id)?;
    if !matches!(request.prompt, Prompt::Step { .. }) {
        return Err("That request is not a manual step.".into());
    }
    let status = match decision { StepDecision::Done => "done", StepDecision::Skip => "skipped" };
    resolve(runs, chat, request, json!({ "status": status }), None)
}

#[tauri::command]
pub async fn chat_plan_decide(
    webview: tauri::Webview,
    chat: String,
    request_id: String,
    permission: Option<Permission>,
    feedback: Option<String>,
    steps: Option<Vec<PlanStep>>,
) -> Result<Value, String> {
    attach::main_only(&webview)?;
    decide_plan(&chat, &request_id, permission, feedback, steps).await.map(|delivery| json!({ "delivery": delivery }))
}

pub(crate) async fn decide_plan(
    chat: &str, request_id: &str, permission: Option<Permission>, feedback: Option<String>, steps: Option<Vec<PlanStep>>,
) -> Result<&'static str, String> {
    let result = plan_result(permission, feedback, steps)?;
    let _clicks = lock_card_clicks().await;
    let mut runs = RUN.lock().unwrap();
    let request = open_request(chat, request_id)?;
    if !matches!(request.prompt, Prompt::Plan { .. }) {
        return Err("That request is not a plan.".into());
    }
    resolve(&mut runs, chat, request, result, permission)
}

/// A step of the plan as the user left it on the card.
#[derive(Deserialize)]
pub struct PlanStep {
    text: String,
    /// Crossed out.
    #[serde(default)]
    out: bool,
    #[serde(default)]
    note: Option<String>,
}

/// The plan with the user's own changes, for Gemini.
fn changed_plan(steps: &[PlanStep]) -> Result<String, String> {
    let bounds = |s: &PlanStep| bounded(&s.text, 4096) && s.note.as_ref().is_none_or(|n| n.len() <= 4096);
    if !(1..=50).contains(&steps.len()) || !steps.iter().all(bounds) { return Err("A step of the plan is empty or too long.".into()); }
    let kept: Vec<_> = steps.iter().filter(|s| !s.out).collect();
    if kept.is_empty() { return Err("Every step is crossed out. Keep at least one, or ask for changes.".into()); }
    let mut text = String::new();
    for (i, step) in kept.iter().enumerate() {
        text.push_str(&format!("{}. {}\n", i + 1, step.text.trim()));
        if let Some(note) = step.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) { text.push_str(&format!("   The user's note: {note}\n")); }
    }
    let out: Vec<_> = steps.iter().filter(|s| s.out).map(|s| format!("- {}", s.text.trim())).collect();
    if !out.is_empty() { text.push_str(&format!("The user crossed out, so do not do it:\n{}\n", out.join("\n"))); }
    Ok(text)
}

fn plan_result(permission: Option<Permission>, feedback: Option<String>, steps: Option<Vec<PlanStep>>) -> Result<Value, String> {
    let changed = steps.map(|steps| changed_plan(&steps)).transpose()?;
    match permission {
        Some(Permission::Plan) => Err("Choose Ask first, Accept edits, Auto, or Full access to approve the plan.".into()),
        Some(p) if feedback.is_none() => {
            let approved = changed.map_or_else(|| "The user approved the plan.".into(), |plan|
                format!("The user approved the plan with changes of their own. This version counts, not yours:\n{plan}"));
            Ok(json!({ "status": "approved", "permission": p, "message": format!("{approved} Proceed with implementation now. {}", mode_note(p, false)) }))
        }
        Some(_) => Err("Feedback is only accepted with Keep planning.".into()),
        None if feedback.as_ref().is_some_and(|s| s.len() > 4096) => {
            Err("Plan feedback may be up to 4096 bytes.".into())
        }
        None => {
            let changed = changed.map_or_else(String::new, |plan| format!(" They already changed the plan themselves. Start from this version:\n{plan}"));
            Ok(json!({ "status": "keep_planning", "feedback": feedback, "message": format!("The user chose Keep planning. Stay in Plan mode and address their feedback.{changed}") }))
        }
    }
}

fn open_request(chat: &str, id: &str) -> Result<Request, String> {
    store::chat(chat)
        .and_then(|c| c.input.request)
        .filter(|r| r.id == id)
        .ok_or_else(|| "That request is no longer open.".into())
}

fn resolve(
    runs: &mut [Option<Run>; PAGES],
    chat: &str,
    request: Request,
    mut result: Value,
    permission: Option<Permission>,
) -> Result<&'static str, String> {
    if RESTARTING.load(Ordering::Relaxed) {
        return Err("Wait for the account change or restart before answering.".into());
    }
    let mut active = runs.iter_mut().flatten().find(|r| r.chat == chat);
    result["requestId"] = json!(request.id);
    let away = result["away"] == true;
    let decision = Decision { result, permission };
    let turn = active.as_ref().map(|r| r.turn);
    let gate =
        active.as_deref_mut().filter(|r| !r.stop).and_then(|r| r.gate.as_mut()).filter(|g| g.request == request.id);
    if let Some(gate) = gate {
        if gate.answer.is_some() || gate.dismiss {
            return Err("That card already has a decision.".into());
        }
        update(chat, |c| {
            c.input.request.as_mut().ok_or("That request is no longer open.")?.staged = Some(decision.clone());
            Ok(())
        })?;
        gate.answer = Some(decision);
        if let Some(turn) = turn.filter(|_| !away) { wake::user_wrote(chat, turn); }
        return Ok("card");
    }
    let send_while_paused = store::inspect_chats(|chats, pause| chat_paused(chats, pause, chat).is_some());
    update(chat, |c| {
        c.input.request = None;
        // An approved plan names the mode the user goes on in here.
        if let Some(permission) = permission { c.choose_mode(permission); }
        c.input.queue_answer(request, decision, send_while_paused);
        Ok(())
    })?;
    if let Some(app) = app() { queue_changed(&app); }
    if let Some(r) = active {
        r.has_input = true;
    }
    Ok("queued")
}

#[tauri::command(async)]
pub fn chat_request_dismiss(webview: tauri::Webview, chat: String, request_id: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    dismiss_request(&chat, &request_id)
}

pub(crate) fn dismiss_request(chat: &str, request_id: &str) -> Result<(), String> { dismiss(&mut RUN.lock().unwrap(), chat, request_id) }

pub(super) fn dismiss(runs: &mut [Option<Run>; PAGES], chat: &str, request_id: &str) -> Result<(), String> {
    let gate = runs
        .iter_mut()
        .flatten()
        .find(|r| r.chat == chat && !r.stop)
        .and_then(|r| r.gate.as_mut())
        .filter(|g| g.request == request_id);
    if gate.as_ref().is_some_and(|g| g.issued.is_some()) {
        return Err("Gemini is already receiving your decision.".into());
    }
    open_request(chat, request_id)?;
    update(chat, |c| {
        c.input.request = None;
        Ok(())
    })?;
    if let Some(gate) = gate {
        gate.dismiss = true;
        gate.answer = None;
    }
    Ok(())
}

pub(super) fn change_request_mode(r: &mut Run, permission: Permission) -> Result<(), String> {
    if !r.has_input {
        return Ok(());
    }
    update(&r.chat, |c| {
        for item in c.input.queue.iter_mut().filter(|q| q.kind == Kind::Media) {
            item.config.permission = Some(permission);
        }
        if let Some(p) = c.input.request.as_mut().filter(|p| p.reply == r.msg) {
            if matches!(p.prompt, Prompt::Plan { .. }) && permission != Permission::Plan {
                c.input.request = None;
            } else {
                p.config.permission = Some(permission);
            }
        }
        Ok(())
    })?;
    if permission != Permission::Plan && r.gate.as_ref().is_some_and(|g| g.tool == TOOLS[1]) {
        r.gate = None;
    }
    if let Some(app) = app() { queue_changed(&app); }
    Ok(())
}

pub(crate) fn check_queued_text(text: &str) -> Result<(), String> {
    let command = text.split_whitespace().next().unwrap_or_default();
    if ["/imagine", "/video", "/music", "/deepresearch"].iter().any(|c| command.eq_ignore_ascii_case(c)) {
        return Err("Send /imagine, /video, /music or /deepresearch from the composer to confirm media generation or research.".into());
    }
    Ok(())
}

/// What the user reads for a message sent to a reply that is just ending after Stop.
const STOPPING: &str = "This reply is stopping. Send it again in a moment.";

fn enqueue(turn: u64, text: Option<String>, kind: Kind, queued_id: Option<&str>) -> Result<String, String> {
    enqueue_then(turn, text, kind, queued_id, |_| {})
}

/// The words that the user of another app wrote while the reply runs. `then` notes them for that app before anything
/// can send them, since a reply that ends first sends them as its next message.
#[cfg(windows)]
pub(crate) fn steer_from_app(turn: u64, text: &str, then: impl FnOnce(&str)) -> Result<String, String> {
    enqueue_then(turn, Some(text.into()), Kind::Steer, None, then)
}

fn enqueue_then(turn: u64, text: Option<String>, kind: Kind, queued_id: Option<&str>, then: impl FnOnce(&str)) -> Result<String, String> {
    let text = text.as_deref().map(str::trim);
    if queued_id.is_none() && !text.is_some_and(|text| bounded(text, TEXT_LIMIT)) {
        return Err("Enter a message up to 120,000 bytes. Attach longer text as a file.".into());
    }
    if let Some(text) = text { check_queued_text(text)?; }
    let mut runs = RUN.lock().unwrap();
    let r = runs
        .iter_mut()
        .flatten()
        .find(|r| r.turn == turn && !r.harness && r.worker.is_none() && (!r.snapshot || kind == Kind::Message))
        .ok_or("That reply has already finished.")?;
    if r.stop {
        return Err(STOPPING.into());
    }
    let id = update(&r.chat, |c| {
        if c.archived { return Err("Unarchive the chat before queueing a message.".into()); }
        let entry = if let Some(id) = queued_id {
            let index = c.input.queue.iter().position(|q| q.id == id && q.kind == Kind::Message && q.wake().is_none())
                .ok_or("That queued message is no longer waiting.")?;
            check_queued_text(&c.input.queue[index].text)?;
            if !c.input.queue[index].attachments.is_empty() || !c.input.queue[index].mentions.is_empty() {
                return Err("Steering takes text only. Leave this message queued to send its files.".into());
            }
            let mut entry = c.input.queue.remove(index);
            entry.kind = Kind::Steer;
            entry
        } else {
            if c.input.queue.len() + c.input.steering.len() >= QUEUE_LIMIT {
                return Err("The message queue is full. Edit or remove a queued message first.".into());
            }
            Queued::new(text.unwrap_or_default().into(), kind, Config::from(&*r))
        };
        let id = entry.id.clone();
        match kind {
            Kind::Steer => c.input.steering.push(entry),
            _ => c.input.queue.push(entry),
        }
        Ok(id)
    })?;
    then(&id);
    r.has_input = true;
    r.steering |= kind == Kind::Steer;
    if kind == Kind::Steer { wake::user_wrote(&r.chat, r.turn); }
    if let Some(app) = app() { queue_changed(&app); }
    Ok(id)
}

#[tauri::command]
pub fn chat_queue(webview: tauri::Webview, turn: u64, text: String) -> Result<String, String> {
    attach::main_only(&webview)?;
    enqueue(turn, Some(text), Kind::Message, None)
}

#[tauri::command]
pub async fn chat_steer(webview: tauri::Webview, turn: u64, text: Option<String>, queued_id: Option<String>) -> Result<String, String> {
    attach::main_only(&webview)?;
    steer_allowed(turn, text.as_deref(), queued_id.as_deref()).await?;
    enqueue(turn, text, Kind::Steer, queued_id.as_deref())
}

/// The user's hooks see a message into a running reply as they see any other. What they print is left out here: the
/// message goes to Gemini beside a step's result.
pub(crate) async fn steer_allowed(turn: u64, text: Option<&str>, queued: Option<&str>) -> Result<(), String> {
    let Some(scope) = RUN.lock().unwrap().iter().flatten().find(|r| r.turn == turn && !r.harness).map(Run::hook_scope) else { return Ok(()) };
    let text = match queued {
        Some(id) => store::glance(&scope.chat, |c| c.input.queue.iter().find(|q| q.id == id).map(|q| q.text.clone())).flatten(),
        None => text.map(|t| t.trim().to_owned()),
    };
    crate::hooks::before_message(&scope, &crate::hooks::Outgoing { prompt: text, ..Default::default() }, || {}).await.map(drop)
}

#[tauri::command(async)]
pub fn chat_queue_edit(webview: tauri::Webview, chat: String, id: String, text: Option<String>) -> Result<(), String> {
    attach::main_only(&webview)?;
    let Some(text) = text else { return remove_queued(&chat, &id) };
    let _runs = RUN.lock().unwrap();
    update(&chat, |c| {
        let queue = &mut c.input.queue;
        let i = queue.iter().position(|q| q.id == id).ok_or("That queued message is no longer waiting.")?;
        let text = text.trim();
        if !bounded(text, TEXT_LIMIT) {
            return Err("Enter a message up to 120,000 bytes. Attach longer text as a file.".into());
        }
        check_queued_text(text)?;
        match queue[i].kind {
            Kind::Answer => return Err("An answer can only be removed from the queue.".into()),
            Kind::Media => return Err("Files Gemini asked to see can be removed or added to your message.".into()),
            Kind::Message | Kind::Steer => {}
        }
        if queue[i].wake().is_some() { return Err("This message is the app's own. It can only be removed from the queue.".into()); }
        queue[i].text = text.into();
        queue[i].confirmed_media = None;
        Ok(())
    })?;
    if let Some(app) = app() { queue_changed(&app); }
    Ok(())
}

/// Messages the user queued one after the other go out as one, so that one reply answers them all.
#[tauri::command(async)]
pub fn chat_queue_join(webview: tauri::Webview, chat: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    join_queued(&chat)
}

pub(super) fn join_queued(chat: &str) -> Result<(), String> {
    let _runs = RUN.lock().unwrap();
    update(chat, |c| {
        let queue = &mut c.input.queue;
        let at = joinable(queue).ok_or("Only one of these messages still waits.")?;
        let text = queue[at.clone()].iter().map(|q| q.text.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
        if text.len() > TEXT_LIMIT { return Err("Together these messages are too long for one. Remove or shorten one first.".into()); }
        if queue[at.clone()].iter().map(|q| q.attachments.len()).sum::<usize>() > attach::MAX_FILES {
            return Err(format!("One message can have {} files, and these have more together.", attach::MAX_FILES));
        }
        let rest: Vec<_> = queue.drain(at.start + 1..at.end).collect();
        let first = &mut queue[at.start];
        first.text = text;
        for q in rest {
            first.attachments.extend(q.attachments);
            first.mentions.extend(q.mentions.into_iter().filter(|m| !first.mentions.contains(m)).collect::<Vec<_>>());
        }
        Ok(())
    })?;
    if let Some(app) = app() { queue_changed(&app); }
    Ok(())
}

/// The first messages in a row that can go as one: the user's own, for the same model and mode. The window finds the
/// same ones (`joinable` in logic.ts).
fn joinable(queue: &[Queued]) -> Option<std::ops::Range<usize>> {
    let own = |q: &Queued| q.kind == Kind::Message && q.is_users() && q.confirmed_media.is_none();
    let start = queue.windows(2).position(|w| own(&w[0]) && own(&w[1]) && w[0].config == w[1].config && w[0].account == w[1].account)?;
    let first = &queue[start];
    let more = queue[start..].iter().take_while(|q| own(q) && q.config == first.config && q.account == first.account).count();
    Some(start..start + more)
}

/// Take the local bridge's waiting turns out of the queue once the bridge no longer permits them (turned
/// off, or Full access withdrawn): left there, each is refused when its turn comes and holds every other
/// message behind it (seen live 2026-12-15). The bridge client was already told its connection closed.
#[cfg(windows)]
pub(crate) fn withdraw_bridge_turns(settings: (bool, bool)) -> usize {
    let waiting: Vec<(String, String)> = store::inspect_chats(|chats, _| chats.iter().flat_map(|c| c.input.queue.iter()
        .filter(|q| q.check_bridge_permission(settings).is_err()).map(|q| (c.id.clone(), q.id.clone()))).collect());
    waiting.iter().filter(|(chat, id)| remove_queued(chat, id)
        .inspect_err(|error| crate::log::add(format!("local bridge: a waiting turn was not removed ({error})"))).is_ok()).count()
}

/// Remove one waiting message from a chat's queue, as its Remove button does (also a paused or deleted
/// schedule's run that has not gone yet).
pub(crate) fn remove_queued(chat: &str, id: &str) -> Result<(), String> {
    let _runs = RUN.lock().unwrap();
    take_queued(chat, id)
}

/// `remove_queued` for a caller that already holds `RUN`.
fn take_queued(chat: &str, id: &str) -> Result<(), String> {
    let item = update(chat, |c| {
        let queue = &mut c.input.queue;
        let i = queue.iter().position(|q| q.id == id).ok_or("That queued message is no longer waiting.")?;
        let item = queue.remove(i);
        if c.input.ready_answer.as_deref() == Some(id) {
            c.input.ready_answer = None;
        }
        c.input.clear_empty_pause();
        Ok(item)
    })?;
    // The user does not want Gemini to go on by itself with this: it goes with their next message.
    if item.wake().is_some() {
        crate::shell::hush(chat);
        // Or its next step comes back at once.
        goal::stopped(chat);
    }
    for file in item.attachments { file.discard(); }
    if let Some(app) = app() {
        withdrawn(&app, &[(chat.to_owned(), id.to_owned())]);
        queue_changed(&app);
    } else {
        crate::schedules::turn_status(chat, Some(id), "cancelled");
    }
    Ok(())
}

/// Queued messages that will not run: removed one by one, or dropped with their chat (deleted, or its
/// conversation rewound). A schedule's run is recorded as cancelled, and a local bridge client
/// waiting on one hears that it will not run (it would otherwise wait out its 20-minute deadline).
pub(crate) fn withdrawn(app: &AppHandle, items: &[(String, String)]) {
    for (chat, id) in items {
        crate::schedules::turn_status(chat, Some(id), "cancelled");
        let _ = app.emit_to("main", "chat-withdrawn", json!({ "chat": chat, "id": id }));
    }
}

/// Where a queued message moves to: just before this queued message, in any chat.
#[derive(Deserialize)]
pub struct QueuePlace {
    chat: String,
    id: String,
}

/// Move one queued message to just before another, in any chat, or to the end with `before` null
/// (one queue for all chats). The message stays in its own chat; only its place in the
/// queue across chats changes.
#[tauri::command(async)]
pub fn chat_queue_move(webview: tauri::Webview, chat: String, id: String, before: Option<QueuePlace>) -> Result<(), String> {
    attach::main_only(&webview)?;
    let _runs = RUN.lock().unwrap();
    let changed = move_queued(&chat, &id, before.as_ref().map(|p| (p.chat.as_str(), p.id.as_str())))?;
    if let Some(app) = app() {
        for chat in &changed {
            if let Some(c) = store::chat(chat) { emit_input(&app, chat, &c.input); }
        }
        if !changed.is_empty() { queue_changed(&app); }
    }
    Ok(())
}

/// Give the moved message its new place. The queue's existing `order` values are dealt out again in
/// the new order, so no value is new, only the messages between the old and the new place change,
/// and every chat's own list keeps the order it shows. Returns the chats whose queue changed.
pub(super) fn move_queued(chat: &str, id: &str, before: Option<(&str, &str)>) -> Result<Vec<String>, String> {
    store::update_inputs_atomic(|chats| {
        let source = chats.iter().find(|c| c.id == chat).ok_or("That chat no longer exists.")?;
        if source.input.steering.iter().any(|q| q.id == id) {
            return Err("A steering message goes with the turn it was sent to, so it cannot be moved.".into());
        }
        if !source.input.queue.iter().any(|q| q.id == id) {
            return Err("That message is no longer waiting: it is being sent or was removed.".into());
        }
        if source.input.ready_answer.as_deref() == Some(id) {
            return Err("This answer goes out next with its turn, so it cannot be moved.".into());
        }
        if let Some((to_chat, to_id)) = before {
            let target = chats.iter().find(|c| c.id == to_chat).ok_or("The chat to move it before no longer exists.")?;
            if !target.input.queue.iter().any(|q| q.id == to_id) {
                return Err("The message to move it before is no longer waiting.".into());
            }
            if (to_chat, to_id) == (chat, id) { return Ok(vec![]); }
        }
        let items = ordered_items(chats);
        let values: Vec<u64> = items.iter().map(|(_, q)| q.order).collect();
        let mut places: Vec<(String, String)> = items.iter().map(|(c, q)| (c.id.clone(), q.id.clone())).collect();
        let from = places.iter().position(|(c, q)| c == chat && q == id).expect("the message is queued");
        let moved = places.remove(from);
        let to = before.map_or(places.len(), |(c, q)| places.iter().position(|p| p.0 == c && p.1 == q).expect("the target is queued"));
        places.insert(to, moved);
        let mut changed = vec![];
        for ((c_id, q_id), order) in places.iter().zip(values) {
            let c = chats.iter_mut().find(|c| &c.id == c_id).expect("a queued chat");
            let item = c.input.queue.iter_mut().find(|q| &q.id == q_id).expect("a queued message");
            if item.order != order {
                item.order = order;
                if !changed.contains(c_id) { changed.push(c_id.clone()); }
            }
        }
        // The other messages keep their relative order; only the moved one changes its place in its
        // chat's own list (an answer waiting to go first stays first).
        let input = &mut chats.iter_mut().find(|c| c.id == chat).expect("the source chat").input;
        let i = input.queue.iter().position(|q| q.id == id).expect("the message is queued");
        let item = input.queue.remove(i);
        let at = input.queue.iter()
            .position(|q| q.order > item.order && input.ready_answer.as_deref() != Some(q.id.as_str()))
            .unwrap_or(input.queue.len());
        input.queue.insert(at, item);
        Ok(changed)
    })
}

#[tauri::command(async)]
pub fn chat_queue_resume(app: AppHandle, webview: tauri::Webview, chat: Option<String>) -> Result<(), String> {
    attach::main_only(&webview)?;
    let runs = RUN.lock().unwrap();
    if runs.iter().flatten().any(|r| r.stop && !r.harness && r.worker.is_none()
        && chat.as_deref().is_none_or(|id| r.chat == id)) {
        return Err("Wait for the stopped turn to finish before resuming the queue.".into());
    }
    drop(runs);
    let affected = match chat.as_deref() {
        Some(id) => vec![id.to_owned()],
        None => store::inspect_chats(|chats, _| chats.iter().filter(|c| c.input.paused().is_some())
            .map(|c| c.id.clone()).collect::<Vec<_>>()),
    };
    store::resume_queue(chat.as_deref())?;
    for id in affected {
        if let Some(c) = store::chat(&id) { emit_input(&app, &id, &c.input); }
    }
    queue_changed(&app);
    Ok(())
}

/// Messages of programs that are gone, as after a restart. Nobody would see their replies.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn drop_unseen() {
    let gone = store::inspect_chats(|chats, _| chats.iter().filter(|c| !crate::connected::shown(&c.id)).flat_map(|c| c.input.queue.iter()
        .filter(|q| matches!(q.background, Some(BackgroundOrigin::Bridge))).map(|q| (c.id.clone(), q.id.clone()))).collect::<Vec<_>>());
    for (chat, id) in gone {
        if let Err(e) = take_queued(&chat, &id) { log::add(format!("local bridge: a waiting message was not removed ({e})")); }
    }
}

/// Goes on with a paused queue for a message from another app in `chat`. The user's own messages keep waiting for
/// them: a pause of every chat goes on only when none of theirs waits anywhere, a chat's own pause when none waits there.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn resume_for_app(app: &AppHandle, chat: Option<&str>) -> Result<(), String> {
    let (global, own, affected) = store::inspect_chats(|chats, pause| {
        let global = pause.is_some();
        let reached = |c: &&store::Row| global || chat.is_none_or(|id| c.id == id);
        (global,
            chats.iter().filter(reached).flat_map(|c| &c.input.queue).any(|q| !matches!(q.background, Some(BackgroundOrigin::Bridge | BackgroundOrigin::Wake(_)))),
            chats.iter().filter(reached).filter(|c| c.input.paused().is_some()).map(|c| c.id.clone()).collect::<Vec<_>>())
    });
    if !global && affected.is_empty() { return Ok(()); }
    if own { return Err("You paused the messages that wait in Progravity. Press Continue in its window, then send this again.".into()); }
    store::resume_queue(if global { None } else { chat })?;
    for id in affected { if let Some(c) = store::chat(&id) { emit_input(app, &id, &c.input); } }
    queue_changed(app);
    Ok(())
}

/// Another app stopped only this reply, or it failed while all that waits comes from other apps. Whoever waits there
/// sees one chat, not the queue, so a pause would only break their messages off.
fn others_go_on(r: &Run) -> bool {
    if r.page_failed || store::has_uncertain_delivery(&r.chat) { return false; }
    if r.stop { return stopped_alone(r.turn); }
    crate::connected::has(&r.chat) && store::inspect_chats(|chats, _| chats.iter().flat_map(|c| &c.input.queue).all(|q| matches!(q.background, Some(BackgroundOrigin::Bridge))))
}

pub(super) fn finish(r: &Run, failed: bool) {
    if r.worker.is_some() {
        return;
    }
    let reason = if r.page_failed {
        failed.then_some(gemini::PAGE_FAILED)
    } else if r.stop {
        Some("The turn was stopped.")
    } else if failed && holding() {
        None // Held until the usage limit resets: the queue waits without a pause.
    } else if failed {
        Some("The turn ended with an error.")
    } else {
        None
    };
    // Another app's Stop, or its failed reply, leaves its chat's next message free to go out.
    let reason = reason.filter(|_| !others_go_on(r));
    if r.has_input {
        let result = update(&r.chat, |c| {
            for item in c.input.queue.iter_mut().filter(|q| q.kind == Kind::Media) {
                item.config.permission = Some(r.permission);
            }
            c.input.finish(if receipt::unresolved(c).is_some() { Some(receipt::UNCERTAIN) } else { reason });
            Ok(())
        });
        if let Err(e) = result {
            // Keep automatic dispatch closed if the durable transition could not be made.
            store::hold_queue(&r.chat);
            if let Some(app) = app() { store_failed(&app, &e); }
        }
    }
}

pub(super) fn pause(reason: &str) {
    let result = store::pause_queue(reason);
    if let Some(app) = app() {
        if let Err(e) = result { store_failed(&app, &e); }
        queue_changed(&app);
    }
}

static QUEUE_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Flow feature 5: Gemini's usage limit, with no other account free. While the hold stands, queued
/// messages wait and new ones join the queue; at Gemini's own reset time they go in order. It is set
/// when the turn fails (`until` unknown) and settled from the usage read that follows. Memory only:
/// after a restart the queue is paused as before. A switch of account ends it. A held message can be
/// edited (`chat_queue_edit`) and moved (`chat_queue_move`); nothing goes before the reset, which then
/// sends in the new order. Moving never changes which account sends.
struct Hold { until: Option<u64>, asks: bool }
static HOLD: std::sync::Mutex<Option<Hold>> = std::sync::Mutex::new(None);
/// Gemini's reset can come a little after the time it shows.
pub(crate) const RESET_MARGIN_MS: u64 = 60_000;
#[cfg(not(test))]
pub(super) fn reset_margin() -> u64 { RESET_MARGIN_MS }
/// Tests only: scenarios shorten the margin so "a minute after the reset" runs in a moment.
#[cfg(test)]
pub(crate) static TEST_RESET_MARGIN: AtomicU64 = AtomicU64::new(RESET_MARGIN_MS);
#[cfg(test)]
pub(super) fn reset_margin() -> u64 { TEST_RESET_MARGIN.load(Ordering::Relaxed) }
const LIMIT_PAUSE: &str = "Gemini's usage limit was reached. Press Continue once it resets.";

pub(crate) fn hold_at_limit() {
    let mut hold = HOLD.lock().unwrap();
    // One whose reset is being looked for already stays.
    if !hold.as_ref().is_some_and(|h| h.until.is_none()) { *hold = Some(Hold { until: None, asks: false }); }
}

/// The queue waits for a usage limit (its reset time may still be unknown).
pub(crate) fn holding() -> bool {
    HOLD.lock().unwrap().as_ref().is_some_and(|h| h.stands(store::now()))
}

/// When held messages go, once the reset time is known.
pub(crate) fn held_until() -> Option<u64> {
    HOLD.lock().unwrap().as_ref().filter(|h| h.stands(store::now())).and_then(|h| h.until)
}

impl Hold {
    /// Until the reset time is known, and then until a minute past it.
    fn stands(&self, now: u64) -> bool { self.stands_with(now, reset_margin()) }
    fn stands_with(&self, now: u64, margin: u64) -> bool { self.until.is_none_or(|t| now < t + margin) }
}

pub(crate) fn clear_hold(app: &AppHandle) {
    if HOLD.lock().unwrap().take().is_some() { queue_changed(app); }
    agents::limit_over();
}

/// The time Gemini's usage resets for the pools at their limit (the later one when both are), from a
/// usage read (`hollow.js` `fetch_usage`). None when no pool is full or the time is missing or odd.
pub(crate) fn limit_reset(usage: &Value, now: u64) -> Option<u64> {
    const WEEK: u64 = 8 * 24 * 60 * 60 * 1_000;
    ["current", "weekly"].iter()
        .filter(|pool| usage[**pool]["used"].as_u64().is_some_and(|u| u >= 100))
        .map(|pool| usage[*pool]["reset_at"].as_u64().filter(|t| *t > now && *t - now <= WEEK))
        .collect::<Option<Vec<u64>>>()?
        .into_iter().max()
}

/// How often, and how many times, the usage is read again when the reset is not known.
const LIMIT_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);
const LIMIT_READS: usize = 12;

/// The usage read gives the hold its end. False while the time is still unknown.
fn settled(app: &AppHandle, usage: &Value) -> bool {
    // Google may still show a full pool whose reset has just passed.
    let until = limit_reset(usage, store::now()).or_else(|| limit_reset(usage, store::now().saturating_sub(LIMIT_EVERY.as_millis() as u64)));
    {
        let mut hold = HOLD.lock().unwrap();
        let Some(h) = hold.as_mut().filter(|h| h.until.is_none()) else { return true };
        if until.is_none() { return false; }
        h.until = until;
    }
    queue_changed(app);
    crate::awake::look(app);
    true
}

/// After the usage read: hold until the reset. One failed read at night must not cost the rest of it, so while the
/// time is unknown the usage is read again for an hour. Only then the user decides.
pub(crate) fn settle_hold(app: &AppHandle, usage: &Value) {
    if settled(app, usage) { return; }
    if HOLD.lock().unwrap().as_mut().is_none_or(|h| std::mem::replace(&mut h.asks, true)) { return; }
    queue_changed(app);
    crate::awake::look(app);
    let app = app.clone();
    tokio::spawn(async move {
        for _ in 0..LIMIT_READS {
            tokio::time::sleep(LIMIT_EVERY).await;
            if HOLD.lock().unwrap().as_ref().is_none_or(|h| h.until.is_some()) { return; }
            super::read_usage_hollow(&app).await;
            let usage = USAGE.lock().unwrap().clone();
            if settled(&app, &usage) { return; }
            let free = usage["stale"] != true && ["current", "weekly"].iter().all(|pool| usage[*pool]["used"].as_u64().is_some_and(|u| u < 100));
            if free {
                crate::log::add("queue: the usage is below its limit again, sending held messages".into());
                clear_hold(&app);
                return;
            }
        }
        if HOLD.lock().unwrap().take_if(|h| h.until.is_none()).is_some() { pause(LIMIT_PAUSE); }
    });
}

/// The reset came: held messages go now, in order.
fn end_hold(app: &AppHandle, until: u64) {
    let mut hold = HOLD.lock().unwrap();
    if hold.as_ref().is_some_and(|h| h.until == Some(until)) {
        hold.take();
        drop(hold);
        crate::log::add("queue: usage limit reset, sending held messages".into());
        queue_changed(app);
        agents::limit_over();
    }
}

/// Look at the queue again, and at what background work has to tell (chat/wake.rs).
pub fn wake_queue() { QUEUE_WAKE.notify_one(); }

pub fn queue_changed(app: &AppHandle) {
    let _ = app.emit_to("main", "queue-changed", ());
    wake_queue();
}

pub(crate) fn has_queue() -> bool {
    store::inspect_chats(|chats, _| chats.iter().any(|c| c.input.has_queue()))
}

/// Why nothing goes out in this chat by itself: a message that may have reached Gemini or not (it holds only its own
/// chat), the pause of every chat (`pause`), or the chat's own.
pub(super) fn chat_paused<'a>(chats: &'a [store::Row], pause: Option<&'a str>, chat: &str) -> Option<&'a str> {
    let own = chats.iter().find(|c| c.id == chat);
    if own.is_some_and(|c| c.unresolved.is_some()) { return Some(receipt::UNCERTAIN); }
    pause.or_else(|| own.and_then(|c| c.input.paused()))
}

pub(super) fn check_queue_not_paused(chat: Option<&str>) -> Result<(), String> {
    store::inspect_chats(|chats, pause| {
        let paused = chat.map_or(pause, |id| chat_paused(chats, pause, id));
        if paused.is_some() { Err("The chat queue is paused.".into()) } else { Ok(()) }
    })
}

/// Stop also takes back a decision that became a queued answer as the previous reply ended.
#[cfg(windows)]
pub(super) fn cancel_continuation(chat: &str) -> Result<(), String> {
    if !store::chat(chat).is_some_and(|c| c.input.request.is_some() || c.input.answered() || c.input.waiting_wake().is_some()) { return Ok(()); }
    update(chat, |c| {
        c.input.request = None;
        c.input.ready_answer = None;
        c.input.queue.retain(|q| q.kind != Kind::Answer && q.wake().is_none());
        c.input.clear_empty_pause();
        Ok(())
    })?;
    if let Some(app) = app() { queue_changed(&app); }
    Ok(())
}

/// Takes back what of `ids` Gemini has not read, and returns its text. On Stop such words went out as a message of their
/// own, and the chat and its subagents went on (T3 Code, live 2026-12-31).
#[cfg(windows)]
pub(super) fn take_back(chat: &str, ids: &[String]) -> Result<Vec<String>, String> {
    if !store::chat(chat).is_some_and(|c| c.input.said().any(|(id, _)| ids.iter().any(|i| i == id))) { return Ok(vec![]); }
    let texts = update(chat, |c| {
        let mut texts = vec![];
        for list in [&mut c.input.queue, &mut c.input.steering] {
            list.retain(|q| { let stays = !ids.contains(&q.id); if !stays { texts.push(q.text.clone()); } stays });
        }
        c.input.clear_empty_pause();
        Ok(texts)
    })?;
    if let Some(app) = app() { queue_changed(&app); }
    Ok(texts)
}

#[cfg(windows)]
pub(super) fn bridge_mode(chat: &str, id: &str, mode: Permission) -> Result<(), String> {
    update(chat, |c| {
        let item = c.input.queue.iter_mut().find(|q| q.id == id && matches!(q.background, Some(BackgroundOrigin::Bridge)))
            .ok_or("That message is no longer queued.")?;
        item.config.permission = Some(mode);
        Ok(())
    })
}

#[cfg(windows)]
pub(super) fn remove_bridge_queue_item(chat: &str, id: &str) -> Result<(), String> {
    let files = update(chat, |c| {
        let index = c.input.queue.iter().position(|item| item.id == id && matches!(item.background, Some(BackgroundOrigin::Bridge)))
            .ok_or("That queued message has already started or been removed.")?;
        let files = c.input.queue.remove(index).attachments;
        c.input.clear_empty_pause();
        Ok(files)
    })?;
    for file in files { file.discard(); }
    if let Some(app) = app() {
        withdrawn(&app, &[(chat.to_owned(), id.to_owned())]);
        queue_changed(&app);
    }
    Ok(())
}

/// More words for a message of another app that still waits here: they go out with it.
#[cfg(windows)]
pub(super) fn add_to_bridge_message(chat: &str, id: &str, text: &str) -> Result<(), String> {
    check_queued_text(text)?;
    update(chat, |c| {
        let item = c.input.queue.iter_mut().find(|q| q.id == id && matches!(q.background, Some(BackgroundOrigin::Bridge)))
            .ok_or("That queued message has already started or been removed.")?;
        let both = format!("{}\n\n{text}", item.text);
        if !bounded(&both, TEXT_LIMIT) { return Err("Both messages together are too long.".into()); }
        item.text = both.trim().to_owned();
        Ok(())
    })?;
    if let Some(app) = app() { queue_changed(&app); }
    Ok(())
}

/// What a message waits for, for the app it came from: Gemini itself, its limit, or a free place.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn waits_for(app: &AppHandle, chat: &str) -> Value {
    if let Some((why, user)) = crate::startup::trouble(app) { return json!({ "connect": why, "user": user }); }
    if super::ready().is_err() { return json!({ "connect": "Progravity is connecting to Gemini.", "user": false }); }
    if holding() { let until = held_until(); return json!({ "until": until, "at": until.and_then(crate::schedules::clock) }); }
    let busy = RUN.lock().unwrap().iter().flatten().find(|r| r.chat != chat && r.worker.is_none()).map(|r| r.chat.clone());
    busy.and_then(|busy| store::chat_title(&busy)).map_or(Value::Null, |title| json!({ "chat": title }))
}

fn ordered_items(chats: &[store::Row]) -> Vec<(&store::Row, &Queued)> {
    let mut items: Vec<_> = chats.iter().flat_map(|c| c.input.queue.iter().map(move |item| (c, item))).collect();
    items.sort_by_key(|(_, item)| item.order);
    items
}

#[tauri::command]
pub fn queue_list(webview: tauri::Webview) -> Result<Value, String> {
    attach::main_only(&webview)?;
    Ok(queue_snapshot())
}

pub(super) fn queue_snapshot() -> Value {
    let runs = RUN.lock().unwrap();
    let holds: BTreeMap<_, _> = runs.iter().flatten().filter_map(|r| r.folder.notice.as_ref().map(|line| (&r.chat, line))).collect();
    store::inspect_chats(|chats, pause| {
        let items: Vec<_> = ordered_items(chats).into_iter().enumerate().map(|(i, (c, q))| json!({
            "id": q.id, "chat": c.id, "title": c.title, "project": c.project, "kind": q.kind,
            "preview": q.wake().map_or_else(|| q.text.chars().take(160).collect(), wake::lines), "position": i + 1, "config": q.config, "wake": q.wake().is_some(),
            "paused": c.input.paused(),
            "attachment_names": q.attachments.iter().map(attach::QueuedFile::name).collect::<Vec<_>>(),
        })).collect();
        // The chats that wait for the user to say whether a message arrived.
        let unclear: Vec<_> = chats.iter().filter(|c| c.unresolved.is_some()).map(|c| &c.id).collect();
        json!({ "items": items, "paused": pause, "unclear": unclear, "held_until": held_until(), "held": holding(), "holds": holds })
    })
}

pub(super) fn enqueue_send(app: &AppHandle, t: NewTurn, mentions: Vec<String>, runs: &mut [Option<Run>; PAGES]) -> Result<Value, String> {
    enqueue_with_title(app, t, mentions, runs, (None, None), None)
}

pub(super) fn enqueue_with_title(
    app: &AppHandle, t: NewTurn, mentions: Vec<String>, runs: &mut [Option<Run>; PAGES],
    // The title and the id that a new chat gets, when the caller has them.
    (requested_title, fresh): (Option<&str>, Option<&str>), background: Option<BackgroundOrigin>,
) -> Result<Value, String> {
    if RESTARTING.load(Ordering::Relaxed) { return Err("Wait for the account change or restart before queueing a message.".into()); }
    if t.text.len() > TEXT_LIMIT { return Err("Queued messages can contain up to 120,000 bytes. Attach longer text as a file.".into()); }
    check_queued_text(&t.text)?;
    let existing = t.chat.as_deref().map(|id| store::chat(id).ok_or("That chat no longer exists.")).transpose()?;
    let project = existing.as_ref().map_or(t.project.as_str(), |c| c.project.as_str());
    if workspace_mutating(project) { return Err(WORKSPACE_BUSY.into()); }
    // A new chat without a project gets its id and folder now (as in `start_turn`).
    let reserved = (existing.is_none() && project == store::PLAIN).then(store::reserve_plain_chat).transpose()?;
    let chat_id = t.chat.as_deref().or(reserved.as_ref().map(store::Reservation::id));
    let p = store::workspace_project(project, chat_id)?;
    let root = crate::files::workspace_root(project, chat_id)?;
    // The id another program already knows the new chat by.
    let named = fresh.filter(|_| chat_id.is_none()).map(store::reserve_chat).transpose()?;
    let chat_id = chat_id.or(named.as_ref().map(store::Reservation::id));
    crate::files::validate_mentions(&root, &mentions)?;
    let mut item = Queued::new(t.text, Kind::Message, Config { mode: t.mode, level: t.level, permission: Some(t.permission) });
    item.confirmed_media = t.confirmed_media;
    item.background = background;
    bind_model(&mut item.config, &models())?;
    item.mentions = mentions;
    let account = crate::accounts::active_id(app);
    item.account = Some(account.clone());
    let id = item.id.clone();
    let active = active_chats(runs);
    let (chat, _) = attach::claim(&t.files, |files| {
        let name = if !item.text.trim().is_empty() { item.text.as_str() }
            else { files.first().map_or("Mentioned files", |a| a.name.as_str()) };
        let title = title(name);
        item.attachments = files.iter().map(attach::QueuedFile::save).collect::<Result<_, _>>()?;
        store::enqueue_message(chat_id, &active, &p, &title, &account, |c| {
            if c.parent.is_some() || c.harness_run.is_some() || c.archived { return Err("Open a regular, unarchived chat to queue a message.".into()); }
            if c.input.queue.len() + c.input.steering.len() >= QUEUE_LIMIT {
                return Err("The message queue is full. Edit or remove a queued message first.".into());
            }
            if let Some(title) = requested_title.filter(|_| t.chat.is_none()) { c.rename(title)?; }
            c.start_mode(t.permission, item.background.is_some());
            c.input.queue.push(item);
            Ok(())
        })
    })?;
    if let Some(r) = runs.iter_mut().flatten().find(|r| r.chat == chat) { r.has_input = true; }
    if let Some(c) = store::chat(&chat) { emit_input(app, &chat, &c.input); }
    queue_changed(app);
    Ok(json!({ "chat": chat, "queued": id }))
}

pub(super) fn bind_model(config: &mut Config, menu: &Value) -> Result<(), String> {
    let selected = menu["modes"].as_array().into_iter().flatten().find(|m|
        config.mode.as_deref().map_or(m["on"] == true, |mode| m["label"] == mode));
    if config.mode.is_none() {
        config.mode = selected.and_then(|m| m["label"].as_str()).map(str::to_owned);
    }
    if config.mode.is_none() { return Err("Choose a model before queueing the message.".into()); }
    if config.level.is_none() {
        config.level = selected.and_then(|m| m["levels"].as_array()).into_iter().flatten()
            .find(|l| l["on"] == true).and_then(|l| l["label"].as_str()).map(str::to_owned);
    }
    Ok(())
}

#[derive(Clone)]
struct Dispatch {
    chat: String,
    project: String,
    account: String,
    archived: bool,
    item: Queued,
}

impl Dispatch {
    /// Its own chat still answers, or it waits for all of that chat's work.
    fn waits_for_own(&self, runs: &[Option<Run>]) -> bool {
        let all = matches!(self.item.background, Some(BackgroundOrigin::Schedule(_))) && self.item.wake().is_none();
        runs.iter().flatten().any(|r| r.chat == self.chat || all && apart::family(r) == self.chat)
    }

    fn next_turn(&self, files: Vec<attach::Attachment>) -> Result<NewTurn, String> {
        if matches!(self.item.background, Some(BackgroundOrigin::Bridge)) {
            #[cfg(windows)]
            let bridge = crate::api::bridge_settings();
            #[cfg(not(windows))]
            let bridge = (false, false);
            self.item.check_bridge_permission(bridge)?;
            if !crate::connected::owns(&self.chat, &self.item.id) { return Err("The program that sent this message disconnected.".into()); }
        }
        if matches!(self.item.kind, Kind::Message | Kind::Steer) {
            check_queued_text(&self.item.text)?;
        }
        let permission = self.item.config.permission.ok_or("This queued permission mode is no longer available.")?;
        if let Some(BackgroundOrigin::Schedule(id)) = &self.item.background {
            crate::schedules::check_dispatch(id, &self.chat, &self.item.id, permission)?;
        }
        let mode = self.item.config.mode.clone().filter(|m| !m.trim().is_empty())
            .ok_or("Remove and send this message again with an observed model.")?;
        Ok(NewTurn {
            chat: Some(self.chat.clone()), project: self.project.clone(), text: self.item.text.clone(),
            files: vec![], media: files, mode: Some(mode), level: self.item.config.level.clone(),
            permission, worker: None, confirmed_media: self.item.confirmed_media.clone(), resend: None,
        })
    }

    fn check_files(&self) -> Result<Vec<attach::Attachment>, String> {
        if self.archived { return Err("Unarchive the chat or remove its queued message.".into()); }
        let root = crate::files::workspace_root(&self.project, Some(&self.chat))?;
        if self.item.files.is_empty() && self.item.attachments.is_empty() { return Ok(vec![]); }
        let ignores = crate::agent_files::ProjectIgnores::new(&root);
        self.item.files.iter().map(|f| tools::project_media(&root, f, &ignores).map_err(|e| format!("{f}: {e}")))
            .chain(self.item.attachments.iter().map(|file| file.open(&root))).collect()
    }
}

#[cfg(test)]
#[test]
fn queued_bridge_turn_obeys_current_settings() {
    let mut item = Queued::new("plan a change".into(), Kind::Message,
        Config { permission: Some(Permission::FullAccess), mode: None, level: None });
    assert!(item.check_bridge_permission((false, false)).is_ok());
    item.background = Some(BackgroundOrigin::Bridge);
    assert!(item.check_bridge_permission((true, true)).is_ok());
    assert!(item.check_bridge_permission((true, false)).is_err());
    assert!(item.check_bridge_permission((false, true)).is_err());
}

#[cfg(test)]
fn select_next(chats: &[store::Row], pause: Option<&str>) -> Option<Dispatch> { waiting(chats, pause).next() }

/// The messages that only wait for running turns, in order.
fn waiting<'a>(chats: &'a [store::Row], pause: Option<&'a str>) -> impl Iterator<Item = Dispatch> + 'a {
    ordered_items(chats).into_iter().filter(move |(c, item)| {
        c.unresolved.is_none() && ((pause.is_none() && c.input.paused().is_none()) || c.input.ready_answer.as_deref() == Some(&item.id))
    }).map(|(c, item)| Dispatch {
        chat: c.id.clone(), project: c.project.clone(), archived: c.archived,
        account: item.account.clone().unwrap_or_else(|| c.account_id.clone()), item: item.clone(),
    })
}

/// Only the first message of each chat may go. A busy chat cannot block another.
fn next_ready(runs: &[Option<Run>]) -> Option<Dispatch> {
    let mut seen = BTreeSet::new();
    store::inspect_chats(|chats, pause| waiting(chats, pause).find(|next|
        seen.insert(next.chat.clone()) && !next.waits_for_own(runs) && !workspace_mutating(&next.project)))
}

pub(super) fn message_ready(runs: &[Option<Run>]) -> bool {
    !holding() && next_ready(runs).is_some()
}

#[cfg(test)]
pub(crate) fn ready_for_test(chats: &[store::Row], pause: Option<&str>) -> bool { select_next(chats, pause).is_some() }
#[cfg(test)]
pub(crate) fn move_for_test(chat: &str, id: &str, before: Option<(&str, &str)>) -> Result<Vec<String>, String> { move_queued(chat, id, before) }

type PageGuard = tokio::sync::MutexGuard<'static, ()>;

enum Admission {
    Idle,
    Maintenance(Page),
    /// `main`: unless another chat works there.
    Ready { next: Box<Dispatch>, main: Option<PageGuard> },
}

fn admission(runs: &[Option<Run>; PAGES]) -> Admission {
    if holding() || RESTARTING.load(Ordering::Relaxed) || crate::relay::setup_running() || ready().is_err() {
        return Admission::Idle;
    }
    admit_next(runs)
}

fn admit_next(runs: &[Option<Run>; PAGES]) -> Admission {
    let next = next_ready(runs);
    let Some(next) = next else { return Admission::Idle; };
    let main = if runs[Page::MAIN.i()].is_none() {
        let Ok(main) = engine_lock(Page::MAIN).try_lock() else { return Admission::Maintenance(Page::MAIN); };
        Some(main)
    } else { None };
    // An extra page linking in the background must not hold up a different,
    // ready entry. The run lock and relay_ready protect the actual selection.
    Admission::Ready { next: Box::new(next), main }
}

pub(super) async fn run_queue(app: AppHandle) {
    let mut next_wake = None;
    loop {
        let wake_due = async {
            match next_wake { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending().await }
        };
        // Also one whose time is over already: it passed while this worked or the computer slept, and only `end_hold`
        // lets the subagents go on.
        let ends = HOLD.lock().unwrap().as_ref().and_then(|h| h.until);
        match ends {
            Some(until) => {
                let wait = (until + reset_margin()).saturating_sub(store::now());
                tokio::select! {
                    _ = QUEUE_WAKE.notified() => {}
                    () = wake_due => {}
                    _ = tokio::time::sleep(std::time::Duration::from_millis(wait)) => end_hold(&app, until),
                }
            }
            None => tokio::select! {
                _ = QUEUE_WAKE.notified() => {}
                () = wake_due => {}
            },
        }
        loop {
            let away = answer_for_away();
            next_wake = wake::pass(&app).into_iter().chain(away).min();
            attention_changed(&app);
            let check = admission(&RUN.lock().unwrap());
            let next = match check {
                Admission::Idle => break,
                Admission::Maintenance(page) => {
                    drop(engine_lock(page).lock().await);
                    continue;
                }
                Admission::Ready { next, main } => {
                    drop(main);
                    *next
                }
            };
            let checked = next.clone();
            let files = tauri::async_runtime::spawn_blocking(move || checked.check_files()).await
                .map_err(|e| e.to_string()).and_then(|r| r);
            match dispatch_step(&app, next, files) {
                DispatchStep::Advance => {}
                DispatchStep::Stop => break,
                DispatchStep::RetryAfter(wait) => {
                    let at = tokio::time::Instant::now() + wait;
                    next_wake = Some(next_wake.map_or(at, |cur| cur.min(at)));
                    break;
                }
            }
        }
    }
}

enum DispatchStep { Advance, Stop, RetryAfter(Duration) }

fn schedule_refuses(item: &Queued, chat: &str) -> bool {
    let (Some(BackgroundOrigin::Schedule(id)), Some(permission)) = (&item.background, item.config.permission) else { return false };
    crate::schedules::check_dispatch(id, chat, &item.id, permission).is_err()
}

/// Tests only: offer the queue's head to `dispatch` as `run_queue` does (no files). `None` when
/// nothing is ready; else whether the queue stops there.
#[cfg(test)]
pub(crate) fn dispatch_head(app: &AppHandle) -> Option<bool> {
    wake::pass(app);
    let next = match admission(&RUN.lock().unwrap()) {
        Admission::Ready { next, .. } => *next,
        _ => return None,
    };
    Some(!matches!(dispatch_step(app, next, Ok(vec![])), DispatchStep::Advance))
}

/// Check the head again after file work. Only the same item, still eligible, can claim the page.
fn dispatch_step(app: &AppHandle, checked: Dispatch, files: Result<Vec<attach::Attachment>, String>) -> DispatchStep {
    let mut runs = RUN.lock().unwrap();
    let (next, engine) = match admission(&runs) {
        Admission::Idle => return DispatchStep::Stop,
        Admission::Maintenance(_) => return DispatchStep::Advance,
        Admission::Ready { next, main } => (next, main),
    };
    if (next.item.id.as_str(), &next.item.files, next.archived, &next.project, &next.account)
        != (checked.item.id.as_str(), &checked.item.files, checked.archived, &checked.project, &checked.account) {
        return DispatchStep::Advance;
    }
    let item = &next.item;
    let start = files.map_err(Refused::Fail).and_then(|files| {
        if next.account != crate::accounts::active_id(app) {
            return Err(Refused::Fail("Switch back to the Google account that queued this message.".into()));
        }
        let turn = next.next_turn(files).map_err(Refused::Fail)?;
        start_turn_with_mentions(app, turn, Pick::User, &mut runs, Some(&item.id), item.mentions.clone())
    });
    match start {
        Ok(mut started) => {
            started.engine = engine.map(|guard| Engine::new(Page::MAIN, guard));
            apart::started(&next.chat);
            // Words the app's user wrote into a reply that ended first: the same task goes on in that app.
            let continuation = item.wake().is_some() || item.kind == Kind::Answer || crate::connected::is_steer(&next.chat, &item.id);
            if matches!(item.background, Some(BackgroundOrigin::Bridge)) || continuation {
                crate::connected::started(&next.chat, started.turn);
            } else { crate::connected::sent_here(&next.chat); }
            let _ = app.emit_to("main", "chat-started", json!({
                "chat": next.chat, "turn": started.turn, "reply": started.msg, "id": item.id,
                "text": item.text, "permission": item.config.permission, "mode": item.config.mode, "level": item.config.level,
                "wake": item.wake().is_some(), "answer": item.kind == Kind::Answer,
            }));
            if let Some(news) = item.wake() { wake::went(&next.chat, news); }
            else if item.is_users() || matches!(item.background, Some(BackgroundOrigin::Bridge)) { wake::user_wrote(&next.chat, started.turn); }
            // A subagent's question that moved into this reply (`start_turn`): the UI knows the reply only now.
            show_ask_in(&*runs, started.page);
            if let Some(c) = store::chat(&next.chat) { emit_input(app, &next.chat, &c.input); }
            queue_changed(app);
            spawn_turn(drive(app.clone(), started, None));
            agents::wake(); // subagents that let this message go first
            DispatchStep::Stop
        }
        Err(Refused::Wait(_)) => DispatchStep::RetryAfter(Duration::from_secs(2)),
        // A schedule paused, deleted or lowered while its run was on its way here: the run is
        // withdrawn, as Pause, Delete and Edit do, and the other queued messages go on.
        Err(Refused::Fail(_)) if schedule_refuses(item, &next.chat) => {
            if let Err(err) = take_queued(&next.chat, &item.id) { store_failed(app, &err); }
            DispatchStep::Advance
        }
        // Nobody asked for a wake to go now, so one that cannot start holds up no other message: its news
        // waits in the chat, which says so.
        Err(Refused::Fail(e)) if item.wake().is_some() => {
            crate::log::add(format!("queue: background work could not go on by itself ({e})"));
            wake::refused(&next.chat);
            // Out of the queue now, or the next look finds it there again at once (a full disk).
            if store::update_chat_atomic(&next.chat, |c| { c.input.set_wake(None); Ok(()) }).is_err() {
                DispatchStep::Stop
            } else {
                DispatchStep::Advance
            }
        }
        Err(Refused::Fail(e)) => {
            crate::schedules::turn_status(&next.chat, Some(&item.id), "failed");
            if let Err(err) = update(&next.chat, |c| {
                c.input.finish(Some(&e));
                Ok(())
            }) {
                store::hold_queue(&next.chat);
                store_failed(app, &err);
            } else if let Some(c) = store::chat(&next.chat) {
                emit_input(app, &next.chat, &c.input);
            }
            crate::notifications::show(app, &next.chat, crate::notifications::Event::Failed(&e));
            queue_changed(app);
            DispatchStep::Advance
        }
    }
}

/// The message that brings the files Gemini asked to see.
/// Plain text: the chat shows it as the user's message, which is not Markdown.
fn media_text(files: &[String]) -> String { format!("{BRINGS}{}. Continue the task.", files.join(", ")) }
const ANSWERS: &str = "My response to your request:";
/// A message that the app wrote: files Gemini asked to see, or the user's answer to a card. The same task goes on with it.
pub(super) fn from_app(text: &str) -> bool { text.starts_with(BRINGS) || text.contains(ANSWERS) }
const BRINGS: &str = "Here are the files you asked to see with view_media: ";

/// So many of these messages go out in a row. Each one costs a reply, so then the user has the word.
const MEDIA_IN_A_ROW: usize = 3;

/// Why a file does not go to Gemini with a message of the app: it has this very file, or the app has sent files
/// again and again and the user has not said anything.
fn no_more_media(c: &store::Chat, path: &str, changed: Option<u64>) -> Option<String> {
    // What a message with a wake says came from background work, so it is not a word of the user either.
    let sent = c.messages.iter().rev().filter(|m| m.role == "user" && m.wake.is_empty())
        .take_while(|m| m.text.starts_with(BRINGS) && !m.files.is_empty()).count();
    if sent >= MEDIA_IN_A_ROW {
        return Some(format!("The app has sent you files {MEDIA_IN_A_ROW} times in a row without a word from the user, so no more go out now. Call view_media with a question instead, or end your reply and tell the user what you still need to see."));
    }
    if c.detached.is_some() { return None; } // A new conversation, which has none of them.
    let here = &c.messages[c.segment_start()..];
    let name = path.rsplit('/').next().unwrap_or(path);
    let asked = here.iter().enumerate().flat_map(|(i, m)| m.tools.iter().map(move |t| (i, t)))
        .filter(|(_, t)| t["name"] == "view_media" && t["ok"] == true && t["args"]["attach"] == true && t["args"]["path"].as_str().is_some_and(|p| same_path(p, path)));
    asked.into_iter().any(|(i, t)| {
        // It did arrive, and nobody has written the file since.
        here[i + 1..].iter().any(|m| m.role == "user" && m.files.iter().any(|f| f["name"] == name))
            && t["time"].as_u64().zip(changed).is_some_and(|(then, changed)| changed < then)
    }).then(|| "This file came with an earlier message of this conversation and has not changed since. Look at it there, or call view_media with a question about it.".into())
}

fn same_path(a: &str, b: &str) -> bool { a.replace('\\', "/").trim_start_matches("./") == b.trim_start_matches("./") }

/// view_media, after the file was checked: Gemini's page takes no input during a reply, so the file
/// goes with the next message. Every file asked for in a turn goes in one message, before the
/// user's queued messages, so Gemini can carry on where it stopped.
pub fn queue_media(dest: &Dest, file: &Value) -> Result<Value, String> {
    if dest.worker.is_some() {
        return Err(MEDIA_ROOT_ONLY.into());
    }
    let path = file["path"].as_str().ok_or("path is missing.")?.replace('\\', "/");
    let mut runs = RUN.lock().unwrap();
    let r = runs.iter_mut().flatten().find(|r| r.turn == dest.turn).ok_or("That reply has already finished.")?;
    if r.stop {
        return Err(STOPPED.into());
    }
    let config = Config::from(&*r);
    let changed = std::fs::metadata(r.project.join(&path)).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
    update(&r.chat, |c| {
        if let Some(why) = no_more_media(c, &path, changed) { return Err(why); }
        let queue = &mut c.input.queue;
        let i = match queue.iter().position(|q| q.kind == Kind::Media) {
            Some(i) => i,
            None if queue.len() + c.input.steering.len() >= QUEUE_LIMIT => {
                return Err("The user's message queue is full, so the file cannot be added. Ask the user to attach it.".into());
            }
            None => {
                queue.push(Queued::new(String::new(), Kind::Media, config));
                queue.len() - 1
            }
        };
        let item = &mut queue[i];
        if !item.files.contains(&path) {
            if item.files.len() >= MEDIA_LIMIT {
                return Err(format!("Up to {MEDIA_LIMIT} files go with one message. Ask for the others after these arrive."));
            }
            item.files.push(path.clone());
            item.text = media_text(&item.files);
        }
        Ok(())
    })?;
    r.has_input = true;
    if let Some(app) = app() { queue_changed(&app); }
    Ok(json!({ "path": path, "name": file["name"], "bytes": file["bytes"],
        "note": "The app queued this file for upload after your reply ends and the queue can send it. End this reply now by saying what you will check; do not describe the file before it arrives." }))
}

/// "Add to my message": the files Gemini asked to see leave the queue for the composer, where the
/// user can write a message with them.
#[tauri::command]
pub async fn chat_media_take(webview: tauri::Webview, chat: String, id: String) -> Result<Value, String> {
    attach::main_only(&webview)?;
    let page = attach::draft_page();
    tokio::task::spawn_blocking(move || take_media(&chat, &id, page)).await.map_err(|e| e.to_string())?
}

fn take_media(chat: &str, id: &str, page: u64) -> Result<Value, String> {
    let c = store::chat(chat).ok_or("That chat no longer exists.")?;
    let item = c.input.queue.iter().find(|q| q.id == id && q.kind == Kind::Media).ok_or("Those files are no longer waiting.")?;
    let root = crate::files::workspace_root(&c.project, Some(chat))?;
    let ignores = crate::agent_files::ProjectIgnores::new(&root);
    // A file that is gone or no longer allowed leaves the queue; one the composer has no room for stays.
    let (mut files, mut paths, mut refused, mut done) = (vec![], vec![], vec![], vec![]);
    for f in &item.files {
        match tools::project_media(&root, f, &ignores) {
            Ok(a) => {
                files.push(a);
                paths.push(f.clone());
            }
            Err(e) => { refused.push(json!(format!("{f}: {e}"))); done.push(f.clone()); }
        }
    }
    // Claim against the same queue item after validation, with neither side changed on save failure.
    let _runs = RUN.lock().unwrap();
    let (files, full) = attach::add_media(files, page, |added| {
        done.extend(paths.into_iter().take(added.len()));
        store::update_chat_atomic(chat, |c| {
            let i = c.input.queue.iter().position(|q| q.kind == Kind::Media && q.id == id && q.files == item.files)
                .ok_or("Those files changed or are no longer waiting.")?;
            let q = &mut c.input.queue[i];
            q.files.retain(|f| !done.contains(f));
            if q.files.is_empty() {
                c.input.queue.remove(i);
            } else {
                q.text = media_text(&q.files);
            }
            c.input.clear_empty_pause();
            Ok(())
        })
    })?;
    if full { refused.push(json!(format!("Gemini takes up to {MEDIA_LIMIT} files per message."))); }
    if let Some(c) = store::chat(chat) {
        if let Some(app) = app() {
            emit_input(&app, chat, &c.input);
            queue_changed(&app);
        }
    }
    Ok(json!({ "files": files, "refused": refused }))
}

/// `tokens`: what the call and its result add to the conversation before any steering.
pub(super) fn record_tool(dest: &Dest, ev: &mut Value, result: &mut Value, rpc_id: &Value, mut tokens: u64,
                          text: Option<(Value, Option<Value>)>) -> Result<(), String> {
    let mut recorded = ev.clone();
    // What the user wrote to a subagent waits in its record (agents/words.rs).
    let words = dest.worker.as_ref().map(|w| crate::agents::words::unread(&w.job));
    // The output of the user's own commands goes with their next message, and this is one.
    let bangs = words.is_none().then(|| store::read_chat(&dest.chat, |c| (!c.input.steering.is_empty() && c.pending_bangs.iter().any(|b| b.included)).then(|| (c.project.clone(), c.pending_bangs.clone()))))
        .flatten().flatten().and_then(|(project, bangs)| super::bang_context(&bangs, &crate::files::workspace_root(&project, Some(&dest.chat)).ok()?).map(|text| (bangs, text)));
    let augmented = update(&dest.chat, |c| {
        let steered: Vec<_> = match &words {
            Some(words) => words.iter().map(|w| json!({ "id": w.id, "text": w.text })).collect(),
            None => c.input.steering.iter().map(|q| json!({ "id": q.id, "text": q.text })).collect(),
        };
        // A plain value (an MCP server's own answer) has no place for a key, as in the notices path.
        let mut candidate = if result.is_object() { result.clone() } else { json!({ "result": result.clone() }) };
        candidate["userSteering"] = json!({ "message": "Messages from the user that arrived during this turn.", "messages": steered });
        if let Some((_, text)) = &bangs { candidate["userSteering"]["local_commands"] = json!(text); }
        let wire = json!({ "jsonrpc": "2.0", "id": rpc_id, "result": crate::server::tool_result(&candidate, ev["ok"] != true) });
        let fits = wire.to_string().len() <= crate::relay::REPLY_LIMIT;
        if fits {
            recorded["steered"] = json!(steered);
            c.input.steering.clear();
            for bang in bangs.iter().flat_map(|(bangs, _)| bangs).filter(|b| b.included) {
                for had in c.pending_bangs.iter_mut().filter(|b| b.id == bang.id) { (had.included, had.told) = (false, true); }
            }
            c.pending_bangs.retain(|b| b.later || !b.told);
            tokens += crate::tokens::byte_estimate(candidate["userSteering"].to_string().len() as u64 + 18);
        }
        let reply = c.reply(&dest.msg)?;
        reply.tools.push(recorded.clone());
        reply.add_tokens(tokens);
        if let Some(text) = text { reply.keep_text(text); }
        Ok(fits.then_some(candidate))
    })?;
    *ev = recorded;
    if let Some(candidate) = augmented {
        *result = candidate;
        if let (Some(w), Some(words)) = (&dest.worker, &words) { crate::agents::words::heard(&w.job, words); }
    }
    Ok(())
}

pub fn steering_pending(dest: &Dest) -> bool {
    RUN.lock().unwrap().iter().flatten().any(|r| r.turn == dest.turn && r.steering && !r.stop)
}

/// Tests only: queue a message behind the running turn `turn`, as `chat_queue` does (chat/scenarios.rs).
#[cfg(test)]
pub(crate) fn queue_message(turn: u64, text: &str) -> Result<String, String> {
    enqueue(turn, Some(text.into()), Kind::Message, None)
}

/// Tests only: steer the running turn, as the composer's Steer does through `chat_steer`.
#[cfg(test)]
pub(crate) fn steer_message(turn: u64, text: &str) -> Result<String, String> {
    enqueue(turn, Some(text.into()), Kind::Steer, None)
}

/// Tests only: approve (`permission`) or keep planning (`None`, with feedback) on the chat's open
/// plan card, as `chat_plan_decide` does (chat/scenarios.rs).
#[cfg(test)]
pub(crate) fn decide_open_plan(chat: &str, permission: Option<Permission>, feedback: Option<String>) -> Result<&'static str, String> {
    let result = plan_result(permission, feedback, None)?;
    let mut runs = RUN.lock().unwrap();
    let request = store::chat(chat).and_then(|c| c.input.request).ok_or("No open request.")?;
    if !matches!(request.prompt, Prompt::Plan { .. }) {
        return Err("That request is not a plan.".into());
    }
    resolve(&mut runs, chat, request, result, permission)
}

/// Tests only: mark the chat's open manual step done or skipped, as `chat_step_decide` does.
#[cfg(test)]
pub(crate) fn decide_open_step(chat: &str, done: bool) -> Result<&'static str, String> {
    let mut runs = RUN.lock().unwrap();
    let id = store::chat(chat).and_then(|c| c.input.request).ok_or("No open request.")?.id;
    decide_step(&mut runs, chat, &id, if done { StepDecision::Done } else { StepDecision::Skip })
}

/// Tests only: whether the chat has an open card request (chat/scenarios.rs).
#[cfg(test)]
pub(crate) fn has_open_request(chat: &str) -> bool {
    store::chat(chat).is_some_and(|c| c.input.request.is_some())
}

/// Tests only: which request the chat has open.
#[cfg(test)]
pub(crate) fn open_request_id(chat: &str) -> Option<String> {
    store::chat(chat)?.input.request.map(|r| r.id)
}

/// Tests only: answer the chat's open question card with these option indexes, one per question,
/// as the user's click does through `chat_answer` (chat/scenarios.rs).
#[cfg(test)]
pub(crate) fn answer_open_question(chat: &str, options: Vec<Vec<usize>>) -> Result<&'static str, String> {
    let mut runs = RUN.lock().unwrap();
    let request = store::chat(chat).and_then(|c| c.input.request).ok_or("No open request.")?;
    let Prompt::Question { questions } = &request.prompt else {
        return Err("That request is not a question.".into());
    };
    let answers = options.into_iter().map(|options| Answer { options, other: None }).collect();
    let result = question_result(questions, answers)?;
    resolve(&mut runs, chat, request, result, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_limit_hold_waits_for_geminis_own_reset_time() {
        let now = 1_000_000;
        let usage = |cur: Value, week: Value| json!({ "current": cur, "weekly": week });
        let full = |at: u64| json!({ "used": 100, "reset_at": at });
        let open = json!({ "used": 40, "reset_at": now + 5 });
        assert_eq!(limit_reset(&usage(full(now + 3_600_000), open.clone()), now), Some(now + 3_600_000));
        // Both pools full: the later reset is when messages can go.
        assert_eq!(limit_reset(&usage(full(now + 10), full(now + 99_000)), now), Some(now + 99_000));
        // No pool full (a single model's limit), a past, missing or far-off time: no hold, the queue pauses.
        assert_eq!(limit_reset(&usage(open.clone(), open.clone()), now), None);
        assert_eq!(limit_reset(&usage(full(now - 1), open.clone()), now), None);
        assert_eq!(limit_reset(&usage(json!({ "used": 100 }), open.clone()), now), None);
        assert_eq!(limit_reset(&usage(full(now + 9 * 24 * 3_600_000), open.clone()), now), None);
        assert_eq!(limit_reset(&usage(full(now + 10), json!({ "used": 100, "reset_at": null })), now), None);
        assert_eq!(limit_reset(&Value::Null, now), None);
        // A hold stands while its time is unknown, and until a minute past the reset.
        assert!(Hold { until: None, asks: false }.stands(now));
        assert!(Hold { until: Some(now), asks: false }.stands_with(now + RESET_MARGIN_MS - 1, RESET_MARGIN_MS));
        assert!(!Hold { until: Some(now), asks: false }.stands_with(now + RESET_MARGIN_MS, RESET_MARGIN_MS));
    }

    #[test]
    fn queued_user_text_requires_media_commands_to_use_confirmation() {
        assert!(bounded(&"x".repeat(35 * 1024), TEXT_LIMIT));
        assert!(!bounded(&"x".repeat(TEXT_LIMIT + 1), TEXT_LIMIT));
        for text in ["/imagine", "  /IMAGINE\tline", "/Video\nscene", "/video\u{00a0}scene", "/Music lo-fi", "/DeepResearch toml crates"] {
            assert!(check_queued_text(text).unwrap_err().contains("confirm media generation"));
            assert!(enqueue(0, Some(text.into()), Kind::Message, None).unwrap_err().contains("confirm media generation"));
        }
        for text in ["", "/imagined", "/video-edit scene", "Explain /video", "/musical", "/deepresearcher"] {
            check_queued_text(text).unwrap();
        }
        let dispatch = Dispatch {
            chat: "chat".into(), project: "project".into(), account: "account".into(), archived: false,
            item: Queued::new("/Video sunset".into(), Kind::Message, Config { mode: Some("Model".into()), level: None, permission: Some(Permission::Ask) }),
        };
        assert!(matches!(dispatch.next_turn(vec![]), Err(error) if error.contains("confirm media generation")));
    }

    #[tokio::test]
    async fn global_queue_keeps_fifo_binding_and_restart_pause() {
        static IDLE: [Option<Run>; PAGES] = [const { None }; PAGES];
        let _runs = super::super::tests::RUNS.lock().await;
        let _store = store::TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("chats.json");
        store::load(path.clone()).unwrap();
        let a = store::add_project(dir.0.display().to_string());
        let second = dir.0.join("second");
        std::fs::create_dir(&second).unwrap();
        let b = store::add_project(second.display().to_string());
        let chat_a = store::start_turn(None, &[], None, &a.id, "Older chat", [store::Message::default(), store::Message::default()], None).unwrap();
        let enqueue = |chat: Option<&str>, project: &store::Project, model: &str, level: &str, permission| {
            let item = Queued::new(model.into(), Kind::Message, Config { mode: Some(model.into()), level: Some(level.into()), permission: Some(permission) });
            let id = item.id.clone();
            let chat = store::enqueue_message(chat, &[], project, model, "saved-account", |c| {
                c.input.queue.push(item);
                Ok(())
            }).unwrap();
            (chat, id)
        };
        let (chat_b, first) = enqueue(None, &b, "Model B", "High", Permission::Plan);
        let (_, second_id) = enqueue(Some(&chat_a), &a, "Model A", "Low", Permission::AcceptEdits);
        let (_, third) = enqueue(Some(&chat_b), &b, "Model C", "Low", Permission::Ask);
        let order = || store::inspect_chats(|chats, _| ordered_items(chats).iter().map(|(_, q)| q.id.clone()).collect::<Vec<_>>());
        assert_eq!(order(), [first.clone(), second_id.clone(), third]);
        assert!(store::chat(&chat_b).unwrap().messages.is_empty(), "a queued first send creates only the chat and its input");
        assert!(background_busy(&*RUN.lock().unwrap(), &chat_b, true));
        assert!(!background_busy(&*RUN.lock().unwrap(), "missing-chat", true));

        let maintenance = engine_lock(Page::MAIN).try_lock().unwrap();
        assert!(matches!(admit_next(&IDLE), Admission::Maintenance(Page::MAIN)));
        drop(maintenance);
        let Admission::Ready { next, main } = admit_next(&IDLE) else { panic!("the first item should take the free engine"); };
        assert_eq!(next.item.id, first);
        assert_eq!(next.account, "saved-account");
        let turn = next.next_turn(next.check_files().unwrap()).unwrap();
        assert_eq!((turn.chat, turn.project), (Some(chat_b.clone()), b.id.clone()));
        assert_eq!((turn.mode.as_deref(), turn.level.as_deref(), turn.permission), (Some("Model B"), Some("High"), Permission::Plan));
        drop(main);

        finish(&Run { stop: true, has_input: false, chat: "different-chat".into(), ..super::super::tests::run(Permission::Ask) }, false);
        assert!(matches!(admit_next(&IDLE), Admission::Ready { .. }), "stopping one chat leaves the others' messages going");
        assert!(matches!(admit_next(&IDLE), Admission::Ready { next, .. } if next.item.id == first));
        store::load(path).unwrap();
        assert!(matches!(admit_next(&IDLE), Admission::Idle));
        store::resume_queue(None).unwrap();
        assert_eq!(order()[..2], [first, second_id.clone()]);
        assert!(move_chat(&chat_b, &a.id).is_err());
        assert!(organize_archive(&chat_b, true).is_err());
        std::fs::remove_dir(&second).unwrap();
        let head = store::inspect_chats(select_next).unwrap();
        assert!(head.check_files().err().unwrap().contains("folder is missing"));
        store::delete_chat(&chat_b).unwrap();
        let mut next = store::inspect_chats(select_next).unwrap();
        assert_eq!(next.item.id, second_id);
        assert_eq!(next.project, a.id);
        next.item.config = serde_json::from_value(json!({"mode": "Model A", "permission": "retired"})).unwrap();
        assert!(next.next_turn(vec![]).is_err());
    }

    /// A chat deleted (with its subagents' chats) or a project removed while messages wait in their
    /// queues: each waiting message is reported, so its schedule run is cancelled and a local bridge
    /// client waiting on it hears "removed" at once instead of waiting out its 20-minute deadline.
    #[tokio::test]
    async fn deleting_a_chat_or_project_withdraws_its_queued_messages() {
        use tauri::Listener;
        let _runs = super::super::tests::RUNS.lock().await;
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::agent_files::tests::Fixture::new();
        store::load(dir.0.join("chats.json")).unwrap();
        let project = store::add_project(dir.0.display().to_string());
        let chat = |parent: Option<&str>, project: &str| store::start_turn(None, &[], parent, project, "Chat",
            [store::Message::default(), store::Message::default()], None).unwrap();
        let queue = |chat: &str, text: &str| store::update_chat_atomic(chat, |c| Ok(c.input.queue_for_test(text))).unwrap();
        let (parent, other) = (chat(None, &project.id), chat(None, &project.id));
        let child = chat(Some(&parent), &project.id);
        let waiting = [(parent.clone(), queue(&parent, "One")), (child.clone(), queue(&child, "Two"))];
        let kept = queue(&other, "Kept");

        let mut dropped = store::delete_chat(&parent).unwrap();
        dropped.sort();
        let mut expected = waiting.to_vec();
        expected.sort();
        assert_eq!(dropped, expected, "the chat's and its subagent's waiting messages");
        assert!(store::chat(&other).unwrap().input.has_queue_item(&kept), "another chat keeps its queue");

        // What the delete hands to `withdrawn` reaches a bridge client's listener as chat-withdrawn.
        let app = crate::gemini::sim::app();
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = app.listen_any("chat-withdrawn", move |event| { tx.send(event.payload().to_owned()).unwrap(); });
        withdrawn(&app, &dropped);
        app.unlisten(listener);
        let heard: Vec<Value> = rx.try_iter().map(|payload| serde_json::from_str(&payload).unwrap()).collect();
        assert_eq!(heard.len(), 2);
        for (chat, id) in &dropped {
            assert!(heard.contains(&json!({ "chat": chat, "id": id })), "{chat} {id}");
        }

        let removed = store::remove_project(&project.id, || {}).unwrap();
        assert_eq!(removed, [(other, kept)], "a removed project's waiting messages");
    }

    #[tokio::test]
    async fn queue_move_within_and_across_chats() {
        let _runs = super::super::tests::RUNS.lock().await;
        let _store = store::TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("chats.json");
        store::load(path.clone()).unwrap();
        let project = store::add_project(dir.0.display().to_string());
        let new_chat = |title| store::start_turn(None, &[], None, &project.id, title, [store::Message::default(), store::Message::default()], None).unwrap();
        let (a, b) = (new_chat("Chat A"), new_chat("Chat B"));
        let push = |chat: &str, text: &str, kind: Kind| {
            let item = Queued::new(text.into(), kind, Config { mode: Some("Model".into()), level: None, permission: Some(Permission::Ask) });
            let id = item.id.clone();
            store::update_chat_atomic(chat, |c| {
                if kind == Kind::Steer { c.input.steering.push(item) } else { c.input.queue.push(item) }
                Ok(())
            }).unwrap();
            id
        };
        let (a1, a2, b1) = (push(&a, "A1", Kind::Message), push(&a, "A2", Kind::Message), push(&b, "B1", Kind::Message));
        let order = || store::inspect_chats(|chats, _| ordered_items(chats).iter().map(|(_, q)| q.text.clone()).collect::<Vec<_>>());
        let own = |chat: &str| store::chat(chat).unwrap().input.queued_texts().0;
        assert_eq!(order(), ["A1", "A2", "B1"]);

        // Within one chat: A2 before A1.
        assert_eq!(move_queued(&a, &a2, Some((&a, &a1))).unwrap(), std::slice::from_ref(&a));
        assert_eq!(order(), ["A2", "A1", "B1"]);
        assert_eq!(own(&a), ["A2", "A1"], "the chat's own list follows");
        // Across chats: B1 ahead of chat A's messages. It stays in chat B.
        let mut changed = move_queued(&b, &b1, Some((&a, &a2))).unwrap();
        changed.sort();
        let mut both = vec![a.clone(), b.clone()];
        both.sort();
        assert_eq!(changed, both);
        assert_eq!(order(), ["B1", "A2", "A1"]);
        assert_eq!((own(&a), own(&b)), (vec!["A2".to_string(), "A1".into()], vec!["B1".to_string()]));
        // To the end.
        move_queued(&b, &b1, None).unwrap();
        assert_eq!(order(), ["A2", "A1", "B1"]);
        // To its own place, and the last one to the end: nothing changes.
        assert!(move_queued(&a, &a1, Some((&a, &a1))).unwrap().is_empty());
        assert!(move_queued(&b, &b1, None).unwrap().is_empty());
        assert_eq!(order(), ["A2", "A1", "B1"]);
        // Unknown ids, targets and chats.
        assert_eq!(move_queued(&a, "gone", None).unwrap_err(), "That message is no longer waiting: it is being sent or was removed.");
        assert_eq!(move_queued(&a, &a1, Some((&b, "gone"))).unwrap_err(), "The message to move it before is no longer waiting.");
        assert_eq!(move_queued(&a, &a1, Some(("gone", &b1))).unwrap_err(), "The chat to move it before no longer exists.");
        assert_eq!(move_queued("gone", &a1, None).unwrap_err(), "That chat no longer exists.");
        assert_eq!(move_queued(&b, &a1, None).unwrap_err(), "That message is no longer waiting: it is being sent or was removed.", "an id is looked up in its own chat");
        // A steering message, the message being sent and the answer about to go are refused.
        let steer = push(&a, "Steer", Kind::Steer);
        assert_eq!(move_queued(&a, &steer, None).unwrap_err(), "A steering message goes with the turn it was sent to, so it cannot be moved.");
        assert_eq!(move_queued(&b, &b1, Some((&a, &steer))).unwrap_err(), "The message to move it before is no longer waiting.");
        store::update_chat_atomic(&a, |c| { c.input.steering.clear(); Ok(()) }).unwrap();
        store::update_chat_atomic(&a, |c| c.input.claim(&a2)).unwrap();
        assert_eq!(move_queued(&a, &a2, None).unwrap_err(), "That message is no longer waiting: it is being sent or was removed.");
        let answer = push(&b, "Answer", Kind::Answer);
        store::update_chat_atomic(&b, |c| { c.input.ready_answer = Some(answer.clone()); Ok(()) }).unwrap();
        assert_eq!(move_queued(&b, &answer, None).unwrap_err(), "This answer goes out next with its turn, so it cannot be moved.");
        store::update_chat_atomic(&b, |c| { c.input.ready_answer = None; c.input.queue.retain(|q| q.id != answer); Ok(()) }).unwrap();
        assert_eq!(order(), ["A1", "B1"], "refusals change nothing");
        // A paused chat's message moves and stays paused, without blocking unrelated chats.
        store::update_chat_atomic(&b, |c| { c.input.paused = Some("The turn was stopped.".into()); Ok(()) }).unwrap();
        move_queued(&b, &b1, Some((&a, &a1))).unwrap();
        assert_eq!(order(), ["B1", "A1"]);
        assert_eq!(store::chat(&b).unwrap().input.paused(), Some("The turn was stopped."));
        assert_eq!(store::inspect_chats(select_next).unwrap().item.id, a1, "chat B's pause must not block chat A");
        // Resuming only chat A leaves chat B paused; resuming chat B unblocks B1 ahead of A1.
        store::resume_queue(Some(&a)).unwrap();
        assert_eq!(store::chat(&b).unwrap().input.paused(), Some("The turn was stopped."));
        store::resume_queue(Some(&b)).unwrap();
        assert_eq!(store::inspect_chats(select_next).unwrap().item.id, b1, "after Resume the moved message goes first");
        // A global queue pause holds every chat until global Resume.
        store::pause_queue("Stopped.").unwrap();
        assert!(store::inspect_chats(select_next).is_none());
        store::resume_queue(None).unwrap();
        assert_eq!(store::inspect_chats(select_next).unwrap().item.id, b1);
        // The order is saved and kept across a restart.
        store::load(path).unwrap();
        assert_eq!(order(), ["B1", "A1"]);
        let a3 = push(&a, "A3", Kind::Message);
        assert_eq!(order(), ["B1", "A1", "A3"], "a new message still joins the end");
        move_queued(&a, &a3, Some((&b, &b1))).unwrap();
        assert_eq!(order(), ["A3", "B1", "A1"]);
    }

    #[tokio::test]
    async fn tray_counts_saved_questions_and_live_approvals_once_per_chat() {
        let _runs = super::super::tests::RUNS.lock().await;
        let _store = store::TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        store::load(dir.0.join("chats.json")).unwrap();
        let project = store::add_project(dir.0.display().to_string());
        let chat = || store::start_turn(None, &[], None, &project.id, "Chat", [store::Message::default(), store::Message::default()], None).unwrap();
        let (saved, active, idle) = (chat(), chat(), chat());
        store::update_chat_atomic(&saved, |c| {
            c.archived = true;
            c.input.request = Some(Request { id: "q".into(), reply: "r".into(), staged: None, away_at: None, prompt: question(),
                config: Config { mode: None, level: None, permission: Some(Permission::Ask) } });
            Ok(())
        }).unwrap();
        let approval = || vec![Ask {
            version: None,
            id: 1,
            tool: "exec_command".into(),
            args: json!({ "cmd": "git status" }),
            due: Instant::now() + ASK_WINDOW,
            answer: tokio::sync::oneshot::channel().0,
        }];
        {
            let mut runs = RUN.lock().unwrap();
            runs[0] = Some(Run { chat: active.clone(), asks: approval(), ..super::super::tests::run(Permission::Ask) });
            runs[1] = Some(Run { chat: "worker".into(), asks: approval(),
                worker: Some(Worker { job: "job".into(), handle: "agent-1".into(), parent: active.clone(), tools: None, said: 0, copy: None }),
                ..super::super::tests::run(Permission::Ask) });
            runs[2] = Some(Run { chat: idle, asks: approval(), stop: true, ..super::super::tests::run(Permission::Ask) });
        }
        let waiting = || waiting_chats().into_iter().map(|c| c.chat).collect::<std::collections::HashSet<_>>();
        assert_eq!(waiting(), [saved.clone(), active].into_iter().collect());
        *RUN.lock().unwrap() = [const { None }; PAGES];
        assert_eq!(waiting(), [saved].into_iter().collect());
        assert!(waiting_input(false, false, true), "a held account-limit decision counts");
        assert!(!waiting_input(false, false, false));
    }

    fn question_args() -> Value {
        json!({ "questions": json!([{
            "header": "Scope", "question": "Which files?", "multiSelect": true,
            "options": [{ "label": "Docs" }, { "label": "Code", "description": "*Rust* source" }]
        }]).to_string() })
    }

    fn question() -> Prompt {
        Prompt::parse(TOOLS[0], question_args()).unwrap()
    }

    fn card(tool: &str, id: &str, args: &Value) -> Value {
        let (field, label) = match tool {
            "ask_user" => ("questions", "Questions"),
            "step_for_you" => ("step", "Step"),
            _ => ("plan", "Plan"),
        };
        json!({ "instance": id, "tool": tool, "args": [format!("Key: {}",args["key"].as_str().unwrap()),
            format!("{label}: {}", args[field].as_str().map_or_else(|| args[field].to_string(), str::to_owned))] })
    }

    fn observe(tool: &str, card: &Value) -> Result<Option<bool>, String> {
        prepare_card(RUN.lock().unwrap()[0].as_mut().unwrap(), tool, card)
    }

    fn receive(tool: &str, args: Value) -> Result<Value, String> {
        consume(&mut RUN.lock().unwrap(), 7, tool, args, Instant::now())
    }

    fn request_id(chat: &str) -> String {
        store::chat(chat).unwrap().input.request.unwrap().id
    }

    fn response(prompt: &Prompt) -> Value {
        let Prompt::Question { questions } = prompt else {
            panic!("expected question");
        };
        question_result(questions, vec![Answer { options: vec![0, 1], other: Some("Tests".into()) }]).unwrap()
    }

    #[tokio::test]
    async fn manual_step_holds_exact_command_and_survives_restart() {
        let _runs = super::super::tests::RUNS.lock().await;
        let _store = store::TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("chats.json");
        store::load(path.clone()).unwrap();
        let project = store::add_project(dir.0.display().to_string());
        let other = store::add_project(dir.0.join("other").display().to_string());
        let chat = store::start_turn(None, &[], None, &project.id, "test", [store::Message::default(),
            store::Message { id: "m".into(), role: "gemini".into(), ..Default::default() }], None).unwrap();
        RUN.lock().unwrap()[0] = Some(Run { chat: chat.clone(), project: dir.0.clone(), ..super::super::tests::run(Permission::Auto) });

        let tool = "step_for_you";
        let command = "Set-Content 'manual.txt' 'test string'";
        let args = |number, command, expected_file| json!({ "key": format!("m-{number}"), "step":
            format!("\x60\x60 {} \x60\x60", json!({"command": command, "workdir": ".", "expected_files": [expected_file]})) });
        let invalid = args(1, command, "../outside.txt");
        assert!(observe(tool, &card(tool, "unsafe-path", &invalid)).is_err());
        let first = args(1, command, "manual.txt");
        let preview = card(tool, "first", &first);
        assert_eq!(observe(tool, &preview).unwrap(), None);
        assert_eq!(crate::chat::move_chat(&chat, &other.id).unwrap_err(), "Stop this chat or wait for it to finish before moving it.");
        let id = request_id(&chat);
        let mut wire = json!(store::chat(&chat).unwrap().input);
        expose_step(&mut wire);
        assert!(wire["request"].is_null());
        assert_eq!(wire["step_request"]["step"]["command"], command);
        assert_eq!(wire["step_request"]["folder"], crate::browse::display_path(&dir.0));
        assert!(receive(tool, first.clone()).is_err(), "the call needs the user's decision");
        assert_eq!(decide_step(&mut RUN.lock().unwrap(), &chat, &id, StepDecision::Done).unwrap(), "card");
        assert_eq!(observe(tool, &preview).unwrap(), Some(true));
        let changed = args(1, "Set-Content 'manual.txt' 'changed'", "manual.txt");
        assert!(receive(tool, changed).unwrap_err().contains("differ"));
        assert!(!dir.0.join("manual.txt").exists());

        let second = args(2, command, "manual.txt");
        let preview = card(tool, "second", &second);
        assert_eq!(observe(tool, &preview).unwrap(), None);
        let id = request_id(&chat);
        assert_eq!(decide_step(&mut RUN.lock().unwrap(), &chat, &id, StepDecision::Skip).unwrap(), "card");
        assert_eq!(observe(tool, &preview).unwrap(), Some(true));
        assert_eq!(receive(tool, second).unwrap(), json!({"status": "skipped", "requestId": id}));
        assert!(!dir.0.join("manual.txt").exists());

        let third = args(3, command, "manual.txt");
        assert_eq!(observe(tool, &card(tool, "third", &third)).unwrap(), None);
        let id = request_id(&chat);
        RUN.lock().unwrap()[0] = None;
        store::load(path).unwrap();
        assert_eq!(crate::chat::move_chat(&chat, &other.id).unwrap()["project"], other.id);
        assert_eq!(decide_step(&mut RUN.lock().unwrap(), &chat, &id, StepDecision::Done).unwrap(), "queued");
        let saved = store::chat(&chat).unwrap();
        assert!(saved.input.request.is_none());
        assert!(saved.input.queue[0].text.contains(command));
        assert!(saved.input.queue[0].text.contains("\"status\":\"done\""));
        assert!(saved.input.queue[0].text.contains(&crate::browse::display_path(&dir.0).replace('\\', "\\\\")));
        assert!(!dir.0.join("manual.txt").exists());
    }

    #[test]
    fn questions_validate_choices_and_other() {
        let prompt = question();
        let wire = question_args();
        let fenced = json!({ "questions": format!("`{}`", wire["questions"].as_str().unwrap()) });
        assert!(Prompt::parse(TOOLS[0], fenced).is_ok_and(|decoded| decoded == prompt));
        assert!(Prompt::parse(TOOLS[0], json!({ "questions": "`[]" })).is_err());
        let result = response(&prompt);
        assert_eq!(result["answers"][0]["selected"], json!(["Docs", "Code"]));
        assert_eq!(result["answers"][0]["other"], "Tests");
        let Prompt::Question { mut questions } = prompt else { unreachable!() };
        for options in [vec![], vec![0, 0], vec![2]] {
            assert!(question_result(&questions, vec![Answer { options, other: None }]).is_err());
        }
        questions[0].multi_select = false;
        assert!(question_result(&questions, vec![Answer { options: vec![0], other: Some("also".into()) }]).is_err());
        assert!(Prompt::parse("ask_user", json!({ "questions": "[]" })).is_err());
        assert!(Prompt::parse("exit_plan_mode", json!({ "plan": "  " })).is_err());
        // The call sends steps; the card shows them as rendered Markdown (live shape: code spans
        // gone, escapes gone). They still match, and a different plan does not.
        let call = Prompt::parse(TOOLS[1], json!({ "plan": ["Create `a.txt`.", " Reply \"done\"."] })).unwrap();
        assert!(call == Prompt::Plan { plan: "1. Create `a.txt`.\n2. Reply \"done\".".into() });
        let shown = Prompt::parse(TOOLS[1], json!({ "plan": r#"["Create a.txt.", "Reply "done"."]"# })).unwrap();
        assert!(shown == Prompt::Plan { plan: "1. Create a.txt.\n2. Reply \"done\".".into() });
        assert!(call.shown_on(&shown));
        let other = Prompt::parse(TOOLS[1], json!({ "plan": ["Create b.txt.", "Reply done."] })).unwrap();
        assert!(!other.shown_on(&shown));
        for bad in [json!("one string"), json!([]), json!(["ok", ""]), json!(["ok", 2]), json!(42)] {
            assert!(Prompt::parse(TOOLS[1], json!({ "plan": bad })).is_err(), "{bad}");
        }
        assert!(plan_result(Some(Permission::Plan), None, None).is_err());
        // The plan as the user changed it on the card.
        let steps = |v: Value| Some(serde_json::from_value::<Vec<PlanStep>>(v).unwrap());
        let changed = json!([{ "text": "Read `a.txt`" }, { "text": "Rewrite it", "out": true, "note": "gone" }, { "text": "Run the tests ", "note": "only the fast ones" }]);
        let approved = plan_result(Some(Permission::Auto), None, steps(changed.clone())).unwrap();
        let said = approved["message"].as_str().unwrap();
        assert_eq!((&approved["status"], &approved["permission"]), (&json!("approved"), &json!("auto")));
        assert!(said.contains("1. Read `a.txt`\n2. Run the tests\n   The user's note: only the fast ones\nThe user crossed out, so do not do it:\n- Rewrite it\n") && !said.contains("gone"), "{said}");
        let kept = plan_result(None, Some("shorter".into()), steps(changed)).unwrap();
        assert!(kept["feedback"] == "shorter" && kept["message"].as_str().unwrap().contains("Start from this version:\n1. Read `a.txt`"));
        for bad in [json!([]), json!([{ "text": " " }]), json!([{ "text": "all", "out": true }]), json!([{ "text": "x".repeat(5000) }])] {
            assert!(plan_result(Some(Permission::Auto), None, steps(bad)).is_err());
        }
    }

    #[tokio::test]
    async fn view_media_sends_the_files_with_the_next_message() {
        let _runs = super::super::tests::RUNS.lock().await;
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let _store = store::TEST_STORE.lock().unwrap();
            runtime.block_on(media_turn());
        })
        .await
        .unwrap();
    }

    #[test]
    fn the_same_file_does_not_go_out_again_and_again() {
        let brings = |names: &[&str]| json!({ "role": "user", "text": media_text(&names.iter().map(|n| format!("shots/{n}")).collect::<Vec<_>>()), "files": names.iter().map(|n| json!({ "name": n, "size": 4 })).collect::<Vec<_>>() });
        let asks = |path: &str| json!({ "role": "gemini", "id": "g", "done": 1, "tools": [{ "name": "view_media", "ok": true, "args": { "path": path, "attach": true }, "time": 1_000 }] });
        let user = json!({ "role": "user", "text": "Look at the page" });
        let chat = |messages: Value| -> store::Chat { serde_json::from_value(json!({ "id": "c", "project": "p", "title": "t", "updated": 0, "messages": messages })).unwrap() };
        let why = |messages: Value, path: &str, changed: u64| no_more_media(&chat(messages), path, Some(changed));

        let once = json!([user, asks("./shots/a.png"), brings(&["a.png"]), { "role": "gemini" }]);
        assert!(why(once.clone(), "shots/a.png", 500).unwrap().contains("has not changed since"));
        assert!(why(once.clone(), "shots/b.png", 500).is_none(), "another file");
        assert!(why(once.clone(), "shots/a.png", 2_000).is_none(), "it was written again");
        assert!(why(json!([user, asks("shots/a.png"), user, { "role": "gemini" }]), "shots/a.png", 500).is_none(), "it never went out");
        let mut fresh = once.clone();
        fresh[3] = json!({ "role": "gemini", "handoff": { "tokens": 0, "previous": null, "preamble_tokens": 0, "reason": "compact", "preamble": "" } });
        assert!(why(fresh, "shots/a.png", 500).is_none(), "a new conversation has not seen it");

        let mut long = vec![user.clone()];
        for i in 0..MEDIA_IN_A_ROW {
            assert!(why(json!(long), "shots/new.png", 5_000).is_none(), "after {i}");
            long.extend([asks(&format!("shots/{i}.png")), brings(&[&format!("{i}.png")])]);
        }
        long.push(json!({ "role": "gemini" }));
        assert!(why(json!(long), "shots/new.png", 5_000).unwrap().contains("3 times in a row"));
        long.extend([user, json!({ "role": "gemini" })]);
        assert!(why(json!(long), "shots/new.png", 5_000).is_none(), "the user said something");
    }

    async fn media_turn() {
        let dir = crate::agent_files::tests::Fixture::new();
        let root = dir.0.clone();
        for (name, bytes) in [("shot.png", &b"\x89PNG"[..]), ("spec.pdf", b"%PDF-1.4"), ("notes.txt", b"text")] {
            std::fs::write(root.join(name), bytes).unwrap();
        }
        dir.write(".agents/ignore", "private/\n");
        dir.write("private/secret.png", "x");
        let path = dir.0.join("chats.json");
        store::load(path.clone()).unwrap();
        let project = store::add_project(root.display().to_string());
        let chat = store::start_turn(None, &[], None, &project.id, "test", [
            store::Message { role: "user".into(), ..Default::default() },
            store::Message { id: "m".into(), role: "gemini".into(), ..Default::default() },
        ], None).unwrap();
        RUN.lock().unwrap()[0] = Some(Run { chat: chat.clone(), project: root.clone(), ..super::super::tests::run(Permission::Ask) });
        let dest = Dest { turn: 7, chat: chat.clone(), msg: "m".into(), worker: None };
        let view = |path: &str| {
            let (chat, root, dest, args) = (chat.clone(), root.clone(), dest.clone(), json!({ "path": path }));
            async move {
                let file = tools::call_in(chat, root, Instant::now() + Duration::from_secs(30), "view_media", &args).await?;
                queue_media(&dest, &file)
            }
        };

        let first = view("shot.png").await.unwrap();
        assert!(first["note"].as_str().unwrap().contains("queued"));
        assert_eq!(first["bytes"], 4);
        enqueue(7, Some("then update the docs".into()), Kind::Message, None).unwrap();
        view("spec.pdf").await.unwrap();
        view("./shot.png").await.unwrap();
        assert!(view("notes.txt").await.unwrap_err().contains("not an image or a PDF"));
        assert!(view("private/secret.png").await.unwrap_err().contains("ignored"));
        assert!(view("../outside.png").await.is_err());
        assert!(view("missing.png").await.is_err());
        dir.write(".env.png", "secret");
        assert!(view(".env.png").await.is_err());
        dir.write(".progravity/private.png", "secret");
        assert!(view(".progravity/private.png").await.is_err());
        std::fs::hard_link(root.join("shot.png"), root.join("linked.png")).unwrap();
        assert!(view("linked.png").await.unwrap_err().contains("linked"));
        std::fs::remove_file(root.join("linked.png")).unwrap();
        let worker = Worker { job: "j".into(), handle: "agent-1".into(), parent: chat.clone(), tools: None, said: 0, copy: None };
        assert!(queue_media(&Dest { worker: Some(worker), ..dest.clone() }, &json!({ "path": "shot.png" })).unwrap_err().contains("root chat"));

        // One message brings every file asked for, before the user's own queued message.
        let queue = store::chat(&chat).unwrap().input.queue;
        assert_eq!(queue.len(), 2);
        assert!(queue[0].kind == Kind::Media && queue[1].kind == Kind::Message);
        assert_eq!(queue[0].files, ["shot.png", "spec.pdf"]);
        assert_eq!(queue[0].text, media_text(&queue[0].files));
        assert!(queue[0].text.contains(": shot.png, spec.pdf. Continue"));
        assert!(RUN.lock().unwrap()[0].as_ref().unwrap().has_input, "the queue is handled when the turn ends");
        enqueue(7, Some("undelivered steer".into()), Kind::Steer, None).unwrap();
        chat_set_permission(7, Permission::Plan).await.unwrap();
        store::load(path).unwrap();
        let restored = store::chat(&chat).unwrap().input;
        assert!(!restored.can_dispatch(), "restart pauses media and unsent user input");
        assert!(restored.queue[0].kind == Kind::Media && restored.queue[2].kind == Kind::Steer);
        assert_eq!(restored.queue[0].config.permission, Some(Permission::Plan), "a queued upload cannot restore its stale mode");
        assert_eq!(restored.queue[2].config.permission, Some(Permission::Plan), "an undelivered steer cannot restore its stale mode");
        // Checked again when the message starts: the attachment is the project file itself.
        let a = tools::project_media(&root, "spec.pdf", &Default::default()).unwrap();
        assert_eq!((a.path, a.image, a.size), (root.join("spec.pdf"), false, 8));

        // Up to Gemini's ten files per message.
        for i in 0..8 {
            std::fs::write(root.join(format!("{i}.png")), "x").unwrap();
            view(&format!("{i}.png")).await.unwrap();
        }
        std::fs::write(root.join("eleventh.png"), "x").unwrap();
        assert!(view("eleventh.png").await.unwrap_err().contains("Up to 10"));
        RUN.lock().unwrap()[0] = None;
    }

    // A single fixture covers card grants and both orders at the finish boundary, with the real
    // chat store and run lock. Tokio's clock is not needed to manufacture scheduler delays.
    #[tokio::test]
    async fn durable_input_follows_card_identity_modes_and_stop() {
        let _runs = super::super::tests::RUNS.lock().await;
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let _store = store::TEST_STORE.lock().unwrap();
            runtime.block_on(exercise_turns());
        })
        .await
        .unwrap();
    }

    /// An MCP server may answer with a plain value. The user's steering must still go with it.
    #[test]
    fn steering_goes_with_a_result_that_is_no_object() {
        let _store = store::TEST_STORE.lock().unwrap();
        let folder = crate::test_dir::test_dir();
        store::load(folder.path().join("chats.json")).unwrap();
        let project = store::add_project(folder.path().display().to_string());
        let pair = [
            store::Message { role: "user".into(), ..Default::default() },
            store::Message { id: "m".into(), role: "gemini".into(), ..Default::default() },
        ];
        let chat = store::start_turn(None, &[], None, &project.id, "test", pair, None).unwrap();
        let dest = Dest { turn: 1, chat: chat.clone(), msg: "m".into(), worker: None };
        for plain in [json!("ok"), json!([1, 2]), json!(3), json!(true)] {
            store::update_chat_atomic(&chat, |c| {
                c.input.steering.push(Queued::new("Look here".into(), Kind::Steer, Config { mode: None, level: None, permission: None }));
                Ok(())
            }).unwrap();
            let mut result = plain.clone();
            record_tool(&dest, &mut json!({ "name": "mcp_call", "ok": true }), &mut result, &json!(1), 0, None).unwrap();
            assert_eq!(result["result"], plain);
            assert_eq!(result["userSteering"]["messages"][0]["text"], "Look here");
        }
        assert_eq!(store::chat(&chat).unwrap().messages[1].tools.len(), 4);
    }

    async fn exercise_turns() {
        use Permission::{Ask, Auto, Plan};
        // A test folder, so the store's backup file is removed with it.
        let folder = crate::test_dir::test_dir();
        let path = folder.path().join("chats.json");
        store::load(path.clone()).unwrap();
        let project = store::add_project(std::env::temp_dir().display().to_string());
        let chat = store::start_turn(
            None,
            &[],
            None,
            &project.id,
            "test",
            [
                store::Message { role: "user".into(), ..Default::default() },
                store::Message { id: "m".into(), role: "gemini".into(), ..Default::default() },
            ],
            None,
        )
        .unwrap();
        let run = |permission| Run { chat: chat.clone(), ..super::super::tests::run(permission) };
        RUN.lock().unwrap()[0] = Some(run(Plan));
        let mut plan = json!({ "key": "m-1", "plan": ["Update docs", "Keep **this**"] });
        let mut plan_card = card(TOOLS[1], "first", &plan);
        let mut ask_args = question_args();
        ask_args["key"] = json!("m-3");
        let ask_card = card(TOOLS[0], "ask", &ask_args);
        let answer = |id: &str, permission| {
            let mut g = RUN.lock().unwrap();
            let request = open_request(&chat, id).unwrap();
            let result = if matches!(request.prompt, Prompt::Plan { .. }) {
                plan_result(permission, None, None).unwrap()
            } else {
                response(&request.prompt)
            };
            resolve(&mut g, &chat, request, result, permission).unwrap()
        };

        assert!(receive(TOOLS[1], plan.clone()).is_err(), "uncarded plan call");
        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), None);
        let id = request_id(&chat);
        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), None);
        assert_eq!(request_id(&chat), id, "the same waiting element keeps its request");
        assert_eq!(answer(&id, None), "card");
        assert!(receive(TOOLS[1], plan.clone()).is_err(), "answer before Allow is not a grant");
        let before_allow = Instant::now() - Duration::from_secs(1);
        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), Some(true));
        assert!(consume(&mut RUN.lock().unwrap(), 7, TOOLS[1], plan.clone(), before_allow).is_err());
        assert_eq!(observe(TOOLS[0], &ask_card).unwrap(), None, "second card waits for the first call");
        let mut foreign = plan.clone();
        foreign["key"] = json!("anotherchat-1");
        assert!(receive(TOOLS[1], foreign).is_err(), "a different reply cannot claim the grant");
        assert_eq!(receive(TOOLS[1], plan.clone()).unwrap()["status"], "keep_planning");
        assert_eq!(run_info(7).unwrap().permission, Plan);
        assert!(receive(TOOLS[1], plan.clone()).is_err(), "a grant can be consumed once");

        assert!(observe(TOOLS[1], &plan_card).is_err(), "a used key cannot open another card");
        plan["key"] = json!("m-2");
        plan_card = card(TOOLS[1], "second", &plan);
        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), None);
        let id = request_id(&chat);
        assert_eq!(answer(&id, Some(Auto)), "card");
        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), Some(true));
        assert_eq!(run_info(7).unwrap().permission, Plan, "mode changes only after a matching call");
        assert_eq!(receive(TOOLS[1], plan.clone()).unwrap()["status"], "approved");
        assert_eq!(run_info(7).unwrap().permission, Auto);
        assert!(observe(TOOLS[1], &plan_card).unwrap_err().contains("only in Plan"));
        {
            let mut runs = RUN.lock().unwrap();
            let r = runs[0].as_mut().unwrap();
            r.worker = Some(Worker { job: "child".into(), handle: "agent-1".into(), parent: chat.clone(), tools: None, said: 0, copy: None });
            assert!(prepare_card(r, TOOLS[0], &ask_card).unwrap_err().contains("root chat"));
            r.worker = None;
        }
        assert_eq!(observe(TOOLS[0], &ask_card).unwrap(), None, "Auto still holds the question");
        let id = request_id(&chat);
        dismiss(&mut RUN.lock().unwrap(), &chat, &id).unwrap();
        assert_eq!(observe(TOOLS[0], &ask_card).unwrap(), Some(false));
        assert!(receive(TOOLS[0], ask_args.clone()).is_err());

        // A new card can follow a dismissal. Stop invalidates its grant while a call is waiting.
        ask_args["key"] = json!("m-6");
        let ask_card = card(TOOLS[0], "after-dismissal", &ask_args);
        assert_eq!(observe(TOOLS[0], &ask_card).unwrap(), None);
        let interrupted = request_id(&chat);
        assert_eq!(answer(&interrupted, None), "card");
        let click = CARD_CLICK[0].lock().await;
        assert_eq!(observe(TOOLS[0], &ask_card).unwrap(), Some(true));
        let admit = authorize(TOOLS[0], &ask_args, Instant::now()).await.unwrap();
        let unheld = call(admit.clone(), TOOLS[0], json!({"key": "foreign-1"}));
        assert!(tokio::time::timeout(Duration::from_millis(100), unheld).await.unwrap().is_err());
        let pending = call(admit, TOOLS[0], ask_args.clone());
        tokio::pin!(pending);
        assert!(tokio::time::timeout(Duration::from_millis(10), &mut pending).await.is_err());
        chat_stop(Some(7));
        drop(click);
        assert!(pending.await.is_err());
        let mut stopped = store::chat(&chat).unwrap().input;
        stopped.finish(Some("The turn was stopped."));
        stopped.finish(None);
        assert!(stopped.request.is_none() && !stopped.can_dispatch());
        assert_eq!(stopped.queue.len(), 1);
        assert_eq!(stopped.queue[0].id, interrupted);
        // Restart reads the staged decision from disk. Repeated recovery produces one paused item.
        store::load(path.clone()).unwrap();
        let recovered = store::chat(&chat).unwrap().input;
        assert!(recovered.request.is_none() && !recovered.can_dispatch());
        assert_eq!(recovered.queue.len(), 1);
        assert_eq!(recovered.queue[0].id, interrupted);
        assert!(recovered.queue[0].text.contains("Tests"));
        update(&chat, |c| { c.input = Input::default(); Ok(()) }).unwrap();
        RUN.lock().unwrap()[0] = Some(run(Auto));
        ask_args["key"] = json!("m-5");
        let ask_card = card(TOOLS[0], "new-question", &ask_args);
        chat_set_permission(7, Plan).await.unwrap();
        plan["key"] = json!("m-4");
        plan_card = card(TOOLS[1], "third", &plan);
        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), None);
        let id = request_id(&chat);
        chat_set_permission(7, Ask).await.unwrap();
        assert!(open_request(&chat, &id).is_err());
        assert!(observe(TOOLS[1], &plan_card).is_err());
        chat_set_permission(7, Plan).await.unwrap();

        assert_eq!(observe(TOOLS[1], &plan_card).unwrap(), None);
        let previous = request_id(&chat);
        let replaced = card(TOOLS[1], "replacement", &plan);
        assert_eq!(observe(TOOLS[1], &replaced).unwrap(), None);
        assert!(open_request(&chat, &previous).is_err(), "a replacement requires a fresh answer");
        let id = request_id(&chat);
        assert_eq!(answer(&id, Some(Auto)), "card");
        assert_eq!(observe(TOOLS[1], &replaced).unwrap(), Some(true));
        assert!(receive(TOOLS[1], json!({"key": "m-4", "plan": ["Different plan"]})).is_err());
        assert_eq!(run_info(7).unwrap().permission, Plan, "a mismatched plan cannot elevate mode");
        assert!(open_request(&chat, &id).unwrap().staged.is_none(), "a refused approval cannot elevate a follow-up");
        assert!(receive(TOOLS[1], plan.clone()).is_err(), "a mismatch burns the grant");
        dismiss(&mut RUN.lock().unwrap(), &chat, &id).unwrap();

        assert_eq!(observe(TOOLS[0], &ask_card).unwrap(), None);
        let id = request_id(&chat);
        chat_set_permission(7, Ask).await.unwrap();
        assert_eq!(open_request(&chat, &id).unwrap().config.permission, Some(Ask));
        let queue = enqueue(7, Some("queued normally".into()), Kind::Message, None).unwrap();
        let queued = enqueue(7, Some("go ahead with docs".into()), Kind::Message, None).unwrap();
        let delivered = enqueue(7, None, Kind::Steer, Some(&queued)).unwrap();
        assert_eq!(delivered, queued);
        assert!(enqueue(7, None, Kind::Steer, Some(&queued)).is_err());
        let input = store::chat(&chat).unwrap().input;
        assert_eq!(input.queue.len(), 1);
        assert_eq!(input.steering.len(), 1);
        let dest = Dest { turn: 7, chat: chat.clone(), msg: "m".into(), worker: None };
        let mut result = json!({ "ok": true });
        let mut large = json!({ "content": "x".repeat(2 << 20) });
        tool_event(Page::MAIN, Some(dest.clone()), json!({"name":"read_file"}), &mut large, Some(&json!(1)), 100).await;
        assert!(large.get("userSteering").is_none(), "keep steering for a result the relay can deliver");
        tool_event(Page::MAIN, Some(dest), json!({"name":"read_file"}), &mut result, Some(&json!(2)), 100).await;
        assert_eq!(result["userSteering"]["messages"][0]["id"], delivered);
        let steer = enqueue(7, Some("undelivered steer".into()), Kind::Steer, None).unwrap();
        chat_stop(Some(7));
        assert!(receive(TOOLS[0], ask_args).unwrap_err().contains(STOPPED));
        finish_run(Page::MAIN, false, false).await;
        assert!(enqueue(7, Some("too late".into()), Kind::Steer, None).is_err());
        store::load(path.clone()).unwrap();
        assert_eq!(open_request(&chat, &id).unwrap().id, id);
        let before = store::chat(&chat).unwrap();
        assert_eq!(before.messages[1].tools[1]["steered"][0]["id"], delivered);
        assert!(before.messages[1].tokens.unwrap() > 200, "delivered steering adds to the call counts");
        assert_eq!(before.messages[1].user_responses.len(), 2);
        assert!(!before.input.can_dispatch());
        assert_eq!(before.input.queue[0].id, queue);
        assert_eq!(before.input.queue[1].id, steer);

        assert_eq!(answer(&id, None), "queued");
        let after = store::chat(&chat).unwrap();
        assert_eq!(after.input.queue[0].id, id);
        assert!(after.input.can_dispatch());
        assert!(open_request(&chat, &id).is_err());
        assert!(store::update_chat_atomic(&chat, |c| {
            c.input.claim("unexpected")?;
            Ok(())
        })
        .is_err());
        store::start_turn(
            Some(&chat),
            &[],
            None,
            &project.id,
            "",
            [
                store::Message { role: "user".into(), text: after.input.queue[0].text.clone(), ..Default::default() },
                store::Message { role: "gemini".into(), id: "next".into(), ..Default::default() },
            ],
            Some(&id),
        )
        .unwrap();
        let claimed = store::chat(&chat).unwrap();
        assert_eq!(claimed.input.queue.len(), 2);
        assert!(!claimed.input.can_dispatch(), "the older queue remains paused");
        assert_eq!(claimed.messages[2].text, after.input.queue[0].text);
    }
}
