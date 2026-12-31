use super::{
    check_link, check_rel, check_text_size, decode_text, hidden, open_verified, project_root,
    read_result, remember, resolve_at, time_left, FileVersion, BINARY, FILES, MAX_FILE, OWNER, SEEN,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{WalkBuilder, WalkState};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant, SystemTime},
};

const MAX_RESULTS: usize = 200;
const MAX_BATCH: usize = 32;
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_SELECTOR: usize = 1024;
const TIMEOUT: &str = "The tool ran out of time. Retry with a narrower directory or filter.";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRange {
    path: String,
    start_line: Option<u64>,
    end_line: Option<u64>,
}

struct Batch {
    include: GlobSet,
    /// The exact paths in the order asked, each with its place in the project.
    files: Vec<(PathBuf, FileRange)>,
    /// Exact paths Gemini may not read, with the reason.
    refused: Vec<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    Content,
    FilesWithMatches,
    Count,
}

enum Query {
    Glob(GlobSet),
    Grep {
        pattern: Regex,
        include: Option<GlobSet>,
        context: usize,
        output_mode: OutputMode,
    },
}

const NO_ROOM: &str = "No room was left in this result. Read it in another call.";
const NOT_OPENED: &str = "Linked, or it could not be opened.";

struct Results {
    items: Vec<Value>,
    remaining: usize,
    truncated: bool,
    /// Files that matched but could not be searched: the reason, how many, and the first names.
    skipped: BTreeMap<String, (usize, Vec<String>)>,
}

impl Results {
    /// Include JSON escaping in the budget; bound the MCP text and structured response alike.
    fn add(&mut self, cap: usize, value: Value) -> bool {
        let bytes = value.to_string().len() + 1;
        if self.items.len() >= cap || bytes > self.remaining { return false; }
        self.remaining -= bytes;
        self.items.push(value);
        true
    }

    fn new(context: bool) -> Self {
        Self { items: Vec::new(), remaining: MAX_OUTPUT - if context { 224 } else { 128 }, truncated: false, skipped: BTreeMap::new() }
    }

    fn push(&mut self, cap: usize, value: Value) -> WalkState {
        if self.truncated || !self.add(cap, value) {
            self.truncated = true;
            return WalkState::Quit;
        }
        WalkState::Continue
    }

    fn skip(&mut self, reason: String, path: String) {
        let (count, names) = self.skipped.entry(reason).or_default();
        *count += 1;
        names.push(path);
        names.sort_unstable();
        names.truncate(5);
    }

    fn finish(mut self, label: &str, key: &str) -> Value {
        fn path(v: &Value) -> &str {
            v.as_str().or_else(|| v["path"].as_str()).unwrap_or("")
        }
        self.items.sort_unstable_by(|a, b| {
            path(a)
                .cmp(path(b))
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
        });
        let summary = format!(
            "{} {label}{}",
            self.items.len(),
            if self.truncated { " (partial)" } else { "" }
        );
        let mut result = json!({ key: self.items, "truncated": self.truncated, "summary": summary });
        if !self.skipped.is_empty() {
            result["skipped"] = self.skipped.into_iter().map(|(reason, (files, names))| {
                let mut skipped = json!({ "reason": reason, "files": files });
                // Pictures and programs hold no text to miss.
                if reason != BINARY && reason != NOT_OPENED { skipped["first"] = json!(names); }
                skipped
            }).collect();
        }
        result
    }
}

fn relative(text: &str, pattern: bool) -> Result<PathBuf, String> {
    if text.is_empty() || text.len() > MAX_SELECTOR || text.contains([':', '\0']) {
        return Err("Use a project-relative path or glob of 1 to 1024 bytes.".into());
    }
    let path = PathBuf::from(text.replace('\\', "/"));
    check_rel(&path, pattern)?;
    if path.components().any(|c| match c {
        std::path::Component::Normal(name) => {
            let name = name.to_string_lossy();
            super::dimmed(&name)
        }
        _ => false,
    }) {
        return Err("Path is excluded from project search.".into());
    }
    Ok(path.components().collect())
}

fn scoped_path(root: &Path, rel: &Path) -> Result<PathBuf, String> {
    let canon = resolve_at(root, rel, true)?;
    if canon
        .strip_prefix(root)
        .unwrap()
        .components()
        .any(|c| hidden(&c.as_os_str().to_string_lossy()))
    {
        return Err("Path is excluded from project search.".into());
    }
    Ok(canon)
}

fn add_glob(globs: &mut GlobSetBuilder, pattern: &str, sensitive: bool) -> Result<(), String> {
    relative(pattern, true)?;
    let pattern = pattern.replace('\\', "/");
    let pattern = pattern.trim_start_matches("./");
    let pattern = if pattern.contains('/') {
        pattern.to_owned()
    } else {
        format!("**/{pattern}")
    };
    let build = |pattern: &str| GlobBuilder::new(pattern)
        .literal_separator(true)
        .case_insensitive(!sensitive)
        .build();
    // `app/[id]/page.tsx` names a real folder in many web projects: a bracket stands for itself too.
    let brackets = pattern.contains('[');
    if brackets {
        let literal: String = pattern.chars().map(|c| match c {
            '[' => "[[]".to_owned(),
            ']' => "[]]".to_owned(),
            c => c.to_string(),
        }).collect();
        globs.add(build(&literal).map_err(|e| format!("Invalid glob: {e}"))?);
    }
    match build(&pattern) {
        Ok(glob) => { globs.add(glob); }
        Err(_) if brackets => {}
        Err(e) => return Err(format!("Invalid glob: {e}")),
    }
    Ok(())
}

