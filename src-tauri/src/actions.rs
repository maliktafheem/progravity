//! User-owned command definitions and exact grants for one project.
use crate::{attach, files, store, tools};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::Webview;

const INPUT_LIMIT: u64 = 4 * 1024 * 1024;
const STORE_LIMIT: u64 = 1024 * 1024;
const MAX_ACTIONS: usize = 32;
static STORE: Mutex<()> = Mutex::new(());
type Data = BTreeMap<String, BTreeMap<String, Entry>>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    name: String,
    program: String,
    args: Vec<String>,
    folder: String,
    timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    definition: Definition,
    program_path: PathBuf,
    launch_args: Vec<String>,
    grant: Option<Fingerprint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Fingerprint {
    definition: BTreeMap<String, String>,
    inputs: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Approval {
    FullAccess,
    Granted,
    Once(u64),
    Remember(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Prepared {
    project: String,
    name: String,
    fingerprint: Fingerprint,
    granted: bool,
    preview: Value,
}

impl Prepared {
    pub(crate) fn granted(&self) -> bool { self.granted }
    pub(crate) fn preview(&self) -> &Value { &self.preview }
    pub(crate) fn project(&self) -> &str { &self.project }
    pub(crate) fn check_fingerprint(&self) -> String { self.fingerprint.key() }
}

impl Fingerprint {
    fn key(&self) -> String {
        digest(&serde_json::to_vec(self).expect("action fingerprint contains only strings"))
    }
}

fn load(path: &Path) -> Result<Data, String> {
    Ok(store::load_json(path, STORE_LIMIT)?.unwrap_or_else(Data::new))
}

fn save(path: &Path, data: &Data) -> Result<(), String> {
    let bytes = serde_json::to_vec(data).map_err(|_| "Could not encode project actions.")?;
    if bytes.len() as u64 > STORE_LIMIT { return Err("The saved project actions are full.".into()); }
    store::save_json::<Data>(path, &bytes, STORE_LIMIT)
}

#[cfg(test)]
tokio::task_local! { pub(crate) static TEST_PATH: PathBuf; }

pub(crate) fn path() -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Ok(path) = TEST_PATH.try_with(PathBuf::clone) { return Ok(path); }
    Ok(store::data_dir()?.join("project-actions.json"))
}

fn read(file: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("File exceeds the size limit."));
    }
    Ok(bytes)
}

fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn relative(value: &str) -> Result<&Path, String> {
    let path = Path::new(value);
    if value.contains(':') || path.components().any(|p| matches!(p, std::path::Component::ParentDir)) {
        return Err("Use a project-relative path without parent folders.".into());
    }
    tools::check_rel(path, false)?;
    Ok(path)
}

fn folder(root: &Path, value: &str) -> Result<PathBuf, String> {
    let dir = tools::resolve_at(root, relative(value)?, false)
        .map_err(|_| "The action folder is unavailable or blocked.")?;
    if !dir.is_dir() { return Err("The action folder must be a directory.".into()); }
    Ok(dir)
}

fn resolve_program(root: &Path, program: &str) -> Result<PathBuf, String> {
    let rel = relative(program)?;
    let project_program = program.contains(['/', '\\']);
    if !project_program && program.is_empty() { return Err("Enter a program name.".into()); }
    let mut exe = rel.to_path_buf();
    if exe.extension().is_none() { exe.set_extension("exe"); }
    if !exe.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return Err("Use a native Windows .exe program. Shell and batch scripts cannot be launched directly.".into());
    }
    let path = if project_program {
        tools::resolve_at(root, &exe, false).map_err(|_| "The project program is unavailable or blocked.")?
    } else {
        std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths)
            .filter(|dir| dir.is_absolute())
            .filter_map(|dir| dir.join(&exe).canonicalize().ok())
            .find(|file| file.is_file()))
            .ok_or("That executable was not found on PATH.")?
    };
    if path.strip_prefix(root).is_ok_and(|rel| tools::resolve_at(root, rel, false).is_err()) {
        return Err("The project program is blocked.".into());
    }
    if !path.is_file() { return Err("The program must be an executable file.".into()); }
    let file = path.file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if matches!(file.as_str(), "cmd" | "powershell" | "powershell_ise" | "pwsh" | "bash" | "sh" | "zsh" | "wsl" | "busybox") {
        return Err("Choose the program that does the work instead of a shell.".into());
    }
    Ok(path)
}

