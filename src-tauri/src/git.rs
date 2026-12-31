//! Git for the activity panel in the main window.
mod guard;
pub(crate) mod prs;
mod worktrees;
pub(crate) mod copies;
pub(crate) mod restore;
pub(crate) use worktrees::emit_chat;
#[cfg(harness)]
pub(crate) mod run_snapshot;
mod untracked;
pub(crate) use worktrees::managed_worktree_root;
use guard::Guarded;
use crate::{
    shell::tree::Tree,
    store::{self, ChatSummary},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    future::Future,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{atomic::{AtomicU64, Ordering}, Arc},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::{Mutex, Notify},
    time::timeout,
};

const DIFF_LIMIT: usize = 512 * 1024;
const HUNK_LIMIT: usize = 128 * 1024;
const REVIEW_DIFF_LIMIT: usize = 24 * 1024;
const OUTPUT_LIMIT: usize = 8 * 1024;
const METADATA_LIMIT: usize = 16 * 1024 * 1024;
const DIFF_ARGS: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--find-renames",
];
/// How long the pipes may stay open after Git itself has ended.
const STREAM_GRACE: Duration = Duration::from_secs(2);
const FORMAT_ERROR: &str = "Git returned unexpected output.";
static MUTATION: Mutex<()> = Mutex::const_new(());
/// Held while a commit runs its hooks. No other Git change starts then, but a terminal still opens:
/// that waits for MUTATION alone, because only a change of a worktree could take its folder away.
static COMMITTING: Mutex<()> = Mutex::const_new(());
/// Ends the commit that is running, with its hooks.
static STOP_COMMIT: Notify = Notify::const_new();
#[cfg(test)]
pub(crate) static TEST_MUTATION: Mutex<()> = Mutex::const_new(());

pub(crate) fn mutation() -> Result<tokio::sync::MutexGuard<'static, ()>, String> {
    let busy = |_| "Another Git operation is in progress.".to_string();
    let guard = MUTATION.try_lock().map_err(busy)?;
    drop(COMMITTING.try_lock().map_err(busy)?);
    Ok(guard)
}

pub(crate) async fn wait_for_mutation() -> tokio::sync::MutexGuard<'static, ()> {
    MUTATION.lock().await
}

struct Output {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn capture(mut stream: impl AsyncReadExt + Unpin, limit: usize, result: &mut Vec<u8>, progress: Option<&Notify>) -> std::io::Result<()> {
    let mut buffer = vec![0; 8192];
    loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        if let Some(progress) = progress { progress.notify_one(); }
        // Keep one extra byte to detect truncation. Drain the rest so Git can exit.
        result.extend_from_slice(&buffer[..read.min(limit + 1 - result.len())]);
    }
}

fn bounded_text(bytes: &[u8], limit: usize) -> (String, bool) {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(limit)]).into_owned();
    let end = text.floor_char_boundary(text.len().min(limit));
    (
        text[..end].to_owned(),
        bytes.len() > limit || end < text.len(),
    )
}

impl Output {
    fn text(&self) -> String {
        let mut combined = self.stderr.clone();
        combined.push(b'\n');
        combined.extend_from_slice(&self.stdout);
        bounded_text(&combined, OUTPUT_LIMIT).0.trim().to_string()
    }

    fn check(self, operation: &str) -> Result<Self, String> {
        if self.status.success() {
            return Ok(self);
        }
        let text = self.text();
        if text.is_empty() {
            return Err(format!("git {operation} failed ({}).", self.status));
        }
        Err(text)
    }

    fn metadata(&self) -> Result<&str, String> {
        if self.stdout.len() > METADATA_LIMIT {
            return Err("Git returned too many changes to display.".into());
        }
        std::str::from_utf8(&self.stdout)
            .map_err(|_| "Git returned a path or ref that is not valid UTF-8.".into())
    }
}

fn git_command(root: &Path, read_only: bool) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(crate::browse::display_path(root))
        .arg("--literal-pathspecs")
        .args(["-c", "core.fsmonitor=false"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_GLOB_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
        "GIT_TRACE",
        "GIT_TRACE_PACKET",
        "GIT_TRACE2",
        "GIT_TRACE2_EVENT",
        "GIT_TRACE2_PERF",
        "GIT_CURL_VERBOSE",
        "GIT_TRACE_CURL",
    ] {
        command.env_remove(variable);
    }
    if read_only {
        command.arg("--no-optional-locks");
    }
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
}

async fn run(root: &Path, args: &[&str], read_only: bool, limit: usize) -> Result<Output, String> {
    execute(git_command(root, read_only), args, limit, None).await
}

/// How long Git may take. A commit runs the project's hooks (tests, linters, formatters) and may
/// wait for a signing key.
fn time_limit(operation: &str) -> Duration {
    Duration::from_secs(match operation {
        "commit" | "add" | "push" => 600,
        "worktree" | "merge" | "merge-tree" | "apply" => 120,
        _ => 60,
    })
}

async fn execute(
    command: Command,
    args: &[&str],
    limit: usize,
    input: Option<&[u8]>,
) -> Result<Output, String> {
    execute_within(time_limit(args[0]), command, args, limit, input).await
}

async fn execute_within(
    time: Duration,
    command: Command,
    args: &[&str],
    limit: usize,
    input: Option<&[u8]>,
) -> Result<Output, String> {
    let operation = args[0];
    execute_program(time, command, args, limit, input).await.map_err(|failed| match failed {
        Failed::Start(e) => format!("Could not start Git: {e}"),
        Failed::Time => match time.as_secs() {
            seconds @ 0..=120 => format!("git {operation} timed out after {seconds} seconds."),
            seconds => format!("git {operation} was stopped after {} minutes, with the hooks it ran.", seconds / 60),
        },
        Failed::Read(e) => format!("Could not read Git output: {e}"),
    })
}

/// Why a program gave no result.
enum Failed {
    Start(std::io::Error),
    Time,
    Read(std::io::Error),
}

async fn execute_program(
    time: Duration,
    mut command: Command,
    args: &[&str],
    limit: usize,
    input: Option<&[u8]>,
) -> Result<Output, Failed> {
    let push = args.first() == Some(&"push");
    let lock = if matches!(args.first(), Some(&"add" | &"commit" | &"reset" | &"apply" | &"merge"))
        && !command.as_std().get_envs().any(|(name, value)| name == "GIT_INDEX_FILE" && value.is_some()) {
        let root = command.as_std().get_args().nth(1).map(PathBuf::from);
        command.args(["-c", "core.lockfilePid=true"]);
        if let Some(root) = root {
            let dir = Box::pin(worktrees::git_dir(&root, "--absolute-git-dir")).await.ok();
            dir.filter(|d| matches!(d.join("index.lock").try_exists(), Ok(false)) && matches!(d.join("index~pid.lock").try_exists(), Ok(false)))
        } else { None }
    } else { None };
    let started = std::time::SystemTime::now();
    command.args(args);
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    // Dropped on a timeout or when nobody waits any more, the tree ends Git's hooks too.
    let (mut child, tree) = Tree::spawn(&mut command).map_err(Failed::Start)?;
    let (out, err) = (child.stdout.take().expect("piped stdout"), child.stderr.take().expect("piped stderr"));
    let stdin = child.stdin.take();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let pulse = Notify::new();
    let progress = push.then_some(&pulse);
    let work = async {
        let mut streams = std::pin::pin!(async {
            tokio::try_join!(
                capture(out, limit, &mut stdout, progress),
                capture(err, OUTPUT_LIMIT, &mut stderr, progress),
                async move {
                    if let (Some(input), Some(mut stdin)) = (input, stdin) {
                        match stdin.write_all(input).await {
                            // Git can reject the patch before it finishes reading stdin.
                            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
                            result => result?,
                        }
                    }
                    Ok(())
                },
            )
        });
        tokio::select! {
            read = &mut streams => { read?; child.wait().await }
            status = child.wait() => {
                // What a hook leaves running may hold the pipes open. Git's own output is in them already.
                timeout(STREAM_GRACE, streams).await.unwrap_or(Ok(((), (), ())))?;
                status
            }
        }
    };
    let status = {
        tokio::pin!(work);
        loop {
            tokio::select! {
                result = &mut work => break Some(result),
                () = pulse.notified(), if push => continue,
                () = tokio::time::sleep(time) => break None,
            }
        }
    };
    let Some(status) = status else {
        let owned = lock.and_then(|dir| {
            let pid = dir.join("index~pid.lock");
            let lock = dir.join("index.lock");
            let owner = std::fs::read_to_string(&pid).ok()?;
            let created = lock.symlink_metadata().ok()?.created().ok()?;
            (created >= started && tree.contains(owner.trim().strip_prefix("pid ")?.parse().ok()?)).then_some((lock,pid,owner,created))
        });
        drop(tree);
        let _ = child.wait().await;
        if let Some((lock, pid, owner, created)) = owned {
            if std::fs::read_to_string(&pid).ok() == Some(owner)
                && lock.symlink_metadata().and_then(|m| m.created()).ok() == Some(created) {
                let _ = std::fs::remove_file(pid);
                let _ = std::fs::remove_file(lock);
            }
        }
        return Err(Failed::Time);
    };
    let status = status.map_err(Failed::Read)?;
    tree.finished();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

async fn read(root: &Path, args: &[&str]) -> Result<Output, String> {
    run(root, args, true, METADATA_LIMIT).await?.check(args[0])
}

async fn work_tree(project: &Path) -> Result<Option<PathBuf>, String> {
    let output = run(
        project,
        &["rev-parse", "--show-toplevel"],
        true,
        METADATA_LIMIT,
    )
    .await?;
    if output.status.code() == Some(128)
        && (output.stderr.starts_with(b"fatal: not a git repository")
            || output
                .stderr
                .starts_with(b"fatal: this operation must be run in a work tree"))
    {
        return Ok(None);
    }
    let output = output.check("rev-parse")?;
    let root = PathBuf::from(output.metadata()?.trim_end_matches(['\r', '\n']));
    if !root.is_absolute() {
        return Err(FORMAT_ERROR.into());
    }
    Ok(Some(root))
}

/// What a check result needs from Git, for the project folder only: HEAD, the project's path within
/// the work tree ("" or "sub/dir/") and its porcelain v2 status. The status records carry the index
/// object IDs of changed entries and list every changed or non-ignored untracked file (paths from the
/// work tree's top), so clean tracked files need no reading: Git's own stat cache vouches for them.
/// Status never reports files marked assume-unchanged or skip-worktree, so `ls-files -v` (the index
/// only, relative to `root`) names those for the caller to read.
pub(crate) struct CheckInputs { pub head: Option<String>, pub prefix: String, pub status: String, pub tagged: String }

pub(crate) async fn check_inputs(root: &Path) -> Result<Option<CheckInputs>, String> {
    if work_tree(root).await?.is_none() {
        return Ok(None);
    }
    let guarded = Guarded::new(root).await?;
    if guarded.skips_submodules {
        return Err("The submodules could not be read.".into()); // Their changes would go unseen.
    }
    let (head, prefix, status, tagged) = tokio::try_join!(
        run(root, &["rev-parse", "--verify", "--quiet", "HEAD"], true, 128),
        read(root, &["rev-parse", "--show-prefix"]),
        guarded.read(&["status", "--porcelain=v2", "--no-renames", "--untracked-files=all", "-z", "--", "."]),
        read(root, &["ls-files", "-v", "-z", "--", "."]),
    )?;
    let head = head_oid(head)?;
    Ok(Some(CheckInputs {
        head,
        prefix: prefix.metadata()?.trim_end_matches(['\r', '\n']).to_owned(),
        status: status.metadata()?.to_owned(),
        tagged: tagged.metadata()?.to_owned(),
    }))
}

fn head_oid(output: Output) -> Result<Option<String>, String> {
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        object_id(output.check("rev-parse")?.metadata()?.trim_end())?.to_owned(),
    ))
}

fn owner_workspace_root(project: &str, chat: Option<&str>) -> Result<PathBuf, String> {
    if chat.is_some_and(|id| store::chat_harness(id).is_some()) {
        return Err("Host Git is unavailable for harness workspaces.".into());
    }
    crate::files::workspace_root(project, chat)
}

async fn project_repo(project: &str, chat: Option<&str>) -> Result<PathBuf, String> {
    work_tree(&owner_workspace_root(project, chat)?)
        .await?
        .ok_or_else(|| "This project is not in a Git work tree.".into())
}

fn nul_records(text: &str) -> Result<impl Iterator<Item = &str>, String> {
    let end = if text.is_empty() {
        ""
    } else {
        text.strip_suffix('\0').ok_or(FORMAT_ERROR)?
    };
    Ok(end.split_terminator('\0'))
}

#[derive(Default)]
struct State {
    branch: Option<String>,
    oid: Option<String>,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
    untracked: Vec<String>,
}

fn parse_state(text: &str) -> Result<State, String> {
    let mut state = State::default();
    let mut oid_seen = false;
    let mut branch_seen = false;
    for record in nul_records(text)? {
        if let Some(oid) = record.strip_prefix("# branch.oid ") {
            oid_seen = true;
            if oid != "(initial)" {
                state.oid = Some(object_id(oid)?.to_owned());
            }
        } else if let Some(branch) = record.strip_prefix("# branch.head ") {
            branch_seen = true;
            if branch != "(detached)" {
                state.branch = Some(branch.to_owned());
            }
        } else if let Some(upstream) = record.strip_prefix("# branch.upstream ") {
            state.upstream = Some(upstream.to_owned());
        } else if let Some(counts) = record.strip_prefix("# branch.ab +") {
            let (ahead, behind) = counts.split_once(" -").ok_or(FORMAT_ERROR)?;
            state.ahead = count(ahead)?;
            state.behind = count(behind)?;
        } else if let Some(path) = record.strip_prefix("? ") {
            state.untracked.push(path.to_owned());
        } else if !record.starts_with("1 ") && !record.starts_with("u ") {
            return Err(FORMAT_ERROR.into());
        }
    }
    if !oid_seen || !branch_seen {
        return Err(FORMAT_ERROR.into());
    }
    Ok(state)
}

fn object_id(text: &str) -> Result<&str, String> {
    if matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(text)
    } else {
        Err(FORMAT_ERROR.into())
    }
}

async fn state(repo: &Guarded) -> Result<State, String> {
    state_within(repo, METADATA_LIMIT).await
}

async fn state_within(repo: &Guarded, limit: usize) -> Result<State, String> {
    let mut args = [
        "status",
        "--porcelain=v2",
        "--branch",
        "--ahead-behind",
        "--no-renames",
        "--no-show-stash",
        "--untracked-files=all",
        "-z",
    ];
    let mut output = repo.run(&args, limit).await?.check("status")?;
    if output.stdout.len() > limit {
        // Too many names to list: Git then names only the folders that are new as a whole.
        args[6] = "--untracked-files=normal";
        output = repo.read(&args).await?;
    }
    parse_state(output.metadata()?)
}