fn glob(pattern: &str, sensitive: bool) -> Result<GlobSet, String> {
    let mut globs = GlobSetBuilder::new();
    add_glob(&mut globs, pattern, sensitive)?;
    globs.build().map_err(|e| e.to_string())
}

fn bounded(
    args: &Value,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|&n| (min as u64..=max as u64).contains(&n))
            .map(|n| n as usize)
            .ok_or_else(|| format!("{key} must be between {min} and {max}.")),
    }
}

fn batch(root: &Path, args: &Value, ignores: &crate::agent_files::ProjectIgnores) -> Result<Batch, String> {
    let include = args["include"].as_array().map_or(&[][..], Vec::as_slice);
    let files = args["files"].as_array().map_or(&[][..], Vec::as_slice);
    if !(1..=MAX_BATCH).contains(&(include.len() + files.len())) {
        return Err("Supply 1 to 32 paths or globs in include and files combined.".into());
    }
    let mut asked = Vec::new();
    let mut globs = GlobSetBuilder::new();
    let place = |path: &str| {
        let place = scoped_path(root, &relative(path, false)?)?;
        ignores.check(&place, false)?;
        Ok::<_, String>(place)
    };
    for item in include {
        let item = item
            .as_str()
            .ok_or("Each include entry must be a path or glob string.")?;
        // A file whose own name has brackets is that file.
        if item.contains(['*', '?']) || (item.contains(['[', '{']) && !place(item).is_ok_and(|path| path.is_file())) {
            add_glob(&mut globs, item, !cfg!(windows))?;
        } else {
            asked.push(FileRange { path: item.to_owned(), ..Default::default() });
        }
    }
    for file in files {
        let range: FileRange = serde_json::from_value(file.clone()).map_err(|_| {
            "Each files entry needs a path and optional integer start_line/end_line."
        })?;
        if range.start_line == Some(0)
            || range.end_line == Some(0)
            || range
                .start_line
                .zip(range.end_line)
                .is_some_and(|(a, b)| a > b)
        {
            return Err("Line ranges must be positive and ordered.".into());
        }
        asked.push(range);
    }
    let globs = globs.build().map_err(|e| e.to_string())?;
    let mut batch = Batch { include: globs, files: Vec::new(), refused: Vec::new() };
    let mut refusal = None;
    for range in asked {
        match place(&range.path) {
            // The same file asked for twice is read once, as asked last.
            Ok(path) => match batch.files.iter_mut().find(|(known, _)| *known == path) {
                Some((_, known)) => *known = range,
                None => batch.files.push((path, range)),
            },
            Err(reason) => {
                batch.refused.push(json!({ "path": range.path, "reason": reason }));
                refusal.get_or_insert(reason);
            }
        }
    }
    match refusal {
        Some(reason) if batch.files.is_empty() && batch.include.is_empty() => Err(reason),
        _ => Ok(batch),
    }
}

fn open_plain(path: &Path) -> io::Result<File> {
    open_verified(path, File::options().read(true))
}

pub(crate) fn read_plain(path: &Path) -> Result<(String, Option<SystemTime>), String> {
    let file = open_plain(path).map_err(|_| NOT_OPENED)?;
    read_handle(file)
}

fn read_handle(file: File) -> Result<(String, Option<SystemTime>), String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    check_text_size(&meta)?;
    let timestamp = meta.modified().ok();
    // Sniff the first 8 KiB for NUL bytes so large binary files are rejected immediately
    // without allocating and reading up to MAX_FILE bytes.
    let len = meta.len() as usize;
    let mut head = [0u8; 8192];
    let mut read_head = 0usize;
    while read_head < head.len() {
        let n = (&file).read(&mut head[read_head..]).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        read_head += n;
    }
    let utf16_bom = head[..read_head].starts_with(&[0xFF, 0xFE]) || head[..read_head].starts_with(&[0xFE, 0xFF]);
    if !utf16_bom && head[..read_head].contains(&0) {
        return Err(BINARY.into());
    }
    let mut bytes = Vec::with_capacity(len.max(read_head));
    bytes.extend_from_slice(&head[..read_head]);
    if read_head == head.len() {
        let remaining = (MAX_FILE + 1).saturating_sub(read_head as u64);
        (&file)
            .take(remaining)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
    }
    let timestamp =
        timestamp.filter(|t| file.metadata().and_then(|m| m.modified()).ok() == Some(*t));
    Ok((decode_text(bytes)?, timestamp))
}

