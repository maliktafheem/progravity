//! What Progravity offers in the "/" and "$" menus of another app, and what each command does there: the same as in
//! this window (ui/src/Picker.tsx).
use super::*;
use crate::{agent_files, prompts};

/// Its own commands: name, what it does, and what stands after it.
const OWN: [(&str, &str, &str); 9] = [
    ("usage", "How much of Gemini's usage is gone, and when it resets. Costs nothing", ""),
    ("compact", "Shorten the chat memory: Gemini goes on from a summary", "notes for the summary"),
    ("btw", "Ask something at the side, also while Gemini works. It is not added to the chat", "question"),
    ("goal", "Work toward a goal over several replies", "what must be true at the end, or stop"),
    ("style", "How Gemini answers here: short, explaining, teaching or your own", "its name, or normal"),
    ("imagine", "Make an image. Asks first", "what it shows"),
    ("video", "Make a video. Asks first", "what it shows"),
    ("music", "Make music. Asks first", "how it sounds"),
    ("deepresearch", "Research a question in depth; the report is saved in the project. Asks first", "question"),
];
/// What Gemini gets for the ones that make something, as in this window (ui/src/logic/steps.ts `COMMAND_ASKS`): the
/// kind, the question to the user, and what goes before their words.
const MAKES: [(&str, &str, &str, &str); 4] = [
    ("imagine", "image", "Make this image?", "Generate an image with generate_image (with a path if the project needs it):\n\n"),
    ("video", "video", "Make this video?", "Generate a video with generate_video (with a path if the project needs it):\n\n"),
    ("music", "music", "Make this music?", "Generate music with generate_music (with a path if the project needs it):\n\n"),
    ("deepresearch", "research", "Start this research?", "Run a deep research with deep_research and save its report as a new Markdown file in the project (a fitting path such as docs/research/<topic>.md):\n\n"),
];
/// A goal from another app has no form: so many replies, until the user says more there.
const GOAL_REPLIES: u32 = 10;

/// The menus of a chat in `cwd`. A command of the user's own goes before one of the app's with its name.
pub(super) fn list(params: &Value) -> Value {
    let project = params["cwd"].as_str().and_then(|cwd| registered(&store::projects(), cwd).ok().map(|p| p.id.clone()));
    let saved = prompts::commands(project.as_deref()).unwrap_or_default();
    let mut all: Vec<Value> = OWN.iter().filter(|(name, ..)| !saved.iter().any(|(own, ..)| own == name))
        .map(|(name, what, hint)| json!({"name":name,"description":what,"hint":hint})).collect();
    all.extend(saved.into_iter().map(|(name, what, hint)| json!({"name":name,"description":what,"hint":hint})));
    all.extend(agent_files::context::skills(project.as_deref()).into_iter().map(|(name, what)| json!({"name":format!("${name}"),"description":scrub(&what, Path::new(""), 320)})));
    all.into()
}

/// A command that the user typed in the app. The answer says what comes of it: `say` is shown and nothing goes to
/// Gemini; `send` goes to Gemini in its place, after the question in `asks` where there is one; `goal` starts one. An
/// empty answer: no command, so the words go as they are.
pub(super) async fn run(app: &AppHandle, params: Value) -> Result<Value, Error> {
    let text = field(&params, "text")?.trim();
    let (name, args) = text.split_once(char::is_whitespace).map_or((text, ""), |(name, args)| (name, args.trim()));
    let project = params["cwd"].as_str().and_then(|cwd| registered(&store::projects(), cwd).ok().map(|p| p.id.clone()));
    let chat = params["chat"].as_str().and_then(|id| chat_details(id).ok());
    let say = |text: &str| Ok(json!({ "say": text }));
    if let Some(name) = name.strip_prefix('$') {
        if !agent_files::context::skills(project.as_deref()).iter().any(|(own, _)| own == name) { return Ok(json!({})); }
        return Ok(json!({"send": if args.is_empty() { format!("Load the skill \"{name}\" with use_skill and do what it says.") }
            else { format!("Use the skill \"{name}\" for this (load it with use_skill first):\n\n{args}") }}));
    }
    let Some(name) = name.strip_prefix('/') else { return Ok(json!({})) };
    if let Some(text) = prompts::expanded(project.as_deref(), name, args) { return Ok(json!({"send": text})); }
    if let Some((_, kind, asks, before)) = MAKES.iter().find(|(own, ..)| *own == name) {
        if args.is_empty() { return say("Write after the command what it should be."); }
        return Ok(json!({"send":format!("{before}{args}"), "asks":asks, "makes":kind, "about":args}));
    }
    match name {
        "usage" => say(&usage(app, chat.as_ref()).await),
        "compact" => {
            let Some(chat) = chat else { return say("This chat has nothing to shorten yet.") };
            chat::compact(app, &chat.id, args.to_owned()).map_err(|e| busy(&e))?;
            Ok(json!({"say":"Your next message starts a fresh Gemini conversation with a summary of this chat. Nothing in the project changes.", "compacted":true}))
        }
        "btw" => {
            let Some(chat) = chat else { return say("A side question is about a chat that has begun. Here you can just send it.") };
            if args.is_empty() { return say("Write your question after /btw."); }
            chat::aside::answered(app, &chat.id, args.to_owned()).await.map(|text| json!({ "say": text })).map_err(|e| busy(&e))
        }
        "style" => {
            let styles = prompts::styles(project.as_deref()).map_err(|e| invalid(&e))?;
            let style = args.to_lowercase();
            if style != "normal" && !styles.contains(&style) { return say(&format!("Write /style and one of these: normal, {}.", styles.join(", "))); }
            let chosen = (style != "normal").then_some(style);
            if let Some(chat) = chat { prompts::choose_style(app, &chat.id, chosen.clone()).map_err(|e| busy(&e))?; }
            Ok(json!({"say":chosen.as_ref().map_or_else(|| "Gemini answers without a style from your next message on.".into(),
                |style| format!("Gemini answers in the style \u{201c}{style}\u{201d} from your next message on.")), "style":chosen.unwrap_or_default()}))
        }
        "goal" => {
            if args.is_empty() || args.eq_ignore_ascii_case("stop") {
                let Some(chat) = chat.filter(|c| c.aim.is_some()) else { return say("Write after /goal what must be true at the end.") };
                if args.is_empty() { return say("Gemini has a goal here already. Write /goal stop to end it."); }
                chat::goal::turn(&chat.id, chat::goal::To::Drop).map_err(|e| busy(&e))?;
                return say("The goal is gone. The chat stays as it is.");
            }
            Ok(json!({"goal":args}))
        }
        _ => Ok(json!({})),
    }
}

