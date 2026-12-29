//! Unit tests for chat/project storage, atomic saves, and migrations.
use super::{load_critical, save_critical};

/// Whether the store keeps the chats in chats.json ([`OldWay`]).
pub(super) static OLD_WAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// While it lives the store works with chats.json, as after a move that failed. Made while TEST_STORE is held.
struct OldWay;
impl OldWay { fn new() -> Self { OLD_WAY.store(true, std::sync::atomic::Ordering::Relaxed); Self } }
impl Drop for OldWay { fn drop(&mut self) { OLD_WAY.store(false, std::sync::atomic::Ordering::Relaxed); } }

#[test]
fn context_folder_aliases_are_safe_bounded_and_case_insensitively_unique() {
    use super::*;
    let occupied = |name: &str| ContextFolder { id: String::new(), name: name.into(), path: String::new(), write: false };
    for name in ["", ".", "..", "東京", "PRN", "nul.txt", "COM1.md", "LPT9"] {
        assert_eq!(context_alias(name, &[]), "folder", "{name}");
    }
    assert_eq!(context_alias("Design notes!", &[]), "Design-notes");
    assert_eq!(context_alias("Design notes", &[occupied("design-NOTES"), occupied("Design-notes-2")]), "Design-notes-3");
    let long = "A".repeat(60);
    let first = context_alias(&long, &[]);
    let second = context_alias(&long, &[occupied(&first)]);
    assert_eq!(first.len(), MAX_CONTEXT_ALIAS);
    assert_eq!(second.len(), MAX_CONTEXT_ALIAS);
    assert!(second.ends_with("-2"));
    assert!(valid_context_folder_name(&second));
}

#[test]
fn context_folder_changes_are_validated_and_persisted_atomically() {
    use super::*;
    use std::fs;

    let _store = TEST_STORE.lock().unwrap();
    let fixture = crate::test_dir::test_dir();
    let database = fixture.path().join("chats.json");
    load(database.clone()).unwrap();
    let project_root = fixture.path().join("workspace/project");
    let descendant = project_root.join("inside");
    let private = fixture.path().join(".progravity/EBWebView");
    for path in [&descendant, &private] { fs::create_dir_all(path).unwrap(); }
    let project = add_project(crate::browse::display_path(&project_root.canonicalize().unwrap()));
    let legacy = serde_json::to_value(&project).unwrap();
    assert!(legacy.get("context_folders").is_none());
    assert!(serde_json::from_value::<Project>(legacy).unwrap().context_folders.is_empty());

    let canonical = project_root.canonicalize().unwrap();
    let drive = canonical.ancestors().last().unwrap();
    for (path, reason) in [
        (drive, "filesystem root"),
        (project_root.as_path(), "outside the project"),
        (descendant.as_path(), "outside the project"),
        (project_root.parent().unwrap(), "outside the project"),
        (private.as_path(), "Progravity data folder"),
    ] {
        assert!(add_context_folder(&project.id, path).err().unwrap().contains(reason));
    }
    assert!(project_context_folders(&project.id).is_empty());

    let first_path = fixture.path().join("a/Reference notes");
    fs::create_dir_all(&first_path).unwrap();
    let first = add_context_folder(&project.id, &first_path).unwrap().context_folders.remove(0);
    assert_eq!(first.name, "Reference-notes");
    assert_eq!(first.path, crate::browse::display_path(&first_path.canonicalize().unwrap()));
    assert!(add_context_folder(&project.id, &first_path).err().unwrap().contains("already attached"));
    assert_eq!(resolve_context_folder(&project.id, &first.name), Some(first.clone()));
    assert!(resolve_context_folder(&project.id, "reference-notes").is_none());
    for index in 1..MAX_CONTEXT_FOLDERS {
        let path = fixture.path().join(index.to_string()).join("reference notes");
        fs::create_dir_all(&path).unwrap();
        let updated = add_context_folder(&project.id, &path).unwrap();
        assert_eq!(updated.context_folders[index].name, format!("reference-notes-{}", index + 1));
    }
    let extra = fixture.path().join("extra");
    fs::create_dir(&extra).unwrap();
    assert!(add_context_folder(&project.id, &extra).err().unwrap().contains("up to 5"));

    load(database.clone()).unwrap();
    assert_eq!(project_context_folders(&project.id).len(), MAX_CONTEXT_FOLDERS);
    refuse_saves_for_test(&database, true);
    assert!(remove_context_folder(&project.id, &first.id).is_err());
    assert_eq!(resolve_context_folder(&project.id, &first.name), Some(first.clone()));
    refuse_saves_for_test(&database, false);
    let updated = remove_context_folder(&project.id, &first.id).unwrap();
    assert_eq!(updated.context_folders.len(), MAX_CONTEXT_FOLDERS - 1);
    assert!(resolve_context_folder(&project.id, &first.name).is_none());
    assert!(first_path.is_dir());
    remove_project(&project.id, || {}).unwrap();
    assert!(project_context_folders(&project.id).is_empty());
}

/// Every row says what its chat says.
fn rows_agree() {
    use super::*;
    let ids = inspect_chats(|chats, _| chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>());
    for id in ids {
        let own = read_chat(&id, |c| serde_json::to_value(Row::of(c)).unwrap()).unwrap();
        assert_eq!(listed(&id, |row| serde_json::to_value(Row { stamp: None, ..row.clone() }).unwrap()).unwrap(), own);
    }
}