pub(crate) fn ignore_rules(dir: &Path, names: &[&str]) -> Result<Option<Gitignore>, String> {
    let mut builder = GitignoreBuilder::new(dir);
    // Windows paths ignore letter case, so `*.txt` must also exclude `private.TXT`.
    builder
        .case_insensitive(cfg!(windows))
        .map_err(|e| e.to_string())?;
    let mut found = false;
    for name in names {
        let file = match open_plain(&dir.join(name)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        found = true;
        let (text, modified) = read_handle(file)?;
        if modified.is_none() {
            return Err("Project ignore rules changed during the read.".into());
        }
        for line in text.trim_start_matches('\u{feff}').lines() {
            if let Err(e) = builder.add_line(None, line) {
                if *name != ".gitignore" { return Err(e.to_string()); }
            }
        }
    }
    found.then(|| builder.build().map_err(|e| e.to_string())).transpose()
}

fn preview(text: &str, at: usize) -> String {
    const LIMIT: usize = 2048;
    if text.len() <= LIMIT {
        return text.to_owned();
    }
    let start = text.floor_char_boundary(at.saturating_sub(LIMIT / 4));
    let end = text.floor_char_boundary(start + LIMIT);
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        &text[start..end],
        if end < text.len() { "…" } else { "" }
    )
}

fn find_lines(
    pattern: &Regex,
    context: usize,
    path: &str,
    text: &str,
    limit: usize,
    results: &Mutex<Results>,
    expired: impl Fn() -> bool,
) -> WalkState {
    let mut prior = VecDeque::with_capacity(context);
    let mut lines = text.lines().enumerate();
    while let Some((idx, line)) = lines.next() {
        if idx % 256 == 0 && expired() {
            return WalkState::Quit;
        }
        if let Some(m) = pattern.find(line) {
            let mut value =
                json!({ "path": path, "line": idx + 1, "text": preview(line, m.start()) });
            if context != 0 {
                value["before"] = json!(prior
                    .iter()
                    .map(|l: &&str| preview(l, 0))
                    .collect::<Vec<_>>());
                value["after"] = json!(lines
                    .clone()
                    .take(context)
                    .map(|(_, l)| preview(l, 0))
                    .collect::<Vec<_>>());
            }
            if results.lock().unwrap().push(limit, value) == WalkState::Quit {
                return WalkState::Quit;
            }
        }
        if context > 0 {
            if prior.len() == context {
                prior.pop_front();
            }
            prior.push_back(line);
        }
    }
    WalkState::Continue
}

fn walk(
    root: &Path,
    scope: &Path,
    query: &Query,
    cap: usize,
    until: Instant,
    cancelled: &Arc<AtomicBool>,
    agent_ignores: crate::agent_files::ProjectIgnores,
) -> Result<Results, String> {
    let expired = || Instant::now() >= until || cancelled.load(Ordering::Relaxed);
    let results = Mutex::new(Results::new(agent_ignores.is_context()));
    let truncated = walk_entries(
        root,
        scope,
        until,
        cancelled,
        usize::MAX,
        agent_ignores,
        |path| {
            let Ok(relative) = path.strip_prefix(if scope == path { scope.parent().unwrap_or(root) } else { scope }) else {
                return WalkState::Continue;
            };
            let filter = match query {
                Query::Glob(glob) => Some(glob),
                Query::Grep { include, .. } => include.as_ref(),
            };
            if filter.is_some_and(|glob| !glob.is_match(relative)) {
                return WalkState::Continue;
            }
            let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
                return WalkState::Continue;
            };
            let rel = rel.replace('\\', "/");
            let skip = |reason| {
                results.lock().unwrap().skip(reason, rel.clone());
                WalkState::Continue
            };
            match query {
                Query::Glob(_) if super::entry_metadata(path).is_err() => skip(NOT_OPENED.into()),
                Query::Glob(_) => results.lock().unwrap().push(cap, json!(rel)),
                Query::Grep {
                    pattern, context, output_mode, ..
                } => match read_plain(path) {
                    Ok((text, _)) => match output_mode {
                        OutputMode::Content => find_lines(pattern, *context, &rel, &text, cap, &results, expired),
                        OutputMode::FilesWithMatches => {
                            for (idx, line) in text.lines().enumerate() {
                                if idx % 256 == 0 && expired() {
                                    return WalkState::Quit;
                                }
                                if pattern.is_match(line) {
                                    return results.lock().unwrap().push(cap, json!(rel));
                                }
                            }
                            WalkState::Continue
                        }
                        OutputMode::Count => {
                            let mut count = 0usize;
                            for (idx, line) in text.lines().enumerate() {
                                if idx % 256 == 0 && expired() {
                                    return WalkState::Quit;
                                }
                                if pattern.is_match(line) {
                                    count += 1;
                                }
                            }
                            if count > 0 {
                                results.lock().unwrap().push(cap, json!({ "path": rel, "count": count }))
                            } else {
                                WalkState::Continue
                            }
                        }
                    },
                    Err(reason) => skip(reason),
                },
            }
        },
    )?;
    let mut results = results.into_inner().unwrap();
    results.truncated |= truncated;
    Ok(results)
}

