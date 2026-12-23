use super::*;
use serde_json::{json, Value};

pub(super) const LIMIT: usize = 25 * 1024;
const LINES: usize = 200;

pub(super) fn file(scope: Scope, project: Option<&str>) -> Result<PathBuf, String> {
    match scope {
        Scope::Global => Ok("memory/MEMORY.md".into()),
        Scope::Project => {
            let id = project.ok_or("Choose a project for project memory.")?;
            if id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            {
                return Err("Invalid project ID.".into());
            }
            Ok(Path::new("projects").join(id).join("MEMORY.md"))
        }
    }
}

/// The last notes of a memory file, whole, as many as a new chat gets: new notes are added at the end.
pub(super) fn newest(text: &str) -> &str {
    let mut from = text.len();
    let mut start = from;
    for line in text.split_inclusive('\n').rev().take(LINES) {
        from -= line.len();
        if text.len() - from > LIMIT { break; }
        // The further lines of a note are indented.
        if from == 0 || !line.starts_with("  ") { start = from; }
    }
    &text[start..]
}

#[tauri::command]
pub fn memory_get(
    webview: Webview,
    scope: Scope,
    project: Option<String>,
) -> Result<Editable, String> {
    attach::main_only(&webview)?;
    check_project(scope, project.as_deref())?;
    let home = Source::global()?;
    let file = file(scope, project.as_deref())?;
    Ok(Editable::new(home.target(&file)?, home.read(&file, LIMIT, false)?))
}

#[tauri::command]
pub fn memory_set(
    webview: Webview,
    scope: Scope,
    project: Option<String>,
    text: String,
    version: Option<String>,
) -> Result<String, String> {
    attach::main_only(&webview)?;
    check_project(scope, project.as_deref())?;
    replace(&Source::global()?, &file(scope, project.as_deref())?, &text, version.as_deref())
}

fn replace(home: &Source, path: &Path, text: &str, version: Option<&str>) -> Result<String, String> {
    let _guard = WRITES.lock().unwrap();
    let now = version.map_or(Ok(None), |_| home.read(path, LIMIT, false))?;
    save(&home.target(path)?, text, LIMIT, version, now)
}

fn check_project(scope: Scope, id: Option<&str>) -> Result<(), String> {
    if scope == Scope::Project && id.and_then(store::project).is_none() {
        return Err("That project no longer exists.".into());
    }
    Ok(())
}

/// The user's local date: a note is dated by the calendar the user sees.
#[cfg(windows)]
pub(crate) fn local_date() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let time = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay)
}

#[cfg(not(windows))]
pub(crate) fn local_date() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm); }
    format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
}

/// The global notes, or a project's, for an export (portable.rs).
pub(crate) fn notes(home: &Source, project: Option<&str>) -> Result<Option<String>, String> {
    let scope = if project.is_some() { Scope::Project } else { Scope::Global };
    Ok(home.read(&file(scope, project)?, LIMIT, false)?.map(|t| t.text).filter(|t| !t.trim().is_empty()))
}

/// Notes out of an export go after the ones here. Those that are here already are not added again.
pub(crate) fn add_notes(home: &Source, project: Option<&str>, text: &str) -> Result<(), String> {
    let scope = if project.is_some() { Scope::Project } else { Scope::Global };
    let (path, text) = (file(scope, project)?, text.trim());
    let _guard = WRITES.lock().unwrap();
    let mut all = home.read(&path, LIMIT, false)?.map_or_else(String::new, |t| t.text);
    if all.contains(text) { return Ok(()); }
    if !all.is_empty() && !all.ends_with('\n') { all.push('\n'); }
    all.push_str(text);
    all.push('\n');
    if all.len() > LIMIT { return Err("Memory is full (25 KiB per file).".into()); }
    atomic(&home.target(&path)?, &all, LIMIT)
}

fn append(home: &Source, path: &Path, text: &str, date: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Memory text is empty.".into());
    }
    if text.len() > LIMIT {
        return Err("Memory is full (25 KiB per file).".into());
    }
    let _guard = WRITES.lock().unwrap();
    let mut old = home
        .read(path, LIMIT, false)?
        .map_or_else(String::new, |t| t.text);
    if !old.is_empty() && !old.ends_with('\n') {
        old.push('\n');
    }
    let mut lines = text.lines();
    old.push_str(&format!("- {date} {}\n", lines.next().unwrap()));
    for line in lines {
        old.push_str(&format!("  {line}\n"));
    }
    if old.len() > LIMIT {
        return Err("Memory is full (25 KiB per file).".into());
    }
    atomic(&home.target(path)?, &old, LIMIT)?;
    Ok(old)
}

