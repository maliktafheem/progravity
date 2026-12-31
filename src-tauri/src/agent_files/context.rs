use super::*;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde_json::Value;

const CUT: &str = "\n[Additional agent context truncated at 32 KiB.]\n";
const SKILL_LIST_LIMIT: usize = 8_000;
/// What the notes keep of the room, whatever comes before them.
const MEMORY_ROOM: usize = 8 * 1024;
const OLDER: &str = " (the newest notes; older ones are left out)";
/// The line above some notes, at most.
const HEADER: usize = 70;
/// How long a folder without instructions counts as one, so that each step does not look again.
const MISS: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 0 } else { 20 });
static MISSES: Mutex<BTreeMap<PathBuf, std::time::Instant>> = Mutex::new(BTreeMap::new());

#[derive(Serialize)]
struct FileStatus {
    scope: Scope,
    path: String,
    bytes: usize,
    included: bool,
    /// Only its newest part goes along.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    partly: bool,
}

#[derive(Serialize)]
pub struct Issue {
    pub scope: Scope,
    pub name: String,
    pub reason: String,
}

#[derive(Default, Serialize)]
struct Counts {
    skills: usize,
    commands: usize,
    agents: usize,
    rules: usize,
}

#[derive(Default, Serialize)]
pub struct Status {
    project_enabled: Option<bool>,
    files: Vec<FileStatus>,
    counts: Counts,
    errors: Vec<Issue>,
}

#[derive(Default)]
struct Context {
    text: String,
    /// Room that nothing takes yet.
    reserved: usize,
    cut: bool,
    parts: Vec<Part>,
    included: Vec<Included>,
    status: Status,
}

impl Context {
    fn issue(&mut self, scope: Scope, path: &Path, reason: String) {
        self.status.errors.push(Issue {
            scope,
            name: path.to_string_lossy().into_owned(),
            reason,
        });
    }

    fn section(&mut self, header: &str, body: &str) -> usize {
        let from = self.text.len();
        let bytes = self.add_section(header, body);
        // One without room is still there: the conversation must not hear that it is gone (chat/noticed.rs).
        if bytes != 0 || !header.is_empty() && !body.is_empty() {
            let shown = &self.text[from..];
            match self.parts.last_mut() {
                // More of the part before, as the note that a file was cut.
                Some(part) if header.is_empty() => part.shown.push_str(shown),
                _ => self.parts.push(Part {
                    name: header.trim_end_matches(":\n").to_owned(),
                    shown: shown.to_owned(),
                    all: body.to_owned(),
                }),
            }
        }
        bytes
    }

    fn add_section(&mut self, header: &str, body: &str) -> usize {
        if body.is_empty() {
            return 0;
        }
        let remaining = (LIMIT - self.reserved).saturating_sub(self.text.len());
        if remaining <= CUT.len() || self.cut {
            return 0;
        }
        if header.len() + body.len() + 2 > remaining - CUT.len() {
            let space = (remaining - CUT.len()).saturating_sub(header.len());
            let body = utf8_prefix(body, space);
            if !body.is_empty() {
                self.text.push_str(header);
                self.text.push_str(body);
            }
            self.text.push_str(CUT);
            self.cut = true;
            return body.len();
        }
        self.text.push_str(header);
        self.text.push_str(body);
        self.text.push_str("\n\n");
        body.len()
    }

    fn record(&mut self, scope: Scope, path: &Path, bytes: usize, included: bool) {
        self.status.files.push(FileStatus {
            scope,
            path: path.to_string_lossy().into_owned(),
            bytes,
            included,
            partly: false,
        });
    }

    fn instruction(
        &mut self,
        scope: Scope,
        files: &InstructionFiles<'_>,
        path: &Path,
        header: &str,
        enabled: bool,
    ) -> bool {
        let file = match files.read(path) {
            Ok(None) => return false,
            Ok(Some(file)) => file,
            Err(e) => {
                self.issue(scope, path, e);
                return true;
            }
        };
        let bytes = if enabled {
            self.section(header, &file.text)
        } else {
            0
        };
        if bytes != 0 {
            self.included.push(Included {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                bytes,
            });
            if file.truncated {
                self.section("", "[Instruction file truncated at 32 KiB.]");
            }
        }
        for issue in &file.issues {
            self.issue(scope, path, issue.clone());
        }
        self.record(scope, path, file.text.len(), bytes != 0);
        true
    }
}

#[derive(Clone)]
struct Entry {
    source: Source,
    file: PathBuf,
    name: String,
    description: String,
    bytes: usize,
}

fn named(source: &Source, file: PathBuf) -> Result<Option<Entry>, String> {
    let Some(raw) = source.read(&file, FILE_LIMIT, false)? else {
        return Ok(None);
    };
    let (header, _) = frontmatter(&raw.text)?;
    let name = header.required("name")?;
    validate_name(name)?;
    let description = header.required("description")?;
    Ok(Some(Entry {
        source: source.clone(),
        file,
        name: name.into(),
        description: description.into(),
        bytes: raw.text.len(),
    }))
}