/// `read_many_files`: the exact paths first, in the order asked, then what the globs match, by name.
/// Every exact path that is not in the result is named with the reason.
fn read_batch(
    root: &Path,
    batch: Batch,
    until: Instant,
    cancelled: &Arc<AtomicBool>,
    agent_ignores: crate::agent_files::ProjectIgnores,
) -> Result<(Value, Vec<(PathBuf, FileVersion)>), String> {
    let context = agent_ignores.is_context();
    // Exact paths have already passed the same checks as read_file. Git ignores only affect discovery.
    let found = Mutex::new(Vec::new());
    let expired = !batch.include.is_empty() && walk_entries(root, root, until, cancelled, usize::MAX, agent_ignores, |path| {
        if !batch.files.iter().any(|(exact, _)| exact == path)
            && path.strip_prefix(root).is_ok_and(|rel| batch.include.is_match(rel)) {
            found.lock().unwrap().push(path.to_owned());
        }
        WalkState::Continue
    })?;
    let mut matched = found.into_inner().unwrap();
    matched.sort_unstable();
    let mut results = Results::new(context);
    let mut seen = Vec::new();
    let mut not_read = batch.refused;
    // Ok(false): there was no room.
    let mut read = |results: &mut Results, path: &Path, range: &FileRange| -> Result<bool, String> {
        let rel = path.strip_prefix(root).ok().and_then(Path::to_str).ok_or("Path is not Unicode.")?.replace('\\', "/");
        let (text, time) = read_plain(path)?;
        let version = if context { None } else { FileVersion::of(time, &text) };
        let room = results.remaining.saturating_sub(512 + rel.len() * 2);
        if room == 0 { return Ok(false); }
        let mut part = read_result(&rel, text, range.start_line, range.end_line, 0)?;
        if part.to_string().len() >= results.remaining {
            let first = part["start_line"].as_u64().unwrap_or(1);
            let content = part["content"].as_str().unwrap_or_default();
            let cut = content.floor_char_boundary((room / 6).min(content.len()));
            if cut == 0 { return Ok(false); }
            let prefix = &content[..cut];
            let lines = prefix.matches('\n').count() as u64;
            let byte = prefix.rsplit('\n').next().unwrap_or_default().len();
            let prefix = prefix.to_owned();
            part["content"] = json!(prefix);
            part["truncated"] = json!(true);
            part["start_line"] = json!(first);
            part["end_line"] = json!(first + lines - u64::from(byte == 0));
            part["next_start_line"] = json!(first + lines);
            part["next_start_byte"] = json!(byte);
        }
        if part["truncated"] == true { results.truncated = true; }
        let whole = part.get("total_lines").is_none() && part["truncated"] != true;
        if !results.add(MAX_BATCH, part) { return Ok(false); }
        if let (true, Some(version)) = (whole, version) { seen.push((path.to_owned(), version)); }
        Ok(true)
    };
    for (path, range) in &batch.files {
        let reason = if path.is_file() && Instant::now() < until && !cancelled.load(Ordering::Relaxed) {
            match read(&mut results, path, range) {
                Ok(true) => continue,
                Ok(false) => { results.truncated = true; NO_ROOM.into() }
                Err(reason) => reason,
            }
        } else if expired || Instant::now() >= until || cancelled.load(Ordering::Relaxed) {
            TIMEOUT.into()
        } else {
            match std::fs::symlink_metadata(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => "Not found.".into(),
                Ok(meta) if meta.is_dir() => "A folder. Use a glob such as src/*.rs, or list_files.".into(),
                _ => NOT_OPENED.into(),
            }
        };
        not_read.push(json!({ "path": range.path, "reason": reason }));
    }
    // A glob names no file, so what it matched without room is only counted, and files without text
    // are left out as in a search.
    let mut left = 0;
    for (i, path) in matched.iter().enumerate() {
        let late = Instant::now() >= until || cancelled.load(Ordering::Relaxed);
        if late || results.items.len() >= MAX_BATCH || left >= MAX_BATCH {
            left += matched.len() - i;
            break;
        }
        if let Ok(false) = read(&mut results, path, &FileRange::default()) { left += 1; }
    }
    results.truncated |= expired || left > 0;
    let mut summary = format!("{} files read", results.items.len());
    if !not_read.is_empty() { summary.push_str(&format!(", {} not read", not_read.len())); }
    if results.truncated { summary.push_str(" (partial)"); }
    let mut result = json!({ "files": results.items, "truncated": results.truncated, "summary": summary });
    if !not_read.is_empty() { result["not_read"] = json!(not_read); }
    if left > 0 { result["unread_matches"] = json!(left); }
    Ok((result, seen))
}