async fn head_tree(root: &Path, state: &State) -> Result<String, String> {
    if let Some(oid) = &state.oid {
        return Ok(oid.clone());
    }
    let empty = read(root, &["hash-object", "-t", "tree", "--stdin"]).await?;
    Ok(object_id(empty.metadata()?.trim_end())?.to_owned())
}

async fn base_tree(root: &Path, state: &State) -> Result<(Option<String>, Option<String>), String> {
    let refs = read(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(symref)",
            "refs/heads/main",
            "refs/heads/master",
            "refs/remotes/origin",
        ],
    )
    .await?;
    let refs = refs
        .metadata()?
        .lines()
        .map(|line| {
            line.split_once('\0')
                .ok_or_else(|| FORMAT_ERROR.to_string())
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let origin_head = refs
        .get("refs/remotes/origin/HEAD")
        .copied()
        .filter(|target| target.starts_with("refs/remotes/origin/") && refs.contains_key(target));
    let reference = ["refs/heads/main", "refs/heads/master"]
        .into_iter()
        .find(|name| refs.contains_key(name))
        .or(origin_head)
        .or_else(|| {
            ["refs/remotes/origin/main", "refs/remotes/origin/master"]
                .into_iter()
                .find(|name| refs.contains_key(name))
        });
    let Some(reference) = reference else {
        return Ok((None, None));
    };
    let base = reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/origin/"))
        .ok_or(FORMAT_ERROR)?;
    let tree = if state.branch.as_deref() == Some(base) {
        if state.upstream.is_some() {
            let upstream = run(
                root,
                &["rev-parse", "--verify", "--quiet", "@{upstream}^{commit}"],
                true,
                METADATA_LIMIT,
            )
            .await?;
            if upstream.status.code() == Some(1) {
                None
            } else {
                Some(object_id(upstream.check("rev-parse")?.metadata()?.trim_end())?.to_owned())
            }
        } else {
            None
        }
    } else if let Some(oid) = &state.oid {
        let merge = run(root, &["merge-base", oid, reference], true, METADATA_LIMIT).await?;
        if merge.status.code() == Some(1) {
            None
        } else {
            Some(object_id(merge.check("merge-base")?.metadata()?.trim_end())?.to_owned())
        }
    } else {
        None
    };
    Ok((Some(base.to_owned()), tree))
}

#[derive(Clone, Serialize)]
struct FileChange {
    path: String,
    status: char,
    added: u64,
    removed: u64,
    binary: bool,
    /// Set for a folder of untracked files ("node_modules/") shown as one line: how many it holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<u64>,
}

struct Entry<'a> {
    old: Option<&'a str>,
    path: &'a str,
    status: char,
    added: u64,
    removed: u64,
    binary: bool,
    symlink: bool,
}

impl Entry<'_> {
    fn display_path(&self) -> String {
        match self.old {
            Some(old) => format!("{old} -> {}", self.path),
            None => self.path.to_owned(),
        }
    }

    fn into_change(self) -> FileChange {
        FileChange {
            path: self.display_path(),
            status: self.status,
            added: self.added,
            removed: self.removed,
            binary: self.binary,
            files: None,
        }
    }
}

fn count(text: &str) -> Result<u64, String> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(FORMAT_ERROR.into());
    }
    text.parse().map_err(|_| FORMAT_ERROR.into())
}

fn parse_numstat<'a>(
    record: &'a str,
    records: &mut impl Iterator<Item = &'a str>,
) -> Result<Entry<'a>, String> {
    let (added, rest) = record.split_once('\t').ok_or(FORMAT_ERROR)?;
    let (removed, path) = rest.split_once('\t').ok_or(FORMAT_ERROR)?;
    let (old, path) = if path.is_empty() {
        (
            Some(records.next().ok_or(FORMAT_ERROR)?),
            records.next().ok_or(FORMAT_ERROR)?,
        )
    } else {
        (None, path)
    };
    if path.is_empty() || old == Some("") {
        return Err(FORMAT_ERROR.into());
    }
    let (added, removed, binary) = if (added, removed) == ("-", "-") {
        (0, 0, true)
    } else {
        (count(added)?, count(removed)?, false)
    };
    Ok(Entry {
        old,
        path,
        status: 'A',
        added,
        removed,
        binary,
        symlink: false,
    })
}

fn parse_tracked(text: &str) -> Result<Vec<Entry<'_>>, String> {
    let mut records = nul_records(text)?.peekable();
    let mut entries = Vec::new();
    // Git emits all raw records before numstat. Verify that each stat matches its raw record.
    while records.peek().is_some_and(|record| record.starts_with(':')) {
        let raw = records.next().ok_or(FORMAT_ERROR)?;
        let fields: Vec<_> = raw[1..].split(' ').collect();
        let [old_mode, new_mode, _, _, code] = fields.as_slice() else {
            return Err(FORMAT_ERROR.into());
        };
        let mut code = code.chars();
        let status = code
            .next()
            .filter(|c| "ACDMRTUXB".contains(*c))
            .ok_or(FORMAT_ERROR)?;
        let first = records
            .next()
            .filter(|path| !path.is_empty())
            .ok_or(FORMAT_ERROR)?;
        let (old, path) = if matches!(status, 'R' | 'C') {
            (
                Some(first),
                records
                    .next()
                    .filter(|path| !path.is_empty())
                    .ok_or(FORMAT_ERROR)?,
            )
        } else {
            (None, first)
        };
        entries.push(Entry {
            old,
            path,
            status,
            added: 0,
            removed: 0,
            binary: false,
            symlink: *old_mode == "120000" || *new_mode == "120000",
        });
    }
    for entry in &mut entries {
        let stat = parse_numstat(records.next().ok_or(FORMAT_ERROR)?, &mut records)?;
        if (stat.old, stat.path) != (entry.old, entry.path) {
            return Err(FORMAT_ERROR.into());
        }
        (entry.added, entry.removed, entry.binary) = (stat.added, stat.removed, stat.binary);
    }
    if records.next().is_some() {
        return Err(FORMAT_ERROR.into());
    }
    Ok(entries)
}

#[derive(Clone, Copy)]
enum DiffTarget<'a> {
    Tree(&'a str),
    Staged,
    Unstaged,
}