impl Entry {
    fn new(root: &Path, mut definition: Definition) -> Result<Self, String> {
        if !valid_name(&definition.name) {
            return Err("Use 1–48 lowercase letters, digits, hyphens or underscores for the action name. Start with a letter or digit.".into());
        }
        if definition.args.len() > 32 || definition.args.iter().any(|arg| arg.len() > 512 || arg.contains('\0')) {
            return Err("Use at most 32 arguments of up to 512 bytes each, without NUL characters.".into());
        }
        if !definition.timeout_ms.is_none_or(|ms| (100..=86_400_000).contains(&ms)) {
            return Err("Set the timeout between 100 milliseconds and 24 hours, or leave it blank.".into());
        }
        if definition.folder.is_empty() { definition.folder = ".".into(); }
        let dir = folder(root, &definition.folder)?;
        definition.folder = dir.strip_prefix(root).map_err(|_| "The action folder leaves the project.")?
            .to_str().ok_or("The action folder is not Unicode.")?.replace('\\', "/");
        if definition.folder.is_empty() { definition.folder = ".".into(); }
        let mut launch_args = definition.args.clone();
        let program_path = if definition.program.eq_ignore_ascii_case("npm") {
            // The Windows Node distribution exposes npm through shell shims. Use its CLI as an
            // argv entry so no shim interprets arguments.
            let [verb, script] = definition.args.as_slice() else { return Err(npm_usage()); };
            if verb != "run" || !valid_script_name(script) { return Err(npm_usage()); }
            let node = resolve_program(root, "node")?;
            let cli = node.with_file_name(r"node_modules\npm\bin\npm-cli.js").canonicalize().ok()
                .filter(|cli| cli.is_file() && !cli.starts_with(root))
                .ok_or("Use a Node installation on PATH with npm installed beside node.exe.")?;
            // Without the `\\?\` prefix canonicalize adds: Node cannot resolve its main script from it.
            if cli.to_str().is_none() { return Err("The npm CLI path is not Unicode.".into()); }
            launch_args.insert(0, crate::browse::display_path(&cli));
            node
        } else {
            resolve_program(root, &definition.program)?
        };
        let entry = Self { definition, program_path, launch_args, grant: None };
        entry.fingerprint(root)?;
        Ok(entry)
    }

    fn shown(&self) -> Value {
        self.shown_with_program(&self.program_path)
    }

    fn shown_with_program(&self, program: &Path) -> Value {
        json!({ "definition": self.definition, "program_path": crate::browse::display_path(program),
                "launch_args": self.launch_args })
    }

    fn program_in(&self, root: &Path) -> Result<PathBuf, String> {
        if self.definition.program.contains(['/', '\\']) {
            resolve_program(root, &self.definition.program)
        } else {
            Ok(self.program_path.clone())
        }
    }

