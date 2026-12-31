//! `edit_file`: exact replacements in one file, or a change to several files at once. A change to several files is
//! all or nothing: every file is checked before the first one is written, and when a write fails after that, the
//! files already written go back to what they were.
use super::*;

/// The most files one call changes.
pub(super) const MAX_FILES: usize = 20;
/// What the files of one call may hold together, before and after.
const MAX_TOTAL: usize = 16 * 1024 * 1024;

pub(super) enum Change {
    Edits(Vec<Replacement>),
    /// A new file with this text.
    New(String),
}

/// What a call asks for, in order. An error says which file it is about.
pub(super) fn asked(args: &Value) -> Result<Vec<(String, Change)>, String> {
    let Some(files) = args.get("files") else {
        return Ok(vec![(args["path"].as_str().unwrap_or("").into(), Change::Edits(replacements(args)?))]);
    };
    if args.as_object().is_none_or(|a| a.keys().any(|k| k != "files" && k != "context_folder")) { return Err("Send either path with its replacements, or files.".into()); }
    let files = files.as_array().filter(|a| (1..=MAX_FILES).contains(&a.len())).ok_or_else(|| format!("files must list 1 to {MAX_FILES} files."))?;
    files.iter().enumerate().map(|(i, file)| {
        let one = || {
            if file.get("context_folder").is_some() { return Err("Give context_folder once, beside files.".into()); }
            let Some(content) = file.get("content") else { return replacements(file).map(Change::Edits) };
            if file.as_object().is_none_or(|f| f.keys().any(|k| k != "path" && k != "content")) {
                return Err("Send content for a new file, or replacements for one that exists, not both.".into());
            }
            Ok(Change::New(content.as_str().ok_or("content must be text.")?.into()))
        };
        let path = file["path"].as_str().unwrap_or("");
        if path.is_empty() { return Err(format!("File {}: path is required.", i + 1)); }
        Ok((path.to_owned(), one().map_err(|e| format!("{path}: {e}"))?))
    }).collect()
}

/// Only the project host may open an edit target. Use the real replacement rules and cap the
/// whole preview so even a batch fits beside the arguments in a bridge frame.
#[cfg(windows)]
pub(crate) fn preview(root: &Path, tool: &str, args: &Value) -> Vec<Value> {
    use std::io::Read;
    if args.get("context_folder").is_some() || crate::files::check_folder_links(root).is_err() { return vec![]; }
    let changes = match tool {
        "write_file" => match (args["path"].as_str(), args["content"].as_str()) {
            (Some(path), Some(text)) => vec![(path.to_owned(), Change::New(text.into()))],
            _ => return vec![],
        },
        "edit_file" | "edit_many_files" => match asked(args) { Ok(files) => files, Err(_) => return vec![] },
        _ => return vec![],
    };
    let ignores = crate::agent_files::ProjectIgnores::new(root);
    let mut left = 256 * 1024usize;
    changes.into_iter().filter_map(|(path, change)| {
        if !may_write(&path) { return None; }
        let file = resolve_at(root, Path::new(&path), true).ok()?;
        ignores.check(&file, false).ok()?;
        let old = if file.try_exists().ok()? {
            let mut text = String::new();
            open_verified(&file, std::fs::File::options().read(true)).ok()?.take(left as u64 + 1).read_to_string(&mut text).ok()?;
            if text.len() > left { return None; }
            Some(text)
        } else { None };
        let new = match change {
            Change::New(content) if tool == "write_file" && args["offset"].is_u64() => {
                let prefix = old.as_deref().unwrap_or_default();
                if prefix.chars().count() as u64 != args["offset"].as_u64()? { return None; }
                format!("{prefix}{content}")
            }
            Change::New(content) => content,
            Change::Edits(edits) => edits.iter().try_fold(old.clone()?, |text, e| edit::replace(&text, e).ok().map(|(next, _)| next))?,
        };
        let diff = json!({"type":"diff", "path":crate::browse::display_path(&file),
            "oldText":old.map(|s| s.replace("\r\n", "\n")), "newText":new.replace("\r\n", "\n")});
        left = left.checked_sub(diff.to_string().len())?;
        Some(diff)
    }).collect()
}