#[test]
fn lists_never_differ_from_the_chats_also_after_a_failed_save() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    load(path.clone()).unwrap();
    let (a, b) = (add_project("/a".into()).id, add_project("/b".into()).id);
    let turn = || [Message { role: "user".into(), text: "ask".into(), ..Default::default() }, Message { role: "gemini".into(), id: new_id(), ..Default::default() }];
    let id = start_turn(None, &[], None, &a, "One", turn(), None).unwrap();
    let child = start_turn(None, &[], Some(&id), &a, "Child", turn(), None).unwrap();
    let reply = chat(&id).unwrap().messages[1].id.clone();
    rows_agree();
    let conversation = "c_00000000000000aa";
    add_tool(&id, &reply, serde_json::json!({ "name": "deep_research", "research": { "id": "r", "state": "running", "conversation": conversation } }), 5).unwrap();
    update_chat(&id, |c| { c.url = Some("/app/1".into()); c.previous_urls = vec!["/app/0".into()]; c.input.queue_for_test("later"); Ok(()) }).unwrap();
    rows_agree();
    assert_eq!(conversations(|c| c.id == id), ["/app/1", "/app/0", "/app/00000000000000aa"]);
    assert_eq!(research_steps(&["running"]).len(), 1);
    pause_queue("wait").unwrap();
    hold_queue(&id);
    rows_agree();
    assert!(inspect_chats(|chats, _| chats[0].input.paused().is_some()));

    refuse_saves_for_test(&path, true);
    let before = inspect_chats(|chats, _| serde_json::to_value(chats).unwrap());
    assert!(organize_chat(&id, |c| { c.pinned = true; c.project.clone_from(&b); Ok(()) }).is_err());
    assert!(resume_queue(None).is_err());
    assert!(start_turn(None, &[], None, &a, "Never", turn(), None).is_err());
    assert!(start_turn(Some(&id), &[], None, &a, "", turn(), None).is_err());
    assert!(bin_chat(&id).is_err());
    assert_eq!(inspect_chats(|chats, _| serde_json::to_value(chats).unwrap()), before, "a failed save changes nothing");
    rows_agree();
    assert!(update_chat(&id, |c| { c.title = "Kept".into(); Ok(()) }).is_err());
    assert_eq!(chat_title(&id).unwrap(), "Kept", "this one stays in memory for the next save");
    rows_agree();
    refuse_saves_for_test(&path, false);
    resume_queue(None).unwrap();
    rows_agree();
    organize_chat(&id, |c| { c.project.clone_from(&b); Ok(()) }).unwrap();
    assert_eq!(chat_project(&child).unwrap(), b, "subagents' chats move along");
    rows_agree();
    bin_chat(&id).unwrap();
    assert!(!has_chats() && conversations(|_| true).is_empty());
}

#[test]
fn unread_changes_only_with_saved_reply_completion_or_seen() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap();
    let dir = crate::agent_files::tests::Fixture::new();
    let path = dir.0.join("chats.json");
    load(path.clone()).unwrap();
    let project = add_project(dir.0.display().to_string());
    let id = start_turn(None, &[], None, &project.id, "Prompt", Default::default(), None).unwrap();
    assert_eq!(chat_list()[0]["unread"], false, "older chats and unfinished replies are read");
    assert!(!update_chat_atomic(&id, |c| Ok(c.finish_reply(10, true))).unwrap());
    assert!(update_chat_atomic(&id, |c| Ok(c.finish_reply(10, false))).unwrap());
    load(path.clone()).unwrap();
    assert!(chat(&id).unwrap().unread(), "same-tick completion is persisted as unread");

    refuse_saves_for_test(&path, true);
    assert!(mark_seen(&id).is_err());
    assert!(chat(&id).unwrap().unread(), "failed save kept unread");
    refuse_saves_for_test(&path, false);
    assert_eq!(mark_seen(&id).unwrap().unwrap()["unread"], false);
    load(path).unwrap();
    assert!(!chat(&id).unwrap().unread(), "seen is persisted");
}

#[test]
fn chat_organization_migrates_and_commits_atomically() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap();
    let dir = crate::agent_files::tests::Fixture::new();
    let path = dir.0.join("chats.json");
    load(path.clone()).unwrap();
    let from = add_project(dir.0.display().to_string());
    let to = add_project(dir.0.join("other").display().to_string());
    let messages = || [Message::default(), Message::default()];
    let id = start_turn(None, &[], None, &from.id, "First prompt", messages(), None).unwrap();
    let second = start_turn(None, &[], None, &from.id, "Other title", messages(), None).unwrap();
    let mut legacy = saved_for_test(&path);
    for chat in legacy["chats"].as_array_mut().unwrap() {
        chat.as_object_mut().unwrap().remove("pinned");
        chat.as_object_mut().unwrap().remove("archived");
    }
    save_for_test(&path, &legacy);
    load(path.clone()).unwrap();
    let migrated = chat(&id).unwrap();
    assert!(!migrated.pinned && !migrated.archived);
    assert!(organize_chat(&id, |c| c.rename("   ")).is_err());
    organize_chat(&id, |c| {
        c.rename("  My Project Notes  ")?;
        c.save_gemini_title("Suggested title");
        c.updated = 0;
        c.pinned = true;
        c.agent_context.push("project:rule.md".into());
        Ok(())
    }).unwrap();
    assert_eq!(chat_list()[0]["id"], id);
    organize_chat(&id, |c| { c.archived = true; Ok(()) }).unwrap();
    assert_eq!(chat_list()[0]["id"], second);
    assert_eq!(chat_summaries(Some("  NOTES my  "))[0]["id"], id);
    refuse_saves_for_test(&path, true);
    assert!(crate::chat::move_chat(&id, &to.id).is_err());
    assert_eq!(chat(&id).unwrap().project, from.id);
    refuse_saves_for_test(&path, false);
    assert!(crate::chat::move_chat(&id, "missing").is_err());
    crate::chat::move_chat(&id, &to.id).unwrap();
    load(path).unwrap();
    let restored = chat(&id).unwrap();
    assert_eq!(restored.project, to.id);
    assert!(restored.project_context_pending && restored.agent_context.is_empty());
    assert_eq!(restored.title, "My Project Notes");
    assert!(restored.pinned && restored.archived);
    assert_eq!(restored.messages.len(), 2);
    organize_chat(&id, |c| { c.pinned = false; c.archived = false; Ok(()) }).unwrap();
    assert_eq!(chat_list()[1]["id"], id);
    start_turn(Some(&id), &[], None, &to.id, "", messages(), None).unwrap();
    assert!(start_turn(Some(&id), &[], None, &from.id, "", messages(), None).is_err());
}