    fn fingerprint(&self, root: &Path) -> Result<(Fingerprint, Vec<File>), String> {
        let program_path = self.program_in(root)?;
        if !program_path.is_file() || program_path.canonicalize().ok().as_ref() != Some(&program_path) {
            return Err("The resolved executable moved or is unavailable. Edit the action to resolve it again.".into());
        }
        let dir = folder(root, &self.definition.folder)?;
        let cwd = dir.strip_prefix(root).map_err(|_| "The action folder leaves the project.")?;
        let definition = [
            ("name", json!(self.definition.name)),
            ("program", json!([self.definition.program, program_path])),
            ("arguments", json!([self.definition.args, self.launch_args])),
            ("folder", json!(self.definition.folder)),
            ("timeout", json!(self.definition.timeout_ms)),
        ].into_iter().map(|(field, value)| (field.to_owned(), digest(value.to_string().as_bytes()))).collect();
        let mut inputs = BTreeMap::new();
        let mut pins = Vec::new();
        // Keep the checked project files open with read sharing through execution.
        let mut capture = |rel: &Path, script: Option<&str>| -> Result<(), String> {
            let found = if rel.file_name().is_some_and(|n| n == ".npmrc") { app_only_input(root, rel) } else { tools::resolve_existing(root, rel) };
            let Some(path) = found.map_err(|_| "An action input is blocked.")? else {
                if script.is_some() { return Err("The action folder needs a package.json with this npm script.".into()); }
                return Ok(());
            };
            if path.is_dir() && script.is_none() { return Ok(()); }
            let label = path.strip_prefix(root).map_err(|_| "An action input leaves the project.")?
                .to_string_lossy().replace('\\', "/");
            if inputs.contains_key(&label) { return Ok(()); }
            let (file, _) = tools::open_plain_file(&path, 1).map_err(|_| "Could not lock an action input for reading.")?;
            let bytes = read(&file, INPUT_LIMIT).map_err(|_| "Could not read an action input of up to 4 MiB.")?;
            let hash = if let Some(name) = script {
                let package: Value = serde_json::from_slice(&bytes).map_err(|_| "package.json is invalid.")?;
                let scripts = &package["scripts"];
                if !scripts[name].is_string() { return Err("The named npm script is missing from package.json.".into()); }
                digest(&serde_json::to_vec(&[&scripts[name], &scripts[format!("pre{name}")], &scripts[format!("post{name}")]])
                    .map_err(|_| "Could not encode the npm scripts.")?)
            } else {
                digest(&bytes)
            };
            inputs.insert(label, hash);
            pins.push(file);
            Ok(())
        };
        if let Ok(program) = program_path.strip_prefix(root) { capture(program, None)?; }
        let exe = program_path.file_stem().unwrap_or_default().to_string_lossy();
        if self.definition.program.eq_ignore_ascii_case("npm") {
            capture(&cwd.join("package.json"), Some(&self.definition.args[1]))?;
            for dir in cwd.ancestors() {
                capture(&dir.join(".npmrc"), None)?;
            }
        } else if exe.eq_ignore_ascii_case("make") || exe.eq_ignore_ascii_case("gmake") {
            for file in ["GNUmakefile", "makefile", "Makefile"] { capture(&cwd.join(file), None)?; }
        } else if exe.eq_ignore_ascii_case("cargo") {
            for dir in cwd.ancestors() {
                let manifest = dir.join("Cargo.toml");
                capture(&manifest, None)?;
                if root.join(&manifest).is_file() {
                    capture(&dir.join("build.rs"), None)?;
                    break;
                }
            }
        }
        for arg in &self.definition.args {
            // A complete relative argv value can name a script. Options and embedded paths
            // are interpreted by the selected program.
            if !arg.is_empty() && !arg.starts_with('-') {
                if let Ok(rel) = relative(arg) { capture(&cwd.join(rel), None)?; }
            }
        }
        Ok((Fingerprint { definition, inputs }, pins))
    }

    fn changes(&self, current: &Fingerprint) -> Vec<String> {
        let Some(old) = &self.grant else { return vec![]; };
        let mut changes = Vec::new();
        for (field, hash) in &current.definition {
            if old.definition.get(field) != Some(hash) { changes.push(format!("Action {field} changed.")); }
        }
        for name in old.inputs.keys().chain(current.inputs.keys()) {
            if old.inputs.get(name) != current.inputs.get(name) {
                let change = format!("Project input changed: {name}");
                if !changes.contains(&change) { changes.push(change); }
            }
        }
        changes
    }
}

fn digest(bytes: &[u8]) -> String { URL_SAFE_NO_PAD.encode(Sha256::digest(bytes)) }

fn valid_script_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
}

fn npm_usage() -> String { "For npm, enter exactly two arguments: run and the script name.".into() }

pub(crate) fn for_chat(chat: &str, root: &Path) -> Result<String, String> {
    let id = store::chat_project(chat).ok_or("This chat has no project in the app.")?;
    if files::workspace_root(&id, Some(chat))? != root { return Err("The chat's project has changed.".into()); }
    Ok(id)
}

pub(crate) fn list(project: &str) -> Result<Value, String> {
    let _guard = STORE.lock().unwrap();
    let data = load(&path()?)?;
    let list: Vec<_> = data.get(project).into_iter().flat_map(|entries| entries.values())
        .map(|entry| json!({ "name": entry.definition.name, "folder": entry.definition.folder })).collect();
    Ok(json!({ "actions": list }))
}