fn walk_entries(
    root: &Path,
    scope: &Path,
    until: Instant,
    cancelled: &Arc<AtomicBool>,
    scan_limit: usize,
    agent_ignores: crate::agent_files::ProjectIgnores,
    visit: impl Fn(&Path) -> WalkState + Sync,
) -> Result<bool, String> {
    let mut rules = HashMap::new();
    let use_gitignore = !agent_ignores.is_context();
    if use_gitignore {
        if let Some(matcher) =
            ignore_rules(root, &[".gitignore"]).map_err(|_| "The project .gitignore is unsafe or unreadable.")?
        {
            rules.insert(root.to_owned(), matcher);
        }
    }
    let rules = RwLock::new(rules);
    let filter_scope = scope.to_owned();
    let filter_root = root.to_owned();
    if Instant::now() >= until || cancelled.load(Ordering::Relaxed) {
        return Err(TIMEOUT.into());
    }
    let scanned = Arc::new(AtomicUsize::new(0));
    let scan_count = Arc::clone(&scanned);
    let stop = Arc::clone(cancelled);
    WalkBuilder::new(root)
        .threads(4)
        .follow_links(false)
        .standard_filters(false)
        .filter_entry(move |entry| {
            let path = entry.path();
            if entry.depth() == 0 {
                return true;
            }
            // Let the visitor receive an entry so it can stop the parallel walker.
            if Instant::now() >= until
                || stop.load(Ordering::Relaxed)
                || (scan_limit != usize::MAX
                    && scan_count.fetch_add(1, Ordering::Relaxed) >= scan_limit)
            {
                return true;
            }
            if hidden(&entry.file_name().to_string_lossy())
                || !(path.starts_with(&filter_scope) || filter_scope.starts_with(path))
                || path.strip_prefix(&filter_root).ok().and_then(Path::to_str)
                    .is_some_and(crate::agent_files::project_owner_config)
            {
                return false;
            }
            let file_type = entry.file_type();
            let is_dir = file_type.is_some_and(|t| t.is_dir());
            if agent_ignores.check(path, is_dir).is_err() { return false; }
            if use_gitignore {
                let rules = rules.read().unwrap();
                for dir in path
                    .ancestors()
                    .skip(1)
                    .take_while(|p| p.starts_with(&filter_root))
                {
                    if let Some(matcher) = rules.get(dir) {
                        let matched = matcher.matched(path, is_dir);
                        if matched.is_ignore() {
                            return false;
                        }
                        if matched.is_whitelist() {
                            break;
                        }
                    }
                }
            }
            match file_type {
                Some(t) if t.is_file() => true,
                Some(t) if t.is_dir() => {
                    if !entry.metadata().is_ok_and(|m| check_link(path, &m).is_ok())
                    {
                        return false;
                    }
                    if !use_gitignore { return true; }
                    match ignore_rules(path, &[".gitignore"]) {
                        Ok(Some(matcher)) => {
                            rules.write().unwrap().insert(path.to_owned(), matcher);
                            true
                        }
                        Ok(None) => true,
                        Err(_) => false,
                    }
                }
                _ => false,
            }
        })
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                if Instant::now() >= until
                    || cancelled.load(Ordering::Relaxed)
                    || scanned.load(Ordering::Relaxed) > scan_limit
                {
                    return WalkState::Quit;
                }
                let Ok(entry) = entry else {
                    return WalkState::Continue;
                };
                let path = entry.path();
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                visit(path)
            })
        });
    Ok(scanned.load(Ordering::Relaxed) > scan_limit || Instant::now() >= until)
}

pub(crate) fn walk_project_files(
    root: &Path,
    scan_limit: usize,
    visit: impl Fn(&Path) -> WalkState + Sync,
) -> Result<bool, String> {
    walk_entries(
        root,
        root,
        Instant::now() + Duration::from_secs(2),
        &Arc::new(AtomicBool::new(false)),
        scan_limit,
        Default::default(),
        visit,
    )
}

