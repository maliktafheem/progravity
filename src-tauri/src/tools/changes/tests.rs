use super::*;
use crate::tools::{arguments, call, ROOT};

type Before = Box<dyn FnMut(&Path)>;
thread_local! { static BEFORE: std::cell::RefCell<Option<Before>> = const { std::cell::RefCell::new(None) }; }
/// What a test does just before a file is written.
pub(super) fn before(file: &Path) { BEFORE.with(|b| if let Some(hook) = b.borrow_mut().as_mut() { hook(file) }); }

struct Folder(crate::test_dir::TestDir);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = crate::test_dir::test_dir();
        for (path, text) in files { std::fs::write(dir.path().join(path), text).unwrap(); }
        Self(dir)
    }
    fn read(&self, path: &str) -> String { std::fs::read_to_string(self.0.path().join(path)).unwrap_or_else(|e| format!("{:?}", e.kind())) }
    async fn edit(&self, files: Value) -> Result<Value, String> {
        let args = json!({ "files": files });
        arguments::check("edit_file", &args)?;
        let root = self.0.path().canonicalize().unwrap();
        OWNER.scope(format!("changes-{}", root.display()), ROOT.scope(root, async { call("edit_file", &args).await })).await
    }
}

fn swap(path: &str, old: &str, new: &str) -> Value { json!({ "path": path, "old_string": old, "new_string": new }) }

#[tokio::test]
async fn one_call_changes_several_files_and_makes_new_ones() {
    let dir = Folder::new(&[("a.txt", "one\n"), ("b.txt", "x\r\ny\r\n")]);
    let files = json!([
        swap("a.txt", "one", "one, twice"),
        { "path": "b.txt", "edits": [{ "old_string": "x", "new_string": "X" }, { "old_string": "y", "new_string": "Y\nZ" }] },
        { "path": "new/deep/c.txt", "content": "made\n" },
    ]);
    let result = dir.edit(files.clone()).await.unwrap();
    assert_eq!((dir.read("a.txt").as_str(), dir.read("b.txt").as_str(), dir.read("new/deep/c.txt").as_str()), ("one, twice\n", "X\r\nY\r\nZ\r\n", "made\n"));
    assert_eq!(result["files"][1]["replaced"], 2);
    assert!(result["files"][2]["created"] == true && result["files"][0]["diff"].as_str().unwrap().contains("+one, twice"), "{result}");
    // Gemini sends the same call again when it did not hear the answer.
    let again = dir.edit(files).await.unwrap();
    assert!(again["files"].as_array().unwrap().iter().all(|f| f["note"].is_string() && f.get("diff").is_none()), "{again}");
    assert_eq!(dir.read("a.txt"), "one, twice\n");
}

#[tokio::test]
async fn one_wrong_file_leaves_every_file_as_it_was() {
    let dir = Folder::new(&[("a.txt", "one\n"), ("b.txt", "two two\n")]);
    let first = || swap("a.txt", "one", "1");
    for (last, why) in [
        (swap("b.txt", "three", "3"), "b.txt: Edit 1: "),
        (swap("b.txt", "two", "2"), "2 times"),
        (swap("gone.txt", "x", "y"), "gone.txt: "),
        (json!({ "path": "b.txt", "content": "whole" }), "exists already"),
        (json!({ "path": "../c.txt", "content": "outside" }), "../c.txt: "),
        (json!({ "path": ".agents/ignore", "content": "" }), "owner's"),
        (swap("a.txt", "one", "uno"), "listed twice"),
    ] {
        let error = dir.edit(json!([first(), { "path": "sub/new.txt", "content": "n" }, last])).await.unwrap_err();
        assert!(error.contains(why) && error.ends_with("No file was changed."), "{why}: {error}");
        assert_eq!((dir.read("a.txt").as_str(), dir.read("b.txt").as_str()), ("one\n", "two two\n"));
        assert!(!dir.0.path().join("sub").exists());
    }
    // These never reach a file, nor the user's question.
    for (files, why) in [
        (json!([]), "1 to 20 files"),
        (json!((0..=MAX_FILES).map(|i| json!({ "path": format!("{i}"), "content": "" })).collect::<Vec<_>>()), "1 to 20 files"),
        (json!([{ "content": "x" }]), "File 1: path"),
        (json!([{ "path": "c.txt" }]), "c.txt: "),
        (json!([{ "path": "c.txt", "content": "x", "old_string": "a", "new_string": "b" }]), "not both"),
        (json!([{ "path": "c.txt", "content": 5 }]), "must be text"),
    ] {
        let error = arguments::check("edit_file", &json!({ "files": files })).unwrap_err();
        assert!(error.contains(why), "{why}: {error}");
    }
    assert!(arguments::check("edit_file", &json!({ "path": "a.txt", "files": [first()] })).unwrap_err().contains("either path"));
}

