//! The owner's global and per-project agent files. Only bounded, checked text enters a prompt.
pub(crate) mod context;
mod ignores;
pub(crate) mod memory;

pub(crate) use context::{definition, use_skill, Issue};
pub use context::{first_message, with_path_context};
pub(crate) use context::{harness_message, parts, Part};
pub(crate) use ignores::ProjectIgnores;
pub use memory::{remember, suggests};

use crate::{attach, store, tools};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Webview};
use tauri_plugin_opener::OpenerExt;

pub const HOME_DIR: &str = ".progravity";
pub(crate) const PROJECT_DIR: &str = ".agents";
const GLOBAL: &str = "AGENTS.md";
const LOCAL: &str = "AGENTS.local.md";
const PROJECT_NAMES: [&str; 3] = [GLOBAL, "GEMINI.md", "CLAUDE.md"];
const LIMIT: usize = 32 * 1024;
const FILE_LIMIT: usize = 256 * 1024;
const DIRECTORY_LIMIT: usize = 512;
static WRITES: Mutex<()> = Mutex::new(());

pub(crate) fn owner_config_path(root: &Path, name: &str) -> PathBuf {
    root.join(PROJECT_DIR).join(name)
}

pub(crate) fn project_owner_config(rel: &str) -> bool {
    let mut parts = rel.split(['/', '\\']).filter(|p| !matches!(*p, "" | ".")).peekable();
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case(PROJECT_DIR) && parts.peek().is_some_and(|next| {
            next.eq_ignore_ascii_case("hooks.json") || next.eq_ignore_ascii_case("mcp.json")
        }) { return true; }
    }
    false
}

pub(crate) fn read_owner_config(path: &Path) -> Result<Option<String>, String> {
    let ancestors: Vec<_> = path.ancestors().filter(|p| p.has_root()).collect();
    for part in ancestors.into_iter().rev() {
        let meta = match fs::symlink_metadata(part) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("Could not open configuration.".into()),
        };
        tools::check_link(part, &meta).map_err(|_| "Configuration cannot use linked paths.")?;
    }
    let canonical = path.canonicalize().map_err(|_| "Could not open configuration.")?;
    let displayed = crate::browse::display_path(&canonical);
    let expected = crate::browse::display_path(path);
    if (cfg!(windows) && !displayed.eq_ignore_ascii_case(&expected))
        || (cfg!(not(windows)) && displayed != expected)
    {
        return Err("The configuration path changed.".into());
    }
    read_text(&canonical, 64 * 1024, false).map(|read| Some(read.text))
}

/// A project's own `.agents/hooks.json` or `.agents/mcp.json`. Both run commands, and a cloned
/// repository can ship them, so only text whose exact SHA-256 the owner approved may run.
pub(crate) enum ProjectConfig {
    Absent,
    Off,
    Pending { text: String, sha256: String, changed: bool },
    Approved(String),
}

/// What Settings shows: the state, and for a file waiting on the owner, the exact text to review.
#[derive(Serialize)]
pub(crate) struct ConfigReview {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

impl ProjectConfig {
    pub(crate) fn approved(&self) -> Option<&str> {
        match self { Self::Approved(text) => Some(text), _ => None }
    }