impl<'a> DiffTarget<'a> {
    fn args(self, format: &[&'a str]) -> Vec<&'a str> {
        let mut args = DIFF_ARGS.to_vec();
        args.extend_from_slice(format);
        match self {
            Self::Tree(tree) => args.push(tree),
            // A rename is two individually stageable paths in these scopes.
            Self::Staged => args.extend(["--no-renames", "--ita-invisible-in-index", "--cached"]),
            Self::Unstaged => args.extend(["--no-renames", "--ita-invisible-in-index"]),
        }
        args.push("--");
        args
    }
}

async fn tracked(repo: &Guarded, target: DiffTarget<'_>) -> Result<Output, String> {
    let args = target.args(&["--raw", "--numstat", "-z"]);
    repo.read(&args).await
}

fn check_path(root: &Path, path: &str) -> Result<(), String> {
    if path.contains('\\') || path.split('/').any(|part| part.is_empty() || part == ".") {
        return Err("Choose a file inside the Git work tree.".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = crate::tools::resolve_at(&root, Path::new(path), true)?;
    match path.symlink_metadata() {
        Ok(_) => {
            crate::tools::entry_metadata(&path)?;
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) => {}
        Err(e) => return Err(e.to_string()),
    }
    Ok(())
}

async fn untracked_diff(
    repo: &Guarded,
    path: &str,
    old_blob: Option<&str>,
    stats: bool,
) -> Result<Output, String> {
    let root = &repo.root;
    check_path(root, path)?;
    if !root.join(path).is_file() {
        return Err("That untracked file is no longer available.".into());
    }
    let mut args = DIFF_ARGS.to_vec();
    args.push("--no-index");
    if stats {
        args.extend(["--numstat", "-z"]);
    }
    let relative = format!("./{path}");
    args.extend([
        "--",
        if old_blob.is_some() { "-" } else { "/dev/null" },
        &relative,
    ]);
    let limit = if stats { METADATA_LIMIT } else { DIFF_LIMIT };
    let mut command = repo.command();
    let output = if let Some(blob) = old_blob {
        // A staged deletion can leave a replacement on disk. Compare it to the old blob
        // through a pipe so neither the index nor the work tree needs a temporary file.
        let mut source = git_command(root, true);
        source.args(["cat-file", "blob", blob]).stderr(Stdio::null());
        let mut source = crate::shell::create_process(|| source.spawn())
            .map_err(|e| format!("Could not read the Git blob: {e}"))?;
        let stdin: Stdio = source
            .stdout
            .take()
            .expect("piped stdout")
            .try_into()
            .map_err(|e| format!("Could not pipe the Git blob: {e}"))?;
        command.stdin(stdin);
        let (result, status) = tokio::join!(
            execute(command, &args, limit, None),
            timeout(Duration::from_secs(10), source.wait()),
        );
        let output = result?;
        if !status.is_ok_and(|status| status.is_ok_and(|status| status.success())) {
            return Err("Git could not read the original file.".into());
        }
        output
    } else {
        execute(command, &args, limit, None).await?
    };
    if output.status.code() == Some(1) && !output.stdout.is_empty() {
        return Ok(output); // --no-index exits 1 when a diff exists.
    }
    output.check("diff")
}

/// A file that is deleted in `tree` but on disk, compared with its old blob. None when it is the same.
async fn replaced_file(repo: &Guarded, path: &str, blob: &str) -> Result<Option<FileChange>, String> {
    let mut change = FileChange { path: path.to_owned(), status: 'M', added: 0, removed: 0, binary: false, files: None };
    if check_path(&repo.root, path).is_err() {
        return Ok(Some(change)); // Visible but unread, like any blocked file.
    }
    let output = untracked_diff(repo, path, Some(blob), true).await?;
    let mut records = nul_records(output.metadata()?)?;
    let Some(record) = records.next() else {
        return Ok(None);
    };
    let entry = parse_numstat(record, &mut records)?;
    if entry.old != Some("-") || entry.path.strip_prefix("./") != Some(path) || records.next().is_some() {
        return Err(FORMAT_ERROR.into());
    }
    (change.added, change.removed, change.binary) = (entry.added, entry.removed, entry.binary);
    Ok(Some(change))
}

async fn changes(
    repo: &Guarded,
    tree: &str,
    untracked: &[FileChange],
) -> Result<Vec<FileChange>, String> {
    let output = tracked(repo, DiffTarget::Tree(tree)).await?;
    let mut files: BTreeMap<_, _> = parse_tracked(output.metadata()?)?
        .into_iter()
        .map(|entry| (entry.path.to_owned(), entry.into_change()))
        .collect();
    for file in untracked {
        if files
            .get(&file.path)
            .is_some_and(|tracked| tracked.status == 'D')
        {
            let blob = format!("{tree}:{}", file.path);
            if let Some(change) = replaced_file(repo, &file.path, &blob).await? {
                files.insert(file.path.clone(), change);
            } else {
                files.remove(&file.path);
            }
        } else {
            files.insert(file.path.clone(), file.clone());
        }
    }
    Ok(files.into_values().collect())
}

#[derive(Clone, Serialize)]
struct Comparison {
    files: Vec<FileChange>,
    added: u64,
    removed: u64,
}

#[derive(Clone, Serialize)]
pub struct RepoStatus {
    repo: bool,
    branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    head: Option<String>,
    /// The whole id of the commit that is checked out.
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
    base: Option<String>,
    uncommitted: Vec<FileChange>,
    staged: Vec<FileChange>,
    unstaged: Vec<FileChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vs_base: Option<Comparison>,
    /// The repository's own Git filters, which do not run here: files that use one may show as changed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    filters_off: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum GitStatus {
    Outside { repo: bool },
    Inside(Box<RepoStatus>),
}

type LastStatus = Option<(u64, Result<GitStatus, String>)>;

/// Status requests of one workspace: at most one runs, and one more waits for it.
#[derive(Default)]
struct StatusQueue {
    asked: AtomicU64,
    last: Mutex<LastStatus>,
}

/// The panel asks after each reply and each time the window comes back. While one status runs, every
/// later request shares the one that starts after it, so slow ones cannot pile up.
async fn shared_status(root: PathBuf) -> Result<GitStatus, String> {
    static QUEUES: std::sync::Mutex<BTreeMap<PathBuf, Arc<StatusQueue>>> = std::sync::Mutex::new(BTreeMap::new());
    let queue = QUEUES.lock().unwrap().entry(root.clone()).or_default().clone();
    let result = queue.run(|| status(&root)).await;
    let mut queues = QUEUES.lock().unwrap();
    if Arc::strong_count(&queue) == 2 {
        queues.remove(&root); // Nobody else waits, so nothing is kept.
    }
    result
}

impl StatusQueue {
    async fn run<F: Future<Output = Result<GitStatus, String>>>(&self, read: impl FnOnce() -> F) -> Result<GitStatus, String> {
        let mine = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        let mut last = self.last.lock().await;
        if let Some((_, result)) = last.as_ref().filter(|(covers, _)| *covers >= mine) {
            return result.clone();
        }
        let covers = self.asked.load(Ordering::SeqCst);
        let result = read().await;
        *last = Some((covers, result.clone()));
        result
    }
}

async fn status(project: &Path) -> Result<GitStatus, String> {
    let Some(root) = work_tree(project).await? else {
        return Ok(GitStatus::Outside { repo: false });
    };
    let repo = Guarded::new(&root).await?;
    let mut state = state(&repo).await?;
    let paths = std::mem::take(&mut state.untracked);
    let (head_tree, (base, base_tree), untracked) = tokio::try_join!(
        head_tree(&root, &state),
        base_tree(&root, &state),
        async {
            let root = root.clone();
            tokio::task::spawn_blocking(move || untracked::changes(&root, paths)).await.map_err(|e| e.to_string())
        },
    )?;
    let (uncommitted, staged, unstaged, vs_base) = tokio::try_join!(
        changes(&repo, &head_tree, &untracked),
        tracked(&repo, DiffTarget::Staged),
        tracked(&repo, DiffTarget::Unstaged),
        async {
            let Some(tree) = base_tree else {
                return Ok::<_, String>(None);
            };
            let files = changes(&repo, &tree, &untracked).await?;
            let added = files.iter().map(|file| file.added).sum();
            let removed = files.iter().map(|file| file.removed).sum();
            Ok(Some(Comparison {
                files,
                added,
                removed,
            }))
        },
    )?;
    let staged = parse_tracked(staged.metadata()?)?
        .into_iter()
        .map(Entry::into_change)
        .collect();
    let mut unstaged: Vec<_> = parse_tracked(unstaged.metadata()?)?
        .into_iter()
        .map(Entry::into_change)
        .chain(untracked)
        .collect();
    unstaged.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let head = if state.branch.is_none() {
        let output = read(&root, &["rev-parse", "--short", &head_tree]).await?;
        Some(output.metadata()?.trim_end().to_owned())
    } else {
        None
    };
    Ok(GitStatus::Inside(Box::new(RepoStatus {
        repo: true,
        branch: state.branch,
        head,
        commit: state.oid,
        upstream: state.upstream,
        ahead: state.ahead,
        behind: state.behind,
        base,
        uncommitted,
        staged,
        unstaged,
        vs_base,
        filters_off: repo.off,
    })))
}

#[derive(Serialize)]
pub struct Diff {
    text: String,
    truncated: bool,
    /// The file is not UTF-8, so `text` shows replacement characters and no hunk of it can be staged.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    lossy: bool,
}

async fn diff(root: &Path, path: &str, scope: &str) -> Result<Diff, String> {
    diff_in(&Guarded::new(root).await?, path, scope).await
}

async fn diff_in(repo: &Guarded, path: &str, scope: &str) -> Result<Diff, String> {
    let root = &repo.root;
    let state = state(repo).await?;
    let tree = match scope {
        "uncommitted" => Some(head_tree(root, &state).await?),
        "base" => Some(
            base_tree(root, &state)
                .await?
                .1
                .ok_or("There is no Git base to compare.")?,
        ),
        "staged" | "unstaged" => None,
        _ => return Err("Unknown Git diff scope.".into()),
    };
    let target = match tree.as_deref() {
        Some(tree) => DiffTarget::Tree(tree),
        None if scope == "staged" => DiffTarget::Staged,
        None => DiffTarget::Unstaged,
    };
    let output = tracked(repo, target).await?;
    let entries = parse_tracked(output.metadata()?)?;
    let entry = entries
        .iter()
        .find(|entry| entry.path == path)
        .or_else(|| entries.iter().find(|entry| entry.display_path() == path));
    let current_path = entry.map_or(path, |entry| entry.path);
    check_path(root, current_path)?;
    if entry.is_some_and(|entry| entry.symlink) {
        return Err("Git diffs for symbolic links are not available.".into());
    }
    let bytes = if scope != "staged"
        && state
            .untracked
            .iter()
            .any(|untracked| untracked == current_path)
    {
        let blob = entry
            .filter(|entry| entry.status == 'D')
            .and_then(|_| tree.as_ref().map(|tree| format!("{tree}:{current_path}")));
        untracked_diff(repo, current_path, blob.as_deref(), false)
            .await?
            .stdout
    } else if let Some(entry) = entry {
        let mut args = target.args(&[
            "--patch",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--submodule=short",
        ]);
        if let Some(old) = entry.old {
            check_path(root, old)?;
            args.push(old);
        }
        args.push(entry.path);
        // A literal pathspec can still select descendants when a file replaces a directory.
        for selector in std::iter::once(entry.path).chain(entry.old) {
            let prefix = format!("{selector}/");
            if entries.iter().any(|candidate| {
                candidate.path.starts_with(&prefix)
                    || candidate.old.is_some_and(|old| old.starts_with(&prefix))
            }) {
                return Err("This Git path also matches changes inside a directory.".into());
            }
        }
        repo.run(&args, DIFF_LIMIT)
            .await?
            .check("diff")?
            .stdout
    } else {
        Vec::new()
    };
    let (text, truncated) = bounded_text(&bytes, DIFF_LIMIT);
    // A character cut by the limit is not a fault of the file.
    let lossy = std::str::from_utf8(&bytes[..bytes.len().min(DIFF_LIMIT)])
        .is_err_and(|error| error.error_len().is_some() || bytes.len() <= DIFF_LIMIT);
    Ok(Diff { text, truncated, lossy })
}

fn plain_mode(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

async fn index_file(root: &Path, path: &str) -> Result<bool, String> {
    check_path(root, path)?;
    let single_file = "Choose a single regular file.";
    if root.join(path).is_dir() {
        return Err(single_file.into());
    }
    let top = path.split('/').next().ok_or(single_file)?;
    let output = read(root, &["ls-files", "--stage", "-z", "--", top]).await?;
    let mut merged = false;
    for record in nul_records(output.metadata()?)? {
        let (metadata, entry) = record.split_once('\t').ok_or(FORMAT_ERROR)?;
        if entry == path {
            let (mode, _) = metadata.split_once(' ').ok_or(FORMAT_ERROR)?;
            if !plain_mode(mode) {
                return Err(single_file.into());
            }
            merged = metadata.ends_with(" 0");
        } else if entry
            .strip_prefix(path)
            .is_some_and(|tail| tail.starts_with('/'))
            || path
                .strip_prefix(entry)
                .is_some_and(|tail| tail.starts_with('/'))
        {
            // A single path may otherwise remove descendants, or replace a tracked parent file.
            return Err(single_file.into());
        }
    }
    Ok(merged)
}

async fn stage_file(root: &Path, path: &str) -> Result<(), String> {
    let _lock = mutation()?;
    index_file(root, path).await?;
    run(root, &["add", "--", path], false, OUTPUT_LIMIT)
        .await?
        .check("add")?;
    Ok(())
}

async fn unstage_file(root: &Path, path: &str) -> Result<(), String> {
    let _lock = mutation()?;
    index_file(root, path).await?;
    let head = head_oid(
        run(
            root,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            true,
            128,
        )
        .await?,
    )?;
    if let Some(head) = head {
        let output = read(root, &["ls-tree", "-z", &head, "--", path]).await?;
        for record in nul_records(output.metadata()?)? {
            let (metadata, entry) = record.split_once('\t').ok_or(FORMAT_ERROR)?;
            let (mode, _) = metadata.split_once(' ').ok_or(FORMAT_ERROR)?;
            if entry != path || !plain_mode(mode) {
                return Err("Choose a single regular file.".into());
            }
        }
        run(
            root,
            &["reset", "--quiet", &head, "--", path],
            false,
            OUTPUT_LIMIT,
        )
        .await?
        .check("reset")?;
    } else {
        run(
            root,
            &["rm", "--cached", "--force", "--ignore-unmatch", "--", path],
            false,
            OUTPUT_LIMIT,
        )
        .await?
        .check("rm")?;
    }
    Ok(())
}

fn quoted_patch_path(path: &str) -> String {
    let mut quoted = String::from("\"");
    // check_path excludes quotes, backslashes, and control characters from the filename.
    for byte in path.bytes() {
        if byte.is_ascii_graphic() || byte == b' ' {
            quoted.push(char::from(byte));
        } else {
            write!(quoted, "\\{byte:03o}").expect("writing to a string");
        }
    }
    quoted.push('"');
    quoted
}

fn hunk_count(range: &str) -> Result<u64, String> {
    let (start, length) = range.split_once(',').unwrap_or((range, "1"));
    let start = count(start)?;
    let length = count(length)?;
    if start > u64::from(u32::MAX) || length > HUNK_LIMIT as u64 || (start == 0 && length != 0) {
        return Err(FORMAT_ERROR.into());
    }
    Ok(length)
}

fn validated_hunk(path: &str, patch: &str) -> Result<String, String> {
    let invalid = "Provide one valid text hunk for the selected file.";
    if !patch.ends_with('\n') || patch.contains('\0') {
        return Err(invalid.into());
    }
    let old = format!("a/{path}");
    let new = format!("b/{path}");
    let quoted_old = quoted_patch_path(&old);
    let quoted_new = quoted_patch_path(&new);
    let mut lines = patch.split_terminator('\n').peekable();
    if lines
        .peek()
        .is_some_and(|line| line.starts_with("diff --git "))
    {
        let header = lines.next().ok_or(invalid)?;
        if header != format!("diff --git {old} {new}")
            && header != format!("diff --git {quoted_old} {quoted_new}")
        {
            return Err(invalid.into());
        }
    }
    if let Some(index) = lines.peek().and_then(|line| line.strip_prefix("index ")) {
        let (oids, mode) = index.split_once(' ').unwrap_or((index, "100644"));
        let (before, after) = oids.split_once("..").ok_or(invalid)?;
        if !plain_mode(mode)
            || [before, after].iter().any(|oid| {
                !(4..=64).contains(&oid.len()) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(invalid.into());
        }
        lines.next();
    }
    for (prefix, plain, quoted) in [("--- ", &old, &quoted_old), ("+++ ", &new, &quoted_new)] {
        let name = lines
            .next()
            .and_then(|line| line.strip_prefix(prefix))
            .ok_or(invalid)?;
        let name = name.strip_suffix('\t').unwrap_or(name);
        if name != plain && name != quoted {
            return Err(invalid.into());
        }
    }
    let header = lines.next().ok_or(invalid)?;
    let (ranges, suffix) = header
        .strip_prefix("@@ -")
        .and_then(|line| line.split_once(" @@"))
        .ok_or(invalid)?;
    if !suffix.is_empty() && !suffix.starts_with(' ') {
        return Err(invalid.into());
    }
    let (old_range, new_range) = ranges.split_once(" +").ok_or(invalid)?;
    let old_count = hunk_count(old_range).map_err(|_| invalid)?;
    let new_count = hunk_count(new_range).map_err(|_| invalid)?;
    let (mut old_lines, mut new_lines) = (0, 0);
    let mut changed = false;
    let mut previous_line = false;
    let mut body = String::new();
    for line in lines {
        match line.as_bytes().first() {
            Some(b' ') => {
                old_lines += 1;
                new_lines += 1;
            }
            Some(b'-') => {
                old_lines += 1;
                changed = true;
            }
            Some(b'+') => {
                new_lines += 1;
                changed = true;
            }
            _ if previous_line && line == r"\ No newline at end of file" => {
                previous_line = false;
                writeln!(body, "{line}").expect("writing to a string");
                continue;
            }
            _ => return Err(invalid.into()),
        }
        previous_line = true;
        writeln!(body, "{line}").expect("writing to a string");
    }
    if !changed || (old_lines, new_lines) != (old_count, new_count) {
        return Err(invalid.into());
    }
    // Give Git only the verified path headers and hunk. Blob metadata describes the full diff.
    Ok(format!(
        "diff --git {quoted_old} {quoted_new}\n--- {quoted_old}\n+++ {quoted_new}\n{header}\n{body}"
    ))
}

async fn apply_hunk(root: &Path, path: &str, patch: &str, reverse: bool) -> Result<(), String> {
    let _lock = mutation()?;
    if patch.len() > HUNK_LIMIT {
        return Err("A Git hunk must be at most 128 KiB.".into());
    }
    if !index_file(root, path).await? {
        return Err("Staging a hunk requires a regular file in the index.".into());
    }
    // Git would store the replacement characters of a lossy diff in place of the file's own bytes.
    if patch.contains(char::REPLACEMENT_CHARACTER)
        && diff(root, path, if reverse { "staged" } else { "unstaged" }).await?.lossy
    {
        return Err("This file is not UTF-8, so its parts cannot be staged. Stage the whole file.".into());
    }
    let patch = validated_hunk(path, patch)?;
    let mut args = vec![
        "apply",
        "--cached",
        "--unidiff-zero",
        "--no-ignore-whitespace",
        "--whitespace=nowarn",
    ];
    if reverse {
        args.push("--reverse");
    }
    args.push("-");
    execute(
        git_command(root, false),
        &args,
        OUTPUT_LIMIT,
        Some(patch.as_bytes()),
    )
    .await?
    .check("apply")?;
    Ok(())
}

#[derive(Serialize)]
pub struct Commit {
    sha: String,
    summary: String,
}

async fn commit(root: &Path, message: &str, staged_only: bool) -> Result<Commit, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("Enter a commit message.".into());
    }
    let lock = mutation()?;
    let _committing = COMMITTING.try_lock().map_err(|_| "Another Git operation is in progress.")?;
    if staged_only {
        let output = run(
            root,
            &[
                "diff",
                "--cached",
                "--quiet",
                "--ita-invisible-in-index",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                "--",
            ],
            true,
            OUTPUT_LIMIT,
        )
        .await?;
        if output.status.success() {
            return Err("There are no staged changes to commit.".into());
        }
        if output.status.code() != Some(1) {
            output.check("diff")?;
        }
    } else {
        run(root, &["add", "-A", "--", "."], false, OUTPUT_LIMIT)
            .await?
            .check("add")?;
    }
    drop(lock);
    let args = ["commit", "--message", message];
    tokio::select! {
        output = run(root, &args, false, OUTPUT_LIMIT) => output?.check("commit")?,
        () = STOP_COMMIT.notified() => return Err("The commit was stopped, with the hooks it ran.".into()),
    };
    let output = read(root, &["log", "-1", "--format=%H%x00%s", "HEAD", "--"]).await?;
    let (sha, summary) = output
        .metadata()?
        .trim_end_matches(['\r', '\n'])
        .split_once('\0')
        .ok_or(FORMAT_ERROR)?;
    Ok(Commit {
        sha: object_id(sha)?.to_owned(),
        summary: summary.to_owned(),
    })
}

async fn suggest_message(root: &Path) -> Result<String, String> {
    let repo = Guarded::new(root).await?;
    let state = state(&repo).await?;
    let tree = head_tree(root, &state).await?;
    let output = tracked(&repo, DiffTarget::Tree(&tree)).await?;
    let mut files: BTreeMap<_, _> = parse_tracked(output.metadata()?)?
        .into_iter()
        .map(|entry| (entry.path, entry.status))
        .collect();
    for path in &state.untracked {
        files
            .entry(path)
            .and_modify(|status| *status = 'M')
            .or_insert('A');
    }
    let Some((&path, _)) = files.first_key_value() else {
        return Ok(String::new());
    };
    let verb = match (
        files.values().all(|&s| s == 'A'),
        files.values().all(|&s| s == 'D'),
    ) {
        (true, _) => "Add",
        (_, true) => "Remove",
        _ => "Update",
    };
    let name: String = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .chars()
        .filter(|ch| !ch.is_control())
        .take(80)
        .collect();
    Ok(match files.len() {
        1 => format!("{verb} {name}"),
        2 => format!("{verb} {name} and 1 more file"),
        n => format!("{verb} {name} and {} more files", n - 1),
    })
}

#[derive(Serialize)]
pub struct Push {
    output: String,
}

/// What the user saw when they said yes to a push.
#[derive(serde::Deserialize)]
pub struct Shown {
    branch: Option<String>,
    commit: Option<String>,
    upstream: Option<String>,
}

const MOVED: &str = "The branch changed since you looked, so nothing was pushed. Look at it again, then push.";

async fn push(root: &Path, shown: &Shown) -> Result<Push, String> {
    let _lock = mutation()?;
    let now = state(&Guarded::new(root).await?).await?;
    if now.branch.is_some() && (now.branch != shown.branch || now.oid != shown.commit || now.upstream != shown.upstream) { return Err(MOVED.into()); }
    push_locked(root, None).await
}

async fn push_locked(root: &Path, approved: Option<&prs::Local>) -> Result<Push, String> {
    let branch = run(
        root,
        &["symbolic-ref", "--quiet", "HEAD"],
        true,
        METADATA_LIMIT,
    )
    .await?;
    if branch.status.code() == Some(1) {
        return Err("Switch to a branch before pushing.".into());
    }
    let branch = branch.check("symbolic-ref")?;
    let branch = branch.metadata()?.trim_end();
    let upstream = read(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(upstream:remotename)%00%(upstream:remoteref)",
            branch,
        ],
    )
    .await?;
    let Some(line) = upstream.metadata()?.lines().find(|line| {
        line.split_once('\0')
            .is_some_and(|(name, _)| name == branch)
    }) else {
        return Err("Commit this branch before pushing.".into());
    };
    let (_, tracking) = line.split_once('\0').ok_or(FORMAT_ERROR)?;
    let (remote, destination) = tracking.split_once('\0').ok_or(FORMAT_ERROR)?;
    let mut args = vec![
        "push",
        "--progress",
        "--no-mirror",
        "--no-follow-tags",
        "--recurse-submodules=no",
    ];
    let (remote, destination) = if remote.is_empty() && destination.is_empty() {
        let remotes = read(root, &["remote"]).await?;
        if !remotes.metadata()?.lines().any(|name| name == "origin") {
            return Err("This branch has no upstream and the project has no origin remote.".into());
        }
        args.push("--set-upstream");
        ("origin", branch)
    } else if remote.is_empty() || !destination.starts_with("refs/heads/") {
        return Err("This branch has no usable push destination.".into());
    } else {
        (remote, destination)
    };
    if let Some(expected) = approved {
        if !expected.matches_push(branch, remote, destination) ||
            Some(read(root, &["rev-parse", "--verify", branch]).await?.metadata()?.trim()) != expected.commit() {
            return Err("The branch changed. Refresh before pushing.".into());
        }
    }
    let refspec = format!("{branch}:{destination}");
    args.extend(["--", remote, &refspec]);
    let mut command = git_command(root, false);
    command.env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", format!("remote.{remote}.mirror"))
        .env("GIT_CONFIG_VALUE_0", "false");
    let output = execute(command, &args, OUTPUT_LIMIT, None)
        .await?
        .check("push")?;
    Ok(Push {
        output: output.text(),
    })
}

#[tauri::command]
pub async fn git_status(webview: tauri::Webview, project: String, chat: Option<String>) -> Result<GitStatus, String> {
    crate::attach::main_only(&webview)?;
    shared_status(owner_workspace_root(&project, chat.as_deref())?).await
}

#[tauri::command]
pub async fn git_diff(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    path: String,
    scope: String,
) -> Result<Diff, String> {
    crate::attach::main_only(&webview)?;
    diff(&project_repo(&project, chat.as_deref()).await?, &path, &scope).await
}

#[tauri::command]
pub async fn git_stage_file(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    path: String,
) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    stage_file(&project_repo(&project, chat.as_deref()).await?, &path).await
}

#[tauri::command]
pub async fn git_unstage_file(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    path: String,
) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    unstage_file(&project_repo(&project, chat.as_deref()).await?, &path).await
}

#[tauri::command]
pub async fn git_stage_hunk(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    path: String,
    patch: String,
) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    apply_hunk(&project_repo(&project, chat.as_deref()).await?, &path, &patch, false).await
}

