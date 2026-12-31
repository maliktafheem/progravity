//! A project copy for each of several subagents or chats that write at the same time, and the way of its changes back into the
//! project folder. The copy is a linked worktree of the user's repository with the files as they are now, uncommitted
//! ones too, and without a branch. Git compares three states to bring the changes back: the copy as it was made, the
//! copy now and the project now. Nothing is written over a change that the copy did not see.
use super::{execute_within, git_command, guard::Guarded, head_oid, nul_records, object_id, plain_mode, read, run,
    worktrees::{git_dir, managed_path, plain_dir, project_prefix, remove_checkout}, Output, FORMAT_ERROR, METADATA_LIMIT};
use crate::store::ChatWorktree;
use std::{collections::{BTreeMap, BTreeSet}, fs, io::Read, path::{Path, PathBuf}, time::Duration};
use tokio::{process::Command, sync::Mutex};

/// Beside `worktrees`, where the user's own are. What is in here and no chat has can go.
pub(crate) const FOLDER: &str = "copies";
/// Installed packages, which Git ignores and every command needs: the copy uses those of the project.
const PACKAGES: [&str; 3] = ["node_modules", ".venv", "venv"];
/// Ignored files that a copy gets all the same: one name or pattern a line, as Claude Code and Codex read it too.
const INCLUDE: &str = ".worktreeinclude";
const MAX_INCLUDED: u64 = 256 * 1024 * 1024;
/// Files that Git does not know yet go into its storage with the copy.
const MAX_UNKNOWN: u64 = 512 * 1024 * 1024;
/// A file of this size or more comes back as it is or not at all.
const MAX_FILE: u64 = 64 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(120);

/// What the window shows about the copy that a subagent, or a chat for one reply, works in.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum State {
    /// It is in it now. `settles`: the files where its changes clash with the project.
    Works { settles: Vec<String> },
    /// Its changes are in the project. `left`: not these, which only the user changes.
    /// `commits`: the branch with the commits that a chat made on none.
    Back { files: Vec<String>, left: Vec<String>, #[serde(default, skip_serializing_if = "Option::is_none")] commits: Option<String> },
    /// Its commits are on this branch.
    Branch { branch: String },
    /// It ended, and its changes are still in the copy.
    Kept { why: Option<String> },
    /// There could be no copy.
    Shared { why: String },
    #[serde(other)]
    Unknown,
}

/// How the two sides of a clash are called in the file.
const PROJECT_SIDE: &str = "worktree/project";
const COPY_SIDE: &str = "worktree/subagent";
/// Of the copy alone, so the user's own branches and logs never show it.
const BASE: &str = "refs/worktree/progravity-base";

static MAKING: Mutex<()> = Mutex::const_new(());

/// Git for a copy's own work: no hook runs, and what it commits is only for its own comparisons.
pub(super) fn git(root: &Path, index: Option<&Path>) -> Command {
    let mut command = git_command(root, false);
    let hooks = if cfg!(windows) { "core.hooksPath=NUL" } else { "core.hooksPath=/dev/null" };
    for setting in [hooks, "submodule.recurse=false", "core.safecrlf=false", "core.longpaths=true", "advice.addEmbeddedRepo=false", "commit.gpgSign=false", "merge.conflictStyle=merge"] { command.args(["-c", setting]); }
    for who in ["AUTHOR", "COMMITTER"] { command.env(format!("GIT_{who}_NAME"), "Progravity").env(format!("GIT_{who}_EMAIL"), "progravity@localhost"); }
    if let Some(index) = index { command.env("GIT_INDEX_FILE", crate::browse::display_path(index)); }
    command
}

async fn change(root: &Path, index: Option<&Path>, args: &[&str], input: Option<&[u8]>) -> Result<Output, String> {
    execute_within(TIME, git(root, index), args, METADATA_LIMIT, input).await?.check(args[0])
}

fn line(output: &Output) -> Result<&str, String> { Ok(output.metadata()?.trim_end_matches(['\r', '\n'])) }