#[test]
fn start_up_lists_cut_off_replies_once_and_keep_paused_sticks() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap();
    let dir = crate::agent_files::tests::Fixture::new();
    let path = dir.0.join("chats.json");
    load(path.clone()).unwrap();
    let project = add_project(dir.0.display().to_string()).id;
    let receipt = |delivery: &str| serde_json::json!({ "mode": "ask", "input_sha256": "h", "attempts": [], "delivery": delivery });
    let reply = |extra: Value| {
        let mut m = serde_json::json!({ "id": "r", "role": "gemini", "tools": [{ "name": "read_file" }] });
        m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        m
    };
    let chat = |id: &str, last: Value, extra: Value| {
        let mut c = serde_json::json!({ "id": id, "project": project, "title": id, "updated": 1,
            "messages": [{ "role": "user", "text": "Do it." }, last] });
        c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        c
    };
    let none = serde_json::json!({});
    let mut chats = saved_for_test(&path);
    chats["chats"] = serde_json::json!([
        // Sent, steps saved, no end and no error: the app closed while Gemini worked.
        chat("cut", reply(serde_json::json!({ "receipt": receipt("delivered") })), none.clone()),
        // Saved before receipts and before end times: no answer means it was cut off.
        chat("legacy", reply(none.clone()), none.clone()),
        chat("legacy_answered", reply(serde_json::json!({ "blocks": [{ "t": "p", "c": [{ "s": "Done." }] }] })), none.clone()),
        chat("finished", reply(serde_json::json!({ "receipt": receipt("delivered"), "done": 5 })), none.clone()),
        chat("failed", reply(serde_json::json!({ "receipt": receipt("delivered"), "error": "Gemini stopped." })), none.clone()),
        // Never sent, or unsure whether it was (that one gets its own delivery card): not listed.
        chat("not_sent", reply(serde_json::json!({ "receipt": receipt("not_sent") })), none.clone()),
        chat("pending", reply(serde_json::json!({ "receipt": receipt("pending") })), none.clone()),
        chat("archived", reply(serde_json::json!({ "receipt": receipt("delivered") })), serde_json::json!({ "archived": true })),
        chat("child", reply(serde_json::json!({ "receipt": receipt("delivered") })), serde_json::json!({ "parent": "cut" })),
        chat("asked", serde_json::json!({ "role": "user", "text": "Hello" }), none.clone()),
    ]);
    save_for_test(&path, &chats);
    load(path.clone()).unwrap();
    let listed = || {
        let mut v: Vec<String> = chat_list().iter().filter(|c| c["interrupted"] == true)
            .map(|c| c["id"].as_str().unwrap().to_owned()).collect();
        v.sort();
        v
    };
    assert_eq!(listed(), ["cut", "legacy"]);

    // Keep paused: gone from the list now and after a restart; twice is harmless.
    organize_chat("cut", |c| c.keep_paused()).unwrap();
    organize_chat("cut", |c| c.keep_paused()).unwrap();
    assert_eq!(listed(), ["legacy"]);
    load(path.clone()).unwrap();
    assert_eq!(listed(), ["legacy"]);
    assert!(chat_list().iter().all(|c| c.get("interrupted").is_none() || c["id"] == "legacy"));

    // A new turn in the chat takes it off the list, while that turn runs and after.
    let messages = [Message::default(), Message { id: "r2".into(), role: "gemini".into(), ..Default::default() }];
    start_turn(Some("legacy"), &[], None, &project, "Continue where you stopped.", messages, None).unwrap();
    assert!(listed().is_empty());
    update_chat("legacy", |c| { c.reply("r2")?.done = Some(9); Ok(()) }).unwrap();
    load(path.clone()).unwrap();
    assert!(listed().is_empty());

    // A later cut-off reply in a chat kept paused before is listed again.
    update_chat("cut", |c| {
        c.messages.push(serde_json::from_value(serde_json::json!({ "role": "user", "text": "Next." })).unwrap());
        c.messages.push(serde_json::from_value(reply(serde_json::json!({ "id": "r3", "receipt": receipt("delivered") }))).unwrap());
        Ok(())
    }).unwrap();
    load(path).unwrap();
    assert_eq!(listed(), ["cut"]);
    assert!(organize_chat("missing", |c| c.keep_paused()).is_err());
}

#[test]
fn gemini_title_is_saved_once_and_respects_user_renames() {
    let mut chat: super::Chat = serde_json::from_value(serde_json::json!({
        "id": "chat", "project": "project", "title": "First prompt", "updated": 0,
        "messages": [{"role": "user"}, {"role": "gemini", "id": "reply"}]
    })).unwrap();
    let mut renamed = chat.clone();
    renamed.title_source = super::TitleSource::User;
    renamed.title = "My title".into();
    renamed.save_gemini_title("Gemini suggestion");
    assert_eq!(renamed.title, "My title");
    chat.save_gemini_title("  ");
    assert!(chat.wants_gemini_title());
    chat.messages.extend([super::Message::default(), super::Message::default()]);
    chat.save_gemini_title("Later reply");
    assert_eq!(chat.title, "First prompt");
    chat.messages.truncate(2);
    chat.save_gemini_title("  Gemini title  ");
    let mut chat: super::Chat = serde_json::from_value(serde_json::to_value(chat).unwrap()).unwrap();
    chat.save_gemini_title("Another suggestion");
    assert_eq!(chat.title, "Gemini title");
}

#[test]
fn a_card_key_gemini_puts_in_the_title_is_left_out() {
    let chat = |title: &str| {
        let mut c: super::Chat = serde_json::from_value(serde_json::json!({
            "id": "chat", "project": "project", "title": "First prompt", "updated": 0,
            "messages": [{"role": "user", "id": "HR2mVKMUcDhm"}, {"role": "gemini"}]
        })).unwrap();
        c.save_gemini_title(title);
        c.title
    };
    assert_eq!(chat("HR2mVKMUcDhm-1 Manual Step"), "Manual Step");
    assert_eq!(chat("Manual Step HR2mVKMUcDhm-12:"), "Manual Step");
    // Only this chat's own ids: a real word with a number stays, and so does a negative number.
    assert_eq!(chat("Construction-1 Plan"), "Construction-1 Plan");
    assert_eq!(chat("Temperature -5 Check"), "Temperature -5 Check");
    assert_eq!(chat("HR2mVKMUcDhm-1"), "First prompt");
    assert_eq!(chat("@Progravity (For ask_user, step_for_you and exit_plan_mode: set key to JLtCK4hmZ88x followed by a da"), "First prompt");
}

#[test]
fn plain_chat_files_survive_failed_forks() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    load(dir.path().join("chats.json")).unwrap();
    let reserved_id = reserve_plain_chat().unwrap();
    let unused = chat_folder(reserved_id.id()).unwrap();
    drop(reserved_id);
    assert!(!unused.exists());
    let id = start_turn(None, &[], None, PLAIN, "plain", Default::default(), None).unwrap();
    let folder = chat_folder(&id).unwrap();
    let outside = dir.path().join("outside");
    std::fs::write(&outside, "private").unwrap();
    std::fs::hard_link(&outside, folder.join("copy")).unwrap();
    assert!(fork_chat(&id, &[], "fork".into(), "notes".into(), None, 0).is_err());
    assert_eq!(chat_list().len(), 1);
    assert_eq!(std::fs::read_dir(folder.parent().unwrap()).unwrap().count(), 1);
    std::fs::remove_file(folder.join("copy")).unwrap();
    std::fs::create_dir(folder.join(".agents")).unwrap();
    std::fs::write(folder.join(".agents/ignore"), "hidden").unwrap();
    assert!(fork_chat(&id, &[], "fork".into(), "notes".into(), None, 0).is_err());
    assert!(!valid_chat_id(".."));
    assert!(folder.join(".agents/ignore").exists());
}

