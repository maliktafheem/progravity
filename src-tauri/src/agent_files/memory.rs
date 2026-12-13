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

pub(super) fn prefix(text: &str) -> &str {
    &text[..text.split_inclusive('\n').take(LINES).map(str::len).sum()]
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
    Ok(Editable {
        path: home.target(&file)?,
        text: home
            .read(&file, LIMIT, false)?
            .map_or_else(String::new, |t| t.text),
    })
}

#[tauri::command]
pub fn memory_set(
    webview: Webview,
    scope: Scope,
    project: Option<String>,
    text: String,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    check_project(scope, project.as_deref())?;
    let _guard = WRITES.lock().unwrap();
    let path = Source::global()?.target(&file(scope, project.as_deref())?)?;
    if text.is_empty() {
        delete(&path)
    } else {
        atomic(&path, &text, LIMIT)
    }
}

fn check_project(scope: Scope, id: Option<&str>) -> Result<(), String> {
    if scope == Scope::Project && id.and_then(store::project).is_none() {
        return Err("That project no longer exists.".into());
    }
    Ok(())
}

/// The user's local date: a note is dated by the calendar the user sees.
#[cfg(windows)]
fn local_date() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let time = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay)
}

#[cfg(not(windows))]
fn local_date() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm); }
    format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
}

fn append(home: &Source, path: &Path, text: &str, date: &str) -> Result<usize, String> {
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
    Ok(old.len())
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
    let bytes = append(
        &Source::global()?,
        &file(scope, Some(&chat.project))?,
        text,
        &local_date(),
    )?;
    Ok(json!({ "saved": true, "scope": scope, "bytes": bytes, "summary": "Memory saved" }))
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
        assert_eq!(prefix(&full).lines().count(), 200);
        assert!(append(&home, &rel, "overflow", "2026-12-05")
            .unwrap_err()
            .contains("full"));
        assert_eq!(home.read(&rel, LIMIT, false).unwrap().unwrap().text, full);
    }
}