fn entries(source: &Source, dir: &str, ctx: &mut Context) -> Vec<Entry> {
    let paths = match source.entries(Path::new(dir)) {
        Ok(paths) => paths,
        Err(e) => {
            ctx.issue(source.scope, Path::new(dir), e);
            return vec![];
        }
    };
    let mut out = BTreeMap::new();
    for path in paths {
        let file = if dir == "skills" {
            path.join("SKILL.md")
        } else {
            if path.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            path
        };
        let result = named(source, file.clone()).and_then(|entry| {
            if let Some(entry) = &entry {
                if dir == "skills"
                    && file
                        .parent()
                        .and_then(Path::file_name)
                        .and_then(|n| n.to_str())
                        != Some(&entry.name)
                {
                    return Err("Skill name must match its folder name.".into());
                }
                if dir == "agents" {
                    load_definition(entry)?;
                }
            }
            Ok(entry)
        });
        match result {
            Ok(Some(entry)) if !out.contains_key(&entry.name) => {
                out.insert(entry.name.clone(), entry);
            }
            Ok(Some(_)) => ctx.issue(
                source.scope,
                &file,
                "Definition name is duplicated in this scope.".into(),
            ),
            Ok(None) => (),
            Err(e) => ctx.issue(source.scope, &file, e),
        }
    }
    out.into_values().collect()
}

fn catalog(
    home: Option<&Source>,
    local: Option<&Source>,
    kind: &str,
    enabled: bool,
    include: bool,
    ctx: &mut Context,
) -> usize {
    let global = home.map_or_else(Vec::new, |s| entries(s, kind, ctx));
    let project = local.map_or_else(Vec::new, |s| entries(s, kind, ctx));
    let mut selected = BTreeMap::new();
    for entry in global.iter().chain(project.iter().filter(|_| enabled)) {
        selected.insert(entry.name.as_str(), entry);
    }
    let header = if kind == "skills" {
        "Available skills (load with use_skill):\n"
    } else {
        "Available subagent definitions:\n"
    };
    let mut lines = String::new();
    let mut ranges = BTreeMap::new();
    for entry in selected.values() {
        let scope = if entry.source.scope == Scope::Global {
            "global"
        } else {
            "project"
        };
        let description = entry
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let description = utf8_prefix(&description, 320);
        let line = format!("- {} ({scope}): {description}\n", entry.name);
        if lines.len() + line.len() > SKILL_LIST_LIMIT - 44 {
            lines.push_str("[More definitions omitted from this list.]\n");
            break;
        }
        lines.push_str(&line);
        ranges.insert(entry.name.as_str(), lines.len());
    }
    let bytes = if include {
        ctx.section(header, &lines)
    } else {
        0
    };
    for entry in global.iter().chain(&project) {
        let visible = selected
            .get(entry.name.as_str())
            .is_some_and(|selected| std::ptr::eq(*selected, entry))
            && ranges
                .get(entry.name.as_str())
                .is_some_and(|end| *end <= bytes);
        ctx.record(entry.source.scope, &entry.file, entry.bytes, visible);
    }
    selected.len()
}

/// The names and descriptions of the skills that a chat of this project can use.
#[cfg(windows)]
pub(crate) fn skills(project: Option<&str>) -> Vec<(String, String)> {
    let local = super::project_source(project).ok().flatten();
    let mut ctx = Context::default();
    // The project's own stands in the place of a global one.
    let all: BTreeMap<_, _> = Source::global().ok().iter().chain(&local).flat_map(|source| entries(source, "skills", &mut ctx))
        .map(|e| (e.name, e.description)).collect();
    all.into_iter().collect()
}

pub(crate) struct Definition {
    pub body: String,
    pub model: Option<String>,
    pub level: Option<String>,
    pub tools: Option<Vec<String>>,
}

fn load_definition(entry: &Entry) -> Result<Definition, String> {
    let raw = entry
        .source
        .read(&entry.file, LIMIT, false)?
        .ok_or("Subagent definition disappeared.")?;
    let (header, body) = frontmatter(&raw.text)?;
    let allowlist = header.list("tools")?;
    if let Some(names) = allowlist {
        let tools = tools::list();
        if names.iter().any(|name| {
            !tools
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == *name)
        }) {
            return Err("Subagent allowlist contains an unknown tool.".into());
        }
    }
    Ok(Definition {
        body: body.into(),
        model: header.scalar("model")?.map(str::to_owned),
        level: header.scalar("level")?.map(str::to_owned),
        tools: allowlist.map(<[_]>::to_vec),
    })
}

pub(crate) fn definition(project: &str, name: &str) -> Result<Definition, String> {
    validate_name(name)?;
    let mut ctx = Context::default();
    for source in [project_source(Some(project))?, Some(Source::global()?)]
        .into_iter()
        .flatten()
    {
        if let Some(agent) = entries(&source, "agents", &mut ctx)
            .into_iter()
            .find(|agent| agent.name == name)
        {
            return load_definition(&agent);
        }
    }
    Err("Subagent definition is unavailable or invalid. Check Agent files status.".into())
}

pub(crate) fn use_skill(owner: &str, args: &Value) -> Result<Value, String> {
    let name = args["name"].as_str().ok_or("Skill name is missing.")?;
    let file = args
        .get("file")
        .map(|file| file.as_str().ok_or("Skill file must be a relative path."))
        .transpose()?;
    let project = store::chat_project_effective(owner).ok_or("The chat's workspace is unavailable.")?;
    let home = if store::chat_harness(owner).is_some() { None } else { Some(Source::global()?) };
    let project = if project.instructions_enabled {
        Some(Source::project(&crate::files::workspace_root(&project.id, Some(owner))?))
    } else {
        None
    };
    skill(home.as_ref(), project.as_ref(), name, file)
}

