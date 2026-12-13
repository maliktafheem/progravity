//! What the owner does with a finished run: apply or discard the chosen attempt, adopt harness
//! files one at a time, and read the project's library. Nothing here runs without the owner.
use super::*;
use validate::Files;

const TEXT_LIMIT: usize = 64 * 1024;
/// The size of one part of the chosen attempt's diff in the review (PR #11 review finding 1: the
/// owner reads every part before Apply is offered, instead of a cut preview of a larger change).
const DIFF_LIMIT: usize = 512 * 1024;

#[derive(Serialize)]
pub(crate) struct FileView {
    path: String,
    status: String,
    before: Option<String>,
    after: Option<String>,
    adopted: bool,
}

#[derive(Serialize)]
pub(crate) struct ResultView {
    run: Run,
    /// The first part of the diff; `harness_attempt_part` reads the others.
    attempt_diff: String,
    attempt_parts: usize,
    reply: String,
    files: Vec<FileView>,
    /// The editor's notes for the offered harness.
    notes: String,
}

fn text(bytes: Option<&Vec<u8>>, limit: usize) -> Option<String> {
    bytes.map(|bytes| {
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(limit)]).into_owned();
        if bytes.len() > limit {
            format!("{text}\n[... {} more bytes]", bytes.len() - limit)
        } else {
            text
        }
    })
}

fn finished(run: &str) -> Result<(Run, PathBuf), String> {
    let run = get(run)?;
    if run.stage != Stage::Done {
        return Err("The harness run has not finished.".into());
    }
    let result = run_dir(&run.project, &run.id)?.join("result");
    crate::tools::entry_metadata(&result)
        .map_err(|_| "The run's result is no longer available.")?;
    Ok((run, result))
}

fn offered(
    result: &Path,
    record: &Record,
) -> Result<(Files, Files, Vec<validate::FileChange>), String> {
    let read = |name: &str| {
        let path = result.join(name);
        // Both review folders are written even when the harness is empty.
        if !crate::tools::entry_metadata(&path)?.is_dir() {
            return Err("The run's saved harness is incomplete.".to_owned());
        }
        Ok(validate::collect(&path)?.0)
    };
    let base = read("base_harness")?;
    let chosen = read("harness")?;
    let changes = validate::changes(&base, &chosen);
    let label = record
        .selection
        .as_ref()
        .ok_or("The run has no selection.")?
        .harness;
    let matches = match label {
        Label::Base => changes.is_empty(),
        _ => matches!(record.edits.get(&label).map(|e| &e.outcome),
            Some(EditOutcome::Changed { changes: saved }) if saved == &changes),
    };
    if !matches {
        return Err(
            "The saved files no longer match the harness changes offered by this run.".into(),
        );
    }
    Ok((base, chosen, changes))
}

#[tauri::command]
pub(crate) async fn harness_run_result(
    webview: Webview,
    run: String,
) -> Result<ResultView, String> {
    crate::attach::main_only(&webview)?;
    crate::api::developer_only()?;
    review(&run)
}

/// What the review shows for a finished run. A saved file that cannot be read is an error, never
/// an empty reply or a deletion.
pub(super) fn review(run: &str) -> Result<ResultView, String> {
    let (run, result) = finished(run)?;
    let diff = fs::read(result.join("attempt.diff"))
        .map_err(|e| format!("Could not read the chosen attempt's changes: {e}"))?;
    let reply = fs::read(result.join("reply.md"))
        .map_err(|e| format!("Could not read the chosen attempt's reply: {e}"))?;
    let (base, chosen, changes) = offered(&result, &run.record)?;
    let files = changes
        .into_iter()
        // Shown whole: `validate::collect` refuses a harness file over FILE_LIMIT, so what the
        // owner adopts is exactly what the review showed.
        .map(|change| FileView {
            before: text(base.get(&change.path), validate::FILE_LIMIT),
            after: text(chosen.get(&change.path), validate::FILE_LIMIT),
            adopted: run.record.adopted.contains(&change.path),
            path: change.path,
            status: change.status,
        })
        .collect();
    let notes = run
        .record
        .selection
        .as_ref()
        .filter(|s| s.harness != Label::Base)
        .and_then(|s| run.record.edits.get(&s.harness))
        .map(|e| e.notes.clone())
        .unwrap_or_default();
    let ends = part_ends(&diff);
    Ok(ResultView {
        attempt_parts: ends.len(),
        attempt_diff: String::from_utf8_lossy(&diff[..ends.first().copied().unwrap_or(0)]).into_owned(),
        reply: text(Some(&reply), TEXT_LIMIT).unwrap_or_default(),
        files,
        notes,
        run,
    })
}

