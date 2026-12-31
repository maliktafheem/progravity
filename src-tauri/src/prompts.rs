//! Slash commands and answer styles stored as Markdown in the global and project agent files, beside the app's own.
use crate::{
    agent_files::{self, Issue, Scope, Source},
    attach,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
use tauri::Webview;

const LIMIT: usize = 16 * 1024;
/// What "the current changes" are, for the commands that look at them.
macro_rules! changes { () => { "First see what changed. In a Git repository that is what is not committed yet, together with the commits this branch has on top of the default branch (git status, git diff, git merge-base). Without Git it is what this chat changed. Then read the changed files whole, and the code that calls them." } }
/// The block that the app shows as findings with a button each (ui/src/review.ts).
macro_rules! findings { () => { "Start with a short summary. End with a JSON array in a ```progravity-findings code block, worst first, one entry for each finding: \"severity\" (\"high\", \"medium\" or \"low\"), \"file\" (path in the project), optional \"line\" (a number), \"title\" (short), \"detail\" (when it happens and why it matters) and optional \"fix\". When there is nothing to report, the block holds []." } }

const BUILTINS: [(&str, &str, &str); 6] = [
    ("review", concat!("Review the current changes for bugs and regressions. Do not change any file.\n\n", changes!(), "\n\nReport what is really wrong: behaviour that breaks, cases that are not handled, tests that would not notice. Check each finding against the code before you report it, and leave out style.\n\n$ARGUMENTS\n\n", findings!()), "Review the current changes"),
    ("security-review", concat!("Look for security problems in the current changes. Do not change any file.\n\n", changes!(), "\n\nFollow what comes from outside (requests, files, arguments, messages, environment) to where it is used, and look for:\n- input that becomes part of a command, query, path, page, template or object without being checked for that place\n- a check on who may do or see something that is missing, moved or weaker than before\n- secrets in code, logs, errors or addresses\n- own cryptography, predictable tokens, sessions that do not end\n- connections without certificate checks, or to an address the outside chooses\n- files or folders that others can write and this code trusts\n- data that leaves the computer, and new packages\n\nReport only what somebody could use: say who, what they send and what they get by it. Look for the check that may already stop it before you report. Leave out general advice, load that only slows things down, and what was there before and has nothing to do with these changes.\n\n$ARGUMENTS\n\n", findings!()), "Look for security problems in the current changes"),
    ("simplify", concat!("Make the current changes simpler without changing what they do.\n\n", changes!(), "\n\nLook at the changes four times:\n1. Reuse: does the project, the language or a package it has already do this?\n2. Less: what can go? Code nobody calls, options nobody sets, layers with one use, state that follows from other state, the same lines twice.\n3. Work: what is read, computed, asked for or kept more often than needed?\n4. Place: is a special case patched where the cause is elsewhere, or where a general rule would cover it?\n\nThen make the improvements that clearly help, in small steps. Behaviour, public names and tests stay as they are, and code outside these changes too, unless it is what you reuse. This is not a search for bugs: name one you come across and leave it. Run the project's checks at the end and take back what breaks them. Say what is simpler now, and what you left and why.\n\n$ARGUMENTS"), "Make the current changes simpler, same behaviour"),
    ("verify", concat!("Show that the current changes work by running the program, not only its tests.\n\n", changes!(), "\n\n1. Say what somebody who uses it should now see or get that they did not before.\n2. Find out how it is built and started: the project's actions (list_actions), its skills, README and scripts.\n3. Start it. Put a server in the background and wait until it answers.\n4. Use it as a user would: the changed way itself, one case that should fail or is unusual, and one thing beside it that has to work as before. Run a command-line tool, request a page and look at it with screenshot, call a library from a small script outside the project's own files.\n5. Stop what you started and remove what you made for this.\n\nReport for each thing what you did and what you saw: it works, it does not, or you could not check it and why. Passing tests or a clean build are no proof here. When something does not work, say what is wrong and wait: do not fix it now. If it took you several tries to start the program, offer to save the steps as a skill in .agents/skills.\n\n$ARGUMENTS"), "Run the program and see that the change works"),
    ("explain", "Explain the selected file or code. Describe its purpose, trace how data moves through it, and point out important edge cases.\n\n$ARGUMENTS", "Explain the selected code"),
    ("test", "Write or run focused tests for the current change. Cover expected behavior and relevant failure cases, then report what passed or failed.\n\n$ARGUMENTS", "Test the current change"),
];

/// How Gemini answers in a chat. The user picks one for it, or none.
const STYLES: [(&str, &str, &str); 3] = [
    ("short", "The user wants short answers. Your first sentence is the result or the answer. No lead-in, no account of what you did step by step, no summary at the end. A simple question gets one to three sentences. Do the work itself as thoroughly as ever. Some things stay complete: errors and failing output, risks, what you could not check, a question before something that cannot be undone, and whatever the user asks you to explain.", "The result first, and no more than you need"),
    ("explaining", "The user wants to understand the project while the work gets done. Do the task as you would, and explain why where a choice is not obvious: a paragraph that starts with **Why:** and has one to three points about this project and this code, such as the pattern it follows, what you decided against and what would break otherwise. Put it where the choice comes up. Leave out what any textbook says and what the user can see at a glance.", "Does the work and explains its choices"),
    ("teaching", "The user wants to learn by doing. Do the task with them, not for them.\n- Explain why where a choice is not obvious: a paragraph that starts with **Why:** with one to three points about this project and this code.\n- Leave them a part. Where the task has a piece with a real choice in it (how an error is handled, a data structure, a rule of the business, the core of an algorithm), build everything around it, put a comment that starts with TODO(you) in its place, and end your reply with **Your part:** the file and function, what goes in and must come out, and what to weigh. Two to ten lines of theirs, one part at a time. Write routine code yourself, and don't show the solution.\n- When they say that they are done, read what they wrote, say what is good and what could go wrong, run the check and go on.\n- When they ask you to do it for them, do it. When no code changes, ask one question that makes them think before you give the whole answer.", "Explains, and leaves you a small part to write yourself"),
];

/// What a Markdown file in the agent files is.
#[derive(Clone, Copy, PartialEq)]
enum Kind { Command, Style }

impl Kind {
    fn folder(self) -> &'static str { match self { Self::Command => "commands", Self::Style => "styles" } }
    fn noun(self) -> &'static str { match self { Self::Command => "Command", Self::Style => "Style" } }
    fn own(self) -> &'static [(&'static str, &'static str, &'static str)] { match self { Self::Command => &BUILTINS, Self::Style => &STYLES } }
}