/// An index of our own beside the repository's: the user's staged changes are never touched.
struct Index(PathBuf);
impl Drop for Index { fn drop(&mut self) { let _ = fs::remove_file(&self.0); } }

impl Index {
    /// With what the checkout's own index knows, so that only changed files are read.
    async fn of(root: &Path) -> Result<Self, String> {
        let dir = git_dir(root, "--absolute-git-dir").await?;
        let (own, index) = (dir.join("index"), Self(dir.join(format!("progravity-index-{}", crate::store::new_id()))));
        match fs::copy(&own, &index.0) {
            // Git takes a file for unchanged only when it is older than the index.
            Ok(_) => {
                let time = fs::metadata(&own).and_then(|m| m.modified()).map_err(|e| e.to_string())?;
                fs::File::options().write(true).open(&index.0).and_then(|f| f.set_modified(time)).map_err(|e| e.to_string())?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        Ok(index)
    }

    /// Every file of the checkout as it is now, but for those that Git ignores. `lenient`: without one that cannot be read.
    async fn take_all(&self, root: &Path, lenient: bool) -> Result<(), String> {
        let args: &[&str] = if lenient { &["add", "-A", "--ignore-errors"] } else { &["add", "-A"] };
        let done = execute_within(TIME, git(root, Some(&self.0)), args, METADATA_LIMIT, None).await?;
        if !(lenient && done.status.code() == Some(1)) { done.check("add")?; }
        Ok(())
    }

    async fn tree(&self, root: &Path) -> Result<String, String> { Ok(object_id(line(&change(root, Some(&self.0), &["write-tree"], None).await?)?)?.to_owned()) }
}

async fn head(root: &Path) -> Result<Option<String>, String> { head_oid(run(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], true, 128).await?) }

/// A commit that no branch has.
async fn commit(root: &Path, tree: &str, parent: Option<&str>) -> Result<String, String> {
    let mut args = vec!["commit-tree", tree, "-m", "Progravity: files for a subagent's copy"];
    if let Some(parent) = parent { args.extend(["-p", parent]); }
    Ok(object_id(line(&change(root, None, &args, None).await?)?)?.to_owned())
}

/// One path that differs between two trees. A mode of zeros: the file is not there.
struct Differs { path: String, was: (String, String), is: (String, String) }
impl Differs {
    fn gone(&self) -> bool { self.is.0 == NOTHING }
    fn plain(&self) -> bool { [&self.was.0, &self.is.0].iter().all(|m| *m == NOTHING || plain_mode(m)) }
}
const NOTHING: &str = "000000";

async fn compare(root: &Path, from: &str, to: &str) -> Result<Vec<Differs>, String> {
    let output = read(root, &["diff-tree", "-r", "-z", "--raw", "--no-renames", "--no-abbrev", from, to]).await?;
    let mut records = nul_records(output.metadata()?)?;
    let mut all = vec![];
    while let Some(header) = records.next() {
        let parts: Vec<&str> = header.strip_prefix(':').ok_or(FORMAT_ERROR)?.split(' ').collect();
        let [from_mode, to_mode, from_id, to_id, _] = parts[..] else { return Err(FORMAT_ERROR.into()) };
        all.push(Differs { path: records.next().ok_or(FORMAT_ERROR)?.into(), was: (from_mode.into(), from_id.into()), is: (to_mode.into(), to_id.into()) });
    }
    Ok(all)
}

/// Why this project cannot have copies, or nothing.
async fn fits(main: &Path) -> Result<(), String> {
    let version = run(main, &["version"], true, 256).await?.check("version")?;
    let numbers: Vec<u32> = version.metadata()?.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).take(2).collect();
    if numbers < vec![2, 40] { return Err("it needs Git 2.40 or newer".into()); }
    // The app makes copies by itself, so no program that the repository names may run for one.
    let guard = Guarded::new(main).await?;
    let driver = run(main, &["config", "--local", "--name-only", "--get-regexp", r"^merge\..*\.driver$"], true, METADATA_LIMIT).await?;
    if !guard.off.is_empty() || driver.status.success() { return Err("the repository's own settings name a program that Git would run for it".into()); }
    let unknown = read(main, &["ls-files", "--others", "--exclude-standard", "-z"]).await?;
    let mut bytes = 0;
    for path in nul_records(unknown.metadata()?)? { bytes += fs::symlink_metadata(main.join(path)).map_or(0, |m| m.len()); }
    if bytes > MAX_UNKNOWN { return Err("more than 512 MB of its files are new to Git".into()); }
    Ok(())
}