/// Where each part of the attempt's diff ends: at the last line end within DIFF_LIMIT bytes, so the
/// parts joined are the exact diff and none starts mid-line (only a line longer than the limit is cut).
fn part_ends(diff: &[u8]) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut start = 0;
    while start < diff.len() {
        let hard = (start + DIFF_LIMIT).min(diff.len());
        let end = if hard == diff.len() {
            hard
        } else {
            diff[start..hard].iter().rposition(|&b| b == b'\n').map_or(hard, |i| start + i + 1)
        };
        ends.push(end);
        start = end;
    }
    ends
}

#[test]
fn a_large_attempt_diff_is_read_in_parts_that_join_to_the_exact_diff() {
    assert!(part_ends(b"").is_empty());
    assert_eq!(part_ends(b"+one\n"), vec![5]);
    let mut diff = Vec::new();
    for i in 0..60_000 {
        diff.extend_from_slice(format!("+line {i} of a long generated file\n").as_bytes());
    }
    diff.extend(std::iter::repeat_n(b'x', DIFF_LIMIT + 10));
    let ends = part_ends(&diff);
    assert!(ends.len() >= 4);
    assert_eq!(*ends.last().unwrap(), diff.len());
    let mut start = 0;
    for (i, &end) in ends.iter().enumerate() {
        assert!(end > start && end - start <= DIFF_LIMIT);
        // Every part but the over-long last line ends at a line end.
        if i + 2 < ends.len() {
            assert_eq!(diff[end - 1], b'\n');
        }
        start = end;
    }
}

/// One part of the chosen attempt's diff, counted from 0 (the review already holds part 0).
#[tauri::command]
pub(crate) async fn harness_attempt_part(
    webview: Webview,
    run: String,
    part: usize,
) -> Result<String, String> {
    crate::attach::main_only(&webview)?;
    crate::api::developer_only()?;
    let (_, result) = finished(&run)?;
    let diff = fs::read(result.join("attempt.diff"))
        .map_err(|e| format!("Could not read the chosen attempt's changes: {e}"))?;
    let ends = part_ends(&diff);
    let end = *ends.get(part).ok_or("That part of the change does not exist.")?;
    let start = if part == 0 { 0 } else { ends[part - 1] };
    Ok(String::from_utf8_lossy(&diff[start..end]).into_owned())
}

/// Apply the chosen attempt to the project. It must apply cleanly to the files as they are now.
#[tauri::command]
pub(crate) async fn harness_apply_attempt(
    app: AppHandle,
    webview: Webview,
    run: String,
) -> Result<Vec<String>, String> {
    crate::attach::main_only(&webview)?;
    crate::api::developer_only()?;
    apply(&app, &run).await
}

pub(super) async fn apply(app: &AppHandle, run: &str) -> Result<Vec<String>, String> {
    let _guard = CONTROL.lock().await;
    let (mut run, result) = finished(run)?;
    if run.record.attempt.is_some() {
        return Err("You already decided about this attempt.".into());
    }
    let patch = fs::read(result.join("attempt.diff")).map_err(|e| e.to_string())?;
    let root = crate::files::project_root(&run.project)?;
    let changed = run_snapshot::apply_patch(&root, &patch).await?;
    run.record.attempt = Some("applied".into());
    save(app, &run)?;
    Ok(changed)
}

#[tauri::command]
pub(crate) async fn harness_discard_attempt(
    app: AppHandle,
    webview: Webview,
    run: String,
) -> Result<Run, String> {
    crate::attach::main_only(&webview)?;
    crate::api::developer_only()?;
    discard(&app, &run).await
}

pub(super) async fn discard(app: &AppHandle, run: &str) -> Result<Run, String> {
    let _guard = CONTROL.lock().await;
    let (mut run, _) = finished(run)?;
    if run.record.attempt.is_some() {
        return Err("You already decided about this attempt.".into());
    }
    run.record.attempt = Some("discarded".into());
    save(app, &run)?;
    Ok(run)
}

/// What the project holds at a harness path now: `None` when the file is absent.
fn current(root: &Path, path: &str) -> Result<Option<(fs::File, Vec<u8>)>, String> {
    let target = crate::tools::resolve_at(root, Path::new(path), true)?;
    match target.symlink_metadata() {
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.to_string()),
        Ok(_) => {
            let (file, _) = crate::tools::open_plain_file(&target, crate::tools::SHARE_EDIT)?;
            let mut bytes = Vec::new();
            (&file)
                .take(256 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            Ok(Some((file, bytes)))
        }
    }
}