#[derive(Serialize)]
pub struct Prompt {
    name: String,
    description: Option<String>,
    #[serde(rename = "argument-hint")]
    argument_hint: Option<String>,
    scope: &'static str,
    path: Option<PathBuf>,
    #[serde(skip)]
    text: String,
}

struct File {
    scope: Scope,
    path: PathBuf,
    bytes: usize,
    name: String,
}

fn validate(kind: Kind, name: &str) -> Result<(), String> {
    agent_files::validate_name(name)?;
    if name.len() > 32 {
        return Err(format!("{} names must be 32 characters or shorter.", kind.noun()));
    }
    if kind == Kind::Command && matches!(name, "compact" | "imagine" | "video" | "music" | "deepresearch") {
        return Err(format!("The /{name} command is reserved."));
    }
    if kind == Kind::Style && name == "normal" {
        return Err("Normal is how Gemini answers without a style.".into());
    }
    Ok(())
}

fn relative(kind: Kind, name: &str) -> PathBuf {
    Path::new(kind.folder()).join(format!("{name}.md"))
}

fn read(kind: Kind, source: &Source, path: &Path) -> Result<(Prompt, usize), String> {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("The file name is not valid UTF-8.")?;
    validate(kind, name)?;
    let raw = source
        .read(path, LIMIT + 4 * 1024, false)?
        .ok_or("The file disappeared.")?;
    let (header, body) = agent_files::frontmatter(&raw.text)?;
    if body.len() > LIMIT {
        return Err(format!("{} text must be 16 KiB or smaller.", kind.noun()));
    }
    Ok((
        Prompt {
            name: name.into(),
            description: header.scalar("description")?.map(str::to_owned),
            argument_hint: header.scalar("argument-hint")?.map(str::to_owned),
            scope: match source.scope {
                Scope::Global => "global",
                Scope::Project => "project",
            },
            path: Some(source.target(path)?),
            text: body.into(),
        },
        raw.text.len(),
    ))
}