    pub(crate) fn review(&self) -> ConfigReview {
        let (state, sha256, text) = match self {
            Self::Absent => ("absent", None, None),
            Self::Off => ("off", None, None),
            Self::Approved(_) => ("approved", None, None),
            Self::Pending { text, sha256, changed } =>
                (if *changed { "changed" } else { "new" }, Some(sha256.clone()), Some(text.clone())),
        };
        ConfigReview { state, sha256, text }
    }
}

fn config_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads `name` under `root` (the project or its chat's worktree) and checks it against the approval.
pub(crate) fn project_config(project: &store::Project, root: &Path, name: &str) -> Result<ProjectConfig, String> {
    if !project.instructions_enabled { return Ok(ProjectConfig::Off); }
    let Some(text) = read_owner_config(&owner_config_path(root, name))? else { return Ok(ProjectConfig::Absent) };
    let sha256 = config_digest(&text);
    Ok(match project.approved_configs.get(name) {
        Some(saved) if *saved == sha256 => ProjectConfig::Approved(text),
        saved => ProjectConfig::Pending { text, sha256, changed: saved.is_some() },
    })
}

/// Approve the exact text the owner reviewed (`sha256`), or withdraw the approval (`None`).
#[tauri::command]
pub async fn project_config_trust(
    webview: Webview, project: String, name: String, sha256: Option<String>,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    if !matches!(name.as_str(), "hooks.json" | "mcp.json") { return Err("Unknown project configuration.".into()); }
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(reviewed) = &sha256 {
            let root = crate::files::project_root(&project)?;
            let text = read_owner_config(&owner_config_path(&root, &name))?.ok_or("That file no longer exists.")?;
            if config_digest(&text) != *reviewed {
                return Err("The file changed after you reviewed it. Review it again.".into());
            }
        }
        store::set_project_config_approval(&project, &name, sha256)
    }).await.map_err(|_| "Could not save the approval.")?
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Included {
    pub name: String,
    pub bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Global,
    Project,
}

#[derive(Clone)]
pub struct Source {
    root: PathBuf,
    prefix: PathBuf,
    pub scope: Scope,
}

impl Source {
    /// The app's data folder itself, so project path rules never need to allow its name.
    pub fn global() -> Result<Self, String> {
        Ok(Self {
            root: store::data_dir()?.canonicalize().map_err(io_error)?,
            prefix: PathBuf::new(),
            scope: Scope::Global,
        })
    }

    pub fn project(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            prefix: PROJECT_DIR.into(),
            scope: Scope::Project,
        }
    }

    pub fn target(&self, rel: &Path) -> Result<PathBuf, String> {
        tools::resolve_at(&self.root, &self.prefix.join(rel), true)
    }

    fn existing(&self, rel: &Path) -> Result<Option<PathBuf>, String> {
        tools::resolve_existing(&self.root, &self.prefix.join(rel))
    }

    pub fn read(&self, rel: &Path, limit: usize, truncate: bool) -> Result<Option<Text>, String> {
        read_at(&self.root, &self.prefix.join(rel), limit, truncate)
    }

    pub fn entries(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        let Some(path) = self.existing(dir)? else {
            return Ok(vec![]);
        };
        let mut entries = fs::read_dir(path)
            .map_err(io_error)?
            .take(DIRECTORY_LIMIT + 1)
            .map(|entry| entry.map(|e| dir.join(e.file_name())).map_err(io_error))
            .collect::<Result<Vec<_>, _>>()?;
        if entries.len() > DIRECTORY_LIMIT {
            return Err(format!("Agent file directories can contain at most {DIRECTORY_LIMIT} entries."));
        }
        entries.sort_unstable();
        Ok(entries)
    }
}

pub struct Text {
    pub text: String,
    pub truncated: bool,
    /// What an instruction file asked for with `@` and did not get.
    issues: Vec<String>,
}

fn io_error(e: io::Error) -> String {
    e.to_string()
}

pub(crate) fn read_at(root: &Path, rel: &Path, limit: usize, truncate: bool) -> Result<Option<Text>, String> {
    let Some(path) = tools::resolve_existing(root, rel)? else {
        return Ok(None);
    };
    read_text(&path, limit, truncate).map(Some)
}

fn read_text(path: &Path, limit: usize, truncate: bool) -> Result<Text, String> {
    let (file, _) = tools::open_plain_file(path, tools::SHARE_ALL)?;
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    let truncated = bytes.len() > limit;
    if truncated && !truncate {
        return Err(format!("File exceeds {} KiB.", limit / 1024));
    }
    bytes.truncate(limit);
    let mut text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) if truncated && e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).expect("validated UTF-8 prefix")
        }
        Err(_) => return Err("File must be UTF-8 text.".into()),
    };
    // Some editors and PowerShell 5.1 write one. Left in, it would be part of the first line: an
    // ignore pattern that protects nothing, or a skill without a header.
    if text.starts_with('\u{feff}') { text.drain(..'\u{feff}'.len_utf8()); }
    Ok(Text { text, truncated, issues: Vec::new() })
}

/// The user's global AGENTS.md, for an export (portable.rs).
pub(crate) fn instructions(home: &Source) -> Result<Option<String>, String> {
    Ok(home.read(Path::new(GLOBAL), LIMIT, false)?.map(|t| t.text).filter(|t| !t.trim().is_empty()))
}