pub(super) async fn run(name: &str, args: &Value) -> Result<Value, String> {
    super::arguments::check(name, args)?;
    let left = time_left().unwrap_or(Duration::from_secs(55));
    let deadline = Instant::now() + left;
    let until = deadline
        .checked_sub(Duration::from_millis(100))
        .ok_or(TIMEOUT)?;
    if Instant::now() >= until {
        return Err(TIMEOUT.into());
    }
    let _guard = if name == "read_many_files" {
        Some(
            tokio::time::timeout_at(until.into(), FILES.lock())
                .await
                .map_err(|_| TIMEOUT)?,
        )
    } else {
        None
    };
    let root = project_root()?;
    let agent_ignores = super::IGNORES.try_with(Clone::clone).unwrap_or_default();
    let name = name.to_owned();
    let args = args.clone();
    // spawn_blocking survives a dropped future. Signal its walker when the caller
    // stops, and keep the file lock with the caller so cancelling releases it.
    struct CancelOnDrop(Arc<AtomicBool>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let stop = Arc::clone(&cancel.0);
    let worker = tokio::task::spawn_blocking(move || {
        let scope = match args["dir_path"].as_str() {
            Some(dir) => scoped_path(&root, &relative(dir, false)?)?,
            None => root.clone(),
        };
        if !scope.is_dir() && !(name == "grep_search" && scope.is_file()) {
            return Err("dir_path is not a project directory.".into());
        }
        agent_ignores.check(&scope, scope.is_dir())?;
        let sensitive = args["case_sensitive"].as_bool().unwrap_or(false);
        let pattern = || {
            args["pattern"]
                .as_str()
                .filter(|p| !p.is_empty() && p.len() <= MAX_SELECTOR)
                .ok_or("pattern must be 1 to 1024 bytes.")
        };
        if name == "read_many_files" {
            let batch = batch(&root, &args, &agent_ignores)?;
            return read_batch(&root, batch, until, &stop, agent_ignores);
        }
        let (query, cap, label, key) = match name.as_str() {
            "glob" => (
                Query::Glob(glob(pattern()?, sensitive)?),
                bounded(&args, "max_results", MAX_RESULTS, 1, MAX_RESULTS)?,
                "files",
                "files",
            ),
            _ => {
                let pattern = pattern()?;
                let escaped;
                let pattern = if args["fixed_strings"].as_bool() == Some(true) {
                    escaped = regex::escape(pattern);
                    &escaped
                } else {
                    pattern
                };
                let pattern = RegexBuilder::new(pattern)
                    .case_insensitive(!sensitive)
                    .size_limit(2 * 1024 * 1024)
                    .dfa_size_limit(1024 * 1024)
                    .build()
                    .map_err(|e| format!("Invalid regex: {e}"))?;
                let include = args["include_pattern"]
                    .as_str()
                    .map(|filter| glob(filter, !cfg!(windows)))
                    .transpose()?;
                let context = bounded(&args, "context", 0, 0, 5)?;
                let output_mode = match args["output_mode"].as_str() {
                    None | Some("content") => OutputMode::Content,
                    Some("files_with_matches") => OutputMode::FilesWithMatches,
                    Some("count") => OutputMode::Count,
                    Some(_) => return Err("output_mode must be content, files_with_matches or count.".into()),
                };
                let (label, key) = match output_mode {
                    OutputMode::Content => ("matches", "matches"),
                    OutputMode::FilesWithMatches => ("files", "files"),
                    OutputMode::Count => ("files", "counts"),
                };
                (
                    Query::Grep {
                        pattern,
                        include,
                        context,
                        output_mode,
                    },
                    bounded(&args, "total_max_matches", MAX_RESULTS, 1, MAX_RESULTS)?,
                    label,
                    key,
                )
            }
        };
        let mut out = walk(&root, &scope, &query, cap, until, &stop, agent_ignores)?.finish(label, key);
        if let Query::Grep { output_mode: OutputMode::Count, .. } = query {
            let (file_count, total) = out["counts"].as_array().map_or((0usize, 0u64), |counts| {
                (counts.len(), counts.iter().filter_map(|c| c["count"].as_u64()).sum())
            });
            let partial = if out["truncated"] == true { " (partial)" } else { "" };
            out["total_matches"] = json!(total);
            let matches = if total == 1 { "match" } else { "matches" };
            let files = if file_count == 1 { "file" } else { "files" };
            out["summary"] = json!(format!("{total} {matches} in {file_count} {files}{partial}"));
        }
        Ok::<_, String>((out, Vec::new()))
    });
    let (value, seen) = tokio::time::timeout_at(deadline.into(), worker)
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|e| e.to_string())??;
    if !seen.is_empty() && super::may_change_here() {
        let owner = OWNER.with(String::clone);
        let mut cache = SEEN.lock().unwrap();
        for (path, version) in seen {
            super::touch(&path, Some(version));
            remember(&mut cache, (owner.clone(), path), version);
        }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::super::call_in;
    use super::*;
    use std::fs;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("progravity-search-test-{}-{name}", std::process::id()));
            fs::create_dir_all(path.join("src")).unwrap();
            Scratch(path)
        }

        fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
            fs::write(self.0.join(path), bytes).unwrap();
        }

        async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
            call_in(
                "search-test".into(),
                self.0.canonicalize().unwrap(),
                Instant::now() + Duration::from_secs(15),
                name,
                &args,
            )
            .await
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[tokio::test]
    async fn nested_ignore_negation_and_unsafe_rule_files() {
        let root = Scratch::new("ignore-rules");
        root.put(".gitignore", "\u{feff}*.txt\n");
        root.put("src/.gitignore", "!kept.txt\n");
        root.put("src/kept.txt", "kept");
        root.put("src/private.txt", "excluded");
        #[cfg(windows)]
        root.put("src/private.TXT", "also excluded");
        let result = root.call("glob", json!({"pattern":"*.txt"})).await.unwrap();
        assert_eq!(result["files"], json!(["src/kept.txt"]));
        fs::hard_link(root.0.join("src/.gitignore"), root.0.join("alias")).unwrap();
        let result = root.call("glob", json!({"pattern":"*.txt"})).await.unwrap();
        assert_eq!(result["files"], json!([]));
        fs::hard_link(root.0.join(".gitignore"), root.0.join("root-alias")).unwrap();
        assert!(root.call("glob", json!({"pattern":"*"})).await.is_err());
    }

    #[tokio::test]
    async fn search_tools_share_path_and_text_policy() {
        let root = Scratch::new("policy");
        root.put(".gitignore", "/src/ignored.txt\n/src/ignored/\n");
        fs::create_dir_all(root.0.join("src/ignored")).unwrap();
        root.put("src/ignored/nested.txt", "needle");
        root.put("src/ignored.txt", "needle");
        root.put("src/safe.txt", "needle");
        root.put("src/hardlink-target.txt", "needle");
        fs::hard_link(
            root.0.join("src/hardlink-target.txt"),
            root.0.join("alias-hard.txt"),
        )
        .unwrap();
        root.put("binary.txt", b"needle\0");
        root.put("invalid.txt", [0xff]);
        root.put("oversized.txt", vec![b'x'; MAX_FILE as usize + 1]);
        root.put(".ENVrc", "needle");
        root.put("Credentials.json", "needle");
        root.put("Key.PEM", "needle");
        fs::create_dir_all(root.0.join("node_modules")).unwrap();
        root.put("node_modules/dep.txt", "needle");
        #[cfg(windows)]
        {
            let made = crate::shell::capture_process(std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(root.0.join("alias"))
                .arg(root.0.join("src")))
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.0.join("src"), root.0.join("alias")).unwrap();

        let glob = root
            .call("glob", json!({ "pattern": "*.txt", "dir_path": "src" }))
            .await
            .unwrap();
        assert_eq!(glob["files"], json!(["src/safe.txt"]));
        let glob = root.call("glob", json!({ "pattern": "*" })).await.unwrap();
        // A name says nothing about what a file holds, so glob lists pictures too.
        assert_eq!(glob["files"], json!([".gitignore", "binary.txt", "invalid.txt", "oversized.txt", "src/safe.txt"]));
        assert_eq!(glob["skipped"], json!([{ "reason": NOT_OPENED, "files": 2 }]), "both names of the linked file");
        let grep = root
            .call("grep_search", json!({ "pattern": "needle" }))
            .await
            .unwrap();
        assert_eq!(
            grep["matches"],
            json!([{ "path": "src/safe.txt", "line": 1, "text": "needle" }])
        );
        assert_eq!(grep["skipped"], json!([
            { "reason": BINARY, "files": 1 },
            { "reason": "File is not UTF-8 text.", "files": 1, "first": ["invalid.txt"] },
            { "reason": "Larger than 8 MB.", "files": 1, "first": ["oversized.txt"] },
            { "reason": NOT_OPENED, "files": 2 },
        ]));
        let read = root
            .call(
                "read_many_files",
                json!({ "include": ["*.txt", "src/ignored.txt"] }),
            )
            .await
            .unwrap();
        assert_eq!(
            read["files"],
            json!([{ "path": "src/ignored.txt", "content": "needle" }, { "path": "src/safe.txt", "content": "needle" }])
        );
        for (name, args) in [
            ("glob", json!({ "pattern": "../*.txt" })),
            ("glob", json!({ "pattern": "*.txt", "dir_path": "alias" })),
            (
                "grep_search",
                json!({ "pattern": "needle", "dir_path": "../" }),
            ),
            (
                "grep_search",
                json!({ "pattern": "needle", "dir_path": "alias" }),
            ),
            ("read_many_files", json!({ "include": ["/src/safe.txt"] })),
            ("read_many_files", json!({ "include": ["alias/safe.txt"] })),
            (
                "read_many_files",
                json!({ "include": ["Credentials.json"] }),
            ),
        ] {
            assert!(
                root.call(name, args).await.is_err(),
                "{name} should reject its argument"
            );
        }
    }

    #[tokio::test]
    async fn glob_and_grep_options_are_bounded() {
        let root = Scratch::new("queries");
        root.put("src/a.RS", "Before\r\nneedle.\r\nAfter\r\nneedle.\r\n");
        root.put("src/b.rs", "NEEDLE?\n");
        root.put("c.txt", "needle.\n");
        let r = root
            .call("glob", json!({ "pattern": "*.rs", "case_sensitive": true }))
            .await
            .unwrap();
        assert_eq!(r["files"], json!(["src/b.rs"]));
        let r = root
            .call("glob", json!({ "pattern": "*.rs", "max_results": 1 }))
            .await
            .unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), 1);
        assert_eq!(r["truncated"], true);

        let r = root
            .call(
                "grep_search",
                json!({ "pattern": "^NEEDLE[?]$", "dir_path": "src", "include_pattern": "*.rs" }),
            )
            .await
            .unwrap();
        assert_eq!(
            r["matches"],
            json!([{ "path": "src/b.rs", "line": 1, "text": "NEEDLE?" }])
        );
        let r = root
            .call(
                "grep_search",
                json!({ "pattern": "NEEDLE[?]", "fixed_strings": true }),
            )
            .await
            .unwrap();
        assert_eq!(r["matches"], json!([]));
        let r = root.call("grep_search", json!({
            "pattern": "needle.", "fixed_strings": true, "dir_path": "src", "case_sensitive": true,
            "context": 1, "total_max_matches": 1,
        })).await.unwrap();
        assert_eq!(
            r["matches"],
            json!([{ "path": "src/a.RS", "line": 2, "text": "needle.", "before": ["Before"], "after": ["After"] }])
        );
        assert_eq!(r["truncated"], true);
        for args in [
            json!({"pattern":"("}),
            json!({"pattern":"(?:a{1000}){1000}"}),
            json!({"pattern":"needle","context":6}),
            json!({"pattern":"x","dir_path":false}),
        ] {
            assert!(root.call("grep_search", args).await.is_err());
        }
    }

    #[tokio::test]
    async fn batch_ranges_only_mark_full_delivered_versions_seen() {
        let root = Scratch::new("seen");
        root.put("src/a.txt", "a\r\nb\r\nc\r\n");
        root.put("src/b.txt", "full\n");
        let r = root
            .call(
                "read_many_files",
                json!({
                    "include": ["src/*.txt"],
                    "files": [{"path":"src/a.txt","start_line":2,"end_line":2}],
                }),
            )
            .await
            .unwrap();
        assert_eq!(
            r["files"],
            json!([
                {"path":"src/a.txt","start_line":2,"end_line":2,"total_lines":3,"content":"b"},
                {"path":"src/b.txt","content":"full\n"},
            ])
        );
        let write = |path| {
            root.call(
                "write_file",
                json!({ "path": path, "content": "replacement" }),
            )
        };
        assert!(write("src/a.txt").await.is_err());
        fs::File::options()
            .write(true)
            .open(root.0.join("src/b.txt"))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        assert!(write("src/b.txt").await.is_err());
        root.call("read_many_files", json!({"include":["src/b.txt"]}))
            .await
            .unwrap();
        write("src/b.txt").await.unwrap();
        assert!(root
            .call(
                "read_many_files",
                json!({"files":[{"path":"src/a.txt","start_line":3,"end_line":2}]})
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn a_batch_reads_exact_paths_first_and_names_each_one_it_leaves_out() {
        let root = Scratch::new("not-read");
        root.put(".gitignore", "{broken\ndist.txt\n");
        for name in ["z.txt", "a.txt", "b.txt", "dist.txt"] { root.put(name, name); }
        root.put("big.txt", "line\n".repeat(80_000));
        root.put("photo.txt", b"\0");
        let read = root.call("read_many_files", json!({
            "include": ["z.txt", "mispelt.txt", "src", "dist.txt", "big.txt", "photo.txt", ".env", "*.txt"],
            "files": [{ "path": "b.txt" }, { "path": "big.txt", "start_line": 79_999 }],
        })).await.unwrap();
        let paths = |key: &str| read[key].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(paths("files"), ["z.txt", "dist.txt", "big.txt", "b.txt", "a.txt"], "as asked, then what the glob adds");
        assert_eq!(read["files"][2], json!({ "path": "big.txt", "start_line": 79_999, "end_line": 80_000, "total_lines": 80_000, "content": "line\nline" }));
        assert_eq!(paths("not_read"), [".env", "mispelt.txt", "src", "photo.txt"]);
        let reasons = read["not_read"].to_string();
        for reason in ["Path not allowed", "Not found.", "A folder.", BINARY] {
            assert!(reasons.contains(reason), "{reason}: {reasons}");
        }
        assert_eq!(read["summary"], "5 files read, 4 not read");
        assert_eq!(read["truncated"], false);
        let read = root.call("read_many_files", json!({ "include": ["big.txt", "a.txt"] })).await.unwrap();
        assert_eq!(read["files"][0]["truncated"], true);
        assert!(read["files"][0]["next_start_line"].as_u64().unwrap() > 1);
        let hit = root.call("grep_search", json!({"dir_path":"a.txt","pattern":"txt"})).await.unwrap();
        assert_eq!(hit["matches"][0]["path"], "a.txt");
    }

    #[tokio::test]
    async fn brackets_in_a_name_stand_for_themselves_too() {
        let root = Scratch::new("brackets");
        fs::create_dir_all(root.0.join("app/[user-id]")).unwrap();
        fs::create_dir_all(root.0.join("app/a")).unwrap();
        root.put("app/[user-id]/page.tsx", "route");
        root.put("app/a/page.tsx", "other");
        let exact = "app/[user-id]/page.tsx";
        let read = root.call("read_many_files", json!({ "include": [exact] })).await.unwrap();
        assert_eq!(read["files"], json!([{ "path": exact, "content": "route" }]));
        for pattern in [exact, "app/[user-id]/*.tsx", "[user-id]/page.tsx"] {
            let dir = if pattern.starts_with('[') { "app" } else { "." };
            let found = root.call("glob", json!({ "pattern": pattern, "dir_path": dir })).await.unwrap();
            assert_eq!(found["files"], json!([exact]), "{pattern}");
            let found = root.call("grep_search", json!({ "pattern": "route", "include_pattern": pattern, "dir_path": dir })).await.unwrap();
            assert_eq!(found["matches"][0]["path"], exact, "{pattern}");
        }
        let class = root.call("glob", json!({ "pattern": "app/[ab]/*.tsx" })).await.unwrap();
        assert_eq!(class["files"], json!(["app/a/page.tsx"]));
    }

    #[tokio::test]
    async fn batch_caps_output_and_refuses_expired_calls() {
        let root = Scratch::new("limits");
        root.put("escape.txt", "\\".repeat(MAX_OUTPUT / 2 + 1));
        let r = root
            .call("read_many_files", json!({ "include": ["escape.txt"] }))
            .await
            .unwrap();
        assert_eq!(r["files"][0]["truncated"], true);
        assert_eq!(r["truncated"], true);
        assert!(root
            .call(
                "write_file",
                json!({ "path": "escape.txt", "content": "replacement" })
            )
            .await
            .is_err());
        for i in 0..=MAX_BATCH {
            root.put(&format!("src/{i}.txt"), "short");
        }
        let r = root
            .call("read_many_files", json!({ "include": ["src/*.txt"] }))
            .await
            .unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), MAX_BATCH);
        assert_eq!(r["truncated"], true);
        assert_eq!(r["unread_matches"], 1);

        let project = root.0.canonicalize().unwrap();
        let held = FILES.lock().await;
        let r = call_in(
            "search-test".into(),
            project,
            Instant::now() + Duration::from_millis(160),
            "read_many_files",
            &json!({ "include": ["escape.txt"] }),
        )
        .await;
        assert_eq!(r.unwrap_err(), TIMEOUT);
        drop(held);
    }
}