/// Make a copy of the project for `name`. An error says why there is none, after "because".
pub(crate) async fn make(project_dir: &Path, data: &Path, project: &str, name: &str) -> Result<ChatWorktree, String> {
    let _one = MAKING.lock().await;
    let (main, prefix) = project_prefix(project_dir).await.map_err(|_| "the project is not in a Git repository")?;
    fits(&main).await?;
    let head = head(&main).await?;
    let base = {
        let index = Index::of(&main).await?;
        index.take_all(&main, true).await?;
        let listed = change(&main, Some(&index.0), &["ls-files", "--stage", "-z"], None).await?;
        if nul_records(listed.metadata()?)?.any(|entry| entry.starts_with("160000 ")) { return Err("it has other Git repositories inside".into()); }
        commit(&main, &index.tree(&main).await?, head.as_deref()).await?
    };
    let root = managed_path(data, FOLDER, project, name, true)?;
    if plain_dir(&root)? { return Err("its folder exists already".into()); }
    let made = async {
        change(&main, None, &["worktree", "add", "--detach", "--", &crate::browse::display_path(&root), &base], None).await?;
        change(&root, None, &["update-ref", BASE, &base], None).await?;
        // Uncommitted changes show as such, as in the project.
        if let Some(head) = &head { change(&root, None, &["reset", "-q", "--mixed", head], None).await?; }
        let path = crate::tools::resolve_at(&root, &prefix, false).ok().filter(|p| p.is_dir()).ok_or("Git ignores the project's folder")?;
        bring_ignored(&main, &root, &prefix).await?;
        if let Err(e) = link_packages(&main, &root).await { crate::log::add(format!("copies: packages were not linked ({e})")); }
        let text = |p: &Path| p.to_str().map(str::to_owned).ok_or("its path is not Unicode");
        Ok::<_, String>(ChatWorktree { root: text(&root)?, path: text(&path)?, base: base.clone(), ..Default::default() })
    }.await;
    if made.is_err() { if let Err(e) = remove(Some(&main), &root).await { crate::log::add(format!("copies: a half made one was not removed ({e})")); } }
    made
}

/// A copy's folder, checked to be one of the app's own.
pub(crate) fn root(data: &Path, project: &str, copy: &ChatWorktree) -> Result<PathBuf, String> {
    let name = Path::new(&copy.root).file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let expected = managed_path(data, FOLDER, project, name, false)?;
    if Path::new(&copy.root) != expected { return Err("The copy is outside the folder for copies.".into()); }
    Ok(expected)
}