#[test]
fn chats_saved_by_an_older_version_keep_one_built_in_chats_project() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    // 1.0.7 drops the `plain` flag when it saves; a duplicate must collapse too.
    let old = serde_json::json!({ "id": "chats", "name": "Chats", "path": "x" });
    std::fs::write(&path, serde_json::json!({ "projects": [old, old], "chats": [] }).to_string()).unwrap();
    load(path).unwrap();
    let plain: Vec<_> = projects().into_iter().filter(|p| p.id == PLAIN).collect();
    assert_eq!(plain.len(), 1);
    assert!(plain[0].plain);
    assert_eq!(plain[0].path, dir.path().join(PLAIN_DIR).to_string_lossy());
}

#[test]
fn notebook_work_lists_each_conversation_not_yet_in_its_projects_notebook() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    let chat = |id: &str, project: &str, extra: serde_json::Value| {
        let mut c = serde_json::json!({ "id": id, "project": project, "title": id, "updated": 0, "messages": [], "account_id": "a" });
        c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        c
    };
    let place = |id: &str, url: &str| serde_json::json!({ "id": id, "url": url });
    let chats = serde_json::json!({ "projects": [], "chats": [
        chat("new", "p", serde_json::json!({ "url": "/app/aa" })),
        chat("handoff", "p", serde_json::json!({ "url": "/app/b3", "previous_urls": ["/app/b1", "/app/b2"], "notebook": place("N", "/app/b1") })),
        chat("done", "p", serde_json::json!({ "url": "/app/cc", "notebook": place("N", "/app/cc") })),
        chat("moved", "q", serde_json::json!({ "url": "/app/d2", "previous_urls": ["/app/d1"], "notebook": place("N", "/app/d2") })),
        chat("unsent", "p", serde_json::json!({})),
        chat("other-account", "p", serde_json::json!({ "url": "/app/ee", "account_id": "b" })),
        chat("harness", "p", serde_json::json!({ "url": "/app/ff", "harness_run": "r" })),
        chat("subagent", "x", serde_json::json!({ "url": "/app/gg", "parent": "moved" })),
    ]});
    std::fs::write(&path, chats.to_string()).unwrap();
    load(path).unwrap();
    let ids = |p: &str| match p { "p" => Some("N".to_string()), "q" => Some("M".to_string()), _ => None };
    let work = notebook_work("a", ids);
    let found: Vec<(&str, &str, Vec<&str>, Option<&str>)> = work.iter()
        .map(|w| (w.chat.as_str(), w.project.as_str(), w.urls.iter().map(String::as_str).collect(), w.moved_to.as_deref())).collect();
    assert_eq!(found, [
        ("new", "p", vec!["/app/aa"], None),
        // Only what started after the last move, newest first.
        ("handoff", "p", vec!["/app/b3", "/app/b2"], Some("N")),
        // Moved to another project: all of it goes to that project's notebook.
        ("moved", "q", vec!["/app/d2", "/app/d1"], Some("N")),
        // A subagent's chat goes with its parent's project.
        ("subagent", "q", vec!["/app/gg"], None),
    ]);
    // A project without a notebook yet moves everything.
    assert_eq!(notebook_work("a", |_| None).len(), 5);
    set_notebook("new", "N", "/app/aa").unwrap();
    assert!(notebook_work("a", ids).iter().all(|w| w.chat != "new"));
}