pub(crate) fn prepare(project: String, root: &Path, name: &str) -> Result<Prepared, String> {
    let _guard = STORE.lock().unwrap();
    let data = load(&path()?)?;
    let entry = data.get(&project).and_then(|items| items.get(name))
        .ok_or("Unknown project action. Call list_actions to see the actions for this project.")?;
    let (fingerprint, _) = entry.fingerprint(root)?;
    let granted = entry.grant.as_ref() == Some(&fingerprint);
    let preview = json!({ "action": entry.shown_with_program(&entry.program_in(root)?), "changes": entry.changes(&fingerprint) });
    Ok(Prepared { project, name: name.to_owned(), fingerprint, granted, preview })
}

pub(crate) fn check_fingerprints(
    actions_path: &Path, project: &str, root: &Path, names: &HashSet<String>,
) -> Result<BTreeMap<String, String>, String> {
    if names.is_empty() { return Ok(BTreeMap::new()); }
    let _guard = STORE.lock().unwrap();
    let data = load(actions_path)?;
    Ok(data.get(project).into_iter().flat_map(|entries| entries.iter())
        .filter(|(name, _)| names.contains(*name))
        .filter_map(|(name, entry)| {
            entry.fingerprint(root).ok().map(|(fingerprint, _)| (name.clone(), fingerprint.key()))
        }).collect())
}

pub(crate) fn launch<T>(
    prepared: &Prepared, root: &Path, approval: Approval,
    start: impl FnOnce(&Path, &[String], &Path, &str, Option<u64>, Vec<File>) -> Result<T, String>,
) -> Result<T, String> {
    let _guard = STORE.lock().unwrap();
    let path = path()?;
    let mut data = load(&path)?;
    let entry = data.get_mut(&prepared.project).and_then(|items| items.get_mut(&prepared.name))
        .ok_or("The action was removed. Call list_actions before trying again.")?;
    let (current, pins) = entry.fingerprint(root)?;
    if current != prepared.fingerprint {
        return Err("The action changed before it could start. Call run_action again for a fresh check.".into());
    }
    if approval == Approval::Granted && entry.grant.as_ref() != Some(&current) {
        return Err("The action grant was revoked. Call run_action again for approval.".into());
    }
    let dir = folder(root, &entry.definition.folder)?;
    let program = entry.program_in(root)?;
    if matches!(approval, Approval::Remember(_)) {
        entry.grant = Some(current);
        save(&path, &data)?;
    }
    let entry = &data[&prepared.project][&prepared.name];
    start(&program, &entry.launch_args, &dir, &entry.definition.name, entry.definition.timeout_ms, pins)
}

/// The user allows the action as it is now, to run without asking.
pub(crate) fn allow(project: &str, root: &Path, name: &str, expected: &str) -> Result<(), String> {
    edit(project, |entries| {
        let entry = entries.get_mut(name).ok_or("That action no longer exists.")?;
        let (current, _pins) = entry.fingerprint(root)?;
        if current.key() != expected { return Err("The action changed again. Review it in Settings, Actions.".into()); }
        entry.grant = Some(current);
        Ok(())
    })
}

#[tauri::command]
pub fn actions_list(webview: Webview, project: String, chat: Option<String>) -> Result<Vec<Value>, String> {
    attach::main_only(&webview)?;
    let root = files::workspace_root(&project, chat.as_deref())?;
    let _guard = STORE.lock().unwrap();
    let data = load(&path()?)?;
    Ok(data.get(&project).into_iter().flat_map(|items| items.values()).map(|entry| {
        let mut shown = entry.shown();
        let fingerprint = entry.fingerprint(&root);
        if let Ok((current, _)) = &fingerprint { shown["fingerprint"] = json!(current.key()); }
        let (state, changes) = match fingerprint {
            Ok((current, _)) if entry.grant.as_ref() == Some(&current) => ("granted", vec![]),
            Ok((current, _)) if entry.grant.is_some() => ("changed", entry.changes(&current)),
            Ok(_) => ("ungranted", vec![]),
            Err(error) => ("unavailable", vec![error]),
        };
        shown["grant_state"] = json!(state);
        shown["changes"] = json!(changes);
        shown
    }).collect())
}