/// An edit call for several files as the calls for one file that would do the same: rules and hooks name those.
/// Any other call is itself.
pub(crate) fn as_single_calls<'a>(tool: &'a str, args: &Value) -> Vec<(&'a str, Value)> {
    match args["files"].as_array().filter(|_| matches!(tool, "edit_file" | "edit_many_files")) {
        Some(files) => files.iter().map(|f| {
            let mut one = f.clone();
            if let Some(folder) = args.get("context_folder").filter(|_| one.is_object()) { one["context_folder"] = folder.clone(); }
            (if f.get("content").is_some() { "write_file" } else { "edit_file" }, one)
        }).collect(),
        None => vec![(tool, args.clone())],
    }
}

/// Whether an edit call makes new files, which is what the rules about `write_file` are for too.
pub(crate) fn makes_files(tool: &str, args: &Value) -> bool {
    tool == "edit_file" && args["files"].as_array().is_some_and(|files| files.iter().any(|f| f.get("content").is_some()))
}

/// An edit's or a write's arguments without the text it wrote: the files have that.
pub(crate) fn without_text(args: &Value) -> Value {
    let kept = |args: &Value| args.as_object().map(|a| a.iter().filter(|(key, _)| matches!(key.as_str(), "path" | "context_folder"))
        .map(|(key, value)| (key.clone(), value.clone())).collect::<serde_json::Map<_, _>>()).unwrap_or_default();
    let mut slim = kept(args);
    if let Some(files) = args["files"].as_array() { slim.insert("files".into(), files.iter().map(kept).collect()); }
    slim.into()
}

/// The files that an edit's or a write's arguments name.
pub(crate) fn paths(args: &Value) -> Vec<&str> {
    args["path"].as_str().into_iter().chain(args["files"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str())).collect()
}

/// They in a few words: "a.rs, b.rs and 3 more". Files of another folder: "[web] a.ts, b.ts".
pub(crate) fn names(args: &Value) -> String {
    let paths = paths(args);
    let said = match paths.len() { 0..=3 => paths.join(", "), n => format!("{} and {} more", paths[..2].join(", "), n - 2) };
    match args["context_folder"].as_str().filter(|alias| !alias.is_empty()) { Some(alias) => other_name(alias, &said), None => said }
}

/// One file of a saved step.
pub(crate) struct Edited<'a> { pub path: std::borrow::Cow<'a, str>, pub summary: &'a str, pub detail: &'a str }

/// The files that a saved file-changing step changed. None of a step that did not run, or of another tool.
pub(crate) fn edited(step: &Value) -> Vec<Edited<'_>> {
    if step["ok"] != true
        || !matches!(step["name"].as_str(), Some("edit_file" | "edit_many_files" | "write_file" | "delete_file" | "move_file"))
    {
        return vec![];
    }
    fn text<'a>(of: &'a Value, key: &str) -> &'a str { of[key].as_str().unwrap_or("") }
    let alias = step["args"]["context_folder"].as_str().filter(|alias| !alias.is_empty());
    let one = |path, of| Edited { path: alias.map_or(std::borrow::Cow::Borrowed(path), |alias| other_name(alias, path).into()),
        summary: text(of, "summary"), detail: text(of, "detail") };
    if step["name"] == "move_file" {
        return ["to", "from"].into_iter()
            .filter_map(|k| step["args"][k].as_str().filter(|s| !s.is_empty()))
            .map(|p| one(p, step))
            .collect();
    }
    match step["files"].as_array() {
        Some(files) => files.iter().map(|f| one(text(f, "path"), f)).collect(),
        None => step["args"]["path"].as_str().map(|path| one(path, step)).into_iter().collect(),
    }
}

/// One file's change, worked out in full and not written yet. The open file keeps others from changing it meanwhile (Windows).
struct Plan {
    path: String,
    file: PathBuf,
    /// None: a new file.
    old: Option<(std::fs::File, String)>,
    new: String,
    replaced: usize,
    /// Names the replacements, for a call that comes twice.
    key: Option<[u8; 32]>,
    /// Gemini had read the whole file, or wrote it.
    seen: bool,
    /// The file has this change already, and what Gemini hears of it.
    there: Option<&'static str>,
}

