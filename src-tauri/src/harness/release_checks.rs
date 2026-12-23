//! Release checks that need no Gemini or WebView2, as tests. The scheduled
//! start that races project removal is in `schedules.rs`, beside the scheduler it drives.
use super::*;
use std::process::Command;
use tauri::async_runtime::block_on;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=Release Check", "-c", "user.email=check@example.invalid"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

/// A project folder that is a Git repository with one commit, registered in the test store, and
/// a patch that changes its file.
fn project(dir: &Path) -> (store::Project, Vec<u8>) {
    let repo = dir.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "start"]);
    fs::write(repo.join("a.txt"), "two\n").unwrap();
    let patch = git(&repo, &["diff", "--binary"]).into_bytes();
    git(&repo, &["checkout", "-q", "--", "a.txt"]);
    let repo = repo.canonicalize().unwrap();
    (store::add_project(crate::browse::display_path(&repo)), patch)
}

/// A finished run with its review folder, as `jobs::finish` leaves it, saved to disk.
fn finished_run(app: &AppHandle, project: &str, id: &str, patch: &[u8]) -> Run {
    let mut run = test_run();
    run.id = id.into();
    run.project = project.into();
    run.stage = Stage::Done;
    run.local_cleaned = true;
    delivered_base(&mut run);
    run.record.selection = Some(Selection {
        choice: Label::Base,
        why: "Only output.".into(),
        harness: Label::Base,
        chat: None,
    });
    let result = run_dir(project, id).unwrap().join("result");
    for folder in ["base_harness", "harness"] {
        fs::create_dir_all(result.join(folder)).unwrap();
    }
    fs::write(result.join("attempt.diff"), patch).unwrap();
    fs::write(result.join("reply.md"), "Changed a.txt.").unwrap();
    save(app, &run).unwrap();
    run
}

fn view(run: &str) -> Result<serde_json::Value, String> {
    owner::review(run).map(|v| serde_json::to_value(v).unwrap())
}

/// "During Harness² deletion, apply or discard a result and check that the decision survives a
/// restart." The cleanup saves its progress over a copy read before its Gemini request.
#[test]
fn a_decision_made_while_cleanup_deletes_conversations_survives_a_restart() {
    // A plain test that blocks on each step: the store lock is never held across an await.
    // Git tests first, then the store, in the order the other Git tests take them.
    let _git = block_on(crate::git::TEST_MUTATION.lock());
    let _store = store::TEST_STORE.lock().unwrap_or_else(|e| e.into_inner());
    let _root = test_root();
    let app = crate::gemini::sim::app();
    let fixture = crate::test_dir::test_dir();
    store::load(fixture.path().join("chats.json")).unwrap();
    let (project, patch) = project(fixture.path());
    let path = "/app/0123456789abcdef";
    for (id, decision) in [("RunApplied01", "applied"), ("RunDiscard01", "discarded")] {
        let mut run = finished_run(&app, &project.id, id, &patch);
        run.conversations = vec![path.into()];
        save(&app, &run).unwrap();
        // The cleanup's copy, taken before it asks Gemini to delete the conversation.
        let mut progress = get(id).unwrap();
        if decision == "applied" {
            assert_eq!(block_on(owner::apply(&app, id)).unwrap(), ["a.txt"]);
        } else {
            block_on(owner::discard(&app, id)).unwrap();
        }
        progress.deleted.push(path.into());
        {
            let _guard = block_on(CONTROL.lock());
            save_cleanup(&app, &progress).unwrap();
        }
        // Restart: the scheduler's first pass, then the run as the review reads it from disk.
        block_on(tick(&app)).unwrap();
        let saved = read_runs(Some(&project.id)).unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(saved.record.attempt.as_deref(), Some(decision), "{id}");
        assert_eq!(saved.deleted, [path], "{id}: the cleanup's progress is kept too");
        assert_eq!(view(id).unwrap()["run"]["record"]["attempt"], decision);
        let again = match decision {
            "applied" => block_on(owner::apply(&app, id)).err(),
            _ => block_on(owner::discard(&app, id)).err(),
        };
        assert!(again.unwrap().contains("already decided"), "{id}: never decided twice");
    }
    let root = crate::files::project_root(&project.id).unwrap();
    // Git with core.autocrlf (the Windows default) writes the line as CRLF.
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap().replace("\r\n", "\n"), "two\n", "applied once");
    store::remove_project(&project.id, || {}).unwrap();
}