#[test]
fn handoff_and_retry_survive_restart_and_old_turns_leave_the_ring() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap();
    let dir = std::env::temp_dir().join(format!("progravity-handoff-{}", new_id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("chats.json");
    load(path.clone()).unwrap();
    let p = add_project(dir.display().to_string());
    let user = |text: &str| Message { role: "user".into(), text: text.into(), ..Default::default() };
    let reply = |id: &str, tokens| Message { id: id.into(), role: "gemini".into(), tokens: Some(tokens), ..Default::default() };
    let id = start_turn(None, &[], None, &p.id, "t", [user("Goal"), reply("old", 400_000)], None).unwrap();
    record_context_url(&id, "old", "/app/old", None).unwrap();
    crate::chat::recall::save_output(&id, "hello", "Hello from the project action.").unwrap();
    update_chat_atomic(&id, |c| {
        c.compact_notes = Some("Verify first".into());
        c.compact_snapshot = Some(crate::chat::handoff::Snapshot { url: "/app/old".into(), text: "Check the previous fixture.".into() });
        c.reply("old")?.tools.push(serde_json::json!({
            "name":"run_action","args":{"name":"hello"},"ok":true,"summary":"exit 0","recall_output":"hello"
        }));
        c.tokens_trimmed = 5000;
        c.tokens_trimmed_estimated = true;
        Ok(())
    }).unwrap();
    assert_eq!(context_share(&id), Some((405_000, true)));
    let h = crate::chat::handoff::prepare(&chat(&id).unwrap(), None, true, crate::accounts::DEFAULT, &dir).unwrap();
    assert_eq!(h.snapshot.as_deref(), Some("Check the previous fixture."));
    let label = h.preamble.find("Gemini's notes from the previous conversation").unwrap();
    assert!(h.preamble.find("Command (exit 0): Project action hello").unwrap() < label);
    assert!(label < h.preamble.find("Verify first").unwrap());
    refuse_saves_for_test(&path, true);
    assert!(start_turn(Some(&id), &[], None, &p.id, "",
        [Message { handoff: Some(h.clone()), ..user("unsaved") }, reply("unsaved", 0)], None).is_err());
    refuse_saves_for_test(&path, false);
    let before = chat(&id).unwrap();
    assert_eq!(before.url.as_deref(), Some("/app/old"));
    assert_eq!(before.compact_notes.as_deref(), Some("Verify first"));
    assert!(before.previous_urls.is_empty());
    assert_eq!(context_share(&id), Some((405_000, true)));
    let start = |text: &str, reply_id: &str, handoff| start_turn(Some(&id), &[], None, &p.id, "",
        [Message { handoff, ..user(text) }, reply(reply_id, 0)], None).unwrap();
    start("first attempt", "first", Some(h.clone()));
    load(path.clone()).unwrap();
    let c = chat(&id).unwrap();
    assert!(c.url.is_none() && c.compact_notes.is_none());
    assert_eq!(c.previous_urls, ["/app/old"]);
    assert_eq!(context_share(&id), Some((0, false)));
    let retry = crate::chat::handoff::prepare(&c, None, true, crate::accounts::DEFAULT, &dir).unwrap();
    assert_eq!(retry.preamble, h.preamble);
    assert_eq!(retry.preamble_tokens, h.preamble_tokens);
    assert_eq!(retry.previous.as_deref(), Some("/app/old"));
    assert_eq!(retry.snapshot, h.snapshot);
    start("retry", "retry", Some(retry));
    add_tokens(&id, "retry", 99).unwrap();
    record_context_url(&id, "retry", "/app/new", None).unwrap();
    load(path).unwrap();
    let c = chat(&id).unwrap();
    assert_eq!(c.url.as_deref(), Some("/app/new"));
    assert_eq!(c.previous_urls, ["/app/old"]);
    assert_eq!(c.messages.iter().filter(|m| m.handoff.is_some()).count(), 1);
    assert_eq!(context_share(&id), Some((99, false)));
    update_chat_atomic(&id, |c| { c.messages.resize(MAX_MESSAGES, reply("later", 0)); Ok(()) }).unwrap();
    start("follow up", "followup", None);
    assert_eq!(context_share(&id), Some((99, false)), "evicting old turns never adds them back");
    assert_eq!(chat(&id).unwrap().goal.as_deref(), Some("Goal"));
    let recall = crate::chat::recall::call(&id, &dir, &serde_json::json!({"query":"hello project action"}),
        std::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    let item = &recall["items"][0]["id"];
    let result = crate::chat::recall::call(&id, &dir, &serde_json::json!({"id":item}),
        std::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
    assert!(result["text"].as_str().unwrap().contains("Hello from the project action."));
    delete_chat(&id).unwrap();
    assert!(!beside(&dir).join("recall").join(&id).exists());
    std::fs::remove_dir_all(dir).unwrap();
}

/// What a file holds, and how many names it has.
fn file(path: &std::path::Path) -> String {
    crate::tools::entry_metadata(&path.canonicalize().unwrap()).expect("one name only");
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn missing_chats_come_back_from_the_last_good_copy_and_the_user_is_told() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _old = OldWay::new();
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    load(path.clone()).unwrap();
    assert!(!has_chats());
    let project = add_project(dir.path().display().to_string()).id;
    let id = start_turn(None, &[], None, &project, "Kept", Default::default(), None).unwrap();
    start_turn(None, &[], None, &project, "Newest", Default::default(), None).unwrap();
    NOTICES.with_borrow_mut(Vec::clear);
    std::fs::remove_file(&path).unwrap();
    load(path.clone()).unwrap();
    assert!(chat_exists(&id) && has_chats(), "the last good copy is one save behind");
    assert_eq!(chat_list().len(), 1);
    assert!(NOTICES.with_borrow(|n| n.last().unwrap().starts_with("The file with your chats was missing, so Progravity restored")));
    assert!(path.is_file(), "restored at once, before any save");
    // The next save keeps a good copy of it again.
    organize_chat(&id, |c| c.rename("Renamed")).unwrap();
    std::fs::write(&path, "{broken").unwrap();
    load(path.clone()).unwrap();
    assert_eq!(chat_title(&id).unwrap(), "Kept");
    assert!(NOTICES.with_borrow(|n| n.last().unwrap().contains("was damaged") && n.last().unwrap().contains("is kept")));

    // Without a good copy it is a first run, but the damaged copy is not replaced by it.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(backup_path(&path), "{broken too").unwrap();
    load(path.clone()).unwrap();
    assert!(!has_chats());
    add_project(dir.path().display().to_string());
    assert!(std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("chats.json.bad-")
        && std::fs::read(e.path()).unwrap() == b"{broken too"));
    assert!(NOTICES.with_borrow(|n| n.last().unwrap().contains("its last good copy is damaged")));
    // Every other file keeps its first-run defaults.
    let settings = dir.path().join("settings.json");
    save_critical(&settings, &1_u32, |_| true).unwrap();
    std::fs::remove_file(&settings).unwrap();
    assert_eq!(load_critical::<u32>(&settings, |_| true).unwrap(), None);
}

#[test]
fn a_damaged_file_is_set_aside_with_its_backup_and_never_deleted() {
    use super::*;
    let dir = crate::test_dir::test_dir();
    let kept = |name: &str| std::fs::read_dir(dir.path()).unwrap().flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{name}.bad-")))
        .map(|e| std::fs::read_to_string(e.path()).unwrap()).collect::<std::collections::BTreeSet<_>>();
    for name in ["settings.json", "connection.json", "schedules.json"] {
        let path = dir.path().join(name);
        std::fs::write(&path, "{broken").unwrap();
        std::fs::write(backup_path(&path), "{broken too").unwrap();
        assert!(load_critical::<u32>(&path, |_| true).unwrap_err().contains("is corrupt"));
        set_aside(&path).unwrap();
        assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), None, "{name}: the next start uses defaults");
        save_critical(&path, &1_u32, |_| true).unwrap();
        assert_eq!(kept(name), ["{broken".to_owned(), "{broken too".to_owned()].into());
    }
    set_aside(&dir.path().join("agents.json")).unwrap(); // nothing there, nothing to do

    // Only history: set aside by itself, and said.
    let path = dir.path().join("agents.json");
    assert_eq!(load_history::<u32>(&path, 100).unwrap(), None);
    std::fs::write(&path, "7").unwrap();
    assert_eq!(load_history::<u32>(&path, 100).unwrap(), Some(7));
    assert!(kept("agents.json").is_empty());
    std::fs::write(&path, "{broken").unwrap();
    NOTICES.with_borrow_mut(Vec::clear);
    assert_eq!(load_history::<u32>(&path, 100).unwrap(), None);
    assert_eq!(kept("agents.json"), ["{broken".to_owned()].into());
    assert!(!path.exists());
    assert!(NOTICES.with_borrow(|n| n[0].starts_with("The file with the history of subagents was damaged, so Progravity started without it.")));
}