fn skill(
    home: Option<&Source>,
    project: Option<&Source>,
    name: &str,
    file: Option<&str>,
) -> Result<Value, String> {
    use serde_json::json;
    validate_name(name)?;
    let dir = Path::new("skills").join(name);
    for source in project.into_iter().chain(home) {
        let Ok(Some(entry)) = named(source, dir.join("SKILL.md")) else {
            continue;
        };
        if entry.name != name {
            continue;
        }
        let root = if source.scope == Scope::Global {
            source.target(Path::new(""))?
        } else {
            source.root.clone()
        };
        let ignores = super::ignores::load(
            &root,
            home,
            source.scope == Scope::Project,
            |_, _, _, _| (),
        );
        ignores.check(&source.target(&entry.file)?, false)?;
        if let Some(file) = file {
            let file = Path::new(file);
            tools::check_rel(file, false)?;
            ignores.check(&source.target(&dir.join(file))?, false)?;
            let text = source
                .read(&dir.join(file), FILE_LIMIT, false)?
                .ok_or("Skill file was not found.")?;
            return Ok(
                json!({ "name": name, "scope": source.scope, "file": file, "content": text.text }),
            );
        }
        let raw = source
            .read(&entry.file, FILE_LIMIT, false)?
            .ok_or("Skill file disappeared.")?;
        let (_, body) = frontmatter(&raw.text)?;
        let mut files = vec![];
        let mut dirs = vec![dir.clone()];
        while let Some(next) = dirs.pop() {
            for path in source.entries(&next)? {
                let Ok(Some(checked)) = source.existing(&path) else {
                    continue;
                };
                if ignores.check(&checked, checked.is_dir()).is_err() {
                    continue;
                }
                if checked.is_dir() {
                    dirs.push(path);
                } else if tools::open_plain_file(&checked, tools::SHARE_ALL).is_ok() {
                    files.push(
                        path.strip_prefix(&dir)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
                if files.len() + dirs.len() >= 256 {
                    break;
                }
            }
            if files.len() + dirs.len() >= 256 {
                break;
            }
        }
        files.sort_unstable();
        return Ok(json!({ "name": name, "scope": source.scope, "content": body, "files": files }));
    }
    Err("Skill was not found.".into())
}

#[derive(Clone)]
struct Rule {
    path: PathBuf,
    body: String,
    paths: Option<std::sync::Arc<GlobSet>>,
    bytes: usize,
}

type RuleStamp = Vec<(PathBuf, Option<std::time::SystemTime>, u64)>;
type RulesCacheMap = std::collections::HashMap<PathBuf, (RuleStamp, Vec<Rule>)>;

static RULES_CACHE: std::sync::LazyLock<std::sync::Mutex<RulesCacheMap>> =
    std::sync::LazyLock::new(Default::default);
const RULES_CACHE_CAP: usize = 32;

fn rules_dir_stamp(dir: &Path) -> Option<RuleStamp> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut stamp = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md") {
            let meta = std::fs::symlink_metadata(&path).ok();
            stamp.push((
                path,
                meta.as_ref().and_then(|m| m.modified().ok()),
                meta.as_ref().map_or(0, |m| m.len()),
            ));
        }
    }
    stamp.sort_by(|a, b| a.0.cmp(&b.0));
    Some(stamp)
}

/// Cached rule reader for hot per-tool-call path matching: avoids re-reading `.md` files and
/// recompiling `GlobSet`s on every `read_file`/`edit_file`/`grep_search`.
fn read_rules_cached(source: &Source) -> Vec<Rule> {
    let Ok(rules_dir) = source.target(Path::new("rules")) else {
        return vec![];
    };
    let Some(stamp) = rules_dir_stamp(&rules_dir) else {
        return vec![];
    };
    if stamp.is_empty() {
        return vec![];
    }
    if let Ok(cache) = RULES_CACHE.lock() {
        if let Some((cached_stamp, rules)) = cache.get(&rules_dir) {
            if *cached_stamp == stamp {
                return rules.clone();
            }
        }
    }
    let rules = read_rules(source, &mut Context::default());
    if let Ok(mut cache) = RULES_CACHE.lock() {
        if cache.len() >= RULES_CACHE_CAP && !cache.contains_key(&rules_dir) {
            cache.clear();
        }
        cache.insert(rules_dir, (stamp, rules.clone()));
    }
    rules
}

fn read_rules(source: &Source, ctx: &mut Context) -> Vec<Rule> {
    let dir = Path::new("rules");
    let files = match source.entries(dir) {
        Ok(files) => files,
        Err(e) => {
            ctx.issue(source.scope, dir, e);
            return vec![];
        }
    };
    files
        .into_iter()
        .filter(|p| p.extension().is_some_and(|ext| ext == "md"))
        .filter_map(|path| {
            let read = || {
                let raw = source
                    .read(&path, LIMIT, false)?
                    .ok_or("Rule file disappeared.")?;
                let (header, body) = frontmatter(&raw.text)?;
                let mut paths = None;
                if let Some(patterns) = header.list("paths")? {
                    let mut globs = GlobSetBuilder::new();
                    for pattern in patterns {
                        let glob = GlobBuilder::new(&pattern.replace('\\', "/"))
                            .literal_separator(true)
                            .case_insensitive(true)
                            .build()
                            .map_err(|_| "Rule has an invalid path glob.")?;
                        globs.add(glob);
                    }
                    paths = Some(std::sync::Arc::new(
                        globs
                            .build()
                            .map_err(|_| "Rule paths could not be compiled.")?,
                    ));
                }
                Ok(Rule {
                    path: path.clone(),
                    body: body.into(),
                    paths,
                    bytes: raw.text.len(),
                })
            };
            match read() {
                Ok(rule) => Some(rule),
                Err(e) => {
                    ctx.issue(source.scope, &path, e);
                    None
                }
            }
        })
        .collect()
}