/// Ignored files that the copy needs all the same: what the app itself reads in the project, hooks and ignore rules
/// above all, and what the user lists in `.worktreeinclude`.
async fn bring_ignored(main: &Path, root: &Path, prefix: &Path) -> Result<(), String> {
    let mut specs = BTreeSet::new();
    for name in [crate::agent_files::PROJECT_DIR, "AGENTS.md", "GEMINI.md", "CLAUDE.md"] {
        for dir in [Path::new(""), prefix] { specs.insert(dir.join(name).to_string_lossy().replace('\\', "/")); }
    }
    let mut args = vec!["ls-files", "--others", "--ignored", "--exclude-standard", "-z", "--"];
    args.extend(specs.iter().map(String::as_str));
    // Without these the copy would have fewer rules than the project, so there is none then.
    for path in nul_records(read(main, &args).await?.metadata()?)? { copy_file(main, root, path)?; }
    if !fs::symlink_metadata(main.join(INCLUDE)).is_ok_and(|m| m.is_file()) { return Ok(()); }
    let from = format!("--exclude-from={INCLUDE}");
    let listed = read(main, &["ls-files", "--others", "--ignored", &from, "-z"]).await?;
    let mut bytes = 0;
    for path in nul_records(listed.metadata()?)?.filter(|p| !p.split('/').any(|part| PACKAGES.contains(&part) || part.eq_ignore_ascii_case(".git"))) {
        bytes += fs::symlink_metadata(main.join(path)).map_or(0, |m| m.len());
        if bytes > MAX_INCLUDED { crate::log::add(format!("copies: {INCLUDE} names more than 256 MB, the rest was left out")); break; }
        if let Err(e) = copy_file(main, root, path) { crate::log::add(format!("copies: one file of {INCLUDE} was left out ({e})")); }
    }
    Ok(())
}

/// `root` was made just now, so no link leads out of it; verify `from` has no traversal or symlink ancestors inside `main`.
fn copy_file(main: &Path, root: &Path, path: &str) -> Result<(), String> {
    let rel = Path::new(path);
    let mut cur = main.to_path_buf();
    for comp in rel.components() {
        let std::path::Component::Normal(part) = comp else { return Err("Invalid path in copy.".into()); };
        cur.push(part);
        let meta = fs::symlink_metadata(&cur).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() { return Err("Refusing to copy symlinked path.".into()); }
    }
    let from = cur;
    let to = root.join(rel);
    if !fs::symlink_metadata(&from).map_err(|e| e.to_string())?.is_file() || to.symlink_metadata().is_ok() { return Ok(()); }
    fs::create_dir_all(to.parent().ok_or(FORMAT_ERROR)?).map_err(|e| e.to_string())?;
    let mut opts = fs::File::options();
    opts.read(true);
    let mut src = crate::tools::open_verified(&from, &opts).map_err(|e| e.to_string())?;
    let mut dst = fs::File::create_new(&to).map_err(|e| e.to_string())?;
    std::io::copy(&mut src, &mut dst).map(|_| ()).map_err(|e| e.to_string())
}

async fn link_packages(main: &Path, root: &Path) -> Result<(), String> {
    let listed = read(main, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"]).await?;
    for dir in nul_records(listed.metadata()?)?.filter_map(|path| path.strip_suffix('/')) {
        if !dir.rsplit('/').next().is_some_and(|name| PACKAGES.contains(&name)) { continue; }
        let (from, to) = (main.join(dir), root.join(dir));
        if !plain_dir(&from).is_ok_and(|there| there) || to.symlink_metadata().is_ok() || !to.parent().is_some_and(Path::is_dir) { continue; }
        link(&from, &to).await?;
    }
    Ok(())
}

#[cfg(windows)]
async fn link(from: &Path, to: &Path) -> Result<(), String> {
    // A junction needs no special right. The names go to cmd, which would read a percent sign as its own.
    let names = [crate::browse::display_path(to), crate::browse::display_path(from)];
    if names.iter().any(|n| n.contains(['%', '"', '^', '&'])) { return Err("the path has a character that cmd reads".into()); }
    let mut command = Command::new("cmd");
    command.args(["/D", "/C", "mklink", "/J"]).args(&names).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000).kill_on_drop(true); // CREATE_NO_WINDOW
    let mut child = crate::shell::create_process(|| command.spawn()).map_err(|e| e.to_string())?;
    let done = tokio::time::timeout(Duration::from_secs(10), child.wait()).await.map_err(|_| "mklink did not end")?.map_err(|e| e.to_string())?;
    if done.success() && to.canonicalize().ok() == from.canonicalize().ok() { Ok(()) } else { Err("mklink failed".into()) }
}