/// The goal that `/goal` sets in the app.
pub(super) fn goal(objective: String, permission: chat::Permission) -> Result<chat::goal::Goal, Error> {
    chat::goal::Goal::new(&objective, GOAL_REPLIES, None, permission).map_err(|e| invalid(&e))
}

async fn usage(app: &AppHandle, chat: Option<&store::Chat>) -> String {
    // Read now where Gemini is there; else what was read last.
    if crate::connect::current() == "connected" { let _ = timeout(Duration::from_secs(10), chat::read_usage_hollow(app)).await; }
    let now = chat::usage_get();
    let line = |pool: &str, name: &str| {
        let used = now[pool]["used"].as_u64()?;
        let reset = now[pool]["reset_at"].as_u64().and_then(crate::schedules::clock).map(|at| format!(", resets {at}")).unwrap_or_default();
        Some(format!("- **{name}:** {used}% used{reset}"))
    };
    let mut lines: Vec<String> = [("current", "These 5 hours"), ("weekly", "This week")].iter().filter_map(|(pool, name)| line(pool, name)).collect();
    if lines.is_empty() { lines.push("- Gemini did not say how much is used. Try again in a moment.".into()); }
    if now["stale"] == true { lines.push("- Read a while ago: Gemini did not answer just now.".into()); }
    if let Some(chat) = chat {
        let full = context(chat);
        let (used, size) = (full["used"].as_u64().unwrap_or_default(), full["size"].as_u64().unwrap_or(1).max(1));
        lines.push(format!("- **This chat:** {}% of its memory ({}K of {}K tokens)", used * 100 / size, used / 1000, size / 1000));
    }
    format!("**Gemini usage of {}**\n\n{}", safe_title(&crate::accounts::active_label(app)), lines.join("\n"))
}

/// Said once in a chat for each window of the usage, when little is left.
pub(super) fn little_left(chat: &str) -> Option<String> {
    static SAID: Mutex<std::collections::BTreeSet<(String, String)>> = Mutex::new(std::collections::BTreeSet::new());
    let now = chat::usage_get();
    let (pool, name, used) = [("current", "these 5 hours"), ("weekly", "this week")].into_iter()
        .filter_map(|(pool, name)| Some((pool, name, now[pool]["used"].as_u64()?))).filter(|(.., used)| (NEARLY..100).contains(used)).max_by_key(|(.., used)| *used)?;
    let reset = now[pool]["reset_at"].as_u64();
    if !SAID.lock().unwrap().insert((chat.into(), format!("{pool}{}", reset.unwrap_or_default() / 3_600_000))) { return None; }
    let at = reset.and_then(crate::schedules::clock).map(|at| format!(" It resets {at}.")).unwrap_or_default();
    Some(format!("{used}% of Gemini's usage for {name} is used.{at} At 100% the task waits, and goes on by itself after the reset or when you switch the account in Progravity."))
}
const NEARLY: u64 = 90;