fn collect(
    kind: Kind,
    home: Option<&Source>,
    project: Option<&Source>,
    enabled: bool,
) -> (BTreeMap<String, Prompt>, Vec<File>, Vec<Issue>) {
    let mut prompts: BTreeMap<_, _> = kind.own()
        .iter()
        .map(|&(name, text, description)| {
            (
                name.to_owned(),
                Prompt {
                    name: name.into(),
                    description: Some(description.into()),
                    argument_hint: None,
                    scope: "builtin",
                    path: None,
                    text: text.into(),
                },
            )
        })
        .collect();
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for source in home.into_iter().chain(project) {
        let paths = match source.entries(Path::new(kind.folder())) {
            Ok(paths) => paths,
            Err(reason) => {
                errors.push(Issue {
                    scope: source.scope,
                    name: kind.folder().into(),
                    reason,
                });
                continue;
            }
        };
        for path in paths
            .into_iter()
            .filter(|p| p.extension().is_some_and(|ext| ext == "md"))
        {
            match read(kind, source, &path) {
                Ok((prompt, bytes)) => {
                    files.push(File {
                        scope: source.scope,
                        path,
                        bytes,
                        name: prompt.name.clone(),
                    });
                    if source.scope == Scope::Global || enabled {
                        prompts.insert(prompt.name.clone(), prompt);
                    }
                }
                Err(reason) => errors.push(Issue {
                    scope: source.scope,
                    name: path.to_string_lossy().into_owned(),
                    reason,
                }),
            }
        }
    }
    (prompts, files, errors)
}

pub(crate) struct StatusFile {
    pub scope: Scope,
    pub path: PathBuf,
    pub bytes: usize,
    pub selected: bool,
}

pub(crate) fn inventory(
    home: Option<&Source>,
    project: Option<&Source>,
    enabled: bool,
) -> (usize, Vec<StatusFile>, Vec<Issue>) {
    let (prompts, files, errors) = collect(Kind::Command, home, project, enabled);
    let files = files
        .into_iter()
        .map(|file| StatusFile {
            scope: file.scope,
            path: file.path,
            bytes: file.bytes,
            selected: prompts
                .get(&file.name)
                .is_some_and(|prompt| match file.scope {
                    Scope::Global => prompt.scope == "global",
                    Scope::Project => prompt.scope == "project",
                }),
        })
        .collect();
    (prompts.len(), files, errors)
}

fn available(kind: Kind, project: Option<&str>) -> Result<BTreeMap<String, Prompt>, String> {
    let home = Source::global().ok();
    let project = agent_files::project_source(project)?;
    Ok(collect(kind, home.as_ref(), project.as_ref(), true).0)
}

/// The saved commands and the app's own ready-made ones, for the menu of another app: name, description, hint.
#[cfg(windows)]
pub(crate) fn commands(project: Option<&str>) -> Result<Vec<(String, String, String)>, String> {
    Ok(available(Kind::Command, project)?.into_values().map(|p| (p.name, p.description.unwrap_or_else(|| "Your saved command".into()), p.argument_hint.unwrap_or_default())).collect())
}

/// What Gemini gets for `/name args`. None: no saved command has that name.
#[cfg(windows)]
pub(crate) fn expanded(project: Option<&str>, name: &str, args: &str) -> Option<String> {
    Some(available(Kind::Command, project).ok()?.remove(name)?.text.replace("$ARGUMENTS", args))
}

/// The names of the answer styles.
#[cfg(windows)]
pub(crate) fn styles(project: Option<&str>) -> Result<Vec<String>, String> { Ok(available(Kind::Style, project)?.into_keys().collect()) }

/// What Gemini reads for the answer style of a chat. None: a style whose file is gone.
pub(crate) fn style(name: &str, home: Option<&Source>, project: Option<&Source>, enabled: bool) -> Option<String> {
    collect(Kind::Style, home, project, enabled).0.remove(name).map(|style| style.text)
}