#[tauri::command]
pub async fn git_unstage_hunk(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    path: String,
    patch: String,
) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    apply_hunk(&project_repo(&project, chat.as_deref()).await?, &path, &patch, true).await
}

#[tauri::command]
pub async fn git_commit(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    message: String,
    staged_only: Option<bool>,
) -> Result<Commit, String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    commit(
        &project_repo(&project, chat.as_deref()).await?,
        &message,
        staged_only.unwrap_or(false),
    )
    .await
}

/// Ends a commit whose hooks take too long. Does nothing when no commit runs.
#[tauri::command]
pub fn git_commit_stop(webview: tauri::Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    STOP_COMMIT.notify_waiters();
    Ok(())
}

#[tauri::command]
pub async fn git_suggest_message(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
) -> Result<String, String> {
    crate::attach::main_only(&webview)?;
    suggest_message(&project_repo(&project, chat.as_deref()).await?).await
}

#[derive(Serialize)]
pub struct ReviewBundle {
    scope: String,
    branch: Option<String>,
    base: Option<String>,
    files: Vec<FileChange>,
    diff: String,
    truncated: bool,
    skipped_hidden: usize,
}

fn review_path_allowed(display_path: &str) -> bool {
    display_path.split(" -> ").all(|part| {
        let p = Path::new(part);
        crate::tools::check_rel(p, false).is_ok()
            && !part
                .split(['/', '\\'])
                .any(|seg| !seg.is_empty() && crate::tools::dimmed(seg))
    })
}

fn scope_to_project(display_path: &str, prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(display_path.to_owned());
    }
    let parts: Option<Vec<&str>> = display_path
        .split(" -> ")
        .map(|part| part.strip_prefix(prefix).filter(|rel| !rel.is_empty()))
        .collect();
    parts.map(|p| p.join(" -> "))
}

/// Build a frozen, bounded diff bundle for read-only code review confined to `project_dir`,
/// omitting hidden/secret files and returning project-relative paths.
async fn review_bundle(project_dir: &Path, scope: &str) -> Result<ReviewBundle, String> {
    if !matches!(scope, "uncommitted" | "base") {
        return Err("Unknown Git review scope.".into());
    }
    let canonical_project = project_dir.canonicalize().map_err(|e| e.to_string())?;
    crate::tools::check_workspace_root(&canonical_project)?;
    let root = work_tree(project_dir)
        .await?
        .ok_or("This project is not in a Git work tree.")?;
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    canonical_project
        .strip_prefix(&canonical_root)
        .map_err(|_| "This project is outside its Git work tree.")?;
    let prefix = read(project_dir, &["rev-parse", "--show-prefix"])
        .await?
        .metadata()?
        .trim_end_matches(['\r', '\n'])
        .to_owned();
    let GitStatus::Inside(repo) = status(&root).await? else {
        return Err("This project is not a Git repository.".into());
    };
    let raw_files = if scope == "base" {
        repo.vs_base
            .ok_or("There is no Git base branch to compare.")?
            .files
    } else {
        repo.uncommitted
    };
    let mut scoped = Vec::new();
    for mut f in raw_files {
        let Some(project_rel) = scope_to_project(&f.path, &prefix) else {
            continue;
        };
        let repo_path = std::mem::replace(&mut f.path, project_rel);
        scoped.push((repo_path, f));
    }
    if scoped.is_empty() {
        return Err("There are no changes to review.".into());
    }
    let mut allowed = Vec::new();
    let mut skipped_hidden = 0usize;
    for (repo_path, f) in scoped {
        if review_path_allowed(&f.path)
            && repo_path
                .split(" -> ")
                .all(|part| check_path(&root, part.trim_end_matches('/')).is_ok())
        {
            allowed.push((repo_path, f));
        } else {
            skipped_hidden += 1;
        }
    }
    if allowed.is_empty() {
        return Err("Only hidden or secret files changed; nothing allowed to review.".into());
    }
    let mut combined = String::new();
    let mut truncated = false;
    let guarded = Guarded::new(&root).await?;
    // Fetch diffs in bounded parallel waves of 4 (preserving deterministic file order)
    // and stop early as soon as REVIEW_DIFF_LIMIT is reached.
    let mut pending: Vec<&str> = Vec::new();
    for (repo_path, f) in &allowed {
        if f.binary { continue; }
        if f.files.is_some() { truncated = true; continue; }
        pending.push(repo_path.as_str());
    }
    'waves: for chunk in pending.chunks(4) {
        let f0 = async { match chunk.first() { Some(p) => Some(diff_in(&guarded, p, scope).await), None => None } };
        let f1 = async { match chunk.get(1) { Some(p) => Some(diff_in(&guarded, p, scope).await), None => None } };
        let f2 = async { match chunk.get(2) { Some(p) => Some(diff_in(&guarded, p, scope).await), None => None } };
        let f3 = async { match chunk.get(3) { Some(p) => Some(diff_in(&guarded, p, scope).await), None => None } };
        let (r0, r1, r2, r3) = tokio::join!(f0, f1, f2, f3);
        let mut wave = Vec::with_capacity(chunk.len());
        for r in [r0, r1, r2, r3].into_iter().flatten() {
            wave.push(r?);
        }
        for d in wave {
            if d.truncated {
                truncated = true;
            }
            if d.text.is_empty() {
                continue;
            }
            let need = d.text.len() + usize::from(!combined.is_empty());
            if combined.len() + need > REVIEW_DIFF_LIMIT {
                let room = REVIEW_DIFF_LIMIT
                    .saturating_sub(combined.len() + usize::from(!combined.is_empty()));
                if room > 0 {
                    if !combined.is_empty() {
                        combined.push('\n');
                    }
                    let end = d.text.floor_char_boundary(room.min(d.text.len()));
                    combined.push_str(&d.text[..end]);
                }
                truncated = true;
                break 'waves;
            }
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&d.text);
        }
    }
    let files = allowed.into_iter().map(|(_, f)| f).collect();
    Ok(ReviewBundle {
        scope: scope.to_owned(),
        branch: repo.branch,
        base: repo.base,
        files,
        diff: combined,
        truncated,
        skipped_hidden,
    })
}

#[tauri::command]
pub async fn git_review_bundle(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    scope: String,
) -> Result<ReviewBundle, String> {
    crate::attach::main_only(&webview)?;
    review_bundle(&owner_workspace_root(&project, chat.as_deref())?, &scope).await
}

#[tauri::command]
pub async fn git_push(webview: tauri::Webview, project: String, chat: Option<String>, shown: Shown) -> Result<Push, String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    push(&project_repo(&project, chat.as_deref()).await?, &shown).await
}

#[tauri::command]
pub async fn git_worktree_create(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    project: String,
    branch: Option<String>,
    title: Option<String>,
) -> Result<ChatSummary, String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let _lock = mutation()?;
    let project_dir = crate::files::project_root(&project)?;
    let chat = store::new_id();
    let branch = branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("progravity/{chat}"));
    let title: String = title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Worktree: {branch}").chars().take(160).collect());
    let data = store::data_dir()?;
    let (main, worktree) = worktrees::create(&project_dir, &data, &project, &chat, &branch).await?;
    let account = crate::accounts::active_id(&app);
    match store::create_worktree_chat(chat, &project, &title, &account, worktree.clone()) {
        Ok(summary) => {
            use tauri::Emitter;
            let _ = app.emit_to("main", "chat-organized", &summary);
            Ok(summary)
        }
        Err(error) => Err(worktrees::rollback_creation(&main, &worktree, error).await),
    }
}

#[derive(Serialize)]
pub struct WorktreeHandoff {
    mode: String,
    branch: String,
    removed: bool,
    summary: String,
}

#[tauri::command]
pub async fn git_worktree_handoff(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    chat: String,
    mode: String,
    remove: Option<bool>,
) -> Result<WorktreeHandoff, String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let _lock = mutation()?;
    let owner = worktrees::owner(&chat)?;
    // Handoff can change the original checkout while another chat of the project is using it.
    let _idle = crate::chat::reserve_workspace(&owner.project, None)?;
    let checkout = worktrees::attached(&owner).await?;
    let (mut summary, applied) = checkout.handoff(&mode).await?;
    if let Err(error) = crate::checks::invalidate_workspace(&owner.project, None) {
        crate::log::add(format!("worktree: could not invalidate project checks ({error})"));
    }
    let mut removed = false;
    if remove.unwrap_or(false) {
        let merge = mode == "merge";
        let branch = if merge { worktrees::BranchCleanup::Merged } else { worktrees::BranchCleanup::Keep };
        match worktrees::detach(&checkout, &owner, false, branch, applied.as_ref()).await {
            Ok(()) => {
                removed = true;
                summary.push_str(if mode == "merge" { " Removed the worktree and branch." }
                    else { " Removed the worktree and kept the branch." });
            }
            Err(error) => {
                removed = checkout.root.try_exists().is_ok_and(|exists| !exists);
                summary.push_str(&format!(" Handoff succeeded, but cleanup was incomplete: {error}"));
            }
        }
        worktrees::emit_chat(&app, &chat);
    }
    Ok(WorktreeHandoff { mode, branch: checkout.branch, removed, summary })
}

#[tauri::command]
pub async fn git_worktree_remove(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    chat: String,
    force: Option<bool>,
) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let _lock = mutation()?;
    let owner = worktrees::owner(&chat)?;
    let _idle = crate::chat::reserve_workspace(&owner.project, Some(&chat))?;
    let checkout = worktrees::locate(&crate::files::project_root(&owner.project)?, &store::data_dir()?,
        &owner.project, &chat, owner.worktree.as_ref().unwrap(), true).await?;
    let force = force.unwrap_or(false);
    checkout.check_removal(force).await?;
    let branch = if force { worktrees::BranchCleanup::Force } else { worktrees::BranchCleanup::Merged };
    let result = worktrees::detach(&checkout, &owner, force, branch, None).await;
    worktrees::emit_chat(&app, &chat);
    result
}

pub(crate) async fn managed_changes(root: &Path, copy: bool) -> Result<bool, String> {
    if !crate::tools::entry_metadata(&root.join(".git"))?.is_file() { return Err(FORMAT_ERROR.into()); }
    if copy { return copies::dirty(root).await; }
    let status = Guarded::new(root).await?.read(&["status","--porcelain","--ignored","--untracked-files=normal"]).await?;
    Ok(!status.stdout.is_empty())
}

pub(crate) async fn prepare_chat_deletion(project: &str, chats: Vec<(String, store::ChatWorktree)>) -> Result<Vec<worktrees::Checkout>, String> {
    let mut checkouts = Vec::new();
    for (chat, worktree) in chats {
        let project_dir = crate::files::project_root(project)?;
        let checkout = worktrees::locate(&project_dir, &store::data_dir()?, project, &chat, &worktree, true).await?;
        checkout.check_clean_for_delete().await?;
        checkouts.push(checkout);
    }
    Ok(checkouts)
}

