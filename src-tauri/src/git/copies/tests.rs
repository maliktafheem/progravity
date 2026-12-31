use super::*;
use crate::git::tests::{fixture, Scratch};

struct Project { files: Scratch, data: crate::test_dir::TestDir }
impl Project {
    async fn new() -> Self {
        let files = Scratch::new();
        files.init().await;
        files.write(".gitignore", "node_modules/\nout/\n.env.test\n.agents/\n");
        files.write("a.txt", "one\ntwo\nthree\nfour\nfive\n");
        files.write("b.txt", "b\n");
        files.write("gone.txt", "gone\n");
        fixture(&files.0, &["add", "-A"]).await;
        fixture(&files.0, &["commit", "-qm", "First"]).await;
        Self { files, data: crate::test_dir::test_dir() }
    }
    fn dir(&self) -> &Path { &self.files.0 }
    async fn copy(&self, name: &str) -> ChatWorktree { make(self.dir(), self.data.path(), "project", name).await.unwrap() }
    fn read(&self, path: &str) -> String { fs::read_to_string(self.dir().join(path)).unwrap_or_else(|_| "(none)".into()) }
    async fn remove(&self, copy: &ChatWorktree) { remove(Some(self.dir()), Path::new(&copy.root)).await.unwrap(); }
}
fn write(copy: &ChatWorktree, path: &str, text: &str) {
    let path = Path::new(&copy.path).join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}
fn text(copy: &ChatWorktree, path: &str) -> String { fs::read_to_string(Path::new(&copy.path).join(path)).unwrap_or_else(|_| "(none)".into()) }
/// The changes as `path: text`, or `path: (none)` for a file that goes.
fn shown(came: Came) -> (Vec<String>, Vec<String>) {
    match came {
        Came::Files { changes, left } => (changes.into_iter().map(|c| format!("{}: {}", c.path, c.new.map_or("(none)".into(), |b| String::from_utf8(b).unwrap()))).collect(), left),
        Came::Branch { name, open } => panic!("on {name}, open: {open}"),
        Came::Clash(clash) => panic!("clash in {:?}", clash.files),
    }
}
fn clash(came: Came) -> Clash { match came { Came::Clash(clash) => clash, other => panic!("{:?}", shown(other)) } }

#[tokio::test]
async fn a_copy_has_the_files_as_they_are_now_and_its_changes_come_back() {
    let p = Project::new().await;
    p.files.write("a.txt", "one\ntwo\nthree\nfour\nfive changed\n");
    p.files.write("new.txt", "not committed\n");
    fs::create_dir_all(p.dir().join("node_modules/left-pad")).unwrap();
    p.files.write("node_modules/left-pad/index.js", "x");
    fs::create_dir_all(p.dir().join("out")).unwrap();
    p.files.write("out/built.js", "x");
    fs::create_dir_all(p.dir().join(".agents")).unwrap();
    p.files.write(".agents/ignore", "secret\n");
    p.files.write(".env.test", "KEY=1\n");
    p.files.write(".worktreeinclude", ".env.test\n");
    fixture(p.dir(), &["add", "b.txt", "new.txt"]).await;
    let staged = fixture(p.dir(), &["status", "--porcelain"]).await;

    let copy = p.copy("copy1").await;
    assert_eq!((text(&copy, "a.txt"), text(&copy, "new.txt")), (p.read("a.txt"), "not committed\n".into()));
    assert_eq!((text(&copy, ".env.test"), text(&copy, ".agents/ignore"), text(&copy, "out/built.js")), ("KEY=1\n".into(), "secret\n".into(), "(none)".into()));
    assert_eq!(text(&copy, "node_modules/left-pad/index.js"), "x", "the packages are there");
    let status = fixture(Path::new(&copy.root), &["status", "--porcelain", "--", "a.txt", "new.txt"]).await;
    assert_eq!(status, " M a.txt\n?? new.txt", "what was not committed shows as such");
    assert_eq!(fixture(p.dir(), &["status", "--porcelain"]).await, staged, "the user's staged files stay staged");
    assert!(!changed(&copy).await.unwrap());
    assert!(shown(look(p.dir(), &copy).await.unwrap()).0.is_empty());

    write(&copy, "a.txt", "one from the copy\ntwo\nthree\nfour\nfive changed\n");
    write(&copy, "sub/made.txt", "made\n");
    write(&copy, "out/more.js", "ignored\n");
    write(&copy, ".agents/ignore", "");
    fs::remove_file(Path::new(&copy.path).join("gone.txt")).unwrap();
    // The user works on meanwhile, in another file and in the same one.
    p.files.write("b.txt", "b of the user\n");
    p.files.write("a.txt", "one\ntwo\nthree\nfour\nfive changed again\n");
    assert!(changed(&copy).await.unwrap());
    let (changes, left) = shown(look(p.dir(), &copy).await.unwrap());
    assert_eq!(changes, ["a.txt: one from the copy\ntwo\nthree\nfour\nfive changed again\n", "gone.txt: (none)", "sub/made.txt: made\n"]);
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(p.read("b.txt"), "b of the user\n");

    p.remove(&copy).await;
    assert!(!Path::new(&copy.root).exists());
    assert_eq!(p.read("node_modules/left-pad/index.js"), "x", "deleting the copy never follows a link");
    assert_eq!(fixture(p.dir(), &["worktree", "list"]).await.lines().count(), 1);
    assert_eq!(fixture(p.dir(), &["for-each-ref", "--format=%(refname)"]).await, "refs/heads/main");
}