/// "Try removing a project with a dirty managed worktree and reopen its saved result." Removal
/// reserves the results first; a worktree that is not clean then stops it (`project_remove`
/// returns before `store::remove_project`, and Git's own refusal of a dirty worktree is tested
/// in `git.rs`). The result must still open and accept a decision.
#[test]
fn a_project_removal_stopped_by_a_dirty_worktree_leaves_the_result_reviewable() {
    // Git tests first, then the store, in the order the other Git tests take them.
    let _git = block_on(crate::git::TEST_MUTATION.lock());
    let _store = store::TEST_STORE.lock().unwrap_or_else(|e| e.into_inner());
    let _root = test_root();
    let app = crate::gemini::sim::app();
    let fixture = crate::test_dir::test_dir();
    store::load(fixture.path().join("chats.json")).unwrap();
    let (project, patch) = project(fixture.path());
    let mut run = finished_run(&app, &project.id, "RunRemoval01", &patch);
    run.local_cleaned = false;
    save(&app, &run).unwrap();
    let dir = run_dir(&project.id, &run.id).unwrap();
    jobs::save_output(&dir, Label::Base, &patch, "Changed a.txt.");

    let (guard, results, _) = block_on(reserve_project_removal(&project.id, true)).unwrap();
    let folder = dir.parent().unwrap().parent().unwrap().to_path_buf();
    assert_eq!(results, [dir.join("result"), folder.clone()]);
    assert!(!dir.join("evidence").exists(), "the run's working files go first");
    // The dirty worktree refuses the removal: both reservations are dropped unused.
    drop(results);
    drop(guard);
    assert!(store::project(&project.id).is_some());
    let opened = view(&run.id).unwrap();
    assert!(opened["attempt_diff"].as_str().unwrap().contains("+two"));
    assert_eq!(opened["reply"], "Changed a.txt.");
    block_on(owner::discard(&app, &run.id)).unwrap();

    // Once the worktree is clean, the removal goes through and takes the result with it.
    let (guard, results, _) = block_on(reserve_project_removal(&project.id, true)).unwrap();
    store::remove_project(&project.id, || {
        remove_results(results);
        drop(guard);
    })
    .unwrap();
    assert!(!dir.join("result").exists());
    assert!(!folder.exists(), "the run records and library go with the project");
    let gone = view(&run.id).unwrap_err();
    assert_eq!(gone, "Unknown harness run.", "the run went with the project");
}

/// An unfinished run holds its project and account only in developer mode, where a screen can end
/// it. Without that mode it goes with them, and its conversations are named for deletion.
#[test]
fn an_unfinished_run_holds_its_project_only_in_developer_mode() {
    let _git = block_on(crate::git::TEST_MUTATION.lock());
    let _store = store::TEST_STORE.lock().unwrap_or_else(|e| e.into_inner());
    let _root = test_root();
    let app = crate::gemini::sim::app();
    let fixture = crate::test_dir::test_dir();
    store::load(fixture.path().join("chats.json")).unwrap();
    let (project, patch) = project(fixture.path());
    let mut run = finished_run(&app, &project.id, "RunPaused001", &patch);
    run.stage = Stage::Paused { reason: "Paused by the owner.".into(), resume_at: None };
    run.resume = Some(Stage::Base);
    run.in_flight = true;
    save(&app, &run).unwrap();
    let account = run.account.clone();

    assert!(block_on(reserve_project_removal(&project.id, true)).err().unwrap().contains("Finish the harness run"));
    assert!(block_on(reserve_account_removal(&app, &account, true)).err().unwrap().contains("Stop the harness run"));
    let (guard, results, _) = block_on(reserve_project_removal(&project.id, false)).unwrap();
    assert!(results.contains(&root().unwrap().join(&project.id)), "the run goes with the project");
    drop(guard);
    drop(block_on(reserve_account_removal(&app, &account, false)).unwrap());
    let ended = get(&run.id).unwrap();
    assert!(ended.terminal() && !unfinished(&ended), "the account's run is over");
    // So the project is free in developer mode too.
    drop(block_on(reserve_project_removal(&project.id, true)).unwrap());
    store::remove_project(&project.id, || {}).unwrap();
}

/// "Verify that an unreadable saved reply shows a review error", and "loss of a saved review file
/// never proposes a new deletion". (Adopting AGENTS.md beside an AGENTS.md.tmp draft is
/// `owner::adoption_preserves_the_owners_neighboring_temp_file`.)
#[tokio::test]
async fn an_unreadable_review_file_is_an_error_and_never_a_deletion() {
    let _root = test_root();
    let app = crate::gemini::sim::app();
    let run = finished_run(&app, "Project00001", "RunReview001", b"diff");
    let result = run_dir(&run.project, &run.id).unwrap().join("result");
    assert_eq!(view(&run.id).unwrap()["reply"], "Changed a.txt.");

    // A reply that cannot be read as a file.
    fs::remove_file(result.join("reply.md")).unwrap();
    fs::create_dir(result.join("reply.md")).unwrap();
    let e = view(&run.id).unwrap_err();
    assert!(e.contains("Could not read the chosen attempt's reply"), "{e}");
    fs::remove_dir(result.join("reply.md")).unwrap();
    assert!(view(&run.id).unwrap_err().contains("reply"), "a missing reply is an error too");
    fs::write(result.join("reply.md"), "").unwrap();
    assert_eq!(view(&run.id).unwrap()["reply"], "", "an empty reply is still a reply");
    fs::remove_file(result.join("attempt.diff")).unwrap();
    assert!(view(&run.id).unwrap_err().contains("attempt's changes"));
    fs::write(result.join("attempt.diff"), b"diff").unwrap();

    // An offered harness edit whose saved file is lost.
    let mut edited = get(&run.id).unwrap();
    let selection = edited.record.selection.as_mut().unwrap();
    selection.harness = Label::Inv;
    edited.record.edits.insert(
        Label::Inv,
        edit(EditOutcome::Changed {
            changes: vec![validate::FileChange { path: "AGENTS.md".into(), status: "changed".into() }],
        }),
    );
    save(&app, &edited).unwrap();
    fs::write(result.join("base_harness").join("AGENTS.md"), "before").unwrap();
    fs::write(result.join("harness").join("AGENTS.md"), "after").unwrap();
    let files = &view(&run.id).unwrap()["files"];
    assert_eq!(files[0]["status"], "changed");
    fs::remove_file(result.join("harness").join("AGENTS.md")).unwrap();
    let e = view(&run.id).unwrap_err();
    assert!(e.contains("no longer match"), "never offered as a deletion: {e}");
}