/// The change to one file. `batch`: its replacements came as a list, so an error counts them.
async fn plan(path: String, change: Change, batch: bool) -> Result<Plan, String> {
    let owner = OWNER.with(String::clone);
    refuse_ignore_rules(Path::new(&path))?;
    refuse_dependency_write(Path::new(&path))?;
    let changes = match change {
        Change::Edits(changes) => changes,
        Change::New(new) => {
            if new.len() > MAX_EDIT_BYTES { return Err("File exceeds the 2 MB write limit.".into()); }
            let file = resolve_new(&path)?;
            refuse_dependency_write(&file)?;
            if file.is_dir() { return Err("That path is a folder.".into()); }
            if !file.exists() { return Ok(Plan { path, file, old: None, new, replaced: 0, key: None, seen: true, there: None }); }
            // The same call again finds its own file.
            let (guard, text, _) = open_text(&file, MAX_EDIT_BYTES as u64, SHARE_EDIT).await?;
            if text != new { return Err(keep_write("This file exists already. Read it in full before replacing it.".into(), &json!({"path":path,"context_folder":OTHER.try_with(|o| o.alias.clone()).ok()}), &new)); }
            return Ok(Plan { path, file, old: Some((guard, text)), new, replaced: 0, key: None, seen: true,
                there: Some("This file has exactly this text already.") });
        }
    };
    let file = resolve(&path)?;
    refuse_ignore_rules(&file)?;
    refuse_dependency_write(&file)?;
    // A repeated identical call (a retry) must not apply twice: "foo" -> "foobar" would
    // still match and give "foobarbar". The entire ordered batch is the retry key.
    let key: [u8; 32] = Sha256::digest(serde_json::to_vec(&changes).map_err(|e| e.to_string())?).into();
    let previous = LAST_EDIT.lock().unwrap().iter()
        .find(|edit| edit.owner == owner && edit.file == file && edit.replacements == key)
        .map(|edit| edit.output);
    let (guard, text, modified) = open_text(&file, MAX_EDIT_BYTES as u64, SHARE_EDIT).await?;
    let seen = seen_version(&file, FileVersion::of(modified, &text));
    if previous.is_some_and(|hash| hash == <[u8; 32]>::from(Sha256::digest(text.as_bytes()))) {
        return Ok(Plan { path, file, new: text.clone(), old: Some((guard, text)), replaced: 0, key: None, seen,
            there: Some("This exact edit was already applied.") });
    }
    let mut out = std::borrow::Cow::Borrowed(text.as_str());
    let mut replaced = 0;
    let mut misses = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        match edit::replace(&out, change) {
            Ok((next, count)) => { out = std::borrow::Cow::Owned(next); replaced += count; }
            Err(e) => misses.push(if batch { format!("Edit {}: {e}", i + 1) } else { e }),
        }
    }
    if !misses.is_empty() { return Err(misses.join("\n")); }
    let new = out.into_owned();
    Ok(Plan { path, file, old: Some((guard, text)), new, replaced, key: Some(key), seen, there: None })
}

impl Plan {
    fn text(&self) -> Option<&str> { self.old.as_ref().map(|(_, text)| text.as_str()) }

    fn writes(&self) -> bool { self.text() != Some(&self.new) }

    fn write(&self) -> Result<(), String> {
        match &self.old {
            Some((guard, _)) => commit_edit(&self.file, guard, &self.new),
            None => commit_new(&self.file, self.new.as_bytes()),
        }
    }

    /// Back to what it was, unless somebody else changed the file since.
    fn take_back(&self) -> Result<(), String> {
        use std::io::Read;
        let mut options = std::fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ};
            if self.old.is_none() { options.access_mode(FILE_GENERIC_READ.0 | DELETE.0).share_mode(1); }
            else { options.share_mode(SHARE_EDIT); }
        }
        let mut now = match open_verified(&self.file, &options) {
            Ok(open) => open,
            Err(e) if self.old.is_none() && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        let mut text = Vec::new();
        now.by_ref().take(MAX_EDIT_BYTES as u64 * 2).read_to_end(&mut text).map_err(|e| e.to_string())?;
        if self.text().is_some_and(|old| old.as_bytes() == text) { return Ok(()); }
        if text != self.new.as_bytes() { return Err("The file changed since.".into()); }
        match self.text() {
            Some(old) => commit_edit(&self.file, &now, old),
            None => checkpoints::delete_verified(&self.file, now),
        }
    }

    /// Note what Gemini knows of the file now. Returns what it is told, with the diff for the user's trace.
    fn done(self) -> Value {
        let version = FileVersion::of(mtime(&self.file), &self.new);
        if self.seen { mark_seen(&self.file, version); }
        if let Some(note) = self.there { return json!({ "path": self.path, "replaced": 0, "note": note }); }
        touch(&self.file, version);
        let diff = diff(&self.path, self.text().unwrap_or(""), &self.new);
        if let Some(key) = self.key {
            let owner = OWNER.with(String::clone);
            let mut edits = LAST_EDIT.lock().unwrap();
            edits.retain(|edit| edit.owner != owner || edit.file != self.file);
            if edits.len() == MAX_RECENT_EDITS { edits.pop_front(); }
            edits.push_back(Edit { owner, file: self.file, replacements: key, output: Sha256::digest(self.new.as_bytes()).into() });
        }
        if self.old.is_none() { json!({ "path": self.path, "bytes": self.new.len(), "created": true, "diff": diff }) }
        else { json!({ "path": self.path, "replaced": self.replaced, "diff": diff }) }
    }
}