#[cfg(not(windows))]
async fn link(from: &Path, to: &Path) -> Result<(), String> { std::os::unix::fs::symlink(from, to).map_err(|e| e.to_string()) }

/// Take every link out of `root`, wherever it leads. Deleting a folder through one would delete what it leads to.
pub(super) fn unlink(root: &Path) -> std::io::Result<()> {
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            #[cfg(windows)]
            let linked = {
                use std::os::windows::fs::MetadataExt;
                use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                entry.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            };
            #[cfg(not(windows))]
            let linked = kind.is_symlink();
            if linked {
                #[cfg(windows)]
                { use std::os::windows::fs::FileTypeExt; if kind.is_dir() || kind.is_symlink_dir() { fs::remove_dir(&path)? } else { fs::remove_file(&path)? } }
                #[cfg(not(windows))]
                fs::remove_file(&path)?;
            } else if kind.is_dir() { folders.push(path); }
        }
    }
    Ok(())
}

/// Delete a copy with all that is in it. `main`: the checkout it was made from, when that is still there.
pub(crate) async fn remove(main: Option<&Path>, root: &Path) -> Result<(), String> {
    for tries in 0.. {
        let gone = async {
            if plain_dir(root)? { unlink(root).map_err(|e| e.to_string())?; }
            match main {
                Some(main) => remove_checkout(main, root, true).await,
                None => match fs::remove_dir_all(root) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()), _ => Ok(()) },
            }
        }.await;
        // A program that just ended can hold a file for a moment on Windows.
        match gone { Err(_) if tries < 4 => tokio::time::sleep(Duration::from_millis(500)).await, other => return other }
    }
    unreachable!()
}

/// One file to write in the project, by its path there. `new` of None: it goes.
pub(crate) struct Change { pub path: String, pub old: Option<Vec<u8>>, pub new: Option<Vec<u8>> }

pub(crate) enum Came {
    /// `left`: files that a copy never gives back (settings that only the user changes, links, files outside the project).
    Files { changes: Vec<Change>, left: Vec<String> },
    /// It works on a branch of its own, where its commits stay. `open`: files it did not commit.
    Branch { name: String, open: bool },
    Clash(Clash),
}

/// The project and the copy changed the same lines.
pub(crate) struct Clash { pub files: Vec<String>, index: Index, now: String, project: String, merged: String, head: Option<String> }

/// What the copy changed, as changes to the project folder as it is now. Nothing is written yet.
pub(crate) async fn look(project_dir: &Path, copy: &ChatWorktree) -> Result<Came, String> {
    let root = Path::new(&copy.root);
    let (main, prefix) = project_prefix(project_dir).await?;
    fits(&main).await.map_err(|e| format!("The changes cannot come back, because {e}."))?;
    let base = object_id(&copy.base)?;
    let mine = Index::of(root).await?;
    mine.take_all(root, false).await?;
    let on = run(root, &["symbolic-ref", "--quiet", "--short", "HEAD"], true, METADATA_LIMIT).await?;
    let left = keep_out(root, &mine, base, &prefix).await?;
    let now = mine.tree(root).await?;
    if on.status.success() {
        let committed = head(root).await?.ok_or(FORMAT_ERROR)?;
        return Ok(Came::Branch { name: line(&on)?.to_owned(), open: !compare(root, &committed, &now).await?.iter().all(|d| left.contains(&d.path)) });
    }
    if compare(root, base, &now).await?.is_empty() { return Ok(Came::Files { changes: vec![], left }); }
    let copied = commit(root, &now, Some(base)).await?;
    // Somebody may save a file while the app looks.
    for _ in 0..3 {
        let theirs = Index::of(&main).await?;
        theirs.take_all(&main, false).await?;
        let tree = theirs.tree(&main).await?;
        let project_head = head(&main).await?;
        let project = commit(&main, &tree, project_head.as_deref()).await?;
        for (name, id) in [(PROJECT_SIDE, &project), (COPY_SIDE, &copied)] { change(root, None, &["update-ref", &format!("refs/{name}"), id], None).await?; }
        let merge = format!("--merge-base={base}");
        let output = execute_within(TIME, git(root, None), &["merge-tree", "--write-tree", &merge, "-z", "--name-only", "--no-messages", PROJECT_SIDE, COPY_SIDE], METADATA_LIMIT, None).await?;
        let clashes = output.status.code() == Some(1);
        let output = if clashes { output } else { output.check("merge-tree")? };
        let mut records = nul_records(output.metadata()?)?;
        let merged = object_id(records.next().ok_or(FORMAT_ERROR)?)?.to_owned();
        if clashes {
            let files: BTreeSet<String> = records.filter(|r| !r.is_empty()).map(str::to_owned).collect();
            return Ok(Came::Clash(Clash { files: files.into_iter().collect(), index: mine, now, project, merged, head: project_head }));
        }
        if let Some(changes) = changes(&main, &prefix, &theirs, &tree, &merged, (root, &now)).await? { return Ok(Came::Files { changes, left }); }
    }
    Err("The project's files changed again and again while the app looked at them.".into())
}