/// Take the ones out of an export, unless there are others here: then false, and nothing is changed.
pub(crate) fn add_instructions(home: &Source, text: &str) -> Result<bool, String> {
    let _guard = WRITES.lock().unwrap();
    if let Some(own) = instructions(home)? { return Ok(own.trim() == text.trim()); }
    if !text.trim().is_empty() { atomic(&home.target(Path::new(GLOBAL))?, text, LIMIT)?; }
    Ok(true)
}

fn utf8_prefix(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit.min(text.len()))]
}

fn project(id: &str) -> Result<(store::Project, PathBuf), String> {
    let project = store::project(id).ok_or("That project no longer exists.")?;
    let root = Path::new(&project.path).canonicalize().map_err(io_error)?;
    tools::check_project_root(&root)?;
    Ok((project, root))
}

pub fn source(scope: Scope, project_id: Option<&str>) -> Result<Source, String> {
    match scope {
        Scope::Global => Source::global(),
        Scope::Project => {
            let (_, root) = project(project_id.ok_or("Choose a project first.")?)?;
            Ok(Source::project(&root))
        }
    }
}

pub fn project_source(id: Option<&str>) -> Result<Option<Source>, String> {
    let Some(id) = id else { return Ok(None) };
    let (project, root) = project(id)?;
    Ok(project.instructions_enabled.then(|| Source::project(&root)))
}

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err("Names must use 1–64 lowercase ASCII letters, digits or hyphens.".into());
    }
    Ok(())
}

/// The fields of a skill, rule, command or agent. One that cannot be read says so when it is asked for: files made for
/// other agents have fields this app knows nothing about.
#[derive(Default)]
pub struct Header {
    fields: BTreeMap<String, Result<Vec<String>, String>>,
}

impl Header {
    pub fn scalar(&self, key: &str) -> Result<Option<&str>, String> {
        match self.list(key)? {
            None => Ok(None),
            Some([value]) if !value.is_empty() => Ok(Some(value)),
            Some(_) => Err(format!("Frontmatter {key} needs one nonempty value.")),
        }
    }

    pub fn list(&self, key: &str) -> Result<Option<&[String]>, String> {
        self.fields.get(key).map(|v| v.as_deref().map_err(Clone::clone)).transpose()
    }

    pub fn required(&self, key: &str) -> Result<&str, String> {
        self.scalar(key)?
            .ok_or_else(|| format!("Frontmatter is missing {key}."))
    }
}

fn scalar(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') {
        return serde_json::from_str(raw)
            .map_err(|_| "Invalid double-quoted frontmatter value.".into());
    }
    if let Some(value) = raw.strip_prefix('\'') {
        return value
            .strip_suffix('\'')
            .map(|v| v.replace("''", "'"))
            .ok_or_else(|| "Invalid single-quoted frontmatter value.".into());
    }
    Ok(raw.to_owned())
}

/// The part of YAML such headers use: text on one line or several, `>` and `|` blocks, and lists.
pub fn frontmatter(text: &str) -> Result<(Header, &str), String> {
    const FORM: &str = "Frontmatter needs key: value lines.";
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|first| first.trim_end() == "---") else {
        return Ok((Header::default(), text));
    };
    let mut body = first.len();
    // Each field with the lines that belong to it: indented ones, and list items, which may stand at the edge.
    let mut fields: Vec<(&str, &str, Vec<&str>)> = vec![];
    for line in lines {
        body += line.len();
        let line = line.trim_end();
        if line == "---" {
            let mut header = Header::default();
            for (key, value, more) in fields {
                if header.fields.insert(key.to_owned(), field(key, value, &more)).is_some() {
                    return Err("Frontmatter contains a duplicate key.".into());
                }
            }
            return Ok((header, &text[body..]));
        }
        if line.starts_with('#') { continue; }
        if line.is_empty() || line.starts_with([' ', '\t']) || line == "-" || line.starts_with("- ") {
            match fields.last_mut() {
                Some((.., more)) => more.push(line),
                None if line.is_empty() => {}
                None => return Err(FORM.into()),
            }
            continue;
        }
        let (key, value) = line.split_once(':').filter(|(key, _)| !key.trim().is_empty()).ok_or(FORM)?;
        fields.push((key.trim(), value.trim(), vec![]));
    }
    Err("Frontmatter needs a closing --- line.".into())
}