fn upsert(entries: &mut BTreeMap<String, Entry>, previous: Option<&str>, mut entry: Entry) -> Result<(), String> {
    let name = entry.definition.name.clone();
    if previous != Some(&name) && entries.contains_key(&name) {
        return Err("An action with this name already exists.".into());
    }
    if let Some(previous) = previous {
        let old = entries.remove(previous).ok_or("That action no longer exists.")?;
        entry.grant = old.grant;
    } else if entries.len() >= MAX_ACTIONS {
        return Err("This project already has 32 actions.".into());
    }
    entries.insert(name, entry);
    Ok(())
}

fn edit(project: &str, f: impl FnOnce(&mut BTreeMap<String, Entry>) -> Result<(), String>) -> Result<(), String> {
    let _guard = STORE.lock().unwrap();
    store::project(project).ok_or("This project is no longer in the app.")?;
    let path = path()?;
    let mut data = load(&path)?;
    f(data.entry(project.to_owned()).or_default())?;
    data.retain(|_, actions| !actions.is_empty());
    save(&path, &data)
}

pub(crate) fn forget_project(project: &str) -> Result<(), String> {
    let _guard = STORE.lock().unwrap();
    let path = path()?;
    let mut data = load(&path)?;
    if data.remove(project).is_some() { save(&path, &data)?; }
    Ok(())
}

#[tauri::command]
pub fn action_add(webview: Webview, project: String, definition: Definition) -> Result<(), String> {
    attach::main_only(&webview)?;
    add(&project, definition)
}

pub(crate) fn add(project: &str, definition: Definition) -> Result<(), String> {
    let entry = Entry::new(&files::project_root(project)?, definition)?;
    edit(project, |entries| upsert(entries, None, entry))
}

#[tauri::command]
pub fn action_edit(webview: Webview, project: String, name: String, definition: Definition) -> Result<(), String> {
    attach::main_only(&webview)?;
    edit_action(&project, &name, definition)
}

/// Check history follows the saved actions, so it changes only after the actions file is saved:
/// a failed save leaves both the action and its check results as they were.
pub(crate) fn edit_action(project: &str, name: &str, definition: Definition) -> Result<(), String> {
    let definition_name = definition.name.clone();
    let entry = Entry::new(&files::project_root(project)?, definition)?;
    let mut checks = (false, false);
    edit(project, |entries| {
        let old = entries.get(name).ok_or("That action no longer exists.")?;
        let renamed = entry.definition.name != name;
        let changed = entry.definition != old.definition || entry.program_path != old.program_path
            || entry.launch_args != old.launch_args;
        upsert(entries, Some(name), entry)?;
        checks = (renamed, changed);
        Ok(())
    })?;
    match checks {
        (true, _) => {
            store::rename_auto_check(project, name, Some(&definition_name))?;
            crate::checks::forget_action(project, name)
        }
        (false, true) => crate::checks::invalidate(project, Some(name)),
        _ => Ok(()),
    }
}

#[tauri::command]
pub fn action_delete(webview: Webview, project: String, name: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    delete_action(&project, &name)
}

pub(crate) fn delete_action(project: &str, name: &str) -> Result<(), String> {
    edit(project, |entries| entries.remove(name).map(drop).ok_or("That action no longer exists.".into()))?;
    store::rename_auto_check(project, name, None)?;
    crate::checks::forget_action(project, name)
}

fn revoke(entries: &mut BTreeMap<String, Entry>, name: &str) -> Result<(), String> {
    entries.get_mut(name).ok_or("That action no longer exists.")?.grant = None;
    Ok(())
}

#[tauri::command]
pub fn action_revoke(webview: Webview, project: String, name: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    edit(&project, |entries| revoke(entries, &name))
}

#[tauri::command]
pub fn actions_suggest(webview: Webview, project: String) -> Result<Vec<Definition>, String> {
    attach::main_only(&webview)?;
    suggest(&files::project_root(&project)?)
}