/// Take out of `index` what never comes back, and name it.
async fn keep_out(root: &Path, index: &Index, base: &str, prefix: &Path) -> Result<Vec<String>, String> {
    let (mut left, mut entries) = (vec![], Vec::new());
    for d in compare(root, base, &index.tree(root).await?).await? {
        let inside = Path::new(&d.path).strip_prefix(prefix).ok().and_then(|rel| rel.to_str());
        if d.plain() && inside.is_some_and(comes_back) { continue; }
        // A link to the packages is the app's own.
        if !(d.is.0 == "120000" && d.path.rsplit('/').next().is_some_and(|name| PACKAGES.contains(&name))) { left.push(d.path.clone()); }
        entries.extend_from_slice(format!("{} {}\t{}\0", if d.was.0 == NOTHING { "0" } else { &d.was.0 }, d.was.1, d.path).as_bytes());
    }
    if !entries.is_empty() { change(root, Some(&index.0), &["update-index", "-z", "--index-info"], Some(&entries)).await?; }
    Ok(left)
}

/// Whether Gemini's own file tools could change this file.
fn comes_back(rel: &str) -> bool { crate::tools::may_write(rel) }

/// The way from the project's files to the merged ones, with their text. None: a file is not as Git saw it a moment ago.
async fn changes(main: &Path, prefix: &Path, index: &Index, tree: &str, merged: &str, (root, now): (&Path, &str)) -> Result<Option<Vec<Change>>, String> {
    let all = compare(main, tree, merged).await?;
    if all.is_empty() { return Ok(Some(vec![])); }
    if all.iter().any(|d| !d.plain()) { return Err("Its changes include a link.".into()); }
    let mut old = BTreeMap::new();
    for d in all.iter().filter(|d| d.was.0 != NOTHING) {
        let Ok(bytes) = small(&main.join(&d.path)) else { return Ok(None) };
        old.insert(d.path.as_str(), bytes?);
    }
    let paths: String = old.keys().map(|p| format!("{p}\n")).collect();
    if old.keys().any(|p| p.contains('\n')) { return Err("A file has a line break in its name.".into()); }
    if !old.is_empty() {
        let ids = change(main, Some(&index.0), &["hash-object", "--stdin-paths"], Some(paths.as_bytes())).await?;
        let same = ids.metadata()?.lines().map(str::trim).eq(all.iter().filter(|d| d.was.0 != NOTHING).map(|d| d.was.1.as_str()));
        if !same { return Ok(None); }
    }
    // Git writes the merged files as it would check them out here.
    let stage = Stage::new(main).await?;
    let wanted: Vec<u8> = all.iter().filter(|d| !d.gone()).flat_map(|d| [d.path.as_bytes(), b"\0"].concat()).collect();
    change(main, Some(&stage.index.0), &["read-tree", merged], None).await?;
    change(main, Some(&stage.index.0), &["checkout-index", "-z", "--stdin", &format!("--prefix={}/", crate::browse::display_path(&stage.dir).replace('\\', "/"))], Some(&wanted)).await?;
    // Where only the copy changed a file, its own bytes are the right ones.
    let own: BTreeMap<String, String> = compare(main, tree, now).await?.into_iter().map(|d| (d.path, d.is.1)).collect();
    let mut changes = vec![];
    for d in &all {
        let old = old.remove(d.path.as_str());
        let new = if d.gone() { None } else {
            let from = if own.get(&d.path) == Some(&d.is.1) { root.join(&d.path) } else { stage.dir.join(&d.path) };
            Some(line_ends(old.as_deref(), small(&from).map_err(|_| format!("{} could not be read.", d.path))??))
        };
        let path = Path::new(&d.path).strip_prefix(prefix).ok().and_then(Path::to_str).ok_or("A changed file is outside the project.")?.to_owned();
        if old != new { changes.push(Change { path, old, new }); }
    }
    Ok(Some(changes))
}