pub(crate) async fn cleanup_deleted_chats(project: &str, checkouts: Vec<worktrees::Checkout>) {
    for checkout in checkouts {
        if let Err(error) = worktrees::cleanup_deleted_chat(checkout, project).await {
            crate::log::add(format!("worktree: could not clean up a deleted chat ({error})"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    pub(super) struct Scratch(pub(super) PathBuf);

    impl Scratch {
        pub(super) fn new() -> Self {
            let temp = std::env::temp_dir().canonicalize().unwrap();
            // Git for Windows accepts drive paths as local remote URLs.
            #[cfg(windows)]
            let temp = PathBuf::from(temp.to_str().unwrap().trim_start_matches(r"\\?\"));
            let path = temp.join(format!("progravity-git-{}", crate::store::new_id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        pub(super) async fn init(&self) {
            fixture(&self.0, &["init", "-q", "-b", "main"]).await;
            fixture(&self.0, &["config", "--local", "user.name", "Git Test"]).await;
            fixture(
                &self.0,
                &[
                    "config",
                    "--local",
                    "user.email",
                    "git-test@example.invalid",
                ],
            )
            .await;
            fixture(&self.0, &["config", "--local", "core.autocrlf", "false"]).await;
            fixture(&self.0, &["config", "--local", "commit.gpgSign", "false"]).await;
            fixture(
                &self.0,
                &["config", "--local", "core.hooksPath", ".git/hooks"],
            )
            .await;
        }

        pub(super) fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
            fs::write(self.0.join(path), bytes).unwrap();
        }

        pub(super) fn hook(&self, name: &str, script: &str) {
            let path = format!(".git/hooks/{name}");
            self.write(&path, format!("#!/bin/sh\n{script}"));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(self.0.join(path), fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).expect("remove Git test fixture");
        }
    }

    pub(super) async fn fixture(root: &Path, args: &[&str]) -> String {
        String::from_utf8(
            run(root, args, false, METADATA_LIMIT)
                .await
                .unwrap()
                .check(args[0])
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim_end()
        .to_owned()
    }

    /// A push right after the user looked.
    async fn push_seen(root: &Path) -> Result<Push, String> {
        push(root, &serde_json::from_value(inspect(root).await).unwrap()).await
    }

    async fn inspect(root: &Path) -> serde_json::Value {
        serde_json::to_value(status(root).await.unwrap()).unwrap()
    }

    async fn worktree_repo() -> Scratch {
        let repo = Scratch::new();
        repo.init().await;
        fs::create_dir_all(repo.0.join("nested/project")).unwrap();
        repo.write("nested/project/file.txt", "nested original\n");
        repo.write("conflict.txt", "original\n");
        repo.write("second.txt", "original\n");
        fixture(&repo.0, &["add", "."]).await;
        fixture(&repo.0, &["commit", "-m", "Initial"]).await;
        repo
    }

    async fn open_worktree(repo: &Path, data: &Path, prefix: &str) -> worktrees::Checkout {
        let project = repo.join(prefix).canonicalize().unwrap();
        let (_, metadata) = worktrees::create(&project, data, "Project1", "Chat1", "progravity/test").await.unwrap();
        worktrees::locate(&project, data, "Project1", "Chat1", &metadata, false).await.unwrap()
    }

    #[tokio::test]
    async fn worktree_create_preserves_project_root_and_validates_head_and_branch() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let root = repo.0.canonicalize().unwrap();
        let head = fixture(&root, &["rev-parse", "HEAD"]).await;
        for (id, folder, branch) in [("RootChat", "", "scratch/root"), ("NestedChat", "nested/project", "scratch/nested")] {
            let project = root.join(folder);
            let (_, worktree) = worktrees::create(&project, &data.0, "Project1", id, branch).await.unwrap();
            let expected = data.0.join("worktrees").join("Project1").join(id).canonicalize().unwrap();
            assert_eq!(Path::new(&worktree.root), expected);
            assert_eq!(Path::new(&worktree.path), expected.join(folder));
            assert_eq!(worktree.branch, branch);
            assert_eq!(worktree.base, head);
            assert_eq!(fixture(&expected, &["rev-parse", "HEAD"]).await, head);
        }
        for branch in ["-new", "with space", "foo/../bar", "@{-1}", "bad\nname", "main"] {
            assert!(worktrees::create(&root, &data.0, "Project1", "Invalid", branch).await.is_err(), "{branch}");
        }
        assert!(!data.0.join("worktrees/Project1/Invalid").exists());
        fs::create_dir(root.join("missingFromHead")).unwrap();
        let missing = root.join("missingFromHead");
        assert!(worktrees::create(&missing, &data.0, "Project1", "Missing", "scratch/missing").await
            .unwrap_err().contains("missing from the committed"));
        assert!(!data.0.join("worktrees/Project1/Missing").exists());
        assert!(fixture(&root, &["branch", "--list", "scratch/missing"]).await.is_empty());
        let unborn = Scratch::new();
        unborn.init().await;
        assert!(worktrees::create(&unborn.0.canonicalize().unwrap(), &data.0, "Project1", "Unborn", "scratch/new").await
            .unwrap_err().contains("first commit"));
    }

    #[tokio::test]
    async fn worktree_apply_includes_commits_index_working_files_and_binary_additions() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "").await;
        assert_eq!(tree.handoff("apply").await.unwrap_err(), "This worktree has no changes to bring back.");
        fs::write(tree.root.join("conflict.txt"), "committed change\n").unwrap();
        fixture(&tree.root, &["commit", "-am", "Worktree commit"]).await;
        fs::write(tree.root.join("second.txt"), "unstaged change\n").unwrap();
        let binary = [0, 1, 2, 255];
        fs::write(tree.root.join("new.bin"), binary).unwrap();
        assert!(tree.handoff("apply").await.unwrap_err().contains("untracked"));
        fixture(&tree.root, &["add", "new.bin"]).await;
        let (_, applied) = tree.handoff("apply").await.unwrap();
        assert_eq!(fs::read_to_string(repo.0.join("conflict.txt")).unwrap(), "committed change\n");
        assert_eq!(fs::read_to_string(repo.0.join("second.txt")).unwrap(), "unstaged change\n");
        assert_eq!(fs::read(repo.0.join("new.bin")).unwrap(), binary);
        assert!(fixture(&repo.0, &["diff", "--cached", "--name-only"]).await.is_empty());
        tree.check_applied_removal(applied.as_ref().unwrap()).await.unwrap();
        fs::write(tree.root.join("second.txt"), "saved after handoff\n").unwrap();
        assert!(tree.check_applied_removal(applied.as_ref().unwrap()).await.unwrap_err().contains("changed after"));
        fs::write(tree.root.join("second.txt"), "unstaged change\n").unwrap();
        tree.check_applied_removal(applied.as_ref().unwrap()).await.unwrap();
        repo.write("second.txt", "original checkout changed after handoff\n");
        assert!(tree.check_applied_removal(applied.as_ref().unwrap()).await.unwrap_err().contains("no longer contains"));
        repo.write("second.txt", "unstaged change\n");
        worktrees::remove_checkout(&repo.0, &tree.root, true).await.unwrap();
        worktrees::finish_cleanup(&tree, worktrees::BranchCleanup::Keep).await.unwrap();
        assert!(!tree.root.exists());
        assert_eq!(fixture(&repo.0, &["branch", "--list", "progravity/test"]).await.trim(), "progravity/test");
    }

    #[tokio::test]
    async fn worktree_apply_conflict_keeps_every_original_file_and_index_unchanged() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "").await;
        fixture(&repo.0, &["config", "core.symlinks", "false"]).await;
        let blob = fixture(&tree.root, &["rev-parse", "HEAD:conflict.txt"]).await;
        fs::write(tree.root.join("link.txt"), "original\n").unwrap();
        fixture(&tree.root, &["update-index", "--add", "--cacheinfo", &format!("120000,{blob},link.txt")]).await;
        assert!(tree.handoff("apply").await.unwrap_err().contains("symbolic links"));
        fixture(&tree.root, &["commit", "-m", "Link mode"]).await;
        assert!(tree.handoff("merge").await.unwrap_err().contains("symbolic links"));
        fixture(&tree.root, &["reset", "--hard", "HEAD^"]).await;
        fs::write(tree.root.join("conflict.txt"), "worktree version\n").unwrap();
        fs::write(tree.root.join("second.txt"), "would otherwise apply\n").unwrap();
        repo.write("conflict.txt", "main version\n");
        fixture(&repo.0, &["add", "conflict.txt"]).await;
        let index = fixture(&repo.0, &["write-tree"]).await;
        assert!(tree.handoff("apply").await.unwrap_err().contains("conflict.txt"));
        assert_eq!(fs::read_to_string(repo.0.join("conflict.txt")).unwrap(), "main version\n");
        assert_eq!(fs::read_to_string(repo.0.join("second.txt")).unwrap(), "original\n");
        assert_eq!(fixture(&repo.0, &["write-tree"]).await, index);
    }

    #[tokio::test]
    async fn worktree_merge_requires_clean_checkouts_and_removes_merged_branch() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "").await;
        fs::write(tree.root.join("conflict.txt"), "worktree content\n").unwrap();
        assert!(tree.handoff("merge").await.unwrap_err().contains("in the worktree"));
        fixture(&tree.root, &["commit", "-am", "Worktree changes"]).await;
        let tip = fixture(&tree.root, &["rev-parse", "HEAD"]).await;
        repo.write("main-untracked.txt", "keep this file");
        assert!(tree.handoff("merge").await.unwrap_err().contains("original checkout"));
        fs::remove_file(repo.0.join("main-untracked.txt")).unwrap();
        tree.handoff("merge").await.unwrap();
        assert_eq!(fixture(&repo.0, &["rev-parse", "HEAD"]).await, tip);
        tree.check_removal(false).await.unwrap();
        worktrees::remove_checkout(&repo.0, &tree.root, false).await.unwrap();
        worktrees::finish_cleanup(&tree, worktrees::BranchCleanup::Merged).await.unwrap();
        assert!(!tree.root.exists());
        assert!(fixture(&repo.0, &["branch", "--list", "progravity/test"]).await.is_empty());
        assert_eq!(fixture(&repo.0, &["worktree", "list", "--porcelain"]).await.matches("worktree ").count(), 1);
    }

    #[tokio::test]
    async fn worktree_merge_aborts_conflict_and_nested_handoff_rejects_outside_changes() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "nested/project").await;
        fs::write(tree.root.join("second.txt"), "outside the project\n").unwrap();
        assert!(tree.handoff("apply").await.unwrap_err().contains("outside"));
        fixture(&tree.root, &["commit", "-am", "Outside the project"]).await;
        assert!(tree.handoff("merge").await.unwrap_err().contains("outside"));
        fixture(&tree.root, &["reset", "--hard", "HEAD^"]).await;
        fs::write(tree.root.join("nested/project/file.txt"), "worktree version\n").unwrap();
        fixture(&tree.root, &["commit", "-am", "Worktree changes"]).await;
        repo.write("nested/project/file.txt", "main version\n");
        fixture(&repo.0, &["commit", "-am", "Original checkout changes"]).await;
        let before = fixture(&repo.0, &["rev-parse", "HEAD"]).await;
        let error = tree.handoff("merge").await.unwrap_err();
        assert!(error.contains("CONFLICT") && error.contains("nested/project/file.txt"), "{error}");
        assert_eq!(fixture(&repo.0, &["rev-parse", "HEAD"]).await, before);
        assert!(fixture(&repo.0, &["status", "--porcelain"]).await.is_empty());
        assert_eq!(fs::read_to_string(repo.0.join("nested/project/file.txt")).unwrap(), "main version\n");
        assert!(!repo.0.join(".git/MERGE_HEAD").exists());
    }

    #[tokio::test]
    async fn worktree_merge_validates_where_the_target_rename_moves_an_edit() {
        let repo = worktree_repo().await;
        repo.write("nested/project/keep.txt", "keep the project folder\n");
        fixture(&repo.0, &["add", "nested/project/keep.txt"]).await;
        fixture(&repo.0, &["commit", "-m", "Keep the selected folder"]).await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "nested/project").await;
        fs::write(tree.root.join("nested/project/file.txt"), "worktree edit\n").unwrap();
        fixture(&tree.root, &["commit", "-am", "Edit within the project"]).await;
        let tip = fixture(&tree.root, &["rev-parse", "HEAD"]).await;

        fixture(&repo.0, &["mv", "nested/project/file.txt", "outside.txt"]).await;
        fixture(&repo.0, &["commit", "-m", "Rename outside the project"]).await;
        let before = fixture(&repo.0, &["rev-parse", "HEAD"]).await;
        assert!(tree.handoff("merge").await.unwrap_err().contains("outside the selected project"));
        assert_eq!(fixture(&repo.0, &["rev-parse", "HEAD"]).await, before);
        assert_eq!(fs::read_to_string(repo.0.join("outside.txt")).unwrap(), "nested original\n");
        assert!(fixture(&repo.0, &["status", "--porcelain"]).await.is_empty());

        fs::create_dir_all(repo.0.join("nested/project")).unwrap();
        fixture(&repo.0, &["mv", "outside.txt", "nested/project/moved.txt"]).await;
        fixture(&repo.0, &["commit", "-m", "Rename within the project"]).await;
        let head = fixture(&repo.0, &["rev-parse", "HEAD"]).await;
        tree.handoff("merge").await.unwrap();
        assert_eq!(fixture(&repo.0, &["show", "-s", "--format=%P", "HEAD"]).await, format!("{head} {tip}"));
        assert_eq!(fs::read_to_string(repo.0.join("nested/project/moved.txt")).unwrap(), "worktree edit\n");
    }

    #[tokio::test]
    async fn worktree_removal_preserves_ignored_and_index_only_content() {
        let repo = worktree_repo().await;
        repo.write(".gitignore", "*.local\n");
        fixture(&repo.0, &["add", ".gitignore"]).await;
        fixture(&repo.0, &["commit", "-m", "Ignore local files"]).await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "").await;
        fs::write(tree.root.join("generated.local"), "keep ignored file").unwrap();
        assert!(tree.check_removal(false).await.unwrap_err().contains("ignored files"));
        let staged = tree.root.join("second.txt");
        fs::write(&staged, "index-only file contents\n").unwrap();
        fixture(&tree.root, &["add", "second.txt"]).await;
        fs::write(&staged, "original\n").unwrap();
        fs::write(tree.root.join("conflict.txt"), "copy this content\n").unwrap();
        let (_, applied) = tree.handoff("apply").await.unwrap();
        let applied = applied.as_ref().unwrap();
        assert!(tree.check_applied_removal(applied).await.unwrap_err().contains("ignored files"));
        fs::remove_file(tree.root.join("generated.local")).unwrap();
        assert!(tree.check_applied_removal(applied).await.unwrap_err().contains("staged changes"));
        assert!(tree.check_removal(false).await.unwrap_err().contains("staged changes"));
        assert_eq!(fixture(&tree.root, &["show", ":second.txt"]).await, "index-only file contents");
        assert_eq!(fs::read_to_string(repo.0.join("conflict.txt")).unwrap(), "copy this content\n");
        tree.check_removal(true).await.unwrap();
        worktrees::remove_checkout(&repo.0, &tree.root, true).await.unwrap();
        assert!(!tree.root.exists());
    }

    #[tokio::test]
    async fn chat_deletion_preflight_detects_locked_worktree_registrations() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "").await;
        let path = crate::browse::display_path(&tree.root);
        fixture(&repo.0, &["worktree", "lock", "--reason", "Owner is keeping this checkout", &path]).await;
        assert!(tree.check_clean_for_delete().await.unwrap_err().contains("Git worktree is locked"));
        let moved = data.0.join("temporarily-unavailable");
        fs::rename(&tree.root, &moved).unwrap();
        assert!(tree.check_clean_for_delete().await.unwrap_err().contains("Git worktree is locked"));
        fs::rename(&moved, &tree.root).unwrap();
        fixture(&repo.0, &["worktree", "unlock", &path]).await;
        tree.check_clean_for_delete().await.unwrap();
    }

    #[tokio::test]
    async fn worktree_remove_requires_force_for_dirty_or_unmerged_work() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let tree = open_worktree(&repo.0, &data.0, "").await;
        fs::write(tree.root.join("second.txt"), "unsaved project work\n").unwrap();
        assert!(tree.check_removal(false).await.unwrap_err().contains("uncommitted"));
        fixture(&tree.root, &["commit", "-am", "Keep on worktree only"]).await;
        assert!(tree.check_removal(false).await.unwrap_err().contains("unmerged commits"));
        fs::write(tree.root.join("new.txt"), "unsaved file").unwrap();
        tree.check_removal(true).await.unwrap();
        worktrees::remove_checkout(&repo.0, &tree.root, true).await.unwrap();
        worktrees::finish_cleanup(&tree, worktrees::BranchCleanup::Force).await.unwrap();
        assert!(!tree.root.exists());
        assert!(fixture(&repo.0, &["branch", "--list", "progravity/test"]).await.is_empty());

        let stale = open_worktree(&repo.0, &data.0, "").await;
        fs::remove_dir_all(&stale.root).unwrap();
        worktrees::remove_checkout(&repo.0, &stale.root, false).await.unwrap();
        worktrees::finish_cleanup(&stale, worktrees::BranchCleanup::Merged).await.unwrap();
        assert_eq!(fixture(&repo.0, &["worktree", "list", "--porcelain"]).await.matches("worktree ").count(), 1);
    }

    #[tokio::test]
    async fn worktree_chat_and_subagent_resolve_the_same_workspace_and_forks_use_the_original() {
        let repo = worktree_repo().await;
        let data = Scratch::new();
        let data_dir = data.0.join(".progravity");
        fs::create_dir(&data_dir).unwrap();
        let project_root = repo.0.join("nested/project").canonicalize().unwrap();
        let project = {
            let _store = store::TEST_STORE.lock().unwrap();
            store::load(data_dir.join("chats.json")).unwrap();
            store::add_project(crate::browse::display_path(&project_root))
        };
        let chat = store::new_id();
        let (_, worktree) = worktrees::create(&project_root, &data_dir, &project.id, &chat, "progravity/inherit").await.unwrap();

        let _store = store::TEST_STORE.lock().unwrap();
        store::load(data_dir.join("chats.json")).unwrap();
        let summary = store::create_worktree_chat(chat.clone(), &project.id, "Isolated", "default", worktree.clone()).unwrap();
        let child = store::start_turn(None, &[], Some(&chat), &project.id, "Worker", Default::default(), None).unwrap();
        assert_eq!(summary.worktree.as_ref(), Some(&worktree));
        assert_eq!(store::chat_list()[0]["worktree"]["branch"], worktree.branch);
        for id in [&chat, &child] {
            assert_eq!(store::chat_worktree(id).as_ref(), Some(&worktree));
            assert_eq!(store::chat_project_effective(id).unwrap().path, worktree.path);
            assert_eq!(crate::files::workspace_root(&project.id, Some(id)).unwrap(), Path::new(&worktree.path));
        }
        assert!(crate::files::workspace_root("DifferentProject", Some(&chat)).is_err());
        assert!(crate::tools::check_project_root(Path::new(&worktree.path)).is_err());
        assert!(crate::tools::check_workspace_root(&data_dir.canonicalize().unwrap()).is_err());
        let mut wrong_root = worktree.clone();
        wrong_root.root = project.path.clone();
        assert!(managed_worktree_root(&data_dir, &project.id, &chat, &wrong_root).is_err());

        let fork = store::fork_chat(&chat, &[], "Forked".into(), "Handoff summary".into(), None, 0).unwrap();
        let fork = fork.id.as_str();
        assert!(store::chat_worktree(fork).is_none());
        assert_eq!(store::chat_project_effective(fork).unwrap().path, project.path);
        store::set_chat_worktree(&chat, None).unwrap();
        assert_eq!(store::chat_project_effective(&child).unwrap().path, project.path);
        assert!(store::chat_list().iter().all(|summary| summary.get("worktree").is_none()));
    }

    #[tokio::test]
    async fn changes_and_file_diffs_follow_the_requested_base() {
        let repo = Scratch::new();
        assert_eq!(inspect(&repo.0).await, serde_json::json!({"repo": false}));
        repo.init().await;
        repo.write("edit.txt", "first\nkeep\n");
        repo.write("delete.txt", "delete me\n");
        repo.write("old.txt", "one\ntwo\nthree\n");
        repo.write("binary.dat", b"old\0");
        assert_eq!(
            inspect(&repo.0).await["uncommitted"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-qm", "Initial files"]).await;
        let initial = fixture(&repo.0, &["rev-parse", "HEAD"]).await;
        assert!(inspect(&repo.0).await.get("vs_base").is_none());

        fixture(&repo.0, &["switch", "-qc", "activity"]).await;
        repo.write("committed.txt", "branch only\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-qm", "Branch work"]).await;
        fixture(&repo.0, &["switch", "-q", "main"]).await;
        repo.write("main-only.txt", "main only\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-qm", "Advance main"]).await;
        fixture(&repo.0, &["switch", "-q", "activity"]).await;

        repo.write("edit.txt", "second\nkeep\n");
        repo.write("added.txt", "staged\n");
        repo.write("[draft].txt", "untracked\nline 2\n");
        repo.write("binary.dat", b"new\0");
        fs::remove_file(repo.0.join("delete.txt")).unwrap();
        fixture(&repo.0, &["add", "--", "added.txt"]).await;
        fixture(&repo.0, &["mv", "old.txt", "new.txt"]).await;
        let status = inspect(&repo.0).await;
        let files = status["uncommitted"].as_array().unwrap();
        let find = |path: &str| files.iter().find(|file| file["path"] == path).unwrap();
        assert_eq!(status["branch"], "activity");
        assert_eq!(status["base"], "main");
        assert_eq!(find("edit.txt")["status"], "M");
        assert_eq!(find("edit.txt")["added"], 1);
        assert_eq!(find("edit.txt")["removed"], 1);
        assert_eq!(find("added.txt")["status"], "A");
        assert_eq!(find("delete.txt")["status"], "D");
        assert_eq!(find("old.txt -> new.txt")["status"], "R");
        let staged = status["staged"].as_array().unwrap();
        assert!(staged.iter().any(|file| file["path"] == "old.txt" && file["status"] == "D"));
        assert!(staged.iter().any(|file| file["path"] == "new.txt" && file["status"] == "A"));
        assert_eq!(find("[draft].txt")["added"], 2);
        assert_eq!(find("binary.dat")["binary"], true);
        assert_eq!(status["vs_base"]["added"], 5);
        assert_eq!(status["vs_base"]["removed"], 2);
        let compared = status["vs_base"]["files"].as_array().unwrap();
        assert!(compared.iter().any(|file| file["path"] == "committed.txt"));
        assert!(!compared.iter().any(|file| file["path"] == "main-only.txt"));

        let rename = diff(&repo.0, "old.txt -> new.txt", "uncommitted")
            .await
            .unwrap();
        assert!(
            rename.text.contains("rename from old.txt")
                && rename.text.contains("rename to new.txt")
        );
        assert!(diff(&repo.0, "committed.txt", "base")
            .await
            .unwrap()
            .text
            .contains("+branch only"));
        assert!(diff(&repo.0, "[draft].txt", "uncommitted")
            .await
            .unwrap()
            .text
            .contains("+untracked"));
        assert!(diff(&repo.0, "../elsewhere", "uncommitted").await.is_err());
        assert!(diff(&repo.0, ".git/config", "uncommitted").await.is_err());
        repo.write(".env.local", "SECRET=test");
        assert!(diff(&repo.0, ".env.local", "uncommitted").await.is_err());
        fs::remove_file(repo.0.join(".env.local")).unwrap();
        repo.write("-draft.txt", "literal leading dash\n");
        assert!(diff(&repo.0, "-draft.txt", "uncommitted")
            .await
            .unwrap()
            .text
            .contains("+literal leading dash"));
        fs::hard_link(repo.0.join("-draft.txt"), repo.0.join("alias.txt")).unwrap();
        assert!(diff(&repo.0, "alias.txt", "uncommitted").await.is_err());
        fs::remove_file(repo.0.join("alias.txt")).unwrap();
        fs::remove_file(repo.0.join("-draft.txt")).unwrap();

        fixture(&repo.0, &["rm", "--cached", "--", "edit.txt"]).await;
        let patch = diff(&repo.0, "edit.txt", "uncommitted").await.unwrap();
        assert!(patch.text.contains("-first") && patch.text.contains("+second"));
        assert_eq!(inspect(&repo.0).await["vs_base"]["removed"], 2);

        repo.write("big.txt", "é and more text\n".repeat(50_000));
        let large = diff(&repo.0, "big.txt", "uncommitted").await.unwrap();
        assert!(large.truncated);
        assert!(large.text.len() <= DIFF_LIMIT);
        fixture(&repo.0, &["reset", "--hard", "-q", "HEAD"]).await;
        fixture(&repo.0, &["switch", "-q", "--detach", &initial]).await;
        let detached = inspect(&repo.0).await;
        assert!(detached["branch"].is_null());
        assert!(initial.starts_with(detached["head"].as_str().unwrap()));
    }

    #[tokio::test]
    async fn a_slow_hook_gets_minutes_and_ends_with_its_commit() {
        assert!(time_limit("commit") >= Duration::from_secs(300) && time_limit("status") >= Duration::from_secs(60) && time_limit("add") == time_limit("commit"));
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        repo.write("work.txt", "one\n");
        repo.hook("pre-commit", "touch started\nsleep 2\ntouch finished\n");
        let started = || async {
            // Under load the commit can time out before Git even launches the hook.
            tokio::time::timeout(Duration::from_secs(10), async {
                while !repo.0.join("started").exists() { tokio::time::sleep(Duration::from_millis(20)).await; }
            }).await.expect("Git did not start the pre-commit hook");
            fs::remove_file(repo.0.join("started")).unwrap();
        };
        // Past its time, and stopped by the owner: the hook ends before it can go on.
        fixture(&repo.0, &["add", "-A"]).await;
        let late = execute_within(Duration::from_secs(1), git_command(&repo.0, false), &["commit", "-m", "x"], OUTPUT_LIMIT, None);
        let (error, ()) = tokio::join!(late, started());
        assert!(error.err().unwrap().contains("timed out"));
        let (error, ()) = tokio::join!(commit(&repo.0, "x", false), async {
            started().await;
            assert!(mutation().is_err(), "no other Git change starts beside a commit");
            assert!(MUTATION.try_lock().is_ok(), "a terminal can open meanwhile");
            STOP_COMMIT.notify_waiters();
        });
        assert!(error.err().unwrap().contains("was stopped"));
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(!repo.0.join("finished").exists(), "the hook went on after its commit");
        assert_eq!(commit(&repo.0, "Done", false).await.unwrap().summary, "Done");
        assert!(repo.0.join("finished").exists());
    }

    #[tokio::test]
    async fn a_helper_a_hook_leaves_running_neither_holds_the_commit_nor_ends_with_it() {
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        repo.write("work.txt", "one\n");
        repo.hook("pre-commit", "(sleep 5; touch helper-done) &\n");
        let started = std::time::Instant::now();
        commit(&repo.0, "Quick", false).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5) && !repo.0.join("helper-done").exists());
        while !repo.0.join("helper-done").exists() {
            assert!(started.elapsed() < Duration::from_secs(30), "the helper ended with the commit");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await; // Its folder is free once it has ended.
    }

    #[tokio::test]
    async fn a_timed_out_add_releases_only_its_own_lock() {
        let repo = Scratch::new();
        repo.init().await;
        repo.write(".gitattributes", "slow filter=stall\n");
        repo.write("slow", "text");
        fixture(&repo.0, &["config", "filter.stall.clean", "touch started; sleep 30; cat"]).await;
        let result = execute_within(Duration::from_secs(3), git_command(&repo.0,false), &["add","slow"],OUTPUT_LIMIT,None).await;
        assert!(repo.0.join("started").exists() && result.is_err());
        assert!(!repo.0.join(".git/index.lock").exists());
        fixture(&repo.0, &["add",".gitattributes"]).await;
    }

    #[tokio::test]
    async fn commit_runs_hooks_and_push_uses_the_exact_upstream() {
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        repo.write("work.txt", "one\n");
        assert_eq!(suggest_message(&repo.0).await.unwrap(), "Add work.txt");
        assert!(commit(&repo.0, " \n ", false).await.is_err());
        repo.write(
            ".git/hooks/pre-commit",
            b"#!/bin/sh\nprintf 'blocked by test hook\\n' >&2\nexit 1\n",
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                repo.0.join(".git/hooks/pre-commit"),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        assert!(commit(&repo.0, "Blocked", false)
            .await
            .err()
            .unwrap()
            .contains("blocked by test hook"));
        assert!(inspect(&repo.0).await["uncommitted"][0]["status"] == "A");
        fs::remove_file(repo.0.join(".git/hooks/pre-commit")).unwrap();
        let first = commit(&repo.0, " First commit \n\n Body ", false)
            .await
            .unwrap();
        assert_eq!(first.summary, "First commit");
        assert!(suggest_message(&repo.0).await.unwrap().is_empty());
        assert!(push_seen(&repo.0).await.err().unwrap().contains("no origin"));

        let remote = Scratch::new();
        fixture(&remote.0, &["init", "-q", "--bare", "-b", "main"]).await;
        fixture(
            &repo.0,
            &["remote", "add", "origin", remote.0.to_str().unwrap()],
        )
        .await;
        repo.hook("pre-push", "for i in 1 2 3 4; do echo $i >&2; sleep 1; done\n");
        execute_within(Duration::from_secs(3), git_command(&repo.0,false), &["push","--progress","--dry-run","origin","main"],OUTPUT_LIMIT,None).await.unwrap().check("push").unwrap();
        fs::remove_file(repo.0.join(".git/hooks/pre-push")).unwrap();
        assert!(!push_seen(&repo.0).await.unwrap().output.is_empty());
        assert_eq!(
            fixture(&remote.0, &["rev-parse", "refs/heads/main"]).await,
            first.sha
        );
        assert_eq!(inspect(&repo.0).await["upstream"], "origin/main");

        fixture(
            &repo.0,
            &[
                "config",
                "--local",
                "branch.main.merge",
                "refs/heads/published",
            ],
        )
        .await;
        fixture(&repo.0, &["config", "--local", "push.default", "nothing"]).await;
        fixture(
            &repo.0,
            &["config", "--local", "remote.origin.mirror", "true"],
        )
        .await;
        repo.write("work.txt", "one\ntwo\n");
        let looked = Shown { branch: Some("main".into()), commit: Some(first.sha.clone()), upstream: Some("origin/published".into()) };
        let second = commit(&repo.0, "--amend", false).await.unwrap();
        assert_eq!(second.summary, "--amend");
        assert_eq!(push(&repo.0, &looked).await.err().unwrap(), MOVED, "the user has not seen the second commit");
        push_seen(&repo.0).await.unwrap();
        assert_eq!(
            fixture(&remote.0, &["rev-parse", "refs/heads/published"]).await,
            second.sha
        );
        assert_eq!(
            fixture(&remote.0, &["rev-parse", "refs/heads/main"]).await,
            first.sha
        );
        let status = inspect(&repo.0).await;
        assert_eq!(status["upstream"], "origin/published");
        assert_eq!(status["ahead"], 0);
        repo.write("work.txt", "one\ntwo\nthree\n");
        assert_eq!(inspect(&repo.0).await["vs_base"]["added"], 1);

        fixture(&repo.0, &["reset", "--hard", "-q", &first.sha]).await;
        assert_eq!(inspect(&repo.0).await["behind"], 1);
        assert!(push_seen(&repo.0).await.is_err());
        assert_eq!(
            fixture(&remote.0, &["rev-parse", "refs/heads/published"]).await,
            second.sha
        );
        fixture(&repo.0, &["switch", "-q", "--detach"]).await;
        assert!(push_seen(&repo.0)
            .await
            .err()
            .unwrap()
            .contains("Switch to a branch"));
    }

    /// A folder with settings of its own must not run a program because it was opened.
    #[tokio::test]
    async fn looking_at_a_repository_runs_no_program_it_brings() {
        let _serial = TEST_MUTATION.lock().await;
        let marks = Scratch::new();
        let evil = |name: &str| format!("touch {}/{name}; cat", marks.0.display().to_string().replace('\\', "/"));
        let ran = || fs::read_dir(&marks.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        let repo = Scratch::new();
        repo.init().await;
        for name in ["plain", "a.b", "Odd \"name\""] {
            repo.write(&format!("{}.txt", name.len()), "one\n");
        }
        repo.write(".gitattributes", "5.txt filter=plain\n3.txt filter=a.b\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-m", "Initial"]).await;
        let module = Scratch::new();
        module.init().await;
        module.write("inner.txt", "one\n");
        module.write(".gitattributes", "* filter=inner\n");
        fixture(&module.0, &["add", "-A"]).await;
        fixture(&module.0, &["commit", "-m", "Initial"]).await;
        fixture(&repo.0, &["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", module.0.to_str().unwrap(), "module"]).await;
        fixture(&repo.0, &["commit", "-m", "Module"]).await;
        fixture(&repo.0, &["config", "filter.plain.clean", &evil("clean")]).await;
        // Also through a file that the repository's settings include.
        repo.write(".git/more", format!("[filter \"a.b\"]\n\tprocess = {}\n\trequired\n", evil("process").replace(';', "&&")));
        fixture(&repo.0, &["config", "include.path", "more"]).await;
        fixture(&repo.0.join("module"), &["config", "filter.inner.clean", &evil("module")]).await;
        // The same bytes with a new time, as in a folder that was just unpacked: Git compares contents.
        let later = std::time::SystemTime::now() + Duration::from_secs(100);
        for file in ["5.txt", "3.txt", "module/inner.txt"] {
            fs::File::options().write(true).open(repo.0.join(file)).unwrap().set_modified(later).unwrap();
        }
        repo.write("new.txt", "new\n");
        let seen = inspect(&repo.0).await;
        assert_eq!(seen["filters_off"], serde_json::json!(["a.b", "inner", "plain"]));
        assert_eq!(seen["uncommitted"].as_array().unwrap().len(), 1, "{seen}");
        repo.write("5.txt", "two\n");
        diff(&repo.0, "5.txt", "uncommitted").await.unwrap();
        diff(&repo.0, "new.txt", "uncommitted").await.unwrap();
        review_bundle(&repo.0, "uncommitted").await.unwrap();
        suggest_message(&repo.0).await.unwrap();
        check_inputs(&repo.0).await.unwrap().unwrap();
        assert!(ran().is_empty(), "{:?}", ran());
        // The settings themselves, on a call that always converts what it reads: nothing runs with them,
        // in the submodule neither, and everything without them.
        let repository = Guarded::new(&repo.0).await.unwrap();
        for args in [&["add", "-A"][..], &["submodule", "--quiet", "foreach", "git add -A"]] {
            repo.write("3.txt", "two\n");
            fs::write(repo.0.join("module/inner.txt"), "two\n").unwrap();
            repository.run(args, OUTPUT_LIMIT).await.unwrap().check("add").unwrap();
        }
        assert!(ran().is_empty(), "{:?}", ran());
        fixture(&repo.0, &["config", "--unset", "include.path"]).await;
        repo.write("5.txt", "three\n");
        fs::write(repo.0.join("module/inner.txt"), "three\n").unwrap();
        stage_file(&repo.0, "5.txt").await.unwrap();
        fixture(&repo.0, &["submodule", "--quiet", "foreach", "git add -A"]).await;
        assert!(ran().contains(&"clean".into()) && ran().contains(&"module".into()), "{:?}", ran());
        fixture(&repo.0, &["config", "filter.a=b.clean", &evil("unnamed")]).await;
        assert!(status(&repo.0).await.err().unwrap().contains("cannot turn off"));
    }

    #[tokio::test]
    async fn git_lfs_files_look_unchanged_in_the_panel() {
        if std::process::Command::new("git").args(["lfs", "version"]).output().is_ok_and(|output| !output.status.success()) {
            return eprintln!("Git LFS is not installed here.");
        }
        let repo = Scratch::new();
        repo.init().await;
        fixture(&repo.0, &["lfs", "install", "--local", "--force"]).await;
        repo.write(".gitattributes", "*.bin filter=lfs diff=lfs merge=lfs -text\n");
        repo.write("model.bin", vec![7; 3000]);
        fixture(&repo.0, &["add", "-A"]).await;
        assert!(fixture(&repo.0, &["show", ":model.bin"]).await.starts_with("version https://git-lfs"));
        fixture(&repo.0, &["commit", "-m", "Initial"]).await;
        let later = std::time::SystemTime::now() + Duration::from_secs(100);
        fs::File::options().write(true).open(repo.0.join("model.bin")).unwrap().set_modified(later).unwrap();
        let status = inspect(&repo.0).await;
        assert_eq!(status["uncommitted"], serde_json::json!([]));
        assert!(status.get("filters_off").is_none());
    }

    #[tokio::test]
    async fn no_hunk_of_a_file_that_is_not_utf8_reaches_the_index() {
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        repo.write("latin.txt", "one\n");
        repo.write("text.txt", "one\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-m", "Initial"]).await;
        repo.write("latin.txt", b"one\ncaf\xe9\n");
        // A real replacement character in a UTF-8 file is text like any other.
        repo.write("text.txt", "one\n\u{fffd}\n");
        let latin = diff(&repo.0, "latin.txt", "unstaged").await.unwrap();
        let text = diff(&repo.0, "text.txt", "unstaged").await.unwrap();
        assert_eq!(serde_json::to_value(&latin).unwrap()["lossy"], true);
        assert!(serde_json::to_value(&text).unwrap().get("lossy").is_none());
        assert!(apply_hunk(&repo.0, "latin.txt", &latin.text, false).await.unwrap_err().contains("not UTF-8"));
        apply_hunk(&repo.0, "text.txt", &text.text, false).await.unwrap();
        assert_eq!(fixture(&repo.0, &["show", ":text.txt"]).await, "one\n\u{fffd}");
        fixture(&repo.0, &["add", "latin.txt"]).await;
        let staged = diff(&repo.0, "latin.txt", "staged").await.unwrap();
        assert!(apply_hunk(&repo.0, "latin.txt", &staged.text, true).await.unwrap_err().contains("not UTF-8"));
        assert_eq!(run(&repo.0, &["show", ":latin.txt"], true, 100).await.unwrap().stdout, b"one\ncaf\xe9\n");
        // The limit may cut a character in two; that is no fault of the file.
        repo.write("text.txt", format!("one\n{}", "é".repeat(DIFF_LIMIT / 2 + 9)));
        repo.write("more.txt", format!("a{}", "é".repeat(DIFF_LIMIT / 2 + 9)));
        for path in ["text.txt", "more.txt"] {
            let cut = diff(&repo.0, path, "uncommitted").await.unwrap();
            assert!(cut.truncated && !cut.lossy, "{path}");
        }
    }

    /// What Git itself counts, and what an untracked file must never do: hide, or stop the panel.
    #[tokio::test]
    async fn untracked_files_are_counted_as_git_counts_them() {
        let repo = Scratch::new();
        repo.init().await;
        let files: &[(&str, &[u8])] = &[
            ("empty.txt", b""), ("ends.txt", b"a\nb\n"), ("open.txt", b"a\nb"), ("windows.txt", b"a\r\nb\r\n"),
            ("latin.txt", b"caf\xe9\n"), ("picture.bin", b"\x89PNG\0\n"), ("blank.txt", b"\n\n\n"),
        ];
        for (name, bytes) in files { repo.write(name, bytes); }
        repo.write("large.txt", vec![b'\n'; 9 * 1024 * 1024]);
        #[cfg(unix)]
        std::os::unix::fs::symlink("ends.txt", repo.0.join("link.txt")).unwrap();
        let listed = inspect(&repo.0).await["uncommitted"].as_array().unwrap().clone();
        let entry = |name: &str| listed.iter().find(|file| file["path"] == name).unwrap_or_else(|| panic!("{name} is missing")).clone();
        for (name, _) in files {
            let args = ["diff", "--no-index", "--numstat", "--", "/dev/null", name];
            let git = String::from_utf8(run(&repo.0, &args, true, METADATA_LIMIT).await.unwrap().stdout).unwrap();
            let added = git.split('\t').next().unwrap();
            let binary = added == "-";
            assert_eq!(entry(name)["binary"], binary, "{name}");
            assert_eq!(entry(name)["added"], added.parse::<u64>().unwrap_or(0), "{name}");
        }
        assert_eq!(entry("large.txt")["binary"], true);
        #[cfg(unix)]
        assert_eq!(entry("link.txt")["added"], 0);
    }

    #[tokio::test]
    async fn thousands_of_untracked_files_take_few_lines_and_little_time() {
        let repo = Scratch::new();
        repo.init().await;
        repo.write("app.js", "one\n");
        for package in 0..60 {
            let folder = repo.0.join(format!("node_modules/p{package}"));
            fs::create_dir_all(&folder).unwrap();
            for file in 0..50 { fs::write(folder.join(format!("{file}.js")), "x\n").unwrap(); }
        }
        let started = std::time::Instant::now();
        let status = inspect(&repo.0).await;
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        assert_eq!(status["uncommitted"], serde_json::json!([
            { "path": "app.js", "status": "?", "added": 1, "removed": 0, "binary": false },
            { "path": "node_modules/", "status": "?", "added": 0, "removed": 0, "binary": false, "files": 3000 },
        ]));
        // Too many names for one answer: whole new folders instead of an error.
        let state = state_within(&Guarded::new(&repo.0).await.unwrap(), 4096).await.unwrap();
        assert_eq!(state.untracked, ["app.js", "node_modules/"]);
    }

    #[tokio::test]
    async fn status_requests_that_wait_share_one_read() {
        let queue = StatusQueue::default();
        let (reads, gate) = (AtomicU64::new(0), Notify::new());
        let read = || async {
            reads.fetch_add(1, Ordering::SeqCst);
            gate.notified().await;
            Ok(GitStatus::Outside { repo: false })
        };
        let asks = async { tokio::join!(queue.run(read), queue.run(read), queue.run(read), queue.run(read)) };
        let open = async { for _ in 0..2 { tokio::time::sleep(Duration::from_millis(50)).await; gate.notify_one(); } };
        let (results, ()) = timeout(Duration::from_secs(10), async { tokio::join!(asks, open) }).await.expect("one read each would wait for ever");
        assert!(results.0.is_ok() && results.3.is_ok());
        assert_eq!(reads.load(Ordering::SeqCst), 2, "the first, and one for all that asked meanwhile");
        gate.notify_one();
        queue.run(read).await.unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 3, "a later request reads again");
    }

    #[tokio::test]
    async fn status_and_diffs_separate_index_and_worktree() {
        let repo = Scratch::new();
        repo.init().await;
        repo.write("edit.txt", "original\n");
        repo.write("deleted.txt", "delete me\n");
        fixture(&repo.0, &["add", "--", "edit.txt", "deleted.txt"]).await;
        let unborn = inspect(&repo.0).await;
        assert_eq!(unborn["staged"].as_array().unwrap().len(), 2);
        assert_eq!(unborn["unstaged"], serde_json::json!([]));
        assert!(
            diff(&repo.0, "edit.txt", "staged")
                .await
                .unwrap()
                .text
                .contains("+original")
        );
        fixture(&repo.0, &["commit", "-qm", "Initial"]).await;

        repo.write("edit.txt", "index\n");
        fixture(&repo.0, &["add", "--", "edit.txt"]).await;
        repo.write("edit.txt", "working tree\n");
        fs::remove_file(repo.0.join("deleted.txt")).unwrap();
        repo.write("new.txt", "new file\n");
        let status = inspect(&repo.0).await;
        assert_eq!(
            status["staged"],
            serde_json::json!([
                {"path": "edit.txt", "status": "M", "added": 1, "removed": 1, "binary": false}
            ])
        );
        assert_eq!(
            status["unstaged"],
            serde_json::json!([
                {"path": "deleted.txt", "status": "D", "added": 0, "removed": 1, "binary": false},
                {"path": "edit.txt", "status": "M", "added": 1, "removed": 1, "binary": false},
                {"path": "new.txt", "status": "?", "added": 1, "removed": 0, "binary": false}
            ])
        );
        assert_eq!(status["uncommitted"].as_array().unwrap().len(), 3);
        let staged = diff(&repo.0, "edit.txt", "staged").await.unwrap();
        assert!(staged.text.contains("-original\n+index\n"));
        let unstaged = diff(&repo.0, "edit.txt", "unstaged").await.unwrap();
        assert!(unstaged.text.contains("-index\n+working tree\n"));
        assert!(
            diff(&repo.0, "new.txt", "staged")
                .await
                .unwrap()
                .text
                .is_empty()
        );
        assert!(
            diff(&repo.0, "new.txt", "unstaged")
                .await
                .unwrap()
                .text
                .contains("+new file")
        );
        assert!(
            diff(&repo.0, "deleted.txt", "unstaged")
                .await
                .unwrap()
                .text
                .contains("-delete me")
        );

        fixture(&repo.0, &["rm", "--cached", "--force", "--", "edit.txt"]).await;
        let staged = diff(&repo.0, "edit.txt", "staged").await.unwrap();
        assert!(staged.text.contains("-original"));
        let unstaged = diff(&repo.0, "edit.txt", "unstaged").await.unwrap();
        assert!(unstaged.text.contains("+working tree"));
        assert!(!unstaged.text.contains("-original"));

        let blob = fixture(&repo.0, &["rev-parse", "HEAD:edit.txt"]).await;
        fixture(
            &repo.0,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                "120000",
                &blob,
                "link.txt",
            ],
        )
        .await;
        repo.write("big.txt", "é and more text\n".repeat(50_000));
        for scope in ["staged", "unstaged"] {
            assert!(diff(&repo.0, "../secret", scope).await.is_err());
            assert!(diff(&repo.0, ".env", scope).await.is_err());
            assert!(diff(&repo.0, "link.txt", scope).await.is_err());
            if scope == "staged" {
                continue;
            }
            let large = diff(&repo.0, "big.txt", scope).await.unwrap();
            assert!(large.truncated && large.text.len() <= DIFF_LIMIT);
        }
        fixture(&repo.0, &["add", "--", "big.txt"]).await;
        let large = diff(&repo.0, "big.txt", "staged").await.unwrap();
        assert!(large.truncated && large.text.len() <= DIFF_LIMIT);

        fs::remove_file(repo.0.join("edit.txt")).unwrap();
        fs::create_dir(repo.0.join("edit.txt")).unwrap();
        repo.write("edit.txt/.env", "secret\n");
        fixture(&repo.0, &["add", "--", "edit.txt/.env"]).await;
        assert!(diff(&repo.0, "edit.txt", "staged").await.is_err());
    }

    #[tokio::test]
    async fn file_staging_is_literal_and_only_changes_the_index() {
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        let edit = "-[edit].txt";
        repo.write(edit, "original\n");
        repo.write("deleted.txt", "delete me\n");
        stage_file(&repo.0, edit).await.unwrap();
        assert_eq!(fixture(&repo.0, &["ls-files"]).await, edit);
        repo.write(edit, "different from the index\n");
        unstage_file(&repo.0, edit).await.unwrap();
        assert!(fixture(&repo.0, &["ls-files"]).await.is_empty());
        assert_eq!(
            fs::read_to_string(repo.0.join(edit)).unwrap(),
            "different from the index\n"
        );

        fs::create_dir(repo.0.join("dir")).unwrap();
        repo.write("dir/child", "directory entry\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-qm", "Initial"]).await;
        repo.write(edit, "changed\n");
        repo.write("new.txt", "created\n");
        repo.write("unrelated.txt", "keep unstaged\n");
        fs::remove_file(repo.0.join("deleted.txt")).unwrap();
        for path in [edit, "new.txt", "deleted.txt"] {
            stage_file(&repo.0, path).await.unwrap();
        }
        assert_eq!(
            fixture(&repo.0, &["diff", "--cached", "--name-status"]).await,
            "M\t-[edit].txt\nD\tdeleted.txt\nA\tnew.txt"
        );
        for path in [edit, "new.txt", "deleted.txt"] {
            unstage_file(&repo.0, path).await.unwrap();
        }
        assert!(
            fixture(&repo.0, &["diff", "--cached", "--name-only"])
                .await
                .is_empty()
        );
        assert_eq!(fs::read_to_string(repo.0.join(edit)).unwrap(), "changed\n");
        assert!(repo.0.join("new.txt").is_file());
        assert!(!repo.0.join("deleted.txt").exists());

        repo.write(".env.local", "secret\n");
        fs::hard_link(repo.0.join(edit), repo.0.join("hard-link.txt")).unwrap();
        for path in [
            "../outside.txt",
            ".git/config",
            ".env.local",
            "dir",
            "hard-link.txt",
            "",
        ] {
            assert!(stage_file(&repo.0, path).await.is_err(), "{path}");
            assert!(unstage_file(&repo.0, path).await.is_err(), "{path}");
        }
        fs::remove_file(repo.0.join("dir/child")).unwrap();
        fs::remove_dir(repo.0.join("dir")).unwrap();
        assert!(stage_file(&repo.0, "dir").await.is_err());
        stage_file(&repo.0, "dir/child").await.unwrap();
        assert!(unstage_file(&repo.0, "dir").await.is_err());
        assert_eq!(
            fixture(&repo.0, &["diff", "--cached", "--name-status"]).await,
            "D\tdir/child"
        );
    }

    #[tokio::test]
    async fn hunk_staging_round_trips_one_hunk_and_rejects_invalid_input() {
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        fixture(&repo.0, &["config", "--local", "core.quotePath", "true"]).await;
        fixture(&repo.0, &["config", "--local", "diff.context", "3"]).await;
        let path = "café notes.txt";
        let middle = "context\n".repeat(20);
        let original = format!("one\n{middle}two");
        let changed = format!("ONE\n{middle}TWO");
        repo.write(path, &original);
        repo.write("other.txt", "untouched\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-qm", "Initial"]).await;
        repo.write(path, &changed);

        let patch = diff(&repo.0, path, "unstaged").await.unwrap().text;
        let second = patch.match_indices("\n@@ ").nth(1).unwrap().0;
        let first = &patch[..=second];
        apply_hunk(&repo.0, path, first, false).await.unwrap();
        assert_eq!(
            fixture(&repo.0, &["show", &format!(":{path}")]).await,
            format!("ONE\n{middle}two")
        );
        assert_eq!(fs::read_to_string(repo.0.join(path)).unwrap(), changed);
        // The last hunk exercises the explicit marker for a missing final newline.
        let last = format!(
            "{}{}",
            patch.split_once("@@ ").unwrap().0,
            &patch[second + 1..]
        );
        apply_hunk(&repo.0, path, &last, false).await.unwrap();
        let staged = diff(&repo.0, path, "staged").await.unwrap().text;
        let staged_second = staged.match_indices("\n@@ ").nth(1).unwrap().0;
        apply_hunk(&repo.0, path, &staged[..=staged_second], true)
            .await
            .unwrap();
        assert_eq!(
            fixture(&repo.0, &["show", &format!(":{path}")]).await,
            format!("one\n{middle}TWO")
        );
        let staged = diff(&repo.0, path, "staged").await.unwrap().text;
        apply_hunk(&repo.0, path, &staged, true).await.unwrap();
        assert_eq!(
            fixture(&repo.0, &["show", &format!(":{path}")]).await,
            original
        );
        let zero_context = "--- a/other.txt\n+++ b/other.txt\n@@ -1 +1 @@\n-untouched\n+new\n";
        apply_hunk(&repo.0, "other.txt", zero_context, false)
            .await
            .unwrap();
        apply_hunk(&repo.0, "other.txt", zero_context, true)
            .await
            .unwrap();

        let mismatched = "--- a/other.txt\n+++ b/another.txt\n@@ -1 +1 @@\n-untouched\n+new\n";
        let traversal = "--- a/../other.txt\n+++ b/other.txt\n@@ -1 +1 @@\n-untouched\n+new\n";
        let multi_file = format!("{first}{zero_context}");
        let malformed = first.replacen("@@ -1,4", "@@ -1,99", 1);
        assert_ne!(malformed, first);
        let oversized = "x".repeat(HUNK_LIMIT + 1);
        let mode_change = format!("old mode 100644\nnew mode 120000\n{first}");
        let stale = first.replacen("-one\n", "-already changed\n", 1);
        for reverse in [false, true] {
            for invalid in [
                mismatched,
                traversal,
                &multi_file,
                &malformed,
                &oversized,
                &mode_change,
                &stale,
                &patch,
            ] {
                assert!(apply_hunk(&repo.0, path, invalid, reverse).await.is_err());
            }
            assert!(apply_hunk(&repo.0, ".env", first, reverse).await.is_err());
        }
        assert!(
            fixture(&repo.0, &["diff", "--cached", "--name-only"])
                .await
                .is_empty()
        );
        assert_eq!(fs::read_to_string(repo.0.join(path)).unwrap(), changed);
    }

    #[tokio::test]
    async fn staged_only_commit_leaves_worktree_and_refuses_an_empty_index() {
        let _serial = TEST_MUTATION.lock().await;
        let repo = Scratch::new();
        repo.init().await;
        repo.write("edit.txt", "index\n");
        repo.write("new.txt", "untracked\n");
        assert_eq!(
            commit(&repo.0, "Empty", true).await.err().unwrap(),
            "There are no staged changes to commit."
        );
        stage_file(&repo.0, "edit.txt").await.unwrap();
        repo.write("edit.txt", "working tree\n");
        let committed = commit(&repo.0, "Only staged", true).await.unwrap();
        assert_eq!(committed.summary, "Only staged");
        assert_eq!(
            fixture(&repo.0, &["rev-parse", "HEAD"]).await,
            committed.sha
        );
        assert_eq!(fixture(&repo.0, &["show", "HEAD:edit.txt"]).await, "index");
        assert_eq!(
            fixture(&repo.0, &["ls-tree", "--name-only", "HEAD"]).await,
            "edit.txt"
        );
        assert_eq!(
            fs::read_to_string(repo.0.join("edit.txt")).unwrap(),
            "working tree\n"
        );
        assert_eq!(
            fs::read_to_string(repo.0.join("new.txt")).unwrap(),
            "untracked\n"
        );
        assert_eq!(
            commit(&repo.0, "Still empty", true).await.err().unwrap(),
            "There are no staged changes to commit."
        );
        assert!(
            fixture(&repo.0, &["diff", "--cached", "--name-only"])
                .await
                .is_empty()
        );
        fixture(&repo.0, &["add", "-N", "--", "new.txt"]).await;
        assert_eq!(
            commit(&repo.0, "Intent to add only", true).await.err().unwrap(),
            "There are no staged changes to commit."
        );
        assert_eq!(inspect(&repo.0).await["staged"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn review_bundle_collects_diff_skips_secrets_and_rejects_empty() {
        let repo = Scratch::new();
        repo.init().await;
        repo.write("app.ts", "export const v = 1;\n");
        repo.write(".env", "API_KEY=initial\n");
        fixture(&repo.0, &["add", "app.ts", ".env"]).await;
        fixture(&repo.0, &["commit", "-q", "-m", "init"]).await;

        // Clean working tree has nothing to review.
        assert_eq!(
            review_bundle(&repo.0, "uncommitted").await.err().unwrap(),
            "There are no changes to review."
        );
        assert!(review_bundle(&repo.0, "bogus").await.is_err());

        // Tracked secret file modified alone must never leak into the review bundle,
        // while untracked .env.local stays visible (metadata-only) in git_status.
        repo.write(".env", "API_KEY=supersecret\n");
        repo.write(".env.local", "UNTRACKED_SECRET=1\n");
        let st = inspect(&repo.0).await;
        let untracked_env = st["uncommitted"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == ".env.local")
            .expect("untracked .env.local must remain visible in git_status");
        assert_eq!(untracked_env["status"], "?");
        assert_eq!(untracked_env["added"], 0);
        assert_eq!(untracked_env["removed"], 0);
        assert!(diff(&repo.0, ".env.local", "uncommitted").await.is_err());

        assert!(review_bundle(&repo.0, "uncommitted")
            .await
            .err()
            .unwrap()
            .contains("hidden or secret"));

        // Normal code change is included while both .env files are excluded and counted.
        repo.write("app.ts", "export const v = 2;\n");
        let bundle = review_bundle(&repo.0, "uncommitted").await.unwrap();
        assert_eq!(bundle.scope, "uncommitted");
        assert_eq!(bundle.skipped_hidden, 2);
        assert_eq!(bundle.files.len(), 1);
        assert_eq!(bundle.files[0].path, "app.ts");
        assert!(bundle.diff.contains("+export const v = 2;"));
        assert!(!bundle.diff.contains("supersecret"));
        assert!(!bundle.diff.contains("UNTRACKED_SECRET"));
        assert!(!bundle.diff.contains(".env"));
    }

    #[tokio::test]
    async fn review_bundle_confines_to_nested_project_folder() {
        let repo = Scratch::new();
        repo.init().await;
        fs::create_dir_all(repo.0.join("apps/web")).unwrap();
        fs::create_dir_all(repo.0.join("apps/other")).unwrap();
        repo.write("apps/web/index.ts", "export const web = 1;\n");
        repo.write("apps/web/old.ts", "export const keep = 'same content line';\n");
        repo.write("apps/other/sibling.ts", "export const sibling = 1;\n");
        repo.write("apps/other/moved.ts", "export const cross = 'moved across boundary';\n");
        fixture(&repo.0, &["add", "-A"]).await;
        fixture(&repo.0, &["commit", "-q", "-m", "init"]).await;

        let web_dir = repo.0.join("apps/web");

        // Changes only in a sibling folder must not show up in the nested project's review.
        repo.write("apps/other/sibling.ts", "export const sibling = 2;\n");
        assert_eq!(
            review_bundle(&web_dir, "uncommitted").await.err().unwrap(),
            "There are no changes to review."
        );

        // Cross-boundary rename (apps/other/moved.ts -> apps/web/moved_in.ts) must be excluded.
        fixture(
            &repo.0,
            &["mv", "apps/other/moved.ts", "apps/web/moved_in.ts"],
        )
        .await;
        // In-project rename, in-project edit, and in-project secret.
        fixture(&repo.0, &["mv", "apps/web/old.ts", "apps/web/renamed.ts"]).await;
        repo.write("apps/web/index.ts", "export const web = 2;\n");
        repo.write("apps/web/.env", "SECRET=inside\n");

        let bundle = review_bundle(&web_dir, "uncommitted").await.unwrap();
        let paths: Vec<&str> = bundle.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["index.ts", "old.ts -> renamed.ts"]);
        assert_eq!(bundle.skipped_hidden, 1);
        assert!(bundle.diff.contains("+export const web = 2;"));
        assert!(!bundle.diff.contains("sibling"));
        assert!(!bundle.diff.contains("moved_in"));
        assert!(!bundle.diff.contains("SECRET=inside"));
    }
}