fn suggest(root: &Path) -> Result<Vec<Definition>, String> {
    let mut suggestions = Vec::new();
    let mut add = |name: &str, program: &str, args: &[&str]| {
        if valid_name(name) && suggestions.len() < MAX_ACTIONS {
            suggestions.push(Definition { name: name.into(), program: program.into(),
                args: args.iter().map(|arg| (*arg).into()).collect(), folder: ".".into(), timeout_ms: None });
        }
    };
    let existing = |name: &str| tools::resolve_existing(root, Path::new(name))
        .map_err(|_| "A project action manifest is blocked.".to_string());
    if let Some(path) = existing("package.json")? {
        let (file, _) = tools::open_plain_file(&path, 1).map_err(|_| "Could not open package.json.")?;
        let bytes = read(file, INPUT_LIMIT).map_err(|_| "Could not read package.json of up to 4 MiB.")?;
        let package: Value = serde_json::from_slice(&bytes).map_err(|_| "package.json is invalid.")?;
        for (script, value) in package["scripts"].as_object().into_iter().flatten() {
            if value.is_string() && valid_script_name(script) {
                add(&script.to_ascii_lowercase().replace([':', '.'], "-"), "npm", &["run", script]);
            }
        }
    }
    if existing("Cargo.toml")?.is_some_and(|path| path.is_file()) {
        for name in ["test", "build", "check", "clippy"] { add(name, "cargo", &[name]); }
    }
    if let Some(path) = existing("Makefile")?.filter(|path| path.is_file()) {
        add("make", "make", &["-f", "Makefile"]);
        let (file, _) = tools::open_plain_file(&path, 1).map_err(|_| "Could not open Makefile.")?;
        let bytes = read(file, INPUT_LIMIT).map_err(|_| "Could not read Makefile of up to 4 MiB.")?;
        let contents = String::from_utf8_lossy(&bytes);
        for target in ["test", "lint", "build", "dev"] {
            if contents.lines().any(|line| line.strip_prefix(target).is_some_and(|rest| rest.trim_start().starts_with(':'))) {
                add(target, "make", &["-f", "Makefile", target]);
            }
        }
    }
    Ok(suggestions)
}

