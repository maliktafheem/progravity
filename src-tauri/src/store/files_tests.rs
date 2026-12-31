//! One file per chat: the move from chats.json, what a crash leaves at each step, damaged and lost files, an
//! older version in between, long histories, and what a held or damaged file must never cost.
use super::{files, moving, sample::{self, id}, *};
use crate::test_dir::{test_dir, TestDir};
use serde_json::json;
use std::fs;

struct Bench { dir: TestDir, _store: MutexGuard<'static, ()> }

fn bench() -> Bench {
    let store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *moving::CRASH.lock().unwrap() = None;
    NOTICES.with_borrow_mut(Vec::clear);
    Bench { dir: test_dir(), _store: store }
}

impl Bench {
    fn root(&self) -> &Path { self.dir.path() }
    fn path(&self) -> PathBuf { self.root().join("chats.json") }
    fn start(&self) { load(self.path()).unwrap(); }
    fn file(&self, id: &str) -> PathBuf { files::file(&files::folder(self.root()), id) }
    /// Start with a chats.json of this many chats.
    fn with(chats: usize, messages: usize) -> Self {
        let b = bench();
        let history = sample::history(chats, messages, 400);
        fs::write(b.path(), history.to_string()).unwrap();
        sample::recall(b.root(), &history);
        b
    }
    fn chat(&self, title: &str, parent: Option<&str>) -> String {
        let project = add_project("/work/0".into()).id;
        start_turn(None, &[], parent, &project, title, [
            Message { role: "user".into(), text: format!("ask {title}"), ..Default::default() },
            Message { role: "gemini".into(), id: new_id(), text: format!("answer {title}"), done: Some(2), ..Default::default() }], None).unwrap()
    }
}

fn ids() -> Vec<String> { let mut ids: Vec<_> = inspect_chats(|chats, _| chats.iter().map(|c| c.id.clone()).collect()); ids.sort(); ids }
fn all() -> Vec<Value> { ids().iter().map(|id| read_chat(id, |c| serde_json::to_value(c).unwrap()).unwrap()).collect() }
fn say(id: &str, text: &str) { update_chat(id, |c| { c.messages.push(Message { role: "user".into(), text: text.into(), ..Default::default() }); Ok(()) }).unwrap(); }
fn last(id: &str) -> String { read_chat(id, |c| c.messages.last().unwrap().text.clone()).unwrap() }
fn told(what: &str) -> bool { NOTICES.with_borrow(|n| n.iter().any(|n| n.contains(what))) }
fn held() -> usize { DATA.lock().unwrap().as_ref().unwrap().1.held.len() }
fn save_index() { let mut g = DATA.lock().unwrap(); let (path, data) = g.as_mut().unwrap(); tend::index_now(path, data); }
/// Whole chats, compared without printing them.
fn same<T: PartialEq>(a: T, b: T, what: &str) { assert!(a == b, "not the same: {what}"); }
/// Whether a start now would have to read chats.
fn stale(root: &Path) -> bool { files::open(root).unwrap().stale }

#[test]
fn every_chat_gets_a_file_and_says_what_it_said() {
    let b = Bench::with(40, 12);
    let (before, project_count) = {
        *moving::CRASH.lock().unwrap() = Some(("name".into(), false));
        b.start();
        assert!(!files::folder(b.root()).exists());
        *moving::CRASH.lock().unwrap() = None;
        (all(), projects().len())
    };
    let (main, copy) = (fs::read(b.path()).unwrap(), fs::read(backup_path(&b.path())).unwrap());
    NOTICES.with_borrow_mut(Vec::clear);
    b.start();
    same(all(), before.clone(), "after the move");
    assert_eq!((before.len(), projects().len()), (40, project_count));
    same((fs::read(b.path()).unwrap(), fs::read(backup_path(&b.path())).unwrap()), (main.clone(), copy.clone()), "the old files");
    assert!(NOTICES.with_borrow(Vec::is_empty) && !b.root().join("history.moving").exists());
    assert_eq!(fs::read_dir(b.file("x").parent().unwrap()).unwrap().count(), 40);
    assert!(!stale(b.root()), "the next start reads no chat");
    say(&id('c', 0), "after the move");
    b.start();
    assert_eq!(last(&id('c', 0)), "after the move");
    same((fs::read(b.path()).unwrap(), fs::read(backup_path(&b.path())).unwrap()), (main, copy), "the old files after a save");
}

#[test]
fn a_move_that_fails_or_is_cut_off_leaves_everything_as_it_was() {
    for cut in [true, false] {
        for step in [id('c', 5).as_str(), "projects", "record", "name"] {
            let b = Bench::with(12, 4);
            fs::create_dir(b.root().join("history.moving")).unwrap();
            fs::write(b.root().join("history.moving/older try"), "x").unwrap();
            *moving::CRASH.lock().unwrap() = Some((step.into(), cut));
            b.start();
            assert!(!files::folder(b.root()).exists(), "{step}");
            assert_eq!(b.root().join("history.moving").exists(), cut, "{step}: only a crash leaves it");
            assert!(told("could not give each chat a file of its own yet"), "{step}");
            assert_eq!(ids().len(), 12);
            // This session goes on as before, in chats.json.
            let new = b.chat("In between", None);
            say(&id('c', 0), "in between");
            assert!(fs::read_to_string(b.path()).unwrap().contains("In between"));
            *moving::CRASH.lock().unwrap() = None;
            b.start();
            assert!(files::folder(b.root()).is_dir() && !b.root().join("history.moving").exists());
            assert_eq!((ids().len(), chat_title(&new).as_deref(), last(&id('c', 0)).as_str()), (13, Some("In between"), "in between"), "{step}");
        }
    }
}

#[test]
fn a_chat_that_cannot_be_read_does_not_keep_the_others_away() {
    let b = Bench::with(6, 4);
    let mut history = sample::history(6, 4, 400);
    history["chats"][2]["messages"] = json!("not a list");
    fs::write(b.path(), history.to_string()).unwrap();
    // The move fails too: saving chats.json would drop that chat, so the app does not start on it.
    *moving::CRASH.lock().unwrap() = Some(("name".into(), false));
    assert_eq!(load(b.path()).unwrap_err(), corrupt("chats.json"));
    *moving::CRASH.lock().unwrap() = None;
    b.start();
    assert_eq!(ids().len(), 6);
    let bad = id('c', 2);
    let row = chat_summary(&bad).unwrap();
    assert!(row.title.starts_with("Chat 2:") && row.unread_file.as_ref().unwrap().contains(&b.file(&bad).display().to_string()));
    assert!(fs::read_to_string(b.file(&bad)).unwrap().contains("not a list"), "all of it is still there");
    assert!(open_chat(&bad).err().unwrap().contains("could not be read"));
    assert!(update_chat(&bad, |_| Ok(())).is_err() && chat(&bad).is_none());
    assert_eq!(read_chat(&id('c', 3), |c| c.messages.len()), Some(4));
}

#[test]
fn a_save_cut_off_at_any_step_leaves_the_old_or_the_new_chat() {
    let b = Bench::with(4, 4);
    b.start();
    let one = id('c', 0);
    say(&one, "first");
    say(&one, "second");
    let (file, copy) = (b.file(&one), backup_path(&b.file(&one)));
    let (new, old) = (fs::read(&file).unwrap(), fs::read(&copy).unwrap());
    save_index();
    for (step, wanted) in [("new file half written", "first"), ("new file written", "first"), ("old file has a second name", "first"),
        ("new file in place", "second"), ("copy in place", "second"), ("index behind", "third")]
    {
        fs::write(&file, &old).unwrap();
        fs::write(&copy, "{}").unwrap();
        match step {
            "new file half written" => fs::write(file.with_extension("tmp"), &new[..new.len() / 2]).unwrap(),
            "new file written" => fs::write(file.with_extension("tmp"), &new).unwrap(),
            "old file has a second name" => { fs::write(file.with_extension("tmp"), &new).unwrap(); second_name(&file, &backup_stage(&file)).unwrap(); }
            "new file in place" => { second_name(&file, &backup_stage(&file)).unwrap(); fs::remove_file(&file).unwrap(); fs::write(&file, &new).unwrap(); }
            "copy in place" => { fs::write(&copy, &old).unwrap(); fs::write(&file, &new).unwrap(); }
            _ => { fs::write(&file, &new).unwrap(); b.start(); save_index(); say(&one, "third"); }
        }
        b.start();
        assert_eq!(last(&one), wanted, "{step}");
        assert_eq!(ids().len(), 4, "{step}");
        assert!(NOTICES.with_borrow(Vec::is_empty), "{step}: nothing to tell");
        say(&one, "goes on");
        b.start();
        assert_eq!(last(&one), "goes on", "{step}");
        assert!(!file.with_extension("tmp").exists() && !backup_stage(&file).exists(), "{step}");
    }
    // The first save of a new chat: it is not there before the file is.
    fs::write(b.file("abcdefghijkl").with_extension("tmp"), "{\"chat\":{\"id\":\"abcdefghijkl\"").unwrap();
    b.start();
    assert_eq!(ids().len(), 4);
}

#[test]
fn a_chat_on_its_way_to_the_bin_or_back_is_on_one_side_after_a_crash() {
    let b = bench();
    b.start();
    let parent = b.chat("parent", None);
    let child = b.chat("child", Some(&parent));
    let project = chat_project(&parent).unwrap();
    let home = |_: &str| self::project(&project).as_ref().map(crate::chat::bin::Home::from);
    let (one, two) = (chat(&parent).unwrap(), chat(&child).unwrap());
    let both = [fs::read(b.file(&parent)).unwrap(), fs::read(b.file(&child)).unwrap()];
    let bin = b.root().join("bin").join(format!("{parent}.jsonl"));
    let here = |yes: bool, step: &str| {
        b.start();
        assert_eq!((chat_exists(&parent), chat_exists(&child)), (yes, yes), "{step}");
        assert_eq!((b.file(&parent).exists(), b.file(&child).exists(), bin.exists()), (yes, yes, !yes), "{step}");
        assert_eq!(crate::chat::bin::holds(&parent), !yes, "{step}");
        assert!(chat_kept(&parent) && chat_kept(&child), "{step}");
        if yes { assert_eq!((last(&parent), last(&child)), ("answer parent".into(), "answer child".into()), "{step}"); }
    };
    // It goes.
    crate::chat::bin::put(b.root(), &[&one, &two], &[], home).unwrap();
    let kept = fs::read(&bin).unwrap();
    here(true, "the bin has it, its files are still there");
    fs::write(&bin, &kept).unwrap();
    { let mut g = DATA.lock().unwrap(); let (path, data) = g.as_mut().unwrap(); data.take(&parent); data.take(&child); tend::index_now(path, data); }
    here(true, "the index is without it");
    fs::write(&bin, &kept).unwrap();
    fs::remove_file(b.file(&parent)).unwrap();
    here(false, "its own file is gone, its subagent's is not");
    // It comes back.
    fs::write(b.file(&child), &both[1]).unwrap();
    here(false, "only its subagent's chat is back");
    for (id, bytes) in [&child, &parent].into_iter().zip(both.iter().rev()) { fs::write(b.file(id), bytes).unwrap(); }
    here(true, "both are back, the bin still has them");
    assert!(NOTICES.with_borrow(Vec::is_empty));

    // A bin file that cannot be read is no reason to remove anything.
    bin_chat(&parent).unwrap();
    fs::write(b.file(&child), &both[1]).unwrap();
    let head = fs::read_to_string(&bin).unwrap().lines().next().unwrap().to_owned();
    fs::write(&bin, format!("{head}\n{{\"half\":")).unwrap();
    b.start();
    assert!(b.file(&child).exists() && chat_exists(&child));
}

#[test]
fn a_chat_takes_its_subagents_along_with_one_write() {
    let b = bench();
    b.start();
    let parent = b.chat("parent", None);
    let child = b.chat("child", Some(&parent));
    let to = add_project("/work/other".into()).id;
    let before = fs::read(b.file(&child)).unwrap();
    organize_chat(&parent, |c| { c.project.clone_from(&to); Ok(()) }).unwrap();
    same(fs::read(b.file(&child)).unwrap(), before, "the subagent's file: one file decides for both");
    save_index();
    for _ in 0..2 {
        b.start();
        assert_eq!((chat_project(&parent), chat_project(&child), chat(&child).unwrap().project), (Some(to.clone()), Some(to.clone()), to.clone()));
        let _ = fs::remove_file(b.root().join("history/index.json"));
    }
}

#[test]
fn a_damaged_chat_comes_back_from_its_copy_or_stays_listed_with_its_file() {
    let b = Bench::with(6, 4);
    b.start();
    let (saved, moved, lost, gone) = (id('c', 0), id('c', 1), id('c', 2), id('c', 4));
    say(&saved, "one");
    say(&saved, "two");
    say(&lost, "x");
    say(&lost, "y");
    let was = read_chat(&moved, |c| c.messages.len()).unwrap();
    save_index();
    for file in [&saved, &moved, &lost] { fs::write(b.file(file), "{\"saved_by\":\"x\",\"chat\":{\"id\":\"half").unwrap(); }
    fs::write(backup_path(&b.file(&lost)), "").unwrap();
    fs::remove_file(b.file(&gone)).unwrap();
    // chats.json is as the move read it, so a chat that was never saved since is in it.
    b.start();
    assert_eq!(ids().len(), 6);
    assert_eq!(last(&saved), "one", "one save behind");
    assert_eq!(read_chat(&moved, |c| c.messages.len()), Some(was));
    assert_eq!(read_chat(&gone, |c| c.messages.len()), Some(4), "also when the file is missing");
    assert!(told("was damaged, so Progravity restored its last good copy") && told("was missing"));
    let aside = |id: &str| fs::read_dir(b.file(id).parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{id}.json.bad-"))).count();
    assert_eq!((aside(&saved), aside(&moved), aside(&lost)), (1, 1, 0));

    // No good copy: listed, with its title and its file, also when the index is lost.
    let title = chat_title(&lost).unwrap();
    for index in [true, false] {
        if !index { fs::remove_file(b.root().join("history/index.json")).unwrap(); fs::write(b.file(&lost), format!("{{\"chat\":{{\"id\":\"{lost}\",\"project\":\"{}\",\"title\":{},\"mess", id('p', 2), json!(title))).unwrap(); }
        b.start();
        let row = chat_summary(&lost).unwrap();
        assert_eq!((row.title, row.project), (title.clone(), id('p', 2)), "index: {index}");
        assert!(row.unread_file.unwrap().ends_with(&b.file(&lost).display().to_string()));
        assert!(chat_list().iter().any(|c| c["id"] == lost.as_str() && c["unread_file"].is_string()));
    }
    let bytes = fs::read(b.file(&lost)).unwrap();
    assert!(start_turn(Some(&lost), &[], None, &id('p', 2), "", Default::default(), None).unwrap_err().contains("could not be read"));
    assert_eq!(fs::read(b.file(&lost)).unwrap(), bytes, "left as it was");
    // The user takes it off the list: what is left of it stays beside.
    bin_chat(&lost).unwrap();
    b.start();
    assert!(!chat_exists(&lost) && aside(&lost) == 2, "the file and its copy");

    // Damaged while the app runs, and found when it is opened.
    save_index();
    let one = id('c', 3);
    say(&one, "first");
    say(&one, "second");
    DATA.lock().unwrap().as_mut().unwrap().1.held.clear();
    fs::write(b.file(&one), "").unwrap();
    assert_eq!(last(&one), "first");
    // A file that is there with a damaged chats.json behind it, and never saved: nothing to come back from.
    let other = id('c', 5);
    fs::write(b.path(), "{broken").unwrap();
    DATA.lock().unwrap().as_mut().unwrap().1.held.clear();
    fs::write(b.file(&other), "").unwrap();
    assert!(chat(&other).is_none() && chat_summary(&other).unwrap().unread_file.is_some());
}

#[test]
fn a_lost_or_old_index_costs_no_chat_and_a_lost_file_is_told() {
    let b = Bench::with(12, 4);
    b.start();
    say(&id('c', 0), "newest");
    organize_chat(&id('c', 2), |c| c.rename("Renamed")).unwrap();
    let list = || { let mut list = chat_list(); list.sort_by_key(|c| c["id"].to_string()); list };
    let (rows, chats) = (list(), all());
    let index = b.root().join("history/index.json");
    let good = fs::read(&index).unwrap();
    for (what, bytes) in [("missing", None), ("behind", Some(good.clone())), ("damaged", Some(b"{\"version\":".to_vec())), ("empty", Some(vec![])),
        ("of another version", Some(String::from_utf8(good).unwrap().replace(&format!("\"version\":\"{}\"", files::INDEX_SCHEMA), "\"version\":\"schema-99\"").replace("Chat 4", "Wrong").into_bytes()))]
    {
        match bytes { Some(bytes) => fs::write(&index, bytes).unwrap(), None => fs::remove_file(&index).unwrap() }
        b.start();
        same((list(), all()), (rows.clone(), chats.clone()), what);
    }
    // The index knows a chat whose file and copies are gone: it says so. A chat that was deleted is not missed.
    let (lost, deleted, erased) = (b.chat("Taken away", None), b.chat("Binned", None), b.chat("Erased", None));
    save_index();
    bin_chat(&deleted).unwrap();
    delete_chat(&erased).unwrap();
    fs::remove_file(b.file(&lost)).unwrap();
    b.start();
    assert!(chat_summary(&lost).unwrap().unread_file.unwrap().starts_with("The chat \"Taken away\" has no file any more."));
    assert!(!chat_exists(&deleted) && !chat_exists(&erased));
    bin_chat(&lost).unwrap();
    b.start();
    assert_eq!(ids().len(), 12);
}

#[test]
fn a_lost_list_of_projects_is_put_together_from_the_chats() {
    let b = Bench::with(10, 4);
    b.start();
    let file = b.root().join("history/projects.json");
    let project = add_project("/work/new one".into());
    // A damaged list comes back from its last good copy, which is one project behind.
    let new = start_turn(None, &[], None, &project.id, "In the newest project", Default::default(), None).unwrap();
    fs::write(&file, "{broken").unwrap();
    b.start();
    assert!(told("The file with your projects was damaged"));
    assert_eq!(super::project(&project.id).unwrap().path, "/work/new one", "its chat brings it back");
    NOTICES.with_borrow_mut(Vec::clear);
    for file in [&file, &backup_path(&file)] { fs::write(file, "{broken").unwrap(); }
    b.start();
    assert!(told("put the list together again from your chats"));
    for n in 0..5 { let p = super::project(&id('p', n)).unwrap(); assert_eq!((p.name, p.path), (format!("Project {n}"), format!("/work/{n}"))); }
    assert_eq!(chat_project(&new).unwrap(), project.id);
    assert_eq!(ids().len(), 11);
}

#[test]
fn a_full_disk_loses_nothing_that_was_said() {
    let b = Bench::with(20, 4);
    b.start();
    let (one, two) = (id('c', 0), id('c', 2));
    say(&two, "saved");
    refuse_saves_for_test(&b.path(), true);
    let turn = |id: Option<&str>| start_turn(id, &[], None, &id_of(id), "New", Default::default(), None);
    fn id_of(chat: Option<&str>) -> String { chat.and_then(chat_project).unwrap_or_else(|| id('p', 0)) }
    assert!(turn(None).is_err() && turn(Some(&two)).is_err());
    assert_eq!((ids().len(), last(&two).as_str()), (20, "saved"), "a message that is not saved is not sent");
    // A finished reply is kept in memory instead.
    refuse_saves_for_test(&b.path(), false);
    assert!(chat(&one).is_some());
    refuse_saves_for_test(&b.path(), true);
    let (_, saved) = update_chat_kept(&one, |c| { c.messages.push(Message { role: "gemini".into(), text: "the answer".into(), ..Default::default() }); Ok(()) }).unwrap();
    assert!(saved.is_err() && save_chats().is_err());
    refuse_saves_for_test(&b.path(), false);
    for n in 0..20 { chat(&id('c', n)); }
    assert!(held() <= HOLD + 1);
    assert_eq!(last(&one), "the answer", "it is not let go of before it is saved");
    // The next save of any chat takes it along.
    say(&two, "space again");
    b.start();
    assert_eq!((last(&one), last(&two)), ("the answer".into(), "space again".into()));
    refuse_saves_for_test(&b.path(), true);
    let _ = update_chat_kept(&one, |c| { c.title = "At the end".into(); Ok(()) }).unwrap();
    refuse_saves_for_test(&b.path(), false);
    close();
    b.start();
    assert_eq!(chat_title(&one).unwrap(), "At the end");
    assert!(!stale(b.root()), "the end of the app leaves a current index");
}

#[test]
fn chats_come_in_all_or_none() {
    let b = Bench::with(4, 4);
    b.start();
    let new: Vec<Chat> = (10..14).map(|n| { let mut c = chat(&id('c', 0)).unwrap(); c.id = id('c', n); c.project = "new project".into(); c }).collect();
    let project = || Project::new("new project".into(), "/work/new".into());
    fs::create_dir(b.file(&id('c', 12)).with_extension("tmp")).unwrap();
    assert!(add_chats([project()], new.clone()).is_err());
    assert_eq!((ids().len(), super::project("new project").is_none()), (4, true));
    assert_eq!(fs::read_dir(b.file("x").parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().path().is_file()).count(), 4);
    fs::remove_dir(b.file(&id('c', 12)).with_extension("tmp")).unwrap();
    add_chats([project()], new).unwrap();
    b.start();
    assert_eq!((ids().len(), super::project("new project").is_some()), (8, true));
}

#[test]
fn a_queue_that_is_saved_in_part_keeps_every_message() {
    let b = Bench::with(4, 4);
    b.start();
    let (one, two) = (id('c', 0), id('c', 2));
    let queue = |chat: &str, text: &str| update_chat_atomic(chat, |c| Ok(c.input.queue_for_test(text))).unwrap();
    let (first, second) = (queue(&one, "first"), queue(&two, "second"));
    let before = fs::read(b.file(&one)).unwrap();
    crate::chat::interaction::move_for_test(&two, &second, Some((&one, &first))).unwrap();
    fs::write(b.file(&one), before).unwrap();
    b.start();
    let texts = |id: &str| read_chat(id, |c| c.input.queued_texts().0).unwrap();
    assert_eq!((texts(&one), texts(&two)), (vec!["first".to_owned()], vec!["second".to_owned()]));
}

#[test]
fn two_ids_that_a_disk_takes_for_one_both_stay() {
    let b = bench();
    let chat = |id: &str, title: &str| json!({ "id": id, "project": "p", "title": title, "url": null, "updated": 1, "messages": [{ "role": "user", "text": title }] });
    let mut child = chat("childchat000", "Child");
    child["parent"] = json!("not/a name");
    fs::write(b.path(), json!({ "projects": [{ "id": "p", "name": "p", "path": "/p" }], "chats": [chat("SameSameSame", "One"), chat("samesamesame", "Two"), chat("SameSameSame", "Three"),
        chat("not/a name", "Four"), child] }).to_string()).unwrap();
    b.start();
    let titles = || { let mut t: Vec<_> = inspect_chats(|chats, _| chats.iter().map(|c| c.title.clone()).collect()); t.sort(); t };
    assert_eq!(titles(), ["Child", "Four", "One", "Three", "Two"]);
    let parent = super::chat("childchat000").unwrap().parent.unwrap();
    assert_eq!(chat_title(&parent).unwrap(), "Four");
    b.start();
    assert_eq!(titles().len(), 5);
}

#[test]
fn a_start_changes_nothing_in_a_chat_that_was_left_settled() {
    let receipt = |delivery: &str, evidence: &str| json!({ "mode": "ask", "input_sha256": "h", "delivery": delivery, "attempts": [{ "at_ms": 1, "mode": "ask", "model": null, "connector": "verified",
        "prompt_sha256": "h", "attachment_sha256": [], "conversation_path": null, "evidence": evidence }] });
    let mut seen = [0; 2];
    for done in [None, Some(5)] { for error in [None, Some("Stopped")] { for (delivery, evidence) in [("delivered", "reply"), ("pending", "clicked"), ("uncertain", "clicked"), ("not_sent", "not_sent"),
        ("marked_delivered", "clicked"), ("resent", "clicked")] { for more in [json!({}), json!({ "archived": true }), json!({ "parent": "p" }), json!({ "kept_paused": "r" }), json!({ "kept_paused": "gone" }),
        json!({ "input": { "queue": [], "steering": [], "paused": null, "request": { "id": "q", "reply": "r", "config": { "mode": null, "level": null }, "kind": "plan", "plan": "1. Go" } } })]
    {
        let mut raw = json!({ "id": "chat", "project": "p", "title": "t", "url": null, "updated": 1, "messages": [{ "role": "user", "text": "x" },
            { "role": "gemini", "id": "r", "done": done, "error": error, "tokens": 5, "receipt": receipt(delivery, evidence) }] });
        raw.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let mut chat: Chat = serde_json::from_value(raw).unwrap();
        chat.upgrade();
        let open = chat.left_open();
        seen[usize::from(open)] += 1;
        let before = serde_json::to_value(&chat).unwrap();
        chat.start_up();
        // A mark for a reply that is not cut off any more says nothing.
        let mut after = serde_json::to_value(&chat).unwrap();
        if let Some(mark) = more.get("kept_paused").filter(|_| !open) { after["kept_paused"] = mark.clone(); }
        if !open { assert_eq!(after, before); assert!(chat.interrupted.is_none()); }
    } } } }
    assert!(seen[0] > 20 && seen[1] > 20, "{seen:?}");
}

#[test]
fn many_threads_and_few_chats_in_memory_lose_no_change() {
    let b = Bench::with(30, 2);
    b.start();
    std::thread::scope(|scope| for t in 0..6 {
        scope.spawn(move || for i in 0..60 {
            let id = id('c', (i * 7 + t) % 30);
            update_chat(&id, |c| { c.recall_archived += 1; Ok(()) }).unwrap();
            if i % 10 == t { organize_chat(&self::id('c', 0), |c| { c.pinned = !c.pinned; Ok(()) }).unwrap(); }
            assert!(chat_list().len() > 10);
        });
    });
    assert!(held() <= HOLD);
    let count = || ids().iter().map(|id| chat(id).unwrap().recall_archived).sum::<u64>();
    let had: u64 = sample::history(30, 2, 400)["chats"].as_array().unwrap().iter().map(|c| c["recall_archived"].as_u64().unwrap_or(0)).sum();
    assert_eq!(count(), had + 6 * 60);
    b.start();
    assert_eq!(count(), had + 6 * 60);
}

#[test]
fn five_thousand_chats_start_from_the_index_alone() {
    let b = Bench::with(5000, 2);
    b.start();
    assert_eq!(ids().len(), 5000);
    let project = add_project("/work/0".into()).id;
    for _ in 0..3 { start_turn(None, &[], None, &project, "One more", Default::default(), None).unwrap(); }
    assert_eq!(ids().len(), 5003, "no chat makes room for another");
    assert!(!inspect_chats(crate::chat::interaction::ready_for_test));
    assert!(held() <= HOLD, "nothing here reads every chat");
    close();
    assert!(!stale(b.root()));
    let index = fs::metadata(b.root().join("history/index.json")).unwrap().len();
    assert!(index < 6_000_000, "{index}");
    b.start();
    assert_eq!((ids().len(), held()), (5003, 0));
}

// ---------- an older version in between ----------

/// What version 1.0.12 leaves of chats.json when it saves: it drops what it does not know.
fn older(path: &Path, change: impl FnOnce(&mut Vec<Value>)) {
    let mut saved: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("saved_by");
    let chats = saved["chats"].as_array_mut().unwrap();
    change(chats);
    for chat in chats.iter_mut() {
        for field in ["permission", "detached"] { chat.as_object_mut().unwrap().remove(field); }
        for m in chat["messages"].as_array_mut().unwrap() { for field in ["partial", "continued", "from_the_future"] { m.as_object_mut().unwrap().remove(field); } m["tokens"] = json!(7); }
    }
    std::thread::sleep(Duration::from_millis(5));
    fs::write(path, saved.to_string()).unwrap();
}

fn at<'a>(chats: &'a mut [Value], id: &str) -> &'a mut Value { chats.iter_mut().find(|c| c["id"] == id).unwrap() }
fn add(chat: &mut Value, text: &str) { chat["messages"].as_array_mut().unwrap().push(json!({ "role": "user", "text": text })); chat["updated"] = json!(now()); }

#[test]
fn what_an_older_version_did_comes_in_and_nothing_here_is_lost() {
    let b = Bench::with(24, 4);
    b.start();
    let c = |n| id('c', n);
    // Here: some chats go on, one is renamed, one is binned, one is erased, one is new.
    say(&c(0), "here");
    say(&c(4), "here too");
    organize_chat(&c(8), |c| { c.rename("Renamed here")?; c.choose_mode(crate::chat::Permission::Plan); Ok(()) }).unwrap();
    organize_chat(&c(12), |c| c.rename("Mine")).unwrap();
    for n in [16, 17] { bin_chat(&c(n)).unwrap(); }
    delete_chat(&c(20)).unwrap();
    let new = b.chat("Only here", None);
    update_chat(&c(2), |c| { c.permission = Some(crate::chat::Permission::Plan); Ok(()) }).unwrap();
    b.start();
    let newest = all();

    // Opened and closed there without a word: nothing happens here.
    older(&b.path(), |_| {});
    b.start();
    same(all(), newest, "opened there only");
    assert!(NOTICES.with_borrow(Vec::is_empty));

    older(&b.path(), |chats| {
        add(at(chats, &c(4)), "there");
        add(at(chats, &c(8)), "there, and only there");
        add(at(chats, &c(2)), "there in Auto");
        let mut input = crate::chat::interaction::Input::default();
        input.queue_for_test("next");
        at(chats, &c(2))["input"] = json!(input);
        at(chats, &c(6))["title"] = json!("Renamed there");
        at(chats, &c(12))["title"] = json!("Theirs");
        add(at(chats, &c(16)), "there, but binned here");
        add(at(chats, &c(20)), "there, but erased here");
        at(chats, &c(9))["messages"][0]["text"] = json!("rewritten there");
        chats.retain(|chat| chat["id"] != c(10).as_str());
        let mut fresh = at(chats, &c(0)).clone();
        fresh["id"] = json!("freshchat000");
        fresh["title"] = json!("New there");
        fresh["project"] = json!("p_there");
        chats.push(fresh);
    });
    let mut saved: Value = serde_json::from_slice(&fs::read(b.path()).unwrap()).unwrap();
    saved["projects"].as_array_mut().unwrap().push(json!({ "id": "p_there", "name": "There", "path": "/work/there" }));
    fs::write(b.path(), saved.to_string()).unwrap();
    let theirs = fs::read(b.path()).unwrap();
    b.start();
    let text = NOTICES.with_borrow(|n| n.last().unwrap().clone());
    assert!(text.starts_with("You used an older version of Progravity in between."), "{text}");

    let copies = |title: &str| inspect_chats(|chats, _| chats.iter().filter(|c| c.title.starts_with(title) && c.title.ends_with("(older version)")).map(|c| c.id.clone()).collect::<Vec<_>>());
    assert_eq!(last(&c(0)), "here", "not touched there");
    assert_eq!(last(&c(4)), "here too", "both went on: ours stays");
    let second = copies("Chat 4:");
    assert_eq!((second.len(), last(&second[0]).as_str()), (1, "there"), "and theirs is a second chat");
    let twin = chat(&second[0]).unwrap();
    assert!(twin.url.is_none() && twin.previous_urls.is_empty() && twin.detached.is_some(), "one conversation belongs to one chat");
    assert_eq!((last(&c(8)).as_str(), chat_title(&c(8)).as_deref()), ("there, and only there", Some("Renamed here")));
    assert_eq!(chat(&c(8)).unwrap().permission, Some(crate::chat::Permission::Plan), "the mode never gets looser");
    assert_eq!((last(&c(2)).as_str(), chat(&c(2)).unwrap().permission), ("there in Auto", Some(crate::chat::Permission::Plan)));
    assert_eq!(json!(chat(&c(2)).unwrap().input)["queue"][0]["config"]["permission"], "plan");
    assert_eq!(chat_title(&c(6)).as_deref(), Some("Renamed there"));
    assert_eq!(chat_title(&c(12)).as_deref(), Some("Mine"));
    assert_eq!(last(&c(20)), "there, but erased here", "what is new there comes back");
    assert!(!chat_exists(&c(16)) && last(&copies("Chat 16:")[0]) == "there, but binned here");
    assert_eq!(read_chat(&c(9), |c| c.messages[0].text.clone()).unwrap(), "rewritten there");
    assert!(chat_exists(&c(10)), "what was deleted there stays here");
    assert_eq!((chat_title("freshchat000").as_deref(), super::project("p_there").unwrap().path.as_str()), (Some("New there"), "/work/there"));
    assert_eq!(chat_title(&new).as_deref(), Some("Only here"));
    same(fs::read(b.path()).unwrap(), theirs, "their file is only read");

    // Once is enough, and a second round there counts from what is known now.
    let (count, chats) = (ids().len(), all());
    b.start();
    same((ids().len(), all()), (count, chats), "once is enough");
    older(&b.path(), |chats| add(at(chats, &c(4)), "there again"));
    b.start();
    assert_eq!((ids().len(), last(&c(4)).as_str()), (count + 1, "here too"));
}

#[test]
fn taking_in_can_be_cut_off_anywhere_and_done_again() {
    let b = Bench::with(12, 4);
    b.start();
    let c = |n| id('c', n);
    say(&c(0), "here");
    say(&c(7), "here");
    organize_chat(&c(4), |c| c.rename("Renamed here")).unwrap();
    older(&b.path(), |chats| for n in [0, 2, 4, 7] { add(at(chats, &c(n)), "there"); });
    // The last step, writing down what was seen, does not work: it is all done again at the next start.
    let record = b.root().join("history/moved.json");
    let before = fs::read(&record).unwrap();
    fs::create_dir(record.with_extension("tmp")).unwrap();
    b.start();
    assert!(told("tries again at the next start"));
    let (count, chats) = (ids().len(), all());
    assert_eq!(count, 14);
    same(fs::read(&record).unwrap(), before, "the record");
    fs::remove_dir(record.with_extension("tmp")).unwrap();
    b.start();
    same((ids().len(), all()), (count, chats), "no third chat");
    assert_eq!((chat_title(&c(4)).as_deref(), last(&c(4)).as_str()), (Some("Renamed here"), "there"));
    let twin = inspect_chats(|chats, _| chats.iter().find(|c| c.title.starts_with("Chat 0:") && c.title.ends_with("(older version)")).unwrap().id.clone());
    let twin = chat(&twin).unwrap();
    assert_eq!(crate::chat::recall::archived(b.root(), &twin, 2).unwrap().text, "older 2", "with its older messages");

    // The record is lost: chats here are newer, so nothing is doubled.
    fs::write(&record, "{broken").unwrap();
    b.start();
    assert_eq!(ids().len(), 14);
    // chats.json is damaged there: nothing is taken from it, and it is told.
    fs::write(b.path(), "{broken").unwrap();
    let _ = fs::remove_file(backup_path(&b.path()));
    b.start();
    assert!(told("could not be read, so it is not here yet"));
    assert_eq!(ids().len(), 14);
    // It was removed by the user: fine too.
    fs::remove_file(b.path()).unwrap();
    b.start();
    assert_eq!(ids().len(), 14);
}

#[test]
fn older_messages_and_pictures_outlive_what_the_older_version_removes() {
    use crate::chat::recall;
    let b = Bench::with(16, 4);
    let c = |n| id('c', n);
    let picture = |home: &str, id: &str| b.root().join(home).join("looks").join(id).join("pic.jpg");
    for n in [0, 14] { fs::create_dir_all(picture("", &c(n)).parent().unwrap()).unwrap(); fs::write(picture("", &c(n)), b"drawn").unwrap(); }
    fs::write(b.root().join("recall").join(c(0)).join("command-run1.txt"), "its output").unwrap();
    b.start();
    let older_text = |n: usize, i| recall::archived(b.root(), &chat(&c(n)).unwrap(), i).map(|m| m.text);
    let count = chat(&c(0)).unwrap().recall_archived;
    assert!(count > 1 && older_text(0, 0).unwrap() == "older 0", "read where they were");

    // A new one goes to the new place, where the older version does not clean up.
    recall::archive(b.root(), &c(0), count, &Message { role: "user".into(), text: "newer".into(), ..Default::default() }).unwrap();
    let kept = |id: &str, name: &str| b.root().join("history/recall").join(id).join(name);
    assert!(kept(&c(0), &format!("{count}.json")).is_file() && !b.root().join("recall").join(c(0)).join(format!("{count}.json")).exists());
    // What is there under a name already is newer, and what a copy that was cut off left goes.
    fs::write(kept(&c(0), "0.json"), r#"{"role":"user","text":"from here"}"#).unwrap();
    fs::write(kept(&c(0), "1.json.coming"), "{").unwrap();
    bring_beside();
    assert_eq!((older_text(0, 0).unwrap(), older_text(0, 1).unwrap()), ("from here".into(), "older 1".into()));
    let record = || serde_json::from_slice::<Value>(&fs::read(b.root().join("history/moved.json")).unwrap()).unwrap()["beside"] == true;
    assert!(record() && !kept(&c(0), "1.json.coming").exists());

    // The older version forgets a chat, with all it had beside it, and goes on with another.
    older(&b.path(), |chats| {
        chats.retain(|chat| chat["id"] != c(0).as_str());
        let chat = at(chats, &c(14));
        add(chat, "there");
        chat["recall_archived"] = json!(count + 1);
    });
    for home in ["recall", "looks"] { fs::remove_dir_all(b.root().join(home).join(c(0))).unwrap(); }
    fs::write(b.root().join("recall").join(c(14)).join(format!("{count}.json")), r#"{"role":"user","text":"left there"}"#).unwrap();
    // A save here that failed had put another under that number.
    fs::write(kept(&c(14), &format!("{count}.json")), r#"{"role":"user","text":"never saved"}"#).unwrap();
    b.start();
    assert!(!record(), "looked at again");
    bring_beside();
    assert_eq!((older_text(0, 1).unwrap(), older_text(14, count).unwrap()), ("older 1".into(), "left there".into()));
    assert_eq!(recall::output_by_id(b.root(), &c(0), "run1").unwrap(), "its output");
    assert!(picture("history", &c(0)).is_file() && picture("history", &c(14)).is_file());

    // Deleted for good, nothing of it stays on either side.
    delete_chat(&c(14)).unwrap();
    crate::vision::preview::remove_chat(b.root(), &c(14));
    for home in ["", "history"] { for part in ["recall", "looks"] { assert!(!b.root().join(home).join(part).join(c(14)).exists(), "{home}/{part}"); } }
}

// ---------- rare losses, one after the other ----------

fn let_go() { DATA.lock().unwrap().as_mut().unwrap().1.held.clear(); }

/// The index must not say what only memory has under the stamp of the chat's old file: the next start would believe
/// it, and a reply that was cut off would not be found.
#[test]
fn an_index_never_speaks_for_a_file_that_was_not_saved() {
    let b = Bench::with(4, 4);
    b.start();
    let (one, two) = (id('c', 2), id('c', 3));
    let project = chat_project(&one).unwrap();
    let reply = Message { role: "gemini".into(), id: "reply1".into(), receipt: Some(serde_json::from_value(serde_json::json!({ "mode": "ask", "input_sha256": "", "attempts": [], "delivery": "delivered" })).unwrap()), ..Default::default() };
    start_turn(Some(&one), &[], None, &project, "t", [Message { role: "user".into(), text: "do it".into(), ..Default::default() }, reply], None).unwrap();
    // Another program holds this one file (or the disk has room for small files only).
    fs::create_dir(b.file(&one).with_extension("tmp")).unwrap();
    let (_, saved) = update_chat_kept(&one, |c| { c.title = "Named in memory only".into(); let m = c.reply("reply1")?; m.text = "the answer".into(); m.done = Some(9); Ok(()) }).unwrap();
    assert!(saved.is_err());
    say(&two, "another chat is saved");
    close();
    fs::remove_dir(b.file(&one).with_extension("tmp")).unwrap();
    b.start();
    let file = read_chat(&one, |c| (c.title.clone(), c.messages.last().unwrap().done)).unwrap();
    let listed = chat_summary(&one).unwrap();
    assert_eq!(file.1, None, "the answer is lost with the app, as told");
    assert!(listed.interrupted, "so the start must list the reply as cut off");
    b.start();
    assert_eq!(chat_title(&one).unwrap(), file.0, "the list says what the file says");
}

/// A reader that looked the chat up a moment before it was deleted finds no file. That must not count as a loss: a
/// chat "restored" from chats.json would be back as it was at the move, and the next start would drop the bin's file.
#[test]
fn a_late_reader_brings_no_deleted_chat_back() {
    let b = Bench::with(4, 4);
    b.start();
    let one = id('c', 0);
    say(&one, "weeks of work");
    let_go();
    bin_chat(&one).unwrap();
    assert!(crate::chat::bin::holds(&one));
    // chat/search.rs `find` -> `glance`, or `ready`: the row was there when they looked, the file is read after.
    assert!(files::look(&files::folder(b.root()), &one).is_ok_and(|found| found.is_none()));
    assert!(glance(&one, |_| ()).is_none() && read_chat(&one, |_| ()).is_none());
    b.start();
    assert!(!chat_exists(&one), "deleted, but in the list again");
    assert!(crate::chat::bin::holds(&one), "and gone from the bin with everything since the move");
}

/// While the chats are still in chats.json (the move failed), memory is all there is of them for the next save.
#[test]
fn the_tending_thread_never_lets_go_of_chats_in_chats_json() {
    let b = Bench::with(12, 4);
    *moving::CRASH.lock().unwrap() = Some(("name".into(), false));
    b.start();
    assert!(!files::folder(b.root()).exists());
    let old = Instant::now().checked_sub(HOLD_FOR * 2).expect("the machine runs longer than that");
    DATA.lock().unwrap().as_mut().unwrap().1.held.values_mut().for_each(|s| s.used = old);
    tend::start();
    std::thread::sleep(Duration::from_millis(100));
    // A condvar may wake by itself (std::sync::Condvar::wait says so); this stands for that.
    tend::poke();
    std::thread::sleep(Duration::from_millis(300));
    let project = add_project("/work/0".into()).id;
    start_turn(None, &[], None, &project, "New", Default::default(), None).unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(b.path()).unwrap()).unwrap();
    assert_eq!(saved["chats"].as_array().unwrap().len(), 13);
}

/// A chat whose file was damaged while the app runs, and that is deleted before anyone opened it.
#[test]
fn a_damaged_chat_that_is_deleted_leaves_its_file_or_is_in_the_bin() {
    let b = Bench::with(4, 4);
    b.start();
    let one = id('c', 0);
    say(&one, "first");
    say(&one, "second");
    let_go();
    let text = fs::read_to_string(b.file(&one)).unwrap();
    for path in [b.file(&one), backup_path(&b.file(&one))] { fs::write(path, &text[..text.len() - 20]).unwrap(); }
    bin_chat(&one).unwrap();
    let left = fs::read_dir(b.file(&one).parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&one)).count();
    assert!(crate::chat::bin::holds(&one) || left > 0, "nothing of it is left, and nobody said so");
}

/// A chat that came back from the bin has a last good copy at once, so what is restored is never its state at the move.
#[test]
fn a_chat_back_from_the_bin_is_not_restored_from_before_the_move() {
    let b = Bench::with(4, 4);
    b.start();
    let one = id('c', 0);
    for n in 0..30 { say(&one, &format!("message {n}")); }
    bin_chat(&one).unwrap();
    crate::chat::bin::restore(std::slice::from_ref(&one)).unwrap();
    let_go();
    fs::write(b.file(&one), "").unwrap();
    let now = read_chat(&one, |c| c.messages.len());
    assert!(now.is_none_or(|n| n > 30) || !told("The newest change may be missing"), "30 messages are gone: {now:?}");
}

/// A chat with a reply under way stays in memory, however long the reply waits and whatever else is opened, so its
/// answer has a place when another program holds the file at that moment.
#[test]
fn a_chat_with_a_reply_under_way_is_never_let_go_of() {
    let b = Bench::with(4, 4);
    b.start();
    let one = id('c', 0);
    let project = chat_project(&one).unwrap();
    start_turn(Some(&one), &[], None, &project, "t", [Message { role: "user".into(), text: "do it".into(), ..Default::default() },
        Message { role: "gemini".into(), id: "reply1".into(), receipt: Some(serde_json::from_value(serde_json::json!({ "mode": "ask", "input_sha256": "", "attempts": [], "delivery": "delivered" })).unwrap()), ..Default::default() }], None).unwrap();
    for n in 0..20 { chat(&id('c', n)); }
    for slot in DATA.lock().unwrap().as_mut().unwrap().1.held.values_mut() { slot.used = Instant::now().checked_sub(HOLD_FOR * 2).unwrap(); }
    DATA.lock().unwrap().as_mut().unwrap().1.let_go(Instant::now());
    assert_eq!(DATA.lock().unwrap().as_ref().unwrap().1.held.keys().collect::<Vec<_>>(), [&one], "all others are let go of");
    // Another program holds the file (here: a second name, which every reader refuses).
    let other = b.root().join("held");
    fs::hard_link(b.file(&one), &other).unwrap();
    let end = |text: &str| update_chat_kept(&one, |c| { let m = c.reply("reply1")?; m.text = text.into(); m.done = Some(9); Ok(()) });
    let result = end("an answer of 20 minutes");
    fs::remove_file(other).unwrap();
    assert!(result.is_ok(), "not even in memory: {:?}", result.err());
    assert_eq!(last(&one), "an answer of 20 minutes");
}

/// A damaged chat that is deleted leaves its file, as the window says, and what stands beside it stays too.
#[test]
fn what_stands_beside_a_damaged_chat_stays_with_its_file() {
    let b = Bench::with(16, 4);
    let one = id('c', 14);
    b.start();
    say(&one, "x");
    say(&one, "y");
    for path in [b.file(&one), backup_path(&b.file(&one))] { fs::write(path, "{").unwrap(); }
    b.start();
    assert!(chat_summary(&one).unwrap().unread_file.is_some());
    bin_chat(&one).unwrap();
    assert!(leavings_kept(&one), "every clean-up (recall::sweep, preview::sweep, checkpoints::sweep) removes what is not kept");
}

/// The list of projects is made again once, not at every start.
#[test]
fn a_lost_list_of_projects_is_told_once() {
    let b = Bench::with(4, 4);
    b.start();
    let file = files::folder(b.root()).join("projects.json");
    for file in [&file, &backup_path(&file)] { fs::write(file, "{broken").unwrap(); }
    b.start();
    assert!(told("put the list together again from your chats"));
    NOTICES.with_borrow_mut(Vec::clear);
    b.start();
    assert!(!told("put the list together again from your chats"), "again");
}

/// Without moved.json a chat that was deleted for good would look like one that an older version added.
#[test]
fn a_lost_record_brings_no_erased_chat_back() {
    let b = Bench::with(6, 4);
    b.start();
    let one = id('c', 0);
    delete_chat(&one).unwrap();
    b.start();
    assert!(!chat_exists(&one));
    fs::write(files::folder(b.root()).join("moved.json"), "").unwrap();
    b.start();
    assert!(!chat_exists(&one), "{:?}", NOTICES.with_borrow(|n| n.last().cloned()));
}

#[test]
fn flushed_steps_survive_a_torn_tail_and_replay_only_once() {
    use std::io::Write;
    let b = Bench::with(1, 2);
    b.start();
    let id = id('c', 0);
    let msg = chat(&id).unwrap().messages[1].id.clone();
    update_chat(&id, |c| { c.messages[1].done = None; Ok(()) }).unwrap();
    let path = b.file(&id);
    let base = fs::read(&path).unwrap();
    add_step(&id, &msg, json!({"name":"glob","ok":true}), 11, None).unwrap();
    assert!(fs::read(&path).unwrap() == base);
    let log = path.with_extension("running.jsonl");
    let line = fs::read(&log).unwrap();
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"{").unwrap();
    b.start();
    assert_eq!(chat(&id).unwrap().messages[1].tools.len(), 3);
    update_chat(&id, |c| { c.messages[1].done = Some(3); Ok(()) }).unwrap();
    assert!(!log.exists());
    fs::write(log, line).unwrap();
    b.start();
    assert_eq!(chat(&id).unwrap().messages[1].tools.len(), 3);
}

#[test]
fn heavy_replies_move_to_recall_before_the_count_limit() {
    let b = Bench::with(1, 200);
    b.start();
    let id = id('c', 0);
    let mut c = chat(&id).unwrap();
    for msg in c.messages.iter_mut().filter(|m| m.role == "gemini") {
        msg.tools = vec![json!({"name":"exec_command","detail":"x".repeat(600)});60];
    }
    trim_messages(&b.path(), &mut c).unwrap();
    assert!(c.messages.len() >= 20 && files::encode(&c, &[]).unwrap().len() < 2*1024*1024);
    for i in 3..c.recall_archived { assert!(crate::chat::recall::archived(b.root(), &c, i).is_some()); }
}

#[test]
fn a_newer_chat_survives_the_first_save() {
    let b = Bench::with(1, 2);
    b.start();
    let id = id('c',0);
    let path = b.file(&id);
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["saved_by"] = json!("9.9.9");
    data["chat"]["future"] = json!("keep this");
    data["chat"]["messages"][1]["apart"] = json!({"state":"future"});
    fs::write(&path, data.to_string()).unwrap();
    b.start();
    say(&id, "later");
    assert_eq!(fs::read_to_string(path.with_extension("json.before-9.9.9")).unwrap(),data.to_string());
}

#[test]
fn a_damaged_step_keeps_the_chat_and_every_earlier_step() {
    let b = Bench::with(1,2);
    b.start();
    let id = id('c',0);
    let msg = chat(&id).unwrap().messages[1].id.clone();
    update_chat(&id, |c| { c.messages[1].done = None; Ok(()) }).unwrap();
    for i in 0..2 { add_step(&id,&msg,json!({"name":"glob","i":i}),1,None).unwrap(); }
    let log = b.file(&id).with_extension("running.jsonl");
    let good = fs::read_to_string(&log).unwrap();
    let damaged = good.replacen('\n',"\n{broken}\n",1);
    fs::write(&log,&damaged).unwrap();
    b.start();
    assert_eq!(chat(&id).unwrap().messages[1].tools.len(),3);
    assert_eq!(fs::read_to_string(log.with_extension("jsonl.bad")).unwrap(),damaged);
    assert!(!log.exists());
    b.start();
    assert_eq!(chat(&id).unwrap().messages[1].tools.len(),3);
}