#[tokio::test]
async fn a_clash_goes_into_the_copy_and_never_over_the_users_lines() {
    let p = Project::new().await;
    let mut copy = p.copy("copy1").await;
    write(&copy, "a.txt", "one\ntwo of the copy\nthree\nfour\nfive\n");
    write(&copy, "b.txt", "b of the copy\n");
    fs::remove_file(Path::new(&copy.path).join("gone.txt")).unwrap();
    p.files.write("a.txt", "one\ntwo of the user\nthree\nfour\nfive\n");
    p.files.write("gone.txt", "changed by the user\n");
    let found = clash(look(p.dir(), &copy).await.unwrap());
    assert_eq!(found.files, ["a.txt", "gone.txt"]);
    let files = found.files.clone();
    copy.base = found.into_copy(Path::new(&copy.root)).await.unwrap();
    assert_eq!(text(&copy, "a.txt"), "one\n<<<<<<< worktree/project\ntwo of the user\n=======\ntwo of the copy\n>>>>>>> worktree/subagent\nthree\nfour\nfive\n");
    assert_eq!((text(&copy, "b.txt"), text(&copy, "gone.txt")), ("b of the copy\n".into(), "changed by the user\n".into()));
    assert_eq!(unsettled(Path::new(&copy.root), &files), ["a.txt"]);
    assert_eq!((p.read("a.txt"), p.read("b.txt")), ("one\ntwo of the user\nthree\nfour\nfive\n".into(), "b\n".into()), "nothing was written in the project");

    write(&copy, "a.txt", "one\ntwo of both\nthree\nfour\nfive\n");
    assert!(unsettled(Path::new(&copy.root), &files).is_empty());
    let (changes, _) = shown(look(p.dir(), &copy).await.unwrap());
    assert_eq!(changes, ["a.txt: one\ntwo of both\nthree\nfour\nfive\n", "b.txt: b of the copy\n"]);
    p.remove(&copy).await;
}

#[tokio::test]
async fn only_what_gemini_may_change_comes_back() {
    let p = Project::new().await;
    fs::create_dir(p.dir().join("app")).unwrap();
    p.files.write("app/main.txt", "main\n");
    let app = p.dir().join("app");
    let copy = make(&app, p.data.path(), "project", "copy1").await.unwrap();
    assert!(Path::new(&copy.path).ends_with("app"));
    write(&copy, "main.txt", "changed\n");
    write(&copy, "../b.txt", "outside the project\n");
    write(&copy, "server.pem", "a key\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", Path::new(&copy.path).join("etc")).unwrap();
    let (changes, left) = shown(look(&app, &copy).await.unwrap());
    assert_eq!(changes, ["main.txt: changed\n"]);
    let mut expected = vec!["app/server.pem", "b.txt"];
    if cfg!(unix) { expected.insert(0, "app/etc"); }
    assert_eq!(left, expected);
    remove(Some(&app), Path::new(&copy.root)).await.unwrap();
}

#[tokio::test]
async fn commits_on_a_branch_of_its_own_stay_there() {
    let p = Project::new().await;
    let copy = p.copy("copy1").await;
    let root = Path::new(&copy.root);
    write(&copy, "b.txt", "for a pull request\n");
    fixture(root, &["checkout", "-qb", "topic"]).await;
    assert!(matches!(look(p.dir(), &copy).await.unwrap(), Came::Branch { name, open: true } if name == "topic"));
    fixture(root, &["commit", "-qam", "Topic"]).await;
    assert!(matches!(look(p.dir(), &copy).await.unwrap(), Came::Branch { open: false, .. }));
    p.remove(&copy).await;
    assert_eq!(p.read("b.txt"), "b\n");
    assert_eq!(fixture(p.dir(), &["show", "topic:b.txt"]).await, "for a pull request");
}