#[test]
fn words_of_a_newer_version_read_as_the_careful_choice() {
    use super::*;
    use crate::chat::{receipt::Delivery, handoff::Reason};
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    let attempt = |evidence: &str| serde_json::json!({ "at_ms": 1, "mode": "future", "model": null, "connector": "future",
        "prompt_sha256": "h", "attachment_sha256": [], "conversation_path": null, "evidence": evidence });
    let reply = |id: &str, delivery: &str, attempts: Value| serde_json::json!({ "id": id, "role": "gemini", "done": 1,
        "receipt": { "mode": "future", "input_sha256": "h", "attempts": attempts, "delivery": delivery } });
    let queued = |id: &str, kind: &str, more: Value| {
        let mut q = serde_json::json!({ "id": id, "text": "later", "kind": kind, "config": { "mode": "M", "level": null, "permission": "future" } });
        q.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        q
    };
    let rule = |effect: &str, kind: &str| serde_json::json!({ "id": format!("{effect}-{kind}"), "effect": effect, "kind": kind, "pattern": "git push" });
    std::fs::write(&path, serde_json::json!({ "from_the_future": 1,
        "projects": [{ "id": "p", "name": "p", "path": "x", "permission_rules": [rule("allow", "command"), rule("future", "command"), rule("allow", "future"), rule("deny", "future")] }],
        "chats": [
            { "id": "plain", "project": "p", "title": "Known", "updated": 1, "messages": [{ "role": "user" }, reply("ok", "delivered", serde_json::json!([attempt("reply")]))] },
            { "id": "new", "project": "p", "title": "New words", "title_source": "future", "fork_reason": "future", "updated": 2, "messages": [
                { "role": "user", "handoff": { "tokens": 1, "previous": null, "preamble_tokens": 1, "reason": "future", "preamble": "p" } },
                reply("never", "future", serde_json::json!([])),
                { "role": "user" }, reply("proven", "future", serde_json::json!([attempt("reply")])),
                { "role": "user" }, reply("unclear", "future", serde_json::json!([attempt("future")]))],
              "input": { "queue": [queued("k", "future", serde_json::json!({})), queued("b", "message", serde_json::json!({ "background": { "future": "x" } }))],
                "steering": [], "paused": null, "request": { "id": "q", "reply": "unclear", "config": { "mode": null, "level": null }, "kind": "future", "text": "?" } } },
        ] }).to_string()).unwrap();
    load(path.clone()).unwrap();
    assert_eq!(chat_list().len(), 2, "one unknown word never hides a chat");
    let c = chat("new").unwrap();
    let delivery = |i: usize| c.messages[i].receipt.as_ref().unwrap().delivery;
    assert_eq!((delivery(1), delivery(3), delivery(5)), (Delivery::NotSent, Delivery::Delivered, Delivery::Uncertain));
    assert_eq!(c.messages[5].receipt.as_ref().unwrap().mode, crate::chat::Permission::Plan);
    assert_eq!(c.messages[0].handoff.as_ref().unwrap().reason, Reason::Auto);
    assert!(c.fork_reason.is_none() && c.title_source == TitleSource::User);
    assert!(!c.input.waits(), "a card this version cannot draw is not shown");
    assert!(c.input.paused().is_some() && c.input.has_queue_item("k") && c.input.has_queue_item("b"));
    let rules: Vec<_> = project("p").unwrap().permission_rules.iter().map(|r| (r.id.clone(), r.effect)).collect();
    use crate::permissions::RuleEffect::{Allow, Deny};
    assert_eq!(rules, [("allow-command".to_owned(), Allow), ("future-command".to_owned(), Deny)], "an unknown effect denies, an unknown kind cannot apply");
    save_chats().unwrap();
    load(path).unwrap();
    assert_eq!(chat_list().len(), 2);
}

#[test]
fn another_version_leaves_a_copy_of_the_chats_from_before_it() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _old = OldWay::new();
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    let copies = || { let mut v: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap())
        .filter(|n| n.contains("before")).collect(); v.sort(); v };
    load(path.clone()).unwrap();
    let project = add_project(dir.path().display().to_string()).id;
    load(path.clone()).unwrap();
    assert!(copies().is_empty(), "nothing to keep on a first run");
    start_turn(None, &[], None, &project, "Kept", Default::default(), None).unwrap();
    load(path.clone()).unwrap();
    assert!(copies().is_empty(), "the same version saved it");
    let saved_by = |version: Option<&str>| {
        let mut data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(data["saved_by"], VERSION);
        match version { Some(v) => data["saved_by"] = v.into(), None => { data.as_object_mut().unwrap().remove("saved_by"); } }
        data["newer"] = "field".into();
        std::fs::write(&path, data.to_string()).unwrap();
    };
    // Older copies: only the newest one stays beside the new one.
    for old in ["0.1.0", "0.2.0"] { std::fs::write(dir.path().join(format!("chats.json.before-{old}")), old).unwrap(); std::thread::sleep(std::time::Duration::from_millis(20)); }
    for before in [Some("99.0.0"), None] {
        saved_by(before);
        load(path.clone()).unwrap();
        let copy = std::fs::read_to_string(dir.path().join(format!("chats.json.before-{VERSION}"))).unwrap();
        assert!(copy.contains("\"newer\"") && copy.contains("Kept"), "as the other version left it");
        assert_eq!(copies(), ["chats.json.before-0.2.0".to_owned(), format!("chats.json.before-{VERSION}")]);
        save_chats().unwrap();
    }
    assert!(!std::fs::read_to_string(&path).unwrap().contains("\"newer\""));
}

#[test]
fn a_save_keeps_the_replaced_file_as_the_backup_without_reading_it_again() {
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("settings.json");
    let backup = super::backup_path(&path);
    let save = |n: u32| save_critical(&path, &n, |_| true);
    save(1).unwrap();
    assert_eq!((file(&path), file(&backup)), ("1".into(), "1".into()));
    let reads = super::READS.get();
    for n in 2..5 {
        save(n).unwrap();
        assert_eq!((file(&path), file(&backup)), (n.to_string(), (n - 1).to_string()));
    }
    assert_eq!(super::READS.get(), reads, "the app's own file is not read again");
    let written = std::fs::metadata(&path).unwrap().modified().unwrap();
    save(4).unwrap();
    assert_eq!((std::fs::metadata(&path).unwrap().modified().unwrap(), file(&backup)), (written, "3".into()), "nothing changed, nothing written");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "no stage stays behind");
    // The first save after a start does not read the file again either: the load checked it.
    super::JSON_IO.lock().unwrap().remove(&path);
    assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(4));
    let reads = super::READS.get();
    save(5).unwrap();
    assert_eq!((super::READS.get(), file(&backup)), (reads, "4".into()));
    // A backup that went missing comes back, also when nothing changed.
    std::fs::remove_file(&backup).unwrap();
    save(5).unwrap();
    assert_eq!((file(&path), file(&backup)), ("5".into(), "5".into()));
}