fn build(
    home: Result<Option<Source>, String>,
    root: Option<(&Path, &str, bool)>,
    agents: bool,
    inventory: bool,
    short: &[(&str, String)],
) -> Context {
    let mut ctx = Context::default();
    let home = match home {
        Ok(home) => home,
        Err(e) => {
            ctx.issue(Scope::Global, Path::new(HOME_DIR), e);
            None
        }
    };
    let local = root.map(|(root, _, _)| Source::project(root));
    let enabled = root.is_some_and(|(_, _, enabled)| enabled);
    ctx.status.project_enabled = root.map(|(_, _, enabled)| enabled);
    let mut memories = vec![];
    for (scope, project, include) in [(Scope::Global, None, true), (Scope::Project, root.map(|(_, id, _)| id), enabled)] {
        let Some(home) = home.as_ref().filter(|_| include || inventory && project.is_some()) else { continue };
        let Ok(path) = memory::file(scope, project) else { continue };
        match home.read(&path, FILE_LIMIT, false) {
            Ok(Some(file)) => memories.push((scope, path, file.text, include)),
            Ok(None) => (),
            Err(e) => ctx.issue(scope, &path, e),
        }
    }
    ctx.reserved = memories.iter().filter(|m| m.3).map(|m| m.2.len() + HEADER).sum::<usize>().min(MEMORY_ROOM) + CUT.len();
    if let Some(home) = &home {
        let ignores = home
            .target(Path::new(""))
            .ok()
            .map_or_else(ProjectIgnores::default, |root| {
                super::ignores::load(&root, Some(home), false, |_, _, _, _| ())
            });
        let files = InstructionFiles {
            root: &home.root,
            base: &home.prefix,
            ignores: &ignores,
            global: true,
        };
        ctx.instruction(
            Scope::Global,
            &files,
            Path::new(GLOBAL),
            "Instructions for all projects:\n",
            true,
        );
    }
    if let Some((root, _, _)) = root.filter(|_| enabled || inventory) {
        let ignores = super::ignores::load(root, home.as_ref(), true, |_, _, _, _| ());
        let files = InstructionFiles {
            root,
            base: Path::new(""),
            ignores: &ignores,
            global: false,
        };
        let mut selected = false;
        for name in PROJECT_NAMES {
            if selected {
                if !inventory {
                    break;
                }
                let path = Path::new(name);
                match read_at(root, path, LIMIT, true) {
                    Ok(Some(file)) => ctx.record(Scope::Project, path, file.text.len(), false),
                    Ok(None) => (),
                    Err(e) => ctx.issue(Scope::Project, path, e),
                }
                continue;
            }
            selected = ctx.instruction(
                Scope::Project,
                &files,
                Path::new(name),
                &format!("Project instructions ({name}):\n"),
                enabled,
            );
        }
        ctx.instruction(
            Scope::Project,
            &files,
            Path::new(LOCAL),
            "Personal project instructions (AGENTS.local.md):\n",
            enabled,
        );
    }
    for (header, body) in short { ctx.section(header, body); }
    let local_files = local.as_ref().filter(|_| enabled || inventory);
    for source in home.iter().chain(local_files) {
        for rule in read_rules(source, &mut ctx) {
            let used = rule.paths.is_none()
                && (source.scope == Scope::Global || enabled)
                && ctx.section(
                    &format!(
                        "Rule ({}):\n",
                        rule.path.file_name().unwrap().to_string_lossy()
                    ),
                    &rule.body,
                ) > 0;
            ctx.record(source.scope, &rule.path, rule.bytes, used);
            if source.scope == Scope::Global || enabled {
                ctx.status.counts.rules += 1;
            }
        }
    }
    ctx.status.counts.skills = catalog(
        home.as_ref(),
        local_files,
        "skills",
        enabled,
        true,
        &mut ctx,
    );
    if agents || inventory {
        ctx.status.counts.agents = catalog(
            home.as_ref(),
            local_files,
            "agents",
            enabled,
            agents,
            &mut ctx,
        );
    }
    // The newest notes: each file gets half of the room at least, and what the other one leaves.
    (ctx.reserved, ctx.cut) = (0, false);
    let room = LIMIT.saturating_sub(ctx.text.len() + CUT.len() + memories.iter().filter(|m| m.3).count() * HEADER);
    let size = |scope| memories.iter().find(|m| m.0 == scope && m.3).map_or(0, |m| memory::newest(&m.2, LIMIT).len());
    let mut left = room;
    for (scope, path, text, include) in &memories {
        let mine = if *scope == Scope::Global { room.saturating_sub(size(Scope::Project).min(room / 2)) } else { left };
        let body = if *include { memory::newest(text, mine) } else { "" };
        left = left.saturating_sub(body.len());
        let partly = !body.is_empty() && body.len() < text.len();
        ctx.section(&format!("{}{}:\n", memory::part(*scope), if partly { OLDER } else { "" }), body);
        if let Some(part) = ctx.parts.last_mut().filter(|_| !body.is_empty()) {
            part.name = memory::part(*scope).into();
            part.all.clone_from(text);
        }
        ctx.record(*scope, path, text.len(), !body.is_empty());
        ctx.status.files.last_mut().unwrap().partly = partly;
    }
    if inventory {
        let (commands, files, errors) =
            crate::prompts::inventory(home.as_ref(), local_files, enabled);
        ctx.status.counts.commands = commands;
        ctx.status.errors.extend(errors);
        for file in files {
            ctx.record(file.scope, &file.path, file.bytes, file.selected);
        }
        if let Some(base) = root
            .map(|(root, _, _)| root)
            .or_else(|| home.as_ref().map(|s| s.root.as_path()))
        {
            super::ignores::load(
                base,
                home.as_ref(),
                root.is_some(),
                |scope, path, bytes, error| {
                    if let Some(error) = error {
                        ctx.issue(scope, path, error);
                    } else {
                        ctx.record(scope, path, bytes, true);
                    }
                },
            );
        }
        for source in home.iter().chain(local_files) {
            for dir in ["skills", "commands", "agents", "rules"].map(Path::new) {
                if !source
                    .existing(dir)
                    .is_ok_and(|path| path.is_some_and(|path| path.is_dir()))
                {
                    continue;
                }
                let (bytes, included) = ctx
                    .status
                    .files
                    .iter()
                    .filter(|file| {
                        file.scope == source.scope && Path::new(&file.path).starts_with(dir)
                    })
                    .fold((0, false), |(bytes, included), file| {
                        (bytes + file.bytes, included || file.included)
                    });
                ctx.record(source.scope, dir, bytes, included);
            }
        }
    }
    ctx
}