#[tokio::test]
async fn a_project_that_cannot_have_a_copy_says_why() {
    let data = crate::test_dir::test_dir();
    let plain = Scratch::new();
    let why = |project: PathBuf, data: PathBuf| async move { make(&project, &data, "project", "copy1").await.map(|c| c.root).unwrap_err() };
    assert_eq!(why(plain.0.clone(), data.path().into()).await, "the project is not in a Git repository");

    let p = Project::new().await;
    fs::create_dir(p.dir().join("inner")).unwrap();
    fixture(&p.dir().join("inner"), &["init", "-q"]).await;
    fixture(&p.dir().join("inner"), &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qm", "x", "--allow-empty"]).await;
    assert_eq!(why(p.dir().into(), data.path().into()).await, "it has other Git repositories inside");
    fs::remove_dir_all(p.dir().join("inner")).unwrap();
    for (key, value) in [("filter.x.clean", "evil"), ("merge.x.driver", "evil")] {
        fixture(p.dir(), &["config", "--local", key, value]).await;
        assert!(why(p.dir().into(), data.path().into()).await.starts_with("the repository's own settings"), "{key}");
        fixture(p.dir(), &["config", "--local", "--unset", key]).await;
    }
    assert!(!data.path().join("copies/project/copy1").exists());
    assert_eq!(fixture(p.dir(), &["worktree", "list"]).await.lines().count(), 1);
}

#[tokio::test]
async fn a_repository_without_a_commit_can_have_copies_too() {
    let p = Scratch::new();
    p.init().await;
    p.write("a.txt", "a\n");
    let data = crate::test_dir::test_dir();
    let copy = make(&p.0, data.path(), "project", "copy1").await.unwrap();
    write(&copy, "a.txt", "changed\n");
    assert_eq!(shown(look(&p.0, &copy).await.unwrap()).0, ["a.txt: changed\n"]);
    remove(Some(&p.0), Path::new(&copy.root)).await.unwrap();
}

#[tokio::test]
async fn only_copies_that_no_chat_has_are_swept_away() {
    let p = Project::new().await;
    let (kept, lost) = (p.copy("kept").await, p.copy("lost").await);
    let orphan = p.data.path().join("copies/project/orphan");
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("kept"), "new work").unwrap();
    let dirty = p.copy("dirty").await;
    write(&dirty, "a.txt", "do not lose me");
    fs::create_dir_all(p.data.path().join("copies/removedproject/old")).unwrap();
    let projects = [("project".to_owned(), p.dir().to_owned())];
    sweep(p.data.path(), &projects, &BTreeSet::from([PathBuf::from(&kept.root)])).await;
    assert!(Path::new(&kept.root).exists() && !Path::new(&lost.root).exists());
    assert_eq!(text(&dirty,"a.txt"),"do not lose me");
    assert!(orphan.join("kept").exists());
    p.remove(&dirty).await;
    assert!(!p.data.path().join("copies/removedproject").exists());
    assert_eq!(fixture(p.dir(), &["worktree", "list"]).await.lines().count(), 2);
    p.remove(&kept).await;
}

#[test]
fn a_file_keeps_its_line_ends() {
    let ends = |old: Option<&str>, new: &str| String::from_utf8(line_ends(old.map(str::as_bytes), new.into())).unwrap();
    assert_eq!(ends(Some("a\nb\n"), "a\r\nc\r\n"), "a\nc\n");
    assert_eq!(ends(Some("a\r\nb\r\n"), "a\nc\r\n"), "a\r\nc\r\n");
    assert_eq!(ends(Some("a\r\nb\n"), "a\nc\n"), "a\nc\n", "a mixed file is left to Git");
    assert_eq!(ends(None, "a\nb\n"), "a\nb\n");
    assert_eq!(ends(Some("a"), "a\nb\n"), "a\nb\n");
}

#[cfg(windows)]
#[tokio::test]
async fn remove_retries_a_copy_git_forgot_while_a_file_was_open() {
    use std::os::windows::fs::OpenOptionsExt;
    let p = Project::new().await;
    let copy = p.copy("held").await;
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(Path::new(&copy.path).join("a.txt")).unwrap();
    let close = tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(700)).await; drop(held); });
    p.remove(&copy).await;
    close.await.unwrap();
    assert!(!Path::new(&copy.root).exists());
}

#[test]
fn only_old_private_stages_go() {
    let dir = crate::test_dir::test_dir();
    for name in ["index", "progravity-index-123456789012", "progravity-index-other"] {
        let f = fs::File::create_new(dir.path().join(name)).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(90000)).unwrap();
    }
    stale_stages(dir.path());
    assert!(dir.path().join("index").exists() && dir.path().join("progravity-index-other").exists());
    assert!(!dir.path().join("progravity-index-123456789012").exists());
}
