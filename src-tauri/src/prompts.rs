//! Slash commands stored as Markdown in the global and project agent files.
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
const BUILTINS: [(&str, &str, &str); 3] = [
    ("review", "Review the current changes for bugs and regressions. Report findings in severity order with file and line references and describe when each issue occurs.\n\n$ARGUMENTS", "Review the current changes"),
    ("explain", "Explain the selected file or code. Describe its purpose, trace how data moves through it, and point out important edge cases.\n\n$ARGUMENTS", "Explain the selected code"),
    ("test", "Write or run focused tests for the current change. Cover expected behavior and relevant failure cases, then report what passed or failed.\n\n$ARGUMENTS", "Test the current change"),
];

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

fn validate(name: &str) -> Result<(), String> {
    agent_files::validate_name(name)?;
    if name.len() > 32 {
        return Err("Command names must be 32 characters or shorter.".into());
    }
    if matches!(name, "compact" | "imagine" | "video" | "music" | "deepresearch") {
        return Err(format!("The /{name} command is reserved."));
    }
    Ok(())
}

fn relative(name: &str) -> PathBuf {
    Path::new("commands").join(format!("{name}.md"))
}

fn read(source: &Source, path: &Path) -> Result<(Prompt, usize), String> {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Command filename is not valid UTF-8.")?;
    validate(name)?;
    let raw = source
        .read(path, LIMIT + 4 * 1024, false)?
        .ok_or("Command file disappeared.")?;
    let (header, body) = agent_files::frontmatter(&raw.text)?;
    if body.len() > LIMIT {
        return Err("Command text must be 16 KiB or smaller.".into());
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
    home: Option<&Source>,
    project: Option<&Source>,
    enabled: bool,
) -> (BTreeMap<String, Prompt>, Vec<File>, Vec<Issue>) {
    let mut prompts: BTreeMap<_, _> = BUILTINS
        .into_iter()
        .map(|(name, text, description)| {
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
        let paths = match source.entries(Path::new("commands")) {
            Ok(paths) => paths,
            Err(reason) => {
                errors.push(Issue {
                    scope: source.scope,
                    name: "commands".into(),
                    reason,
                });
                continue;
            }
        };
        for path in paths
            .into_iter()
            .filter(|p| p.extension().is_some_and(|ext| ext == "md"))
        {
            match read(source, &path) {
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
    let (prompts, files, errors) = collect(home, project, enabled);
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

fn available(project: Option<&str>) -> Result<BTreeMap<String, Prompt>, String> {
    let home = Source::global().ok();
    let project = agent_files::project_source(project)?;
    Ok(collect(home.as_ref(), project.as_ref(), true).0)
}

fn save(source: &Source, name: &str, text: &str, description: Option<&str>) -> Result<(), String> {
    validate(name)?;
    let (header, body) = agent_files::frontmatter(text)?;
    if body.len() > LIMIT {
        return Err("Command text must be 16 KiB or smaller.".into());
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
                        .map_err(|_| "Cannot encode command frontmatter.")?
                ));
            }
        }
        raw.push_str("---\n");
    }
    raw.push_str(body);
    agent_files::atomic(&source.target(&relative(name))?, &raw, LIMIT + 4 * 1024)
}

#[tauri::command]
pub fn prompts_list(webview: Webview, project: Option<String>) -> Result<Vec<Prompt>, String> {
    attach::main_only(&webview)?;
    Ok(available(project.as_deref())?.into_values().collect())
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
    validate(&name)?;
    let source = agent_files::source(scope, project.as_deref())?;
    let path = source.target(&relative(&name))?;
    match fs::remove_file(path) {
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && BUILTINS.iter().any(|(builtin, _, _)| *builtin == name) =>
        {
            Err("Built-in commands can only be overridden.".into())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(|e| e.to_string()),
    }
}

#[tauri::command]
pub fn prompts_expand(
    webview: Webview,
    name: String,
    args: String,
    project: Option<String>,
) -> Result<String, String> {
    attach::main_only(&webview)?;
    validate(&name)?;
    let mut prompts = available(project.as_deref())?;
    let prompt = prompts
        .remove(&name)
        .ok_or("Slash command was not found.")?;
    Ok(prompt.text.replace("$ARGUMENTS", &args))
}

#[cfg(test)]
mod tests {
    use super::{agent_files::tests::Fixture, *};

    #[test]
    fn command_files_resolve_by_scope_and_expand_the_exact_body() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let project = Source::project(&fixture.0);
        save(
            &home,
            "review",
            "Review globally: $ARGUMENTS",
            Some("Global review."),
        )
        .unwrap();
        save(
            &project,
            "review",
            "---\nargument-hint: \"[file]\"\n---\nProject review: $ARGUMENTS\n",
            None,
        )
        .unwrap();
        fixture.write(".agents/commands/broken.md", "---\ndescription: broken");
        let (prompts, files, errors) = collect(Some(&home), Some(&project), true);
        let selected = &prompts["review"];
        assert_eq!(selected.argument_hint.as_deref(), Some("[file]"));
        assert_eq!(
            selected.text.replace("$ARGUMENTS", "src/main.rs"),
            "Project review: src/main.rs\n"
        );
        assert_eq!(files.len(), 2);
        assert_eq!(errors.len(), 1);
        assert_eq!(
            collect(Some(&home), Some(&project), false).0["review"].scope,
            "global"
        );
        fs::remove_file(project.target(&relative("review")).unwrap()).unwrap();
        fs::remove_file(home.target(&relative("review")).unwrap()).unwrap();
        assert_eq!(
            collect(Some(&home), Some(&project), true).0["review"].scope,
            "builtin"
        );
        assert!(save(&home, "compact", "reserved", None).is_err());
        assert!(save(&home, "imagine", "reserved", None).is_err());
        assert!(save(&home, "video", "reserved", None).is_err());
        assert!(save(&home, "../elsewhere", "unsafe", None).is_err());
        assert!(save(&home, "too-long", &"é".repeat(LIMIT / 2 + 1), None).is_err());
    }
}