/// The folders of `file` that are not there yet, the deepest first.
pub(super) fn missing_folders(file: &Path) -> Vec<PathBuf> {
    file.ancestors().skip(1).take_while(|dir| !dir.exists()).map(Path::to_owned).collect()
}

/// Run `edit_file`. Gemini gets one result per file when it asked for several.
pub(super) async fn run(args: &Value) -> Result<Value, String> {
    let several = args.get("files").is_some();
    let batch = several || args.get("edits").is_some();
    let mut plans: Vec<Plan> = Vec::new();
    let mut total = 0;
    let mut misses = Vec::new();
    for (path, change) in asked(args)? {
        let next = match plan(path.clone(), change, batch).await {
            Ok(plan) => plan,
            Err(e) => { misses.push(if several { format!("{path}: {e}") } else { e }); continue; }
        };
        if plans.iter().any(|p| p.file == next.file) {
            misses.push(format!("{path}: This file is listed twice. Put all of its replacements in one entry."));
            continue;
        }
        total += next.new.len() + next.text().map_or(0, str::len);
        if total > MAX_TOTAL { return Err("These files are too large to change in one call. Send fewer of them. No file was changed.".into()); }
        plans.push(next);
    }
    if !misses.is_empty() { return Err(format!("{} No file was changed.", misses.join("\n"))); }
    write(&mut plans).map_err(|(path, e)| if several { format!("{path}: {e}") } else { e })?;
    let owner = OWNER.with(String::clone);
    for p in plans.iter().filter(|p| p.writes()) {
        // Only now does a new file have the name that the others have (links, letter case).
        let file = if p.old.is_none() { p.file.canonicalize().unwrap_or_else(|_| p.file.clone()) } else { p.file.clone() };
        crate::type_errors::wrote(&owner, &file, p.text(), &p.new);
    }
    let mut results: Vec<Value> = plans.into_iter().map(Plan::done).collect();
    Ok(if several { json!({ "files": results }) } else { results.remove(0) })
}

/// Write every file or none. The error names the file that failed, and says what stands now.
fn write(plans: &mut [Plan]) -> Result<(), (String, String)> {
    let root = project_root().map_err(|e| (String::new(), e))?;
    let mut made: Vec<PathBuf> = Vec::new();
    let several = plans.len() > 1;
    let result = (|| {
        for p in plans.iter_mut().filter(|p| p.old.is_none()) {
            let failed = |e| (p.path.clone(), e);
            if let Some(dir) = p.file.parent() {
                made.extend(missing_folders(&p.file).into_iter().rev());
                make_parents(&root, dir).map_err(failed)?;
            }
            p.file = resolve_new(&p.path).map_err(failed)?;
        }
        let writes: Vec<&Plan> = plans.iter().filter(|p| p.writes()).collect();
        let Some(first) = writes.first() else { return Ok(()) };
        // All records for Undo come before the first change.
        for p in &writes { checkpoints::before_write(&p.file, p.text(), &p.new).map_err(|e| (p.path.clone(), e))?; }
        invalidate_checks().map_err(|e| (first.path.clone(), e))?;
        for (i, p) in writes.iter().enumerate() {
            #[cfg(test)]
            tests::before(&p.file);
            let Err(e) = p.write() else { continue };
            if !several { return Err((p.path.clone(), e)); }
            let stay: Vec<&str> = writes[..=i].iter().rev().filter(|p| p.take_back().is_err()).map(|p| p.path.as_str()).collect();
            let now = if stay.is_empty() { "No file was changed.".into() } else { format!("The other files were not changed, but look at {} again: it may have changed.", stay.join(", ")) };
            return Err((p.path.clone(), format!("{e} {now}")));
        }
        Ok(())
    })();
    // Only empty ones go.
    if result.is_err() { for dir in made.iter().rev() { let _ = std::fs::remove_dir(dir); } }
    result
}

#[cfg(test)]
mod tests;