/// `.npmrc` is hidden from Gemini (it can hold registry tokens), but an npm action's grant still
/// pins its hash: the folder goes through the project checks and the file itself through the
/// link check; its content is only hashed, never shown.
fn app_only_input(root: &Path, rel: &Path) -> Result<Option<PathBuf>, String> {
    let (Some(dir), Some(name)) = (rel.parent(), rel.file_name()) else { return Ok(None) };
    let Some(dir) = tools::resolve_existing(root, dir)? else { return Ok(None) };
    let path = dir.join(name);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) => tools::check_link(&path, &meta).map(|()| Some(path)).map_err(|e| e.to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    pub(crate) struct Fixture { pub root: PathBuf, pub data: PathBuf }

    impl Fixture {
        pub(crate) fn new() -> Self {
            let temp = std::env::temp_dir().join(format!("progravity-actions-{}", store::new_id()));
            let root = temp.join("project");
            fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let data = root.with_file_name("project-actions.json");
            Self { root, data }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) { fs::remove_dir_all(self.root.parent().unwrap()).unwrap(); }
    }

    fn definition() -> Definition {
        Definition { name: "example".into(), program: "./runner.exe".into(),
            args: vec!["script.js".into()], folder: ".".into(), timeout_ms: None }
    }

    pub(crate) fn timed_definition(timeout_ms: u64) -> Definition {
        Definition { timeout_ms: Some(timeout_ms), ..definition() }
    }

    pub(crate) fn seed(fixture: &Fixture) {
        seed_for(fixture, "p");
    }

    pub(crate) fn seed_for(fixture: &Fixture, project: &str) {
        fs::write(fixture.root.join("runner.exe"), b"example exe").unwrap();
        fs::write(fixture.root.join("script.js"), b"first").unwrap();
        let entry = Entry::new(&fixture.root, definition()).unwrap();
        save(&fixture.data, &Data::from([(project.into(), BTreeMap::from([("example".into(), entry)]))])).unwrap();
    }

    #[test]
    fn validates_names_paths_programs_and_timeouts() {
        let fixture = Fixture::new();
        seed(&fixture);
        let mut def = definition();
        def.name = "x;\ny".into();
        assert!(Entry::new(&fixture.root, def).unwrap_err().contains("name"));
        for folder in [r"C:\Users", "../other", ".env", "folder. "] {
            let def = Definition { folder: folder.into(), ..definition() };
            assert!(Entry::new(&fixture.root, def).unwrap_err().contains("path"));
        }
        let def = Definition { program: "./wrapper.cmd".into(), ..definition() };
        assert!(Entry::new(&fixture.root, def).unwrap_err().contains("native Windows"));
        let def = Definition { timeout_ms: Some(0), ..definition() };
        assert!(Entry::new(&fixture.root, def).unwrap_err().contains("timeout"));
        let def = Definition { args: vec!["a\0b".into()], ..definition() };
        assert!(Entry::new(&fixture.root, def).unwrap_err().contains("NUL"));
    }

    #[tokio::test]
    async fn definition_and_script_edits_invalidate_a_saved_grant() {
        let fixture = Fixture::new();
        seed(&fixture);
        TEST_PATH.scope(fixture.data.clone(), async {
            let prepare = || prepare("p".into(), &fixture.root, "example").unwrap();
            let first = prepare();
            assert!(!first.granted());
            let start = |_: &Path, _: &[String], _: &Path, _: &str, _: Option<u64>, _: Vec<File>| Ok(());
            launch(&first, &fixture.root, Approval::Remember(0), start).unwrap();
            assert!(prepare().granted());

            let mut data = load(&fixture.data).unwrap();
            let def = Definition { timeout_ms: Some(100), ..definition() };
            let entry = Entry::new(&fixture.root, def).unwrap();
            upsert(data.get_mut("p").unwrap(), Some("example"), entry).unwrap();
            save(&fixture.data, &data).unwrap();
            let edited = prepare();
            assert!(!edited.granted());
            assert_eq!(edited.preview()["changes"], json!(["Action timeout changed."]));
            assert!(launch(&first, &fixture.root, Approval::Granted, start).unwrap_err().contains("changed"));

            launch(&edited, &fixture.root, Approval::Remember(0), start).unwrap();
            fs::write(fixture.root.join("script.js"), b"changed").unwrap();
            let edited = prepare();
            assert!(!edited.granted());
            assert_eq!(edited.preview()["changes"], json!(["Project input changed: script.js"]));
            launch(&edited, &fixture.root, Approval::Remember(0), start).unwrap();

            let admitted = prepare();
            let mut data = load(&fixture.data).unwrap();
            revoke(data.get_mut("p").unwrap(), "example").unwrap();
            save(&fixture.data, &data).unwrap();
            assert!(!prepare().granted());
            assert!(launch(&admitted, &fixture.root, Approval::Granted, start).unwrap_err().contains("revoked"));
            assert_eq!(list("p").unwrap(), json!({ "actions": [{ "name": "example", "folder": "." }] }));
            assert_eq!(list("other").unwrap(), json!({ "actions": [] }));
        }).await;
    }

    #[test]
    fn npm_checks_the_script_and_lifecycle_hooks_without_hashing_other_scripts() {
        let fixture = Fixture::new();
        seed(&fixture);
        let mut entry = Entry::new(&fixture.root, definition()).unwrap();
        // Exercise the npm input policy without requiring npm or Node for cargo test.
        entry.definition.program = "npm".into();
        entry.definition.args = vec!["run".into(), "test".into()];
        let write = |scripts: Value| fs::write(fixture.root.join("package.json"),
            json!({ "scripts": scripts }).to_string()).unwrap();
        write(json!({ "test": "x", "pretest": "a", "dev": "z" }));
        let original = entry.fingerprint(&fixture.root).unwrap().0;
        write(json!({ "test": "x", "pretest": "a", "dev": "other" }));
        assert_eq!(entry.fingerprint(&fixture.root).unwrap().0, original);
        write(json!({ "test": "x", "pretest": "b", "dev": "z" }));
        assert_ne!(entry.fingerprint(&fixture.root).unwrap().0, original);
        // `.npmrc` is hidden from Gemini but still pins the grant: a new or changed one revokes it.
        let before = entry.fingerprint(&fixture.root).unwrap().0;
        fs::write(fixture.root.join(".npmrc"), "registry=https://registry.example/\n").unwrap();
        let with_npmrc = entry.fingerprint(&fixture.root).unwrap().0;
        assert_ne!(with_npmrc, before);
        fs::write(fixture.root.join(".npmrc"), "registry=https://other.example/\n").unwrap();
        assert_ne!(entry.fingerprint(&fixture.root).unwrap().0, with_npmrc);
    }
}
