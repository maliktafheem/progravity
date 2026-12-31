#![allow(clippy::await_holding_lock)]
use super::*;

fn problem(line: u64, message: &str, text: &str) -> Problem { Problem { line, message: message.into(), text: text.into() } }
fn write(root: &Path, name: &str, text: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn only_what_the_edit_brought_is_new() {
    let known = [problem(3, "no such name", "foo();"), problem(9, "wrong type", "let a = 1;")];
    // One moved, one went, one came twice.
    let now = [problem(5, "no such name", "foo();"), problem(6, "no such name", "foo();"), problem(7, "wrong type", "let b = 1;")];
    assert_eq!(fresh(&known, &now), now[1..]);
    assert!(fresh(&known, &known).is_empty());
    let found = |left, fixed, files| Found { left, fixed, files };
    let root = Path::new("/p");
    assert_eq!(say(&found(2, false, vec![(root.join("a.ts"), vec![])]), "TypeScript", root), None, "old errors alone are no news");
    assert_eq!(say(&found(0, true, vec![(root.join("a.ts"), vec![])]), "TypeScript", root).unwrap(), "TypeScript: no errors left in this file.");
    let text = say(&found(1, false, vec![(root.join("src/a.ts"), now[2..].to_vec()), (root.join("b.ts"), vec![known[0].clone(); 12])]), "TypeScript", root).unwrap();
    assert!(text.starts_with("TypeScript finds 13 new errors after this edit. Fix them") && text.contains("src/a.ts:7 wrong type\nb.ts:3 no such name"), "{text}");
    assert!(text.ends_with("and 3 more\n1 older error is still in this file."), "{text}");
}

#[test]
fn a_server_of_the_project_runs_only_as_the_user_allowed_it() {
    let dir = crate::test_dir::test_dir();
    let root = dir.path().canonicalize().unwrap();
    let file = write(&root, "ui/src/a.ts", "let a = 1;");
    let ts = &LANGUAGES[0];
    assert!(matches!(server(ts, &file, &root), Err(Missing::Setup)), "a script without any setup");
    let system = match std::env::consts::OS { "windows" => "win32", "macos" => "darwin", other => other };
    write(&root, "ui/node_modules/typescript/package.json", "{}");
    let program = write(&root, &format!("ui/node_modules/@typescript/typescript-{system}-x64/lib/{}", exe("tsc")), "one");
    let found = server(ts, &file, &root).ok().unwrap();
    assert_eq!((found.program.clone(), found.home.clone()), (program.clone(), root.join("ui")));
    assert!(!may_run(&found, &Allowed::default()));
    let allowed = allow(&root).unwrap();
    assert_eq!(allowed.programs.len(), 1);
    assert!(may_run(&found, &allowed));
    let state = |allowed| shown(&root, allowed).iter().map(|l| (l.name, l.state)).collect::<Vec<_>>();
    assert_eq!((state(None), state(Some(&allowed))), (vec![("TypeScript", "found")], vec![("TypeScript", "found")]));
    // Another program in its place does not run.
    std::fs::write(&program, "two").unwrap();
    assert!(!may_run(&found, &allowed));
    assert_eq!(state(Some(&allowed)), [("TypeScript", "changed")]);
    // Languages without a project of their own are left out, and a file of no known language has no server.
    write(&root, "tool.rs", "fn main() {}");
    write(&root, "main.c", "int main;");
    assert_eq!(state(None), [("TypeScript", "found")]);
    assert!(language(Path::new("a.txt")).is_none() && language(Path::new("Makefile")).is_none());
}

#[test]
fn the_disk_tells_what_changed_besides_the_edits() {
    let dir = crate::test_dir::test_dir();
    let root = dir.path().canonicalize().unwrap();
    let (a, b) = (write(&root, "src/a.ts", "1"), write(&root, "src/b.ts", "1"));
    write(&root, "node_modules/x/index.d.ts", "1");
    write(&root, "notes.md", "1");
    let ts = &LANGUAGES[0];
    let before = Tree::read(&root, ts);
    assert_eq!(before.files.len(), 2);
    std::fs::write(&a, "22").unwrap();
    std::fs::remove_file(&b).unwrap();
    let c = write(&root, "src/c.ts", "1");
    let now = Tree::read(&root, ts);
    let mut events = before.changed(&now).unwrap();
    events.sort();
    assert_eq!(events, [(a, 2), (b, 3), (c, 1)]);
    // Packages were installed: the server starts anew.
    write(&root, "node_modules/.package-lock.json", "{}");
    assert!(now.changed(&Tree::read(&root, ts)).is_none());
}

/// A server in a few lines of Node: every "BAD" in a file is an error on its line. With `pull` it answers when asked.
const SERVER: &str = r#"
const pull = process.argv[2] === 'pull', docs = new Map(); let left = Buffer.alloc(0);
const send = m => { const b = JSON.stringify({ jsonrpc: '2.0', ...m }); process.stdout.write(`Content-Length: ${Buffer.byteLength(b)}\r\n\r\n${b}`); };
const look = text => text.split('\n').flatMap((l, line) => l.includes('BAD') ? [{ range: { start: { line, character: 0 }, end: { line, character: 1 } }, severity: 1, code: 7, message: 'this is\n bad' },
  { range: { start: { line, character: 0 }, end: { line, character: 1 } }, severity: 2, message: 'a warning' }] : []);
const got = m => {
  const doc = m.params?.textDocument;
  if (m.method === 'initialize') send({ id: m.id, result: { capabilities: pull ? { diagnosticProvider: {} } : {} } });
  if (m.method === 'initialized') send({ id: 'q', method: 'workspace/configuration', params: { items: [{ section: 'x' }] } });
  if (m.method === 'textDocument/didOpen') docs.set(doc.uri, doc.text);
  if (m.method === 'textDocument/didChange') docs.set(doc.uri, m.params.contentChanges[0].text);
  if (/did(Open|Change)$/.test(m.method) && !pull) setTimeout(() => send({ method: 'textDocument/publishDiagnostics', params: { uri: doc.uri, version: doc.version, diagnostics: look(docs.get(doc.uri)) } }), docs.get(doc.uri).includes('SLOW') ? 4000 : 20);
  if (m.method === 'textDocument/diagnostic') send({ id: m.id, result: { kind: 'full', items: look(docs.get(doc.uri)) } });
};
process.stdin.on('data', d => { left = Buffer.concat([left, d]);
  for (;;) { const at = left.indexOf('\r\n\r\n'); if (at < 0) return; const n = +/length: (\d+)/i.exec(left.subarray(0, at))[1];
    if (left.length < at + 4 + n) return; got(JSON.parse(left.subarray(at + 4, at + 4 + n))); left = left.subarray(at + 4 + n); } });
"#;

fn node(root: &Path, how: &str) -> Option<Server> {
    let script = write(root, "server.cjs", SERVER);
    let node = std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe("node"))).find(|p| p.is_file())?;
    Some(Server { language: &LANGUAGES[0], program: node, args: vec![crate::browse::display_path(&script), how.into()], home: root.to_owned(), own: None })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_tells_what_an_edit_broke() {
    let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    let root = dir.path().canonicalize().unwrap();
    store::load(root.join("chats.json")).unwrap();
    for how in ["pull", "push"] {
        let slot = Slot::default();
        let edit = |before: Option<&str>, after: &str| Edit { path: write(&root, "a.ts", after), kind: "typescript", before: before.map(str::to_owned), after: after.into(), chat: "c".into() };
        let look = async |edit: Edit| {
            // Without Node on this computer there is nothing to talk to.
            let server = node(&root, how)?;
            let found = run(&slot, server, &edit, &Allowed::default()).await.unwrap();
            Some((say(&found, "TypeScript", &root), found.left))
        };
        let Some(first) = look(edit(Some("BAD old\nfine"), "BAD old\nBAD new")).await else { return };
        assert_eq!(first.0.as_deref(), Some("TypeScript finds 1 new error after this edit. Fix it, unless one of your next edits does.\na.ts:2 this is bad (7)\n1 older error is still in this file."), "{how}");
        assert_eq!(look(edit(Some("BAD old\nBAD new"), "x\nBAD old\nBAD new")).await.unwrap(), (None, 2), "{how}: they only moved");
        assert_eq!(look(edit(Some("x\nBAD old\nBAD new"), "fine")).await.unwrap().0.as_deref(), Some("TypeScript: no errors left in this file."), "{how}");
        // Changed by someone else in between: what stood there before the edit is no news.
        assert_eq!(look(edit(Some("BAD of the user"), "BAD of the user\nmore")).await.unwrap(), (None, 1), "{how}");
        stop(&slot);
        // The next edit starts it again.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(look(edit(None, "BAD")).await.unwrap().1, 0, "{how}");
        write(&root, "a.ts", "fixed outside");
        look(Edit { path: write(&root, "b.ts", "fine"), kind:"typescript", before:None, after:"fine".into(), chat:"c".into() }).await.unwrap();
        assert!(slot.client.lock().await.as_ref().unwrap().docs.iter().all(|d| !d.path.ends_with("a.ts")));
        stop(&slot);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}

/// The whole way with the TypeScript of this repository's own window, where it is installed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typescript_itself_tells_gemini_after_an_edit() {
    let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_dir::test_dir();
    store::load(dir.path().join("chats.json")).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui").canonicalize().unwrap();
    if typescript(&root.join("node_modules")).is_none() { return; }
    let project = store::add_project(root.display().to_string()).id;
    let chat = store::start_turn(None, &[], None, &project, "Begin", Default::default(), None).unwrap();
    let (file, dir) = (root.join("src/pastes.ts"), root.join("src/logic.ts"));
    let text = std::fs::read_to_string(&file).unwrap();
    let broken = format!("{text}\nexport const oops: number = 'x';\n");
    let scope = Scope { project: project.clone(), root: root.clone(), chat: chat.clone(), mode: crate::chat::Permission::Auto };
    let due = || Instant::now() + Duration::from_secs(60);
    // Off: nothing is noted, and nothing runs.
    wrote(&chat, &file, Some(&text), &broken);
    let mut result = json!({ "path": "src/pastes.ts" });
    after(&scope, due(), &mut result).await;
    assert_eq!(result, json!({ "path": "src/pastes.ts" }));
    store::set_type_errors(&project, Some(allow(&root).unwrap())).unwrap();
    wrote(&chat, &file, Some(&text), &broken);
    after(&scope, due(), &mut result).await;
    let told = result["type_errors"].as_str().unwrap_or_default().to_owned();
    assert!(told.starts_with("TypeScript finds 1 new error") && told.contains("Type 'string' is not assignable to type 'number'. (2322)"), "{told}");
    // A name that another open file uses: that file breaks.
    let user = std::fs::read_to_string(&dir).unwrap();
    wrote(&chat, &dir, Some(&user), &format!("{user}\nimport {{ oops }} from './pastes';\nexport const fine = oops;\n"));
    let mut result = json!({});
    after(&scope, due(), &mut result).await;
    assert_eq!(result, json!({}));
    wrote(&chat, &file, Some(&broken), &text);
    after(&scope, due(), &mut result).await;
    let told = result["type_errors"].as_str().unwrap_or_default().to_owned();
    assert!(told.contains("src/logic.ts:") && told.contains("oops"), "{told}");
    let_go(&root);
    assert!(LIVE.lock().unwrap().is_empty());
    store::set_type_errors(&project, None).unwrap();
}