fn save(kind: Kind, source: &Source, name: &str, text: &str, description: Option<&str>) -> Result<(), String> {
    validate(kind, name)?;
    let (header, body) = agent_files::frontmatter(text)?;
    if body.len() > LIMIT {
        return Err(format!("{} text must be 16 KiB or smaller.", kind.noun()));
    }
    let description = description
        .or(header.scalar("description")?)
        .filter(|d| !d.is_empty());
    let hint = header.scalar("argument-hint")?;
    let mut raw = String::new();
    if description.is_some() || hint.is_some() {
        raw.push_str("---\n");
        for (key, value) in [("description", description), ("argument-hint", hint)] {
            if let Some(value) = value {
                raw.push_str(&format!(
                    "{key}: {}\n",
                    serde_json::to_string(value)
                        .map_err(|_| "Cannot encode the description.")?
                ));
            }
        }
        raw.push_str("---\n");
    }
    raw.push_str(body);
    agent_files::atomic(&source.target(&relative(kind, name))?, &raw, LIMIT + 4 * 1024)
}

#[tauri::command]
pub fn prompts_list(webview: Webview, project: Option<String>) -> Result<Vec<Prompt>, String> {
    attach::main_only(&webview)?;
    Ok(available(Kind::Command, project.as_deref())?.into_values().collect())
}

#[tauri::command]
pub fn prompts_save(
    webview: Webview,
    scope: Scope,
    project: Option<String>,
    name: String,
    text: String,
    description: Option<String>,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    save(
        Kind::Command,
        &agent_files::source(scope, project.as_deref())?,
        &name,
        &text,
        description.as_deref(),
    )
}

#[tauri::command]
pub fn prompts_delete(
    webview: Webview,
    scope: Scope,
    project: Option<String>,
    name: String,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    delete(Kind::Command, scope, project.as_deref(), &name)
}

fn delete(kind: Kind, scope: Scope, project: Option<&str>, name: &str) -> Result<(), String> {
    validate(kind, name)?;
    let path = agent_files::source(scope, project)?.target(&relative(kind, name))?;
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && kind.own().iter().any(|(own, ..)| *own == name) => {
            Err(format!("Built-in {} can only be overridden.", kind.folder()))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(|e| e.to_string()),
    }
}

#[tauri::command]
pub fn styles_list(webview: Webview, project: Option<String>) -> Result<Vec<serde_json::Value>, String> {
    attach::main_only(&webview)?;
    // With the text of the user's own, which Settings edits.
    Ok(available(Kind::Style, project.as_deref())?.into_values().map(|style| {
        let mut shown = serde_json::json!(style);
        if style.path.is_some() { shown["text"] = style.text.into(); }
        shown
    }).collect())
}

#[tauri::command]
pub fn styles_save(webview: Webview, scope: Scope, project: Option<String>, name: String, text: String, description: Option<String>) -> Result<(), String> {
    attach::main_only(&webview)?;
    save(Kind::Style, &agent_files::source(scope, project.as_deref())?, &name, &text, description.as_deref())
}

#[tauri::command]
pub fn styles_delete(webview: Webview, scope: Scope, project: Option<String>, name: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    delete(Kind::Style, scope, project.as_deref(), &name)
}

/// The user picks how Gemini answers: in `chat`, from its next message on, or in new chats.
#[tauri::command(async)]
pub fn chat_style(app: tauri::AppHandle, webview: Webview, chat: Option<String>, style: Option<String>) -> Result<(), String> {
    attach::main_only(&webview)?;
    if let Some(style) = &style { validate(Kind::Style, style)?; }
    let Some(chat) = chat else { return crate::api::update_settings(|s| s.answer_style = style) };
    choose_style(&app, &chat, style)
}

pub(crate) fn choose_style(app: &tauri::AppHandle, chat: &str, style: Option<String>) -> Result<(), String> {
    let summary = crate::store::organize_chat(chat, |c| { c.style = style; Ok(()) })?;
    let _ = tauri::Emitter::emit(app, "chat-organized", summary);
    Ok(())
}

#[tauri::command]
pub fn prompts_expand(
    webview: Webview,
    name: String,
    args: String,
    project: Option<String>,
) -> Result<String, String> {
    attach::main_only(&webview)?;
    validate(Kind::Command, &name)?;
    let mut prompts = available(Kind::Command, project.as_deref())?;
    let prompt = prompts
        .remove(&name)
        .ok_or("Slash command was not found.")?;
    Ok(prompt.text.replace("$ARGUMENTS", &args))
}