fn field(key: &str, value: &str, more: &[&str]) -> Result<Vec<String>, String> {
    if value.strip_prefix(['>', '|']).is_some_and(|form| form.chars().all(|c| matches!(c, '+' | '-' | '0'..='9'))) {
        let depth = more.iter().find(|l| !l.is_empty()).map_or(0, |l| l.len() - l.trim_start().len());
        let mut text = String::new();
        for line in more {
            let line = line.get(depth..).unwrap_or_else(|| line.trim_start());
            if value.starts_with('|') || line.is_empty() { text.push_str(line); text.push('\n'); }
            else { if !text.is_empty() && !text.ends_with('\n') { text.push(' '); } text.push_str(line); }
        }
        return Ok(vec![text.trim().to_owned()]);
    }
    let more: Vec<&str> = more.iter().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if value.is_empty() && more.iter().all(|l| l.starts_with("- ")) { return more.iter().map(|l| scalar(l[2..].trim())).collect(); }
    let text = [&[value], &more[..]].concat().join(" ").trim().to_owned();
    if !matches!(key, "paths" | "tools") { return Ok(vec![scalar(&text)?]); }
    let wrong = || format!("Frontmatter {key} must be a list.");
    if value.is_empty() { return Err(wrong()); }
    let text = match text.strip_prefix('[') {
        Some(list) => list.strip_suffix(']').ok_or_else(wrong)?.to_owned(),
        // One quoted text can hold several too.
        None if text.starts_with(['"', '\'']) && text.matches(&text[..1]).count() == 2 => scalar(&text)?,
        None => text,
    };
    // The commas of `*.{ts,tsx}` are its own.
    let mut depth = 0;
    text.split(|c| { match c { '{' => depth += 1, '}' => depth -= 1, _ => {} } c == ',' && depth == 0 })
        .map(str::trim).filter(|v| !v.is_empty()).map(scalar).collect()
}