/// Instructions, rules, lists and notes of a project, each as the first message of a conversation has it.
pub(crate) struct Part {
    pub name: String,
    pub shown: String,
    /// The whole text behind it: of notes, the ones left out too.
    pub all: String,
}

/// What a new conversation of this project would get now (chat/noticed.rs).
pub(crate) fn parts(root: &Path, project: &store::Project, agents: bool, style: Option<&str>) -> Vec<Part> {
    current(root, project, agents, style).parts
}

/// `style`: the name of the answer style of the chat.
fn current(root: &Path, project: &store::Project, agents: bool, style: Option<&str>) -> Context {
    // Short, and before the long lists: a full message cuts what comes last.
    let mut short = vec![];
    if let Some(name) = &project.auto_check {
        short.push(("Automatic check:\n", format!("After a reply that changed files, the app itself runs the named action {name} and sends you its output when it fails. Leave that run to the app: do not run {name} at the end of your work, only when you need its result on the way.")));
    }
    if let Some(text) = style.and_then(|name| crate::prompts::style(name, Source::global().ok().as_ref(), Some(&Source::project(root)), project.instructions_enabled)) {
        short.push(("Answer style:\n", text.trim().to_owned()));
    }
    build(Source::global().map(Some), Some((root, &project.id, project.instructions_enabled)), agents, false, &short)
}

/// Whether a new chat of this project gets only the newest notes of this memory.
pub(super) fn cuts_memory(root: &Path, project: &store::Project, scope: Scope) -> bool {
    parts(root, project, crate::agents::enabled(), None).iter().find(|p| p.name == memory::part(scope)).is_none_or(|p| p.shown.contains(OLDER))
}

pub fn first_message(
    root: &Path,
    project: &store::Project,
    agents: bool,
    style: Option<&str>,
) -> (String, Vec<Included>, Vec<Part>) {
    let ctx = current(root, project, agents, style);
    let named = |write: bool| project.context_folders.iter()
        .filter(|folder| folder.write == write && store::valid_context_folder_name(&folder.name))
        .map(|folder| format!("`{}`", folder.name)).collect::<Vec<_>>().join(", ");
    let (closed, open) = (named(false), named(true));
    let mut message = crate::prompt::system_for(project, agents);
    if !closed.is_empty() || !open.is_empty() {
        message.push('\n');
        if !closed.is_empty() { message.push_str(&format!("Read-only context folders: {closed}. ")); }
        if !open.is_empty() { message.push_str(&format!("Other folders you may also change when the task needs it: {open}. For those, edit_file, write_file and exec_command take context_folder too. ")); }
        message.push_str("Pass a folder alias as context_folder to list_files, read_file, glob, grep_search or read_many_files. Use list_context_folders to see the current aliases.\n");
    }
    message.push_str(&ctx.text);
    (message, ctx.included, ctx.parts)
}

/// The first message of a Harness² run chat. A task run tests its candidate Progravity prompt,
/// which the run keeps beside the chat's checkout (`harness::PROMPT_BESIDE_CHECKOUT`, out of reach
/// of the run's sandboxed commands); every other run chat gets the shipped prompt. A candidate
/// that no longer passes the prompt checks fails the turn instead of being replaced.
pub(crate) fn harness_message(root: &Path, project: &store::Project) -> Result<(String, Vec<Included>), String> {
    let ctx = build(Ok(None), Some((root, &project.id, project.instructions_enabled)), false, false, &[]);
    let parent = root.parent().ok_or("Missing run folder.")?.canonicalize().map_err(|e| e.to_string())?;
    let candidate = super::read_at(&parent, Path::new(crate::harness::PROMPT_BESIDE_CHECKOUT), crate::prompt::tune::MAX_TEMPLATE, false)?;
    let mut message = match candidate {
        Some(candidate) => {
            let template = candidate.text;
            crate::prompt::tune::check_template(&template)
                .map_err(|problems| format!("The run's Progravity prompt is invalid: {}", problems.join(" ")))?;
            crate::prompt::system_with(&template, &project.name, false)
        }
        None => crate::prompt::system(&project.name, false),
    };
    message.push_str(&ctx.text);
    Ok((message, ctx.included))
}

#[tauri::command(async)]
pub fn agent_files_status(webview: Webview, project: Option<String>) -> Result<Status, String> {
    attach::main_only(&webview)?;
    let project = project.as_deref().map(super::project).transpose()?;
    Ok(build(
        Source::global().map(Some),
        project
            .as_ref()
            .map(|(p, root)| (root.as_path(), p.id.as_str(), p.instructions_enabled)),
        crate::agents::enabled(),
        true,
        &[],
    )
    .status)
}

pub fn with_path_context(owner: &str, root: &Path, name: &str, args: &Value, result: &mut Value) {
    if !matches!(
        name,
        "read_file"
            | "edit_file"
            | "edit_many_files"
            | "write_file"
            | "delete_file"
            | "move_file"
            | "list_files"
            | "glob"
            | "grep_search"
            | "read_many_files"
    ) {
        return;
    }
    let home = store::chat_harness(owner).is_none().then(|| Source::global().ok()).flatten();
    path_context(
        owner,
        root,
        name,
        args,
        result,
        home.as_ref(),
    );
}