/// Copy one offered harness file into the project, or remove it when the harness removed it.
/// Refused when the project's file changed since the run started, so nothing unseen is lost.
#[tauri::command]
pub(crate) async fn harness_adopt_file(
    app: AppHandle,
    webview: Webview,
    run: String,
    path: String,
) -> Result<Run, String> {
    crate::attach::main_only(&webview)?;
    crate::api::developer_only()?;
    let _guard = CONTROL.lock().await;
    let (mut run, result) = finished(&run)?;
    let (base, chosen, changes) = offered(&result, &run.record)?;
    if !changes.iter().any(|c| c.path == path) {
        return Err("That file is not part of the offered harness change.".into());
    }
    if run.record.adopted.contains(&path) {
        return Err("You already adopted that file.".into());
    }
    let root = crate::files::project_root(&run.project)?;
    adopt(
        &root,
        &path,
        base.get(&path).map(Vec::as_slice),
        chosen.get(&path).map(Vec::as_slice),
    )?;
    run.record.adopted.push(path);
    save(&app, &run)?;
    Ok(run)
}

fn adopt(
    root: &Path,
    path: &str,
    base: Option<&[u8]>,
    chosen: Option<&[u8]>,
) -> Result<(), String> {
    let now = current(root, path)?;
    let contents = now.as_ref().map(|(_, bytes)| bytes.as_slice());
    if contents == chosen {
        return Ok(());
    }
    if contents != base {
        return Err(format!(
            "`{path}` changed in the project since the run started. Compare it by hand."
        ));
    }
    let target = crate::tools::resolve_at(root, Path::new(path), true)?;
    // These are project files. Only an app-owned store can reserve a fixed .tmp sibling.
    match (now, chosen) {
        (Some((original, _)), Some(bytes)) => {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            crate::tools::commit_edit(&target, &original, text)?;
        }
        (None, Some(bytes)) => {
            let parent = target.parent().ok_or("Missing parent folder.")?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let target = crate::tools::resolve_at(root, Path::new(path), true)?;
            crate::tools::commit_new(&target, bytes)?;
        }
        (_, None) => fs::remove_file(&target).map_err(|e| e.to_string())?,
    }
    Ok(())
}

#[test]
fn adoption_preserves_the_owners_neighboring_temp_file() {
    let fixture = crate::test_dir::test_dir();
    let root = fixture.path().canonicalize().unwrap();
    let neighbor = root.join("AGENTS.md.tmp");
    fs::write(&neighbor, b"unsaved draft").unwrap();
    adopt(&root, "AGENTS.md", None, Some(b"first")).unwrap();
    adopt(&root, "AGENTS.md", Some(b"first"), Some(b"second")).unwrap();
    assert!(adopt(&root, "AGENTS.md", Some(b"first"), Some(b"stale")).is_err());
    assert_eq!(fs::read(root.join("AGENTS.md")).unwrap(), b"second");
    assert_eq!(fs::read(neighbor).unwrap(), b"unsaved draft");
}

#[derive(Serialize)]
pub(crate) struct Library {
    experience: String,
    index: String,
}

#[test]
fn a_missing_review_file_cannot_turn_an_edit_into_a_deletion() {
    let fixture = crate::test_dir::test_dir();
    let result = fixture.path();
    let base = result.join("base_harness");
    let chosen = result.join("harness");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&chosen).unwrap();
    fs::write(base.join("AGENTS.md"), "before").unwrap();
    fs::write(chosen.join("AGENTS.md"), "after").unwrap();
    let mut record = Record {
        selection: Some(Selection {
            choice: Label::Inv,
            harness: Label::Inv,
            why: String::new(),
            chat: None,
        }),
        ..Record::default()
    };
    record.edits.insert(
        Label::Inv,
        edit(EditOutcome::Changed {
            changes: vec![validate::FileChange {
                path: "AGENTS.md".into(),
                status: "changed".into(),
            }],
        }),
    );
    assert!(offered(result, &record).is_ok());
    fs::remove_file(chosen.join("AGENTS.md")).unwrap();
    assert!(offered(result, &record).is_err());
    fs::remove_dir(chosen).unwrap();
    assert!(offered(result, &record).is_err());
}

#[tauri::command]
pub(crate) async fn harness_library_get(
    webview: Webview,
    project: String,
) -> Result<Library, String> {
    crate::attach::main_only(&webview)?;
    crate::api::developer_only()?;
    let (experience, index) = jobs::library(&project)?;
    Ok(Library { experience, index })
}