#[tokio::test]
async fn a_write_that_fails_takes_the_earlier_ones_back() {
    let dir = Folder::new(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let files = || json!([swap("a.txt", "one", "1"), { "path": "sub/new.txt", "content": "n" }, swap("b.txt", "two", "2")]);
    // Another program saves b.txt just as it is its turn.
    BEFORE.with(|b| *b.borrow_mut() = Some(Box::new(|file| if file.ends_with("b.txt") {
        std::fs::rename(file, file.with_extension("old")).unwrap();
        std::fs::write(file, "mine\n").unwrap();
    })));
    let error = dir.edit(files()).await.unwrap_err();
    BEFORE.with(|b| *b.borrow_mut() = None);
    assert!(error.starts_with("b.txt: ") && error.contains("look at b.txt again"), "{error}");
    assert_eq!((dir.read("a.txt").as_str(), dir.read("b.txt").as_str()), ("one\n", "mine\n"));
    assert!(!dir.0.path().join("sub").exists());
    // Nothing of that call counts as done.
    std::fs::write(dir.0.path().join("b.txt"), "two\n").unwrap();
    assert!(dir.edit(files()).await.unwrap()["files"][0]["replaced"] == 1 && dir.read("a.txt") == "1\n");
}

#[test]
fn a_call_for_several_files_reads_as_calls_for_one() {
    let args = json!({ "files": [swap("a.rs", "x", "y"), { "path": "b.rs", "content": "text" }, { "path": "c.rs", "edits": [] }, { "path": "d.rs", "edits": [] }] });
    let calls = as_single_calls("edit_file", &args);
    assert_eq!(calls.iter().map(|(tool, args)| (*tool, args["path"].as_str().unwrap())).collect::<Vec<_>>(),
        [("edit_file", "a.rs"), ("write_file", "b.rs"), ("edit_file", "c.rs"), ("edit_file", "d.rs")]);
    assert!(makes_files("edit_file", &args) && !makes_files("edit_file", &swap("a.rs", "x", "y")));
    assert_eq!(without_text(&args)["files"][1], json!({ "path": "b.rs" }));
    assert_eq!((names(&args).as_str(), names(&swap("a.rs", "x", "y")).as_str()), ("a.rs, b.rs and 2 more", "a.rs"));
    assert_eq!(as_single_calls("read_many_files", &args).len(), 1);

    let step = json!({ "name": "edit_file", "ok": true, "args": without_text(&args), "files": [{ "path": "a.rs", "summary": "+1 −1", "detail": "d" }] });
    assert_eq!(edited(&step).iter().map(|f| (&*f.path, f.summary, f.detail)).collect::<Vec<_>>(), [("a.rs", "+1 −1", "d")]);
    let mut failed = step.clone();
    failed["ok"] = json!(false);
    assert!(edited(&failed).is_empty());
}

#[tokio::test]
async fn every_miss_names_its_edit_and_shows_the_difference() {
    let text = (1..=30).map(|n| format!("line {n}\n")).collect::<String>();
    let dir = Folder::new(&[("a", &text), ("b","original")]);
    let error = dir.edit(json!([{"path":"a","edits":[
        {"old_string":text.replace("line 20","wrong"),"new_string":"x"},
        {"old_string":"missing","new_string":"y"}]}, swap("b","original","changed")])).await.unwrap_err();
    for s in ["Edit 1", "line 20", "wrong", "Edit 2", "No file was changed."] { assert!(error.contains(s), "{error}"); }
    assert_eq!(dir.read("b"), "original");
}