pub fn atomic(path: &Path, text: &str, limit: usize) -> Result<(), String> {
    if text.len() > limit {
        return Err(format!("Text must be {} KiB or smaller.", limit / 1024));
    }
    let dir = path
        .parent()
        .ok_or("Agent file needs a parent directory.")?;
    fs::create_dir_all(dir).map_err(io_error)?;
    let staged = dir.join(format!(".progravity-edit-{}", store::new_id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(io_error)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result.map_err(io_error)
}

fn delete(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(io_error),
    }
}

#[derive(Serialize)]
pub struct Editable {
    text: String,
    path: PathBuf,
    version: String,
}

impl Editable {
    /// A missing file is an empty one.
    fn new(path: PathBuf, file: Option<Text>) -> Self {
        let text = file.map_or_else(String::new, |t| t.text);
        Self { version: config_digest(&text), text, path }
    }
}

/// Saves an editor's text and gives its new version. `opened` is the version the editor started from:
/// when the file `now` holds another one (a note Gemini added, an edit elsewhere), nothing is saved.
/// The caller holds WRITES.
fn save(path: &Path, text: &str, limit: usize, opened: Option<&str>, now: Option<Text>) -> Result<String, String> {
    if opened.is_some_and(|opened| opened != config_digest(now.as_ref().map_or("", |t| &t.text))) {
        return Err("This file changed after it was opened.".into());
    }
    if text.is_empty() { delete(path)?; } else { atomic(path, text, limit)?; }
    Ok(config_digest(text))
}

#[tauri::command(async)]
pub fn instructions_get_global(webview: Webview) -> Result<Editable, String> {
    attach::main_only(&webview)?;
    let home = Source::global()?;
    Ok(Editable::new(home.target(Path::new(GLOBAL))?, home.read(Path::new(GLOBAL), LIMIT, false)?))
}

#[tauri::command(async)]
pub fn instructions_set_global(webview: Webview, text: String, version: Option<String>) -> Result<String, String> {
    attach::main_only(&webview)?;
    let _guard = WRITES.lock().unwrap();
    let home = Source::global()?;
    let now = version.as_ref().map_or(Ok(None), |_| home.read(Path::new(GLOBAL), LIMIT, false))?;
    save(&home.target(Path::new(GLOBAL))?, &text, LIMIT, version.as_deref(), now)
}

#[tauri::command]
pub fn instructions_open_global(app: AppHandle, webview: Webview) -> Result<(), String> {
    attach::main_only(&webview)?;
    let path = Source::global()?
        .existing(Path::new(GLOBAL))?
        .ok_or("Save global instructions before opening the file.")?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn agent_files_set_project_enabled(
    webview: Webview,
    project: String,
    enabled: bool,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    store::set_project_instructions(&project, enabled)
}

#[tauri::command(async)]
pub fn instructions_get_local(webview: Webview, project: String) -> Result<Editable, String> {
    attach::main_only(&webview)?;
    let (_, root) = self::project(&project)?;
    Ok(Editable::new(tools::resolve_at(&root, Path::new(LOCAL), true)?, read_at(&root, Path::new(LOCAL), LIMIT, false)?))
}

#[tauri::command(async)]
pub fn instructions_set_local(
    webview: Webview,
    project: String,
    text: String,
    version: Option<String>,
) -> Result<String, String> {
    attach::main_only(&webview)?;
    save_local(&self::project(&project)?.1, &text, version.as_deref())
}

fn save_local(root: &Path, text: &str, version: Option<&str>) -> Result<String, String> {
    let _guard = WRITES.lock().unwrap();
    let path = tools::resolve_at(root, Path::new(LOCAL), true)?;
    let now = version.map_or(Ok(None), |_| read_at(root, Path::new(LOCAL), LIMIT, false))?;
    if text.len() > LIMIT {
        return Err("Text must be 32 KiB or smaller.".into());
    }
    if !text.is_empty() && !path.exists() {
        exclude_local(root)?;
    }
    save(&path, text, LIMIT, version, now)
}

fn exclude_local(root: &Path) -> Result<(), String> {
    // Git also resolves the real info/exclude location for linked worktrees.
    let git = |args: &[&str]| {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args)
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        crate::shell::capture_process(&mut cmd).map_err(io_error)
    };
    if !root.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(());
    }
    let out = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    if !out.status.success() {
        return Err("Could not find the project's Git exclude file.".into());
    }
    let git_dir = PathBuf::from(
        String::from_utf8(out.stdout)
            .map_err(|_| "Git exclude path is not valid UTF-8.")?
            .trim_end(),
    )
    .canonicalize()
    .map_err(io_error)?;
    let path = tools::resolve_at(&git_dir, Path::new("info/exclude"), true)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_error)?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).append(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(&path).map_err(io_error)?;
    tools::check_file_handle(&path, &file).map_err(io_error)?;
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err("The Git exclude file is not a plain file.".into());
    }
    let mut current = String::new();
    (&mut file).take(FILE_LIMIT as u64 + 1).read_to_string(&mut current).map_err(io_error)?;
    if current.len() > FILE_LIMIT {
        return Err("The Git exclude file exceeds 256 KiB.".into());
    }
    if !current.lines().any(|line| line == LOCAL) {
        let newline = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        writeln!(file, "{newline}{LOCAL}").map_err(io_error)?;
    }
    Ok(())
}

struct InstructionFiles<'a> {
    root: &'a Path,
    base: &'a Path,
    ignores: &'a ProjectIgnores,
    global: bool,
}