/// A file's bytes. The outer error: it cannot be read now.
fn small(path: &Path) -> Result<Result<Vec<u8>, String>, std::io::Error> {
    if !fs::symlink_metadata(path)?.is_file() { return Err(std::io::ErrorKind::InvalidInput.into()); }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    Ok(if bytes.len() as u64 > MAX_FILE { Err(format!("{} is larger than 64 MB.", path.file_name().unwrap_or_default().display())) } else { Ok(bytes) })
}

/// `new` with the line ends that the project's file has.
fn line_ends(old: Option<&[u8]>, new: Vec<u8>) -> Vec<u8> {
    let count = |bytes: &[u8]| (bytes.windows(2).filter(|w| w == b"\r\n").count(), bytes.iter().filter(|b| **b == b'\n').count());
    let Some(old) = old.filter(|old| !old.contains(&0) && !new.contains(&0)) else { return new };
    let ((old_crlf, old_all), (new_crlf, new_all)) = (count(old), count(&new));
    let text = |new: &[u8]| String::from_utf8(new.to_vec());
    match text(&new) {
        Ok(text) if old_all > 0 && old_crlf == 0 && new_crlf > 0 => text.replace("\r\n", "\n").into_bytes(),
        Ok(text) if old_all > 0 && old_crlf == old_all && new_crlf < new_all => text.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes(),
        _ => new,
    }
}

/// A folder in the repository's own for files on their way.
struct Stage { dir: PathBuf, index: Index }
impl Stage {
    async fn new(main: &Path) -> Result<Self, String> {
        let name = format!("progravity-stage-{}", crate::store::new_id());
        let home = git_dir(main, "--absolute-git-dir").await?;
        let dir = home.join(&name);
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        Ok(Self { dir, index: Index(home.join(format!("{name}-index"))) })
    }
}
impl Drop for Stage { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.dir); } }

impl Clash {
    /// The copy starts over from the project as it is now, with its own changes in it and marks where both changed the
    /// same lines. Returns its new base.
    pub(crate) async fn into_copy(self, root: &Path) -> Result<String, String> {
        change(root, Some(&self.index.0), &["read-tree", "-m", "-u", &self.now, &self.merged], None).await?;
        change(root, None, &["update-ref", BASE, &self.project], None).await?;
        let head = self.head.as_ref().unwrap_or(&self.project);
        change(root, None, &["update-ref", "--no-deref", "HEAD", head], None).await?;
        change(root, None, &["reset", "-q", "--mixed", head], None).await?;
        Ok(self.project)
    }
}

/// Those of `files` that still have the marks of a clash.
pub(crate) fn unsettled(root: &Path, files: &[String]) -> Vec<String> {
    let mark = format!("<<<<<<< {PROJECT_SIDE}");
    files.iter().filter(|f| fs::read(root.join(f)).is_ok_and(|bytes| bytes.windows(mark.len()).any(|w| w == mark.as_bytes()))).cloned().collect()
}