pub fn remember(owner: &str, args: &Value) -> Result<Value, String> {
    let scope: Scope = serde_json::from_value(args["scope"].clone())
        .map_err(|_| "Memory scope must be project or global.")?;
    let chat = store::chat(owner).ok_or("The chat no longer exists.")?;
    if scope == Scope::Project
        && !store::project(&chat.project).is_some_and(|p| p.instructions_enabled)
    {
        return Err("Project agent files are disabled.".into());
    }
    let text = args["text"].as_str().ok_or("Memory text is missing.")?;
    let saved = append(
        &Source::global()?,
        &file(scope, Some(&chat.project))?,
        text,
        &local_date(),
    )?;
    let mut result = json!({ "saved": true, "scope": scope, "bytes": saved.len(), "summary": "Memory saved" });
    if newest(&saved).len() < saved.len() {
        result["note"] = json!("This memory is longer than a new chat reads, so its oldest notes are left out there. Tell the user, who can shorten it in Settings.");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{super::tests::Fixture, *};

    #[test]
    fn dated_notes_append_within_scope_and_respect_the_read_and_write_caps() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let rel = file(Scope::Project, Some("Proj123")).unwrap();
        assert!(file(Scope::Project, Some("../elsewhere")).is_err());
        append(&home, &rel, "first\nsecond line", "2026-12-04").unwrap();
        append(&home, &rel, "next", "2026-12-05").unwrap();
        assert_eq!(
            home.read(&rel, LIMIT, false).unwrap().unwrap().text,
            "- 2026-12-04 first\n  second line\n- 2026-12-05 next\n"
        );
        let full = "x\n".repeat(LIMIT / 2);
        atomic(&home.target(&rel).unwrap(), &full, LIMIT).unwrap();
        assert_eq!(newest(&full).lines().count(), 200);
        // A new note is read, and the first one shown is whole.
        let notes: String = (0..150).map(|n| format!("- note {n}\n  more\n")).collect();
        assert_eq!(newest(&notes), &notes[notes.find("- note 50\n").unwrap()..]);
        let notes = format!("{notes}- last\n");
        assert_eq!(newest(&notes), &notes[notes.find("- note 51\n").unwrap()..]);
        assert_eq!(newest("- one\n"), "- one\n");
        assert!(append(&home, &rel, "overflow", "2026-12-05")
            .unwrap_err()
            .contains("full"));
        assert_eq!(home.read(&rel, LIMIT, false).unwrap().unwrap().text, full);
    }

    #[test]
    fn an_editor_never_saves_over_a_note_it_has_not_seen() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let rel = file(Scope::Project, Some("Proj123")).unwrap();
        let open = || Editable::new(home.target(&rel).unwrap(), home.read(&rel, LIMIT, false).unwrap());
        let empty = open();
        assert_eq!(empty.version, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "SHA-256 of nothing");
        append(&home, &rel, "from Gemini", "2026-12-04").unwrap();
        let refused = replace(&home, &rel, "typed\n", Some(&empty.version)).unwrap_err();
        assert_eq!(refused, "This file changed after it was opened.");
        assert_eq!(open().text, "- 2026-12-04 from Gemini\n", "nothing was saved");
        assert!(replace(&home, &rel, "", Some(&empty.version)).is_err(), "emptying it is a save too");
        let saved = replace(&home, &rel, "typed\n", Some(&open().version)).unwrap();
        assert_eq!((open().version, open().text.as_str()), (saved.clone(), "typed\n"));
        // The version a save gives is the one for the next save, and a file emptied is a file gone.
        assert_eq!(replace(&home, &rel, "", Some(&saved)).unwrap(), empty.version);
        assert!(!home.target(&rel).unwrap().exists());
        replace(&home, &rel, "without a version\n", None).unwrap();
        // The project's own file follows the same rule.
        let root = fixture.0.join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(LOCAL), "local\n").unwrap();
        assert_eq!(save_local(&root, "new\n", Some(&saved)).unwrap_err(), "This file changed after it was opened.");
        assert_eq!(save_local(&root, "new\n", Some(&config_digest("local\n"))).unwrap(), config_digest("new\n"));
        assert_eq!(std::fs::read_to_string(root.join(LOCAL)).unwrap(), "new\n");
    }
}