impl InstructionFiles<'_> {
    fn read(&self, rel: &Path) -> Result<Option<Text>, String> {
        self.imported(rel, 0, false, &mut HashSet::new(), &mut 64)
    }

    fn read_nested(&self, rel: &Path) -> Result<Option<Text>, String> {
        self.imported(rel, 0, true, &mut HashSet::new(), &mut 64)
    }

    fn imported(
        &self,
        rel: &Path,
        depth: usize,
        check_ignore: bool,
        seen: &mut HashSet<PathBuf>,
        remaining: &mut usize,
    ) -> Result<Option<Text>, String> {
        let full = self.base.join(rel);
        let Some(path) = tools::resolve_existing(self.root, &full)? else {
            return Ok(None);
        };
        if self.global {
            let name = path.strip_prefix(self.root).map_err(|_| "Import leaves the data folder.")?
                .components().next().ok_or("Choose an instruction file.")?
                .as_os_str().to_string_lossy().to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "ebwebview" | "startup-ui" | "attachments" | "check-results" | "checkpoints"
                    | "recall" | "bin" | "history" | "history.moving" | "chats" | "removed"
                    | "looks" | "worktrees" | "harness" | "update-cache" | "projects"
                    | "hollow.log" | "last-crash.txt" | "bridge.token"
            ) || name.ends_with(".log") || name.ends_with(".token") || name.ends_with(".key")
                || ["connection", "chats", "settings", "agents", "project-actions", "hooks", "mcp", "schedules", "notebooks"].iter().any(|stem| {
                    name.strip_prefix(stem).is_some_and(|suffix| {
                        suffix == ".tmp" || suffix == ".json" || suffix.starts_with(".json.")
                    })
                })
            {
                return Err("Instruction imports cannot read Progravity runtime data.".into());
            }
        }
        if check_ignore {
            self.ignores.check(&path, false)?;
        }
        if depth != 0 {
            *remaining = remaining
                .checked_sub(1)
                .ok_or("Instruction files can import at most 64 files.")?;
        }
        let key = PathBuf::from(path.to_string_lossy().to_ascii_lowercase());
        if !seen.insert(key.clone()) {
            return Err("Instruction imports contain a cycle.".into());
        }
        let raw = match read_text(&path, LIMIT, true) {
            Ok(raw) => raw,
            Err(e) => {
                seen.remove(&key);
                return Err(e);
            }
        };
        let mut result = Text {
            text: String::new(),
            truncated: raw.truncated,
            issues: Vec::new(),
        };
        let mut fence = None;
        for (i, line) in raw.text.split_inclusive('\n').enumerate() {
            let mark = ["```", "~~~"].into_iter().find(|mark| line.trim_start().starts_with(mark));
            if mark.is_some() && (fence.is_none() || fence == mark) {
                fence = if fence.is_none() { mark } else { None };
            }
            let candidate = line
                .trim_end_matches(['\r', '\n'])
                .strip_prefix('@')
                .filter(|s| fence.is_none() && !s.is_empty() && !s.starts_with(char::is_whitespace))
                .filter(|_| !raw.truncated || line.ends_with('\n'));
            let mut keep = true;
            if let Some(path) = candidate {
                let content = if depth >= 3 {
                    Err("Instruction imports exceed three nested levels.".into())
                } else if tools::check_rel(Path::new(path), false).is_err() {
                    // A decorator, a CSS import or a package name is a line like any other.
                    Ok(None)
                } else {
                    let next = rel.parent().unwrap_or(Path::new("")).join(path);
                    self.imported(&next, depth + 1, true, seen, remaining)
                };
                match content {
                    Ok(Some(content)) => {
                        keep = false;
                        result.text.push_str(&content.text);
                        result.truncated |= content.truncated;
                        result.issues.extend(content.issues);
                        if line.ends_with('\n') && !result.text.ends_with('\n') {
                            result.text.push('\n');
                        }
                    }
                    Ok(None) => result.issues.push(format!("Line {} starts with @ but names no file here, so it stays as text.", i + 1)),
                    // The rest of the file still counts.
                    Err(e) => {
                        keep = false;
                        result.issues.push(format!("The import on line {} was left out: {e}", i + 1));
                    }
                }
                result.issues.truncate(20);
            }
            if keep { result.text.push_str(line); }
            if result.text.len() > LIMIT {
                result.text.truncate(result.text.floor_char_boundary(LIMIT));
                result.truncated = true;
                break;
            }
        }
        seen.remove(&key);
        Ok(Some(result))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Fixture(pub PathBuf);

    impl Fixture {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!("progravity-agent-files-{}", store::new_id()));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        pub fn home(&self) -> Source {
            let root = self.0.join(HOME_DIR);
            fs::create_dir_all(&root).unwrap();
            Source {
                root,
                prefix: PathBuf::new(),
                scope: Scope::Global,
            }
        }

        pub fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn imports_stay_in_scope_limit_utf8_and_refuse_cycles_and_links() {
        let fixture = Fixture::new();
        let load = || {
            InstructionFiles {
                root: &fixture.0,
                base: Path::new(""),
                ignores: &ignores::load(&fixture.0, None, true, |_, _, _, _| ()),
                global: false,
            }
            .read(Path::new(GLOBAL))
        };
        fixture.write("AGENTS.md", "before\n@nested/notes.md\nafter");
        fixture.write("nested/notes.md", "@part.md");
        fixture.write("nested/part.md", "middle");
        assert_eq!(load().unwrap().unwrap().text, "before\nmiddle\nafter");
        // A refused import is left out with its reason; the lines around it stay.
        let refused = |reason: &str| {
            let file = load().unwrap().unwrap();
            assert_eq!(file.text, "before\nafter", "{reason}");
            assert!(file.issues.iter().any(|issue| issue.contains(reason)), "{reason}: {:?}", file.issues);
        };
        fixture.write(".agents/ignore", "nested/part.md");
        refused("ignored");
        fs::remove_file(fixture.0.join(".agents/ignore")).unwrap();
        fixture.write("nested/part.md", "@notes.md");
        refused("cycle");
        fixture.write("nested/part.md", "@third.md");
        fixture.write("nested/third.md", "@fourth.md");
        fixture.write("nested/fourth.md", "too deep");
        refused("three");
        fs::remove_file(fixture.0.join("nested/notes.md")).unwrap();
        fs::hard_link(
            fixture.0.join("nested/part.md"),
            fixture.0.join("nested/notes.md"),
        )
        .unwrap();
        let linked = load().unwrap().unwrap();
        assert_eq!(linked.text, "before\nafter");
        assert!(linked.issues[0].contains("linked"), "{:?}", linked.issues);
        // A line that names no file is text, and a code block is never read for imports.
        fixture.write("nested/ok.md", "imported");
        fixture.write(GLOBAL, "@app.get(\"/items\")\n@pytest.fixture\n@../outside.md\n```py\n@nested/ok.md\n```\n@nested/ok.md\n");
        let file = load().unwrap().unwrap();
        assert_eq!(file.text, "@app.get(\"/items\")\n@pytest.fixture\n@../outside.md\n```py\n@nested/ok.md\n```\nimported\n");
        assert_eq!(file.issues.len(), 3, "{:?}", file.issues);
        assert!(file.issues[1].starts_with("Line 2 "));
        let boundary = "x".repeat(LIMIT - 1) + "é";
        fixture.write(GLOBAL, &boundary);
        let file = load().unwrap().unwrap();
        assert!(file.truncated);
        assert_eq!(file.text.len(), LIMIT - 1);
    }

    #[test]
    fn global_imports_keep_agent_notes_but_refuse_runtime_data() {
        let fixture = Fixture::new();
        let ignores = ProjectIgnores::default();
        let files = InstructionFiles { root: &fixture.0, base: Path::new(""), ignores: &ignores, global: true };
        fixture.write("notes/context.md", "allowed");
        fixture.write(GLOBAL, "@notes/context.md");
        assert_eq!(files.read(Path::new(GLOBAL)).unwrap().unwrap().text, "allowed");
        for name in ["connection.json", "connection.tmp", "connection.json.bad-1", "ChAtS.json",
            "EBWebView/profile.txt", "attachments/draft.txt", "agents.json", "settings.tmp",
            "Check-Results/check.json", "check-results/check.tmp", "connection.json.last-good",
            "connection.json.last-good.tmp", "checkpoints/record.json", "project-actions.json", "recall/chat/command.txt",
            "History/chats/chat.json", "history/index.json", "history.moving/chats/chat.json", "bin/chat.jsonl"] {
            fixture.write(name, "private");
            fixture.write(GLOBAL, &format!("@{name}"));
            let file = files.read(Path::new(GLOBAL)).unwrap().unwrap();
            assert!(file.text.is_empty() && file.issues[0].contains("runtime data"), "{name}: {:?}", file.issues);
        }
    }

    #[test]
    fn home_reads_leave_no_files_and_atomic_save_preserves_the_previous_version() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let rel = Path::new(GLOBAL);
        assert!(home.read(rel, LIMIT, false).unwrap().is_none());
        assert!(fs::read_dir(&home.root).unwrap().next().is_none());
        let path = home.target(rel).unwrap();
        atomic(&path, "old", LIMIT).unwrap();
        atomic(&path, "replacement", LIMIT).unwrap();
        assert!(atomic(&path, &"x".repeat(LIMIT + 1), LIMIT).is_err());
        assert_eq!(
            home.read(rel, LIMIT, false).unwrap().unwrap().text,
            "replacement"
        );
        delete(&path).unwrap();
        delete(&path).unwrap();
        assert!(home.read(rel, LIMIT, false).unwrap().is_none());
    }

    /// Skills made for other agents, by what one in five of them had (2026-12-30).
    #[test]
    fn headers_of_other_agents_are_read() {
        let read = |fields: &str| frontmatter(&format!("---\nname: check\n{fields}\n---\nBody")).map(|(h, body)| { assert_eq!(body, "Body"); h });
        for (fields, says) in [
            ("description: >-\n  Checks the\n  work.\n\n  Always.\nlicense: MIT", "Checks the work.\nAlways."),
            ("description: |\n  One\n    two", "One\n  two"),
            ("description: Checks the\n  work.\nallowed-tools:\n  - Read\n  - Bash(git:*)", "Checks the work."),
            ("description: \"Checks: the work.\"\nuserInvocable: true\nrun_as: me\nmetadata:\n  author: a\n  tags: [x, \"y\n# note\nhooks:\n- matcher: x\n  run: y", "Checks: the work."),
        ] {
            assert_eq!(read(fields).unwrap().required("description").unwrap(), says, "{fields}");
        }
        let list = |fields: &str, key: &str| read(fields).unwrap().list(key).map(|l| l.map(<[_]>::to_vec));
        let some = |items: &[&str]| Ok(Some(items.iter().map(|s| (*s).to_owned()).collect()));
        for tools in ["tools: read_file, glob", "tools: [read_file, 'glob']", "tools:\n- read_file\n- glob", "tools: \"read_file, glob\"", "tools:\n  # two\n  - read_file\n  - \"glob\""] {
            assert_eq!(list(tools, "tools"), some(&["read_file", "glob"]), "{tools}");
        }
        assert_eq!(list("paths: src/**/*.{ts,tsx}, docs/**", "paths"), some(&["src/**/*.{ts,tsx}", "docs/**"]));
        assert_eq!((list("tools:", "tools"), list("a: b", "tools")), (some(&[]), Ok(None)));
        // What says which tools an agent may use must be readable.
        for tools in ["tools: [read_file", "tools:\n  read_file: true", "tools: [\"read_file]"] { assert!(list(tools, "tools").is_err(), "{tools}"); }
        assert!(read("description: 'open").unwrap().required("description").is_err());
        assert!(read("no field").is_err() && frontmatter("---\nname: x\n").is_err() && read("name: y").is_err());
    }

    #[test]
    fn definition_directory_scan_is_bounded() {
        let fixture = Fixture::new();
        for index in 0..=DIRECTORY_LIMIT {
            fixture.write(&format!(".agents/commands/{index}.md"), "");
        }
        let error = Source::project(&fixture.0).entries(Path::new("commands")).unwrap_err();
        assert!(error.contains(&DIRECTORY_LIMIT.to_string()));
    }

    #[test]
    fn local_exclusion_preserves_existing_git_entries_and_applies_from_a_subdirectory() {
        let fixture = Fixture::new();
        let out = crate::shell::capture_process(std::process::Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(&fixture.0)
            )
            .unwrap();
        assert!(
            out.status.success(),
            "could not create a disposable Git repository"
        );
        fixture.write(".git/info/exclude", "existing-pattern");
        let subdir = fixture.0.join("project");
        fs::create_dir(&subdir).unwrap();
        exclude_local(&subdir).unwrap();
        exclude_local(&subdir).unwrap();
        let contents = fs::read_to_string(fixture.0.join(".git/info/exclude")).unwrap();
        assert_eq!(contents, "existing-pattern\nAGENTS.local.md\n");
        let oversized = "x".repeat(FILE_LIMIT + 1);
        fixture.write(".git/info/exclude", &oversized);
        assert!(exclude_local(&subdir).unwrap_err().contains("256 KiB"));
        assert_eq!(fs::read_to_string(fixture.0.join(".git/info/exclude")).unwrap(), oversized);
    }
}