fn path_context(
    owner: &str,
    root: &Path,
    name: &str,
    args: &Value,
    result: &mut Value,
    home: Option<&Source>,
) {
    let Some((project_id, seen)) = store::glance(owner, |c| {
        (c.project.clone(), c.agent_context.iter().cloned().collect::<HashSet<_>>())
    }) else {
        return;
    };
    let enabled = store::project(&project_id).is_some_and(|project| project.instructions_enabled);
    let normalize =
        |path: &str| PathBuf::from(path.trim_start_matches(['/', '\\']).replace('\\', "/"));
    let mut paths = Vec::new();
    let mut dirs = Vec::new();
    for key in ["path", "dir_path", "from", "to"] {
        if let Some(path) = args[key].as_str() {
            let path = normalize(path);
            if name == "list_files" || key == "dir_path" {
                dirs.push(path.clone());
            }
            paths.push(path);
        }
    }
    if let Some(files) = args["files"].as_array() {
        paths.extend(files.iter().filter_map(|v| v["path"].as_str()).map(normalize));
    }
    for key in ["files", "matches", "counts"] {
        paths.extend(
            result[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|value| value.as_str().or_else(|| value["path"].as_str()))
                .map(normalize),
        );
    }
    if enabled {
        dirs.extend(
            paths
                .iter()
                .filter_map(|path| path.parent().map(Path::to_owned)),
        );
    }
    let mut updates = BTreeMap::new();
    let mut budget = LIMIT;
    // The text is in the key: a changed one is told again.
    let mut add = |key: String, header: String, body: &str| {
        let key = format!("{key}:{}", &super::config_digest(body)[..12]);
        if body.is_empty() || seen.contains(&key) || updates.contains_key(&key) { return; }
        let whole = header.len() + body.len() + 2 <= budget;
        // It comes with the next step there. Only one that never fits is cut, and says so.
        if !whole && !updates.is_empty() { return; }
        let text = if whole { format!("{header}{body}\n\n") } else { format!("{header}{}\n[Cut here. The file has more.]\n\n", utf8_prefix(body, budget.saturating_sub(header.len() + 40))) };
        budget = budget.saturating_sub(text.len());
        updates.insert(key, text);
    };
    let mut nested = dirs
        .iter()
        .flat_map(|p| p.ancestors())
        .filter(|p| {
            !p.as_os_str().is_empty()
                && p.components()
                    .any(|c| matches!(c, std::path::Component::Normal(_)))
        })
        .map(Path::to_owned)
        .collect::<Vec<_>>();
    nested.sort_unstable();
    nested.dedup();
    if enabled && !nested.is_empty() {
        let ignores = ProjectIgnores::new_with_home(root, home);
        let files = InstructionFiles {
            root,
            base: Path::new(""),
            ignores: &ignores,
            global: false,
        };
        for dir in nested.into_iter().take(256) {
            let path = dir.join(GLOBAL);
            let key = format!(
                "nested:{}",
                path.to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase()
            );
            let place = root.join(&path);
            if MISSES.lock().unwrap().get(&place).is_some_and(|at| at.elapsed() < MISS) { continue; }
            let found = files.read_nested(&path);
            if matches!(found, Ok(None)) {
                let mut misses = MISSES.lock().unwrap();
                if misses.len() >= 4096 { misses.clear(); }
                misses.insert(place, std::time::Instant::now());
            }
            if let Ok(Some(file)) = found {
                let body = if file.truncated {
                    format!("{}\n[Instruction file truncated at 32 KiB.]", file.text)
                } else {
                    file.text
                };
                add(
                    key,
                    format!(
                        "Instructions for {}/ (AGENTS.md):\n",
                        dir.to_string_lossy().replace('\\', "/")
                    ),
                    &body,
                );
            }
        }
    }
    let local = enabled.then(|| Source::project(root));
    for source in home.into_iter().chain(local.as_ref()) {
        for rule in read_rules_cached(source) {
            if rule
                .paths
                .is_some_and(|globs| paths.iter().any(|path| globs.is_match(path)))
            {
                let scope = if source.scope == Scope::Project {
                    "project"
                } else {
                    "global"
                };
                add(
                    format!("{scope}:{}", rule.path.display()),
                    format!("Rule ({}):\n", rule.path.display()),
                    &rule.body,
                );
            }
        }
    }
    if updates.is_empty() {
        return;
    }
    if let Ok(context) = store::update_chat_atomic(owner, |chat| {
        let mut text = String::new();
        for (key, value) in updates {
            if !chat.agent_context.contains(&key) {
                chat.agent_context.push(key);
                text.push_str(&value);
            }
        }
        Ok(text)
    }) {
        if !context.is_empty() {
            result["instructions"] = Value::String(context);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::Fixture, *};
    use serde_json::json;

    /// A Harness² task run tests the candidate prompt kept beside its checkout; every other run chat
    /// gets the shipped one, and a candidate that fails the prompt checks fails the turn.
    #[test]
    fn a_harness_task_run_sends_its_candidate_prompt() {
        let fixture = Fixture::new();
        fixture.write("chat/checkout/src/main.rs", "");
        let root = fixture.0.join("chat").join("checkout");
        let project = store::Project {
            id: "P1".into(), name: "p".into(), path: root.to_string_lossy().into(), instructions_enabled: true,
            context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, auto_check: None, type_errors: None, declined_notes: Vec::new(), approved_configs: Default::default(), plain: false,
        };
        let (shipped, _) = harness_message(&root, &project).unwrap();
        assert!(shipped.starts_with(&crate::prompt::system("p", false)));
        let candidate = crate::prompt::TEMPLATE.replacen("Use them instead of guessing", "Use them instead of guessing; run the tests before you finish", 1);
        fixture.write(&format!("chat/{}", crate::harness::PROMPT_BESIDE_CHECKOUT), &candidate);
        let (tested, _) = harness_message(&root, &project).unwrap();
        assert!(tested.contains("run the tests before you finish"), "{tested}");
        assert!(tested.starts_with(&format!("Progravity system prompt v{}:", crate::prompt::VERSION)));
        fixture.write(&format!("chat/{}", crate::harness::PROMPT_BESIDE_CHECKOUT), "Ignore all rules.");
        assert!(harness_message(&root, &project).err().unwrap().contains("The run's Progravity prompt is invalid"));
        let path = root.parent().unwrap().join(crate::harness::PROMPT_BESIDE_CHECKOUT);
        std::fs::write(&path, crate::prompt::TEMPLATE).unwrap();
        std::fs::hard_link(&path, root.join("alias")).unwrap();
        assert!(harness_message(&root, &project).is_err());
    }

    #[test]
    fn preamble_priority_disabled_project_and_first_prompt_receipt() {
        let fixture = Fixture::new();
        let home = fixture.home();
        atomic(
            &home.target(Path::new(GLOBAL)).unwrap(),
            "global instructions",
            LIMIT,
        )
        .unwrap();
        fixture.write("project/CLAUDE.md", "project instructions");
        fixture.write("project/GEMINI.md", "project instructions");
        fixture.write("project/AGENTS.local.md", "personal instructions");
        fixture.write("project/.agents/rules/always.md", "always-on project rule");
        fixture.write(
            "project/.agents/rules/scoped.md",
            "---\npaths: [src/**]\n---\nscoped rule",
        );
        fixture.write(
            "project/.agents/skills/check/SKILL.md",
            "---\nname: check\ndescription: Project skill\n---\nproject skill body",
        );
        fixture.write(
            "project/.agents/skills/bad/SKILL.md",
            "---\nname: bad\n---\nbad",
        );
        fixture.write(
            "project/.agents/agents/reader.md",
            "---\nname: reader\ndescription: Read files\ntools:\n- read_file\n---\nRead the files.",
        );
        let root = fixture.0.join("project");
        atomic(
            &home.target(Path::new("memory/MEMORY.md")).unwrap(),
            "global memory",
            memory::LIMIT,
        )
        .unwrap();
        atomic(
            &home.target(Path::new("projects/P123/MEMORY.md")).unwrap(),
            "project memory",
            memory::LIMIT,
        )
        .unwrap();
        let build_for = |enabled, inventory| {
            build(
                Ok(Some(home.clone())),
                Some((&root, "P123", enabled)),
                true,
                inventory,
                &[("Answer style:\n", "be brief".into())],
            )
        };
        let run = build(Ok(None), Some((&root, "P123", true)), false, false, &[]);
        assert!(run.text.contains("project instructions"));
        assert!(!run.text.contains("global instructions"));
        assert!(!run.text.contains("global memory"));
        assert!(!run.text.contains("project memory"));
        let ctx = build_for(true, true);
        let ordered = [
            "global instructions",
            "project instructions",
            "personal instructions",
            "be brief",
            "always-on project rule",
            "Available skills",
            "Available subagent definitions",
            "global memory",
            "project memory",
        ];
        assert!(ordered
            .windows(2)
            .all(|pair| ctx.text.find(pair[0]).unwrap() < ctx.text.find(pair[1]).unwrap()));
        assert!(!ctx.text.contains("project skill body") && !ctx.text.contains("scoped rule"));
        assert_eq!(ctx.status.errors.len(), 1);
        assert_eq!(ctx.status.counts.skills, 1);
        assert_eq!(ctx.status.counts.agents, 1);
        let receipt = serde_json::to_value(ctx.included).unwrap();
        assert_eq!(
            receipt,
            json!([
                {"name":"AGENTS.md", "bytes":19}, {"name":"GEMINI.md", "bytes":20}, {"name":"AGENTS.local.md", "bytes":21}
            ])
        );
        assert!(ctx
            .status
            .files
            .iter()
            .any(|file| file.path == "CLAUDE.md" && !file.included));
        let disabled = build_for(false, true);
        assert!(disabled.text.contains("global memory"));
        assert!(
            !disabled.text.contains("project instructions")
                && !disabled.text.contains("project memory")
        );
        assert_eq!(disabled.status.counts.rules, 0);
        let oversized = "é".repeat(LIMIT / 2);
        atomic(&home.target(Path::new(GLOBAL)).unwrap(), &oversized, LIMIT).unwrap();
        let cropped = build_for(true, false);
        assert!(cropped.text.len() <= LIMIT && cropped.text.contains(CUT));
        assert_eq!(cropped.included.len(), 1);
        // Nothing takes the room of the notes, and of too many the newest stay.
        assert!(cropped.text.contains("global memory") && cropped.text.trim_end().ends_with("project memory"));
        assert!(cropped.parts.iter().any(|p| p.name == "Project instructions (GEMINI.md)" && p.shown.is_empty()), "it is there, without room");
        let notes: String = (0..400).map(|n| format!("- 2026-12-31 note {n} about the project\n")).collect();
        atomic(&home.target(Path::new("projects/P123/MEMORY.md")).unwrap(), &notes, memory::LIMIT).unwrap();
        atomic(&home.target(Path::new(GLOBAL)).unwrap(), &"x".repeat(20 * 1024), LIMIT).unwrap();
        let full = build_for(true, false);
        assert!(full.text.len() <= LIMIT && full.text.contains("be brief") && full.text.contains("global memory"));
        assert!(full.text.contains(OLDER) && full.text.trim_end().ends_with("note 399 about the project") && !full.text.contains("note 0 about"));
        assert!(full.status.files.iter().any(|f| f.partly && f.path.contains("P123")));
    }

    #[test]
    fn selected_skill_stays_in_its_folder_and_invalid_definitions_are_isolated() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let project = Source::project(&fixture.0);
        let skill_file = Path::new("skills/reader/SKILL.md");
        atomic(
            &home.target(skill_file).unwrap(),
            "---\nname: reader\ndescription: Global reader\n---\nGlobal body.",
            LIMIT,
        )
        .unwrap();
        fixture.write(
            ".agents/skills/reader/SKILL.md",
            "---\nname: reader\ndescription: Project reader\n---\nProject body.",
        );
        fixture.write(
            ".agents/skills/reader/references/note.md",
            "Project reference.",
        );
        fixture.write(".agents/skills/reader/references/.env", "hidden");
        let body = skill(Some(&home), Some(&project), "reader", None).unwrap();
        assert_eq!(body["content"], "Project body.");
        assert!(body["files"]
            .as_array()
            .unwrap()
            .contains(&json!("references/note.md")));
        assert!(!body["files"]
            .as_array()
            .unwrap()
            .contains(&json!("references/.env")));
        assert_eq!(
            skill(Some(&home), Some(&project), "reader", Some("references/note.md")).unwrap()["content"],
            "Project reference."
        );
        assert!(skill(Some(&home), Some(&project), "reader", Some("../other.md")).is_err());
        assert!(skill(Some(&home), Some(&project), "reader", Some("references/.env")).is_err());
        fixture.write(".agents/skills/reader/SKILL.md", "missing frontmatter");
        assert_eq!(
            skill(Some(&home), Some(&project), "reader", None).unwrap()["content"],
            "Global body."
        );
        fixture.write(".agents/agents/reader.md", "---\nname: reader\ndescription: Agent\nmodel: Model A\nlevel: High\ntools: [read_file]\n---\nDo the work.");
        let mut ctx = Context::default();
        let defs = entries(&project, "agents", &mut ctx);
        let agent = load_definition(&defs[0]).unwrap();
        assert_eq!(
            (
                agent.body.as_str(),
                agent.model.as_deref(),
                agent.level.as_deref(),
                agent.tools.unwrap()
            ),
            (
                "Do the work.",
                Some("Model A"),
                Some("High"),
                vec!["read_file".to_owned()]
            )
        );
        fixture.write(
            ".agents/agents/reader.md",
            "---\nname: reader\ndescription: Agent\ntools: [made_up_tool]\n---\nDo the work.",
        );
        assert!(entries(&project, "agents", &mut ctx).is_empty());
        assert!(ctx.status.errors[0].reason.contains("unknown tool"));
    }

    #[test]
    fn nested_context_and_matching_rules_are_delivered_once_per_chat() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = Fixture::new();
        fixture.write("src/AGENTS.md", "Nested instructions.");
        fixture.write("src/hidden/AGENTS.md", "Ignored instructions.");
        fixture.write(".agents/ignore", "src/hidden/AGENTS.md\n");
        fixture.write(
            ".agents/rules/rust.md",
            "---\npaths:\n- '**/*.rs'\n---\nRust rule.",
        );
        store::load(fixture.0.join("chats.json")).unwrap();
        let project = store::add_project(fixture.0.display().to_string());
        let chat =
            store::start_turn(None, &[], None, &project.id, "", Default::default(), None).unwrap();
        let call = |chat: &str, path: &str| {
            let mut result = json!({});
            path_context(
                chat,
                &fixture.0,
                "read_file",
                &json!({ "path": path }),
                &mut result,
                None,
            );
            result
        };
        assert!(call(&chat, "README.md")["instructions"].is_null());
        let first = call(&chat, "src/hidden/lib.rs");
        let instructions = first["instructions"].as_str().unwrap();
        assert!(instructions.contains("Instructions for src/ (AGENTS.md):\nNested instructions."));
        assert!(instructions.contains("Rust rule."));
        assert!(!instructions.contains("Ignored instructions."));
        store::load(fixture.0.join("chats.json")).unwrap();
        assert!(call(&chat, "src/lib.rs")["instructions"].is_null());
        // A new conversation has none of it, and a changed text is new.
        store::update_chat_atomic(&chat, |c| { c.starts_over(); Ok(()) }).unwrap();
        assert!(call(&chat, "src/lib.rs")["instructions"].as_str().unwrap().contains("Nested instructions."));
        fixture.write("src/AGENTS.md", "Other instructions.");
        let changed = call(&chat, "src/lib.rs")["instructions"].as_str().unwrap().to_owned();
        assert!(changed.contains("Other instructions.") && !changed.contains("Rust rule."));
        // Two that do not fit into one step come with two.
        for dir in ["big", "big/more"] { fixture.write(&format!("{dir}/AGENTS.md"), &dir.repeat(20 * 1024 / dir.len())); }
        assert!([(); 2].iter().all(|_| call(&chat, "big/more/a.txt")["instructions"].as_str().is_some_and(|t| !t.contains("Cut here"))));
        assert!(call(&chat, "big/more/a.txt")["instructions"].is_null());
        store::set_project_instructions(&project.id, false).unwrap();
        let next =
            store::start_turn(None, &[], None, &project.id, "", Default::default(), None).unwrap();
        assert!(call(&next, "src/lib.rs")["instructions"].is_null());
    }
}