#[test]
fn a_file_another_program_changed_is_checked_before_it_is_replaced() {
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("settings.json");
    let backup = super::backup_path(&path);
    save_critical(&path, &1_u32, |_| true).unwrap();
    save_critical(&path, &2_u32, |_| true).unwrap();
    std::fs::write(&path, "4000").unwrap();
    save_critical(&path, &3_u32, |_| true).unwrap();
    assert_eq!((file(&path), file(&backup)), ("3".into(), "4000".into()), "the outside version is the last good one");
    std::fs::write(&path, "{broken").unwrap();
    assert!(save_critical(&path, &4_u32, |_| true).unwrap_err().contains("is corrupt"));
    assert_eq!((file(&path), file(&backup)), ("{broken".into(), "4000".into()), "nothing is replaced");
    std::fs::remove_file(&path).unwrap();
    save_critical(&path, &5_u32, |_| true).unwrap();
    assert_eq!((file(&path), file(&backup)), ("5".into(), "5".into()));
}

#[test]
fn a_save_cut_off_halfway_leaves_a_file_that_loads_and_saves() {
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("settings.json");
    let backup = super::backup_path(&path);
    save_critical(&path, &1_u32, |_| true).unwrap();
    save_critical(&path, &2_u32, |_| true).unwrap();
    // The moment between the second name and the replacement.
    let cut_off = || super::second_name(&path, &super::backup_stage(&path)).unwrap();
    cut_off();
    assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(2));
    assert_eq!((file(&path), file(&backup)), ("2".into(), "1".into()));
    cut_off();
    save_critical(&path, &3_u32, |_| true).unwrap();
    assert_eq!((file(&path), file(&backup)), ("3".into(), "2".into()));
}

#[cfg(windows)]
#[test]
fn json_store_distinguishes_missing_corrupt_and_locked() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = crate::agent_files::tests::Fixture::new();
    let path = fixture.0.join("settings.json");
    let load = || load_critical::<u32>(&path, |_| true);
    assert_eq!(load().unwrap(), None);
    std::fs::write(&path, b"{broken").unwrap();
    assert!(load().unwrap_err().contains("is corrupt"));
    assert!(save_critical(&path, &42_u32, |_| true).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
    let lock = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
    let error = load().unwrap_err();
    assert!(error.contains("is locked"), "{error}");
    assert!(save_critical(&path, &42_u32, |_| true).is_err());
    drop(lock);
    assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
}

#[cfg(windows)]
#[test]
fn last_good_copy_restores_only_a_corrupt_main_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = crate::agent_files::tests::Fixture::new();
    let path = fixture.0.join("settings.json");
    let load = || load_critical::<u32>(&path, |_| true);
    save_critical(&path, &1_u32, |_| true).unwrap();
    save_critical(&path, &2_u32, |_| true).unwrap();
    assert_eq!(load().unwrap(), Some(2));
    let lock = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
    assert!(load().is_err(), "a backup must not hide a live lock");
    drop(lock);
    std::fs::write(&path, b"{broken").unwrap();
    assert_eq!(load().unwrap(), Some(1));
    assert_eq!(std::fs::read(&path).unwrap(), b"1");
    let preserved = std::fs::read_dir(&fixture.0).unwrap().flatten().find(|entry|
        entry.file_name().to_string_lossy().starts_with("settings.json.bad-")).unwrap();
    assert_eq!(std::fs::read(preserved.path()).unwrap(), b"{broken");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(load().unwrap(), None, "a missing main file means first run");
}

#[test]
fn old_steps_lose_their_file_text_at_load_except_in_harness_chats() {
    use super::*;
    let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("chats.json");
    let steps = serde_json::json!([
        { "name": "write_file", "args": { "path": "a.txt", "content": "whole text" }, "ok": true, "detail": "+whole text" },
        { "name": "edit_file", "args": { "path": "a.txt", "old_string": "whole", "new_string": "half" }, "ok": true },
        { "name": "edit_file", "args": { "path": "a.txt", "edits": [{ "old_string": "x" }] }, "ok": true },
        { "name": "write_file", "args": { "context_folder": "docs" }, "ok": false },
        { "name": "exec_command", "args": { "cmd": "npm test", "content": "kept" }, "ok": true },
        { "name": "write_file" },
        { "name": "edit_file", "args": { "files": [{ "path": "a.txt", "old_string": "x", "new_string": "y" }, { "path": "b.txt", "content": "whole text" }] }, "ok": true },
    ]);
    let chat = |id: &str| serde_json::json!({ "id": id, "project": "p", "title": id, "updated": 0,
        "messages": [{ "role": "user" }, { "role": "gemini", "id": "r", "done": 1, "tools": steps }] });
    let mut run = chat("run");
    run["harness_run"] = "h".into();
    std::fs::write(&path, serde_json::json!({ "projects": [], "chats": [chat("mine"), run] }).to_string()).unwrap();
    load(path.clone()).unwrap();
    let args = |id: &str| super::chat(id).unwrap().messages[1].tools.iter().map(|t| t["args"].clone()).collect::<Vec<_>>();
    let only = serde_json::json!({ "path": "a.txt" });
    assert_eq!(args("mine"), [only.clone(), only.clone(), only, serde_json::json!({ "context_folder": "docs" }),
        serde_json::json!({ "cmd": "npm test", "content": "kept" }), Value::Null, serde_json::json!({ "files": [{ "path": "a.txt" }, { "path": "b.txt" }] })]);
    assert_eq!(super::chat("mine").unwrap().messages[1].tools[0]["detail"], "+whole text");
    assert_eq!(args("run")[0]["content"], "whole text", "a harness run's evidence is whole");
    assert_eq!(args("run")[1]["new_string"], "half");
    save_chats().unwrap();
    let saved = saved_for_test(&path);
    assert!(!saved["chats"][0].to_string().contains("\"content\":\"whole text"));
    assert!(saved["chats"][1].to_string().contains("\"content\":\"whole text"));
}

#[test]
fn a_file_held_for_a_moment_is_tried_again_and_a_lasting_lock_is_reported() {
    use std::io;
    for code in [5, 32, 33] {
        let mut tries = 0;
        let result = super::while_held(|| { tries += 1; if tries < 4 { Err(io::Error::from_raw_os_error(code)) } else { Ok(tries) } });
        assert_eq!(result.unwrap(), 4);
    }
    let started = std::time::Instant::now();
    let error = super::while_held(|| Err::<(), _>(io::Error::from_raw_os_error(32))).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(32));
    assert!(started.elapsed() >= std::time::Duration::from_millis(900), "tried for about a second");
    // Any other error is final at once.
    let mut tries = 0;
    assert!(super::while_held(|| { tries += 1; Err::<(), _>(io::Error::from(io::ErrorKind::NotFound)) }).is_err());
    assert_eq!(tries, 1);
}