#[cfg(test)]
mod tests {
    use super::{agent_files::tests::Fixture, *};

    #[test]
    fn the_ready_made_commands_are_whole() {
        let prompts = collect(Kind::Command, None, None, true).0;
        assert_eq!(prompts.keys().collect::<Vec<_>>(), ["explain", "review", "security-review", "simplify", "test", "verify"]);
        for (name, prompt) in &prompts {
            validate(Kind::Command, name).unwrap();
            assert!(prompt.text.len() < LIMIT && prompt.text.matches("$ARGUMENTS").count() == 1, "{name}");
            // Only a reply that ends with this block shows its findings with a button each.
            assert_eq!(prompt.text.contains("```progravity-findings"), name.contains("review"), "{name}");
            assert_eq!(prompt.text.contains("Do not change any file."), name.contains("review"), "{name}");
        }
    }

    #[test]
    fn a_style_of_the_users_own_stands_beside_the_apps() {
        let fixture = Fixture::new();
        let (home, project) = (fixture.home(), Source::project(&fixture.0));
        let own = collect(Kind::Style, None, None, true).0;
        assert_eq!(own.keys().collect::<Vec<_>>(), ["explaining", "short", "teaching"]);
        assert!(own.values().all(|s| s.scope == "builtin" && s.description.is_some() && s.text.len() < 2_000 && s.text.starts_with("The user ")));
        // What keeps the user safe is never cut for length.
        assert!(own["short"].text.contains("errors and failing output, risks, what you could not check"));
        save(Kind::Style, &home, "pirate", "Talk like a pirate.", Some("For fun")).unwrap();
        save(Kind::Style, &project, "short", "One word.", None).unwrap();
        let read = |name: &str, enabled| style(name, Some(&home), Some(&project), enabled);
        assert_eq!((read("pirate", true).as_deref(), read("short", true).as_deref()), (Some("Talk like a pirate."), Some("One word.")));
        assert!(read("short", false).unwrap().starts_with("The user wants short answers."), "the project's agent files are off");
        assert_eq!(read("gone", true), None);
        assert!(save(Kind::Style, &home, "normal", "x", None).unwrap_err().contains("without a style"));
        assert!(!collect(Kind::Command, Some(&home), Some(&project), true).0.contains_key("pirate"));
    }

    #[test]
    fn command_files_resolve_by_scope_and_expand_the_exact_body() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let project = Source::project(&fixture.0);
        save(
            Kind::Command,
            &home,
            "review",
            "Review globally: $ARGUMENTS",
            Some("Global review."),
        )
        .unwrap();
        save(
            Kind::Command,
            &project,
            "review",
            "---\nargument-hint: \"[file]\"\n---\nProject review: $ARGUMENTS\n",
            None,
        )
        .unwrap();
        fixture.write(".agents/commands/broken.md", "---\ndescription: broken");
        let (prompts, files, errors) = collect(Kind::Command, Some(&home), Some(&project), true);
        let selected = &prompts["review"];
        assert_eq!(selected.argument_hint.as_deref(), Some("[file]"));
        assert_eq!(
            selected.text.replace("$ARGUMENTS", "src/main.rs"),
            "Project review: src/main.rs\n"
        );
        assert_eq!(files.len(), 2);
        assert_eq!(errors.len(), 1);
        assert_eq!(
            collect(Kind::Command, Some(&home), Some(&project), false).0["review"].scope,
            "global"
        );
        fs::remove_file(project.target(&relative(Kind::Command, "review")).unwrap()).unwrap();
        fs::remove_file(home.target(&relative(Kind::Command, "review")).unwrap()).unwrap();
        assert_eq!(
            collect(Kind::Command, Some(&home), Some(&project), true).0["review"].scope,
            "builtin"
        );
        assert!(save(Kind::Command, &home, "compact", "reserved", None).is_err());
        assert!(save(Kind::Command, &home, "imagine", "reserved", None).is_err());
        assert!(save(Kind::Command, &home, "video", "reserved", None).is_err());
        assert!(save(Kind::Command, &home, "../elsewhere", "unsafe", None).is_err());
        assert!(save(Kind::Command, &home, "too-long", &"é".repeat(LIMIT / 2 + 1), None).is_err());
    }
}