/// Commits that were made in the copy on no branch would go with it. They get one, whose name comes back.
pub(crate) async fn name_commits(copy: &ChatWorktree) -> Result<Option<String>, String> {
    let root = Path::new(&copy.root);
    let start = head_oid(run(root, &["rev-parse", "--verify", "--quiet", &format!("{}^", object_id(&copy.base)?)], true, 128).await?)?;
    let now = head(root).await?;
    // The base has no parent when the project had no commit yet.
    if now == start || now.as_deref() == Some(&*copy.base) || now.is_none() { return Ok(None); }
    let name = format!("progravity/{}", crate::store::new_id());
    change(root, None, &["branch", "--no-track", &name, "HEAD"], None).await?;
    Ok(Some(name))
}

/// Whether anything in the copy differs from what it started with.
pub(crate) async fn changed(copy: &ChatWorktree) -> Result<bool, String> {
    let root = Path::new(&copy.root);
    let index = Index::of(root).await?;
    index.take_all(root, true).await?;
    let differs = compare(root, object_id(&copy.base)?, &index.tree(root).await?).await?;
    Ok(differs.iter().any(|d| d.plain()))
}

/// A crash can leave a private comparison index or merge stage in the Git directory.
fn stale_stages(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name.strip_prefix("progravity-index-").or_else(|| name.strip_prefix("progravity-stage-")) else { continue };
        if id.len() != 12 || !id.bytes().all(|c| c.is_ascii_alphanumeric()) { continue; }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if crate::tools::check_link(&path, &meta).is_err()
            || !meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age.as_secs() > 86400) { continue; }
        if meta.is_file() && name.starts_with("progravity-index-") { let _ = fs::remove_file(path); }
        else if meta.is_dir() && name.starts_with("progravity-stage-") { let _ = fs::remove_dir_all(path); }
    }
}

/// A copy without a readable base might hold the only copy of an edit.
pub(crate) async fn dirty(root: &Path) -> Result<bool, String> {
    let base = read(root, &["rev-parse", "--verify", BASE]).await?;
    let base = object_id(line(&base)?)?;
    let files = read(root, &["ls-files", "--others", "--exclude-standard", "-z"]).await?;
    if !files.stdout.is_empty() { return Ok(true); }
    let result = Guarded::new(root).await?.run(&["diff", "--quiet", "--no-ext-diff", "--no-textconv", base, "--"], METADATA_LIMIT).await?;
    match result.status.code() { Some(0) => Ok(false), Some(1) => Ok(true), _ => Err(FORMAT_ERROR.into()) }
}

/// Delete the copies that no chat has: the app was closed before they were used, or before they were gone.
pub(crate) async fn sweep(data: &Path, projects: &[(String, PathBuf)], used: &BTreeSet<PathBuf>) {
    for (_, project) in projects {
        if let Ok(dir) = git_dir(project, "--absolute-git-dir").await { stale_stages(&dir); }
    }
    let folders = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    for project in folders(&data.join(FOLDER)) {
        if plain_dir(&project) != Ok(true) { continue; }
        let id = project.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let main = match projects.iter().find(|p| p.0 == id) { Some((_, dir)) => project_prefix(dir).await.ok().map(|(main, _)| main), None => None };
        for copy in folders(&project) {
            let name = copy.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let Ok(root) = managed_path(data, FOLDER, &id, name, false) else { continue };
            if used.contains(&root) || used.contains(&copy) { continue; }
            if root.join(".git").exists() {
                if dirty(&root).await != Ok(false) { continue; }
            } else if !fs::read_dir(&root).is_ok_and(|mut entries| entries.next().is_none()) { continue; }
            if let Err(e) = remove(main.as_deref(), &root).await { crate::log::add(format!("copies: an unused one was not removed ({e})")); }
        }
        let _ = fs::remove_dir(&project);
    }
}

pub(crate) mod ready;
#[cfg(test)]
mod tests;