#[cfg(windows)]
#[test]
fn a_save_and_a_load_outlast_a_scanner_that_holds_the_file_for_a_moment() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = crate::agent_files::tests::Fixture::new();
    let path = fixture.0.join("settings.json");
    save_critical(&path, &1_u32, |_| true).unwrap();
    let hold = || {
        let file = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(200)); drop(file); })
    };
    let scanner = hold();
    save_critical(&path, &2_u32, |_| true).unwrap();
    scanner.join().unwrap();
    let scanner = hold();
    assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(2));
    scanner.join().unwrap();
}

#[test]
fn failed_atomic_save_surfaces_and_keeps_the_main_file() {
    let fixture = crate::agent_files::tests::Fixture::new();
    let path = fixture.0.join("settings.json");
    save_critical(&path, &1_u32, |_| true).unwrap();
    std::fs::create_dir(path.with_extension("tmp")).unwrap();
    let error = save_critical(&path, &2_u32, |_| true).unwrap_err();
    assert!(error.contains("Could not save settings.json"), "{error}");
    assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(1));
}

#[test]
fn chat_store_preserves_late_events_and_migrates_legacy_fields() {
    let _store = super::TEST_STORE.lock().unwrap();
    let dir = std::env::temp_dir().join(format!("progravity-store-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("chats.json");
    super::load(path.clone()).unwrap();
    let p = super::add_project(dir.display().to_string());
    let reply = |id: &str| super::Message { id: id.into(), role: "gemini".into(), ..Default::default() };
    let id = super::start_turn(None, &[], None, &p.id, "t", [reply("r1"), reply("r2")], None).unwrap();
    super::add_tool(&id, "r1", serde_json::json!({ "name": "late" }), 40).unwrap();
    assert!(super::add_tool(&id, "", serde_json::json!({}), 0).is_err());
    super::add_tokens(&id, "r1", 60).unwrap();
    super::record_context_url(&id, "r1", "/app/original", None).unwrap();
    let before_retry = super::add_tokens(&id, "r1", 25).unwrap();
    assert_eq!(before_retry, 100);
    let previous = Some(("/app/original", before_retry));
    super::record_context_url(&id, "r1", "/app/original", previous).unwrap();
    assert_eq!(super::context_share(&id), Some((125, false)), "uncertain retry keeps the original share");
    super::add_tokens(&id, "r1", 5).unwrap();
    super::record_context_url(&id, "r1", "/app/retry", previous).unwrap();
    super::record_context_url(&id, "r1", "/app/retry", previous).unwrap();
    assert_eq!(super::context_share(&id), Some((30, false)), "a confirmed retry drops the old share once and keeps new calls");
    super::add_tokens(&id, "r1", 75).unwrap();
    super::remove_tokens(&id, "r1", 75).unwrap();
    assert_eq!(super::context_share(&id), Some((30, false)), "a known unsent prompt leaves the prior reply and calls intact");
    // Before the input tools, chats had no input field and replies had no user_responses.
    let mut legacy = super::saved_for_test(&path);
    legacy["chats"][0].as_object_mut().unwrap().remove("input").unwrap();
    legacy["projects"][0].as_object_mut().unwrap().remove("instructions_enabled").unwrap();
    super::save_for_test(&path, &legacy);
    super::load(path.clone()).unwrap(); // what a restart reads back
    assert!(!super::chat(&id).unwrap().input.has_pending());
    assert!(super::project(&p.id).unwrap().instructions_enabled);
    super::set_project_instructions(&p.id, false).unwrap();
    super::load(path.clone()).unwrap();
    assert!(!super::project(&p.id).unwrap().instructions_enabled);
    let m = super::chat(&id).unwrap().messages;
    assert!(m[0].instructions.is_empty());
    assert_eq!((m[0].tools.len(), m[1].tools.len()), (1, 0), "a late event goes to its own reply, never the newest");
    super::update_chat(&id, |c| { c.messages.resize(super::MAX_MESSAGES, reply("old")); Ok(()) }).unwrap();
    super::start_turn(Some(&id), &[], None, &p.id, "", [reply("u"), reply("new")], None).unwrap();
    assert!(super::add_tool(&id, "r1", serde_json::json!({}), 0).is_err(), "trimmed reply");
    let c = super::chat(&id).unwrap();
    // r1 keeps its counted 30; r2's migrated estimate also survives trimming.
    assert_eq!(c.tokens_trimmed, 30 + m[1].tokens.unwrap());
    assert!(c.tokens_trimmed_estimated);
    assert!(super::add_tool("missing", "new", serde_json::json!({}), 0).is_err());
    // However many chats there are, a new one takes none of them away.
    super::edit_for_test(|_, chats| {
        chats[0].updated = 0;
        for i in 1..320 { chats.push(super::Chat { id: format!("idle{i}"), updated: 1, messages: vec![], ..chats[0].clone() }); }
    });
    super::start_turn(None, std::slice::from_ref(&id), None, &p.id, "second", [reply("u"), reply("second")], None).unwrap();
    assert!(super::chat(&id).is_some());
    assert!(super::start_turn(None, &[], Some("deleted"), &p.id, "", [reply("u"), reply("r")], None).is_err());
    let child = super::start_turn(None, &[], Some(&id), &p.id, "child", [reply("u"), reply("r")], None).unwrap();
    assert_eq!(super::inspect_chats(|chats, _| chats.len()), 322);
    assert!(super::chat_list().iter().all(|c| c["id"] != child));
    super::edit_for_test(|_, chats| chats.retain(|c| c.id == id));
    // A save that fails is reported (the folder is gone, and a file now sits where it was).
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::write(&dir, b"x").unwrap();
    assert!(super::set_project_instructions(&p.id, true).is_err());
    assert!(!super::project(&p.id).unwrap().instructions_enabled);
    assert!(super::add_tool(&id, "new", serde_json::json!({}), 0).is_err());
    assert!(super::start_turn(Some(&id), &[], None, &p.id, "", [reply("u2"), reply("unsent")], None).is_err());
    assert_eq!(super::chat(&id).unwrap().messages.last().unwrap().id, "new");
    assert!(super::start_turn(None, &[], None, &p.id, "", [reply("u3"), reply("unsent")], None).is_err());
    assert_eq!(super::chat_list().len(), 1);
    std::fs::remove_file(&dir).unwrap();
}