//! Build an independent Git object store containing only the run's visible base tree.
use super::*;
use std::collections::BTreeSet;

const MAX_PACK_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) struct Snapshot {
    pub excluded: Vec<String>,
    pub commit: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn worktree(
    project: &str,
    chat: String,
    run: &str,
    account: &str,
    base: &str,
    dest: &Path,
    harness: &Path,
    title: &str,
) -> Result<(PathBuf, Snapshot, Vec<PathBuf>), String> {
    let _commit = super::COMMITTING.lock().await;
    let _git = super::wait_for_mutation().await;
    let source = crate::files::project_root(project)?;
    let source_git = source_git_dirs(&source).await?;
    let snapshot = create(&source, base, dest).await?;
    let root = dest.with_file_name("checkout");
    std::fs::create_dir(&root).map_err(|e| format!("Could not create the run checkout: {e}"))?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    checkout(dest, &root).await?;
    crate::harness::install_harness(harness, &root)?;
    let path = root
        .to_str()
        .ok_or("The worktree path is not Unicode.")?
        .to_owned();
    let tree = store::ChatWorktree {
        root: path.clone(),
        path,
        branch: String::new(),
        base: snapshot.commit.clone(),
        ..Default::default()
    };
    store::create_managed_chat(chat, project, title, account, tree, Some(run.into()))?;
    Ok((root, snapshot, source_git))
}

async fn checkout(snapshot: &Path, root: &Path) -> Result<(), String> {
    let mut git = isolated(snapshot);
    git.env("GIT_WORK_TREE", crate::browse::display_path(root));
    execute(git, &["checkout-index", "--all"], METADATA_LIMIT, None)
        .await?
        .check("checkout-index")?;
    Ok(())
}

/// The largest deliverable diff a run records.
pub(crate) const DELIVERABLE_LIMIT: usize = 4 * 1024 * 1024;

/// A run path that never reaches the owner's project: harness files (the owner adopts those per
/// file), protected names, and Git and agent configuration.
pub(crate) fn excluded_from_deliverable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    path.split('/').any(crate::tools::blocked_context_name)
        || lower == "agents.md"
        || ["agents/skills/", "agents/agents/", "agents/rules/"]
            .iter()
            .any(|dir| lower.starts_with(&format!(".{dir}")))
        || matches!(lower.as_str(), ".agents/hooks.json" | ".agents/mcp.json")
}

/// The change a run made to its checkout, as a binary Git patch against the private base.
/// Ignored files, harness files and protected names are left out; so are links and submodules.
pub(crate) async fn deliverable(snapshot: &Path, checkout: &Path) -> Result<Vec<u8>, String> {
    let index = snapshot.join("deliverable-index");
    match std::fs::remove_file(&index) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let git = || {
        let mut git = isolated(snapshot);
        git.env("GIT_WORK_TREE", crate::browse::display_path(checkout))
            .env("GIT_INDEX_FILE", crate::browse::display_path(&index));
        git
    };
    for args in [&["read-tree", "HEAD"][..], &["add", "--all"]] {
        execute(git(), args, METADATA_LIMIT, None)
            .await?
            .check(args[0])?;
    }
    let listing = execute(git(), &["ls-files", "--stage", "-z"], METADATA_LIMIT, None)
        .await?
        .check("ls-files")?;
    // The base's own entries count too: a left-out file the run deleted is no longer in the index.
    let base = execute(git(), &["ls-tree", "-r", "-z", "HEAD"], METADATA_LIMIT, None)
        .await?
        .check("ls-tree")?;
    let mut drop = Vec::new();
    for record in nul_records(listing.metadata()?)?.chain(nul_records(base.metadata()?)?) {
        let (metadata, path) = record.split_once('\t').ok_or(FORMAT_ERROR)?;
        let mode = metadata.split(' ').next().ok_or(FORMAT_ERROR)?;
        if excluded_from_deliverable(path) || !matches!(mode, "100644" | "100755") {
            drop.extend_from_slice(path.as_bytes());
            drop.push(0);
        }
    }
    // Left-out paths go back to the base's version, so the patch neither changes nor deletes them
    // (removing them from the index would turn every base harness file into a deletion). Paths are
    // literal: a name with `*` or `:` is never read as a pattern.
    if !drop.is_empty() {
        let mut reset = git();
        reset.env("GIT_LITERAL_PATHSPECS", "1");
        execute(
            reset,
            &["reset", "-q", "HEAD", "--pathspec-from-file=-", "--pathspec-file-nul"],
            METADATA_LIMIT,
            Some(&drop),
        )
        .await?
        .check("reset")?;
    }
    let diff = execute(
        git(),
        &[
            "diff",
            "--cached",
            "--binary",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ],
        DELIVERABLE_LIMIT,
        None,
    )
    .await?
    .check("diff")?;
    let _ = std::fs::remove_file(&index);
    if diff.stdout.len() > DELIVERABLE_LIMIT {
        return Err("The run changed more than 4 MiB of files.".into());
    }
    Ok(diff.stdout)
}

/// Apply a run's deliverable to the owner's project folder. The patch must apply cleanly to the
/// files as they are now, so it never overwrites a change the run did not see.
pub(crate) async fn apply_patch(project: &Path, patch: &[u8]) -> Result<Vec<String>, String> {
    if patch.is_empty() {
        return Err("The chosen attempt changed no files.".into());
    }
    for line in patch.split(|&byte| byte == b'\n') {
        let mode = [
            b"new file mode ".as_slice(),
            b"deleted file mode ",
            b"old mode ",
            b"new mode ",
        ]
        .into_iter()
        .find_map(|prefix| line.strip_prefix(prefix))
        .or_else(|| {
            let index = line.strip_prefix(b"index ")?;
            let space = index.iter().position(|&byte| byte == b' ')?;
            Some(&index[space + 1..])
        });
        if mode.is_some_and(|mode| !matches!(mode, b"100644" | b"100755")) {
            return Err("The attempt includes links or submodule entries.".into());
        }
    }
    let _git = super::mutation()?;
    let top = execute(
        git_command(project, true),
        &["rev-parse", "--show-toplevel", "--show-prefix"],
        METADATA_LIMIT,
        None,
    )
    .await?
    .check("rev-parse")?;
    let mut lines = top.metadata()?.lines();
    let top = PathBuf::from(lines.next().ok_or(FORMAT_ERROR)?);
    let prefix = lines.next().unwrap_or("").to_owned();
    let directory = format!("--directory={}", prefix.trim_end_matches('/'));
    let with = |args: &[&'static str]| {
        let mut args: Vec<&str> = args.to_vec();
        if !prefix.is_empty() {
            args.insert(1, &directory);
        }
        args
    };
    let paths = execute(
        git_command(&top, true),
        &with(&["apply", "--numstat", "-z", "-"]),
        METADATA_LIMIT,
        Some(patch),
    )
    .await?
    .check("apply")?;
    let mut changed = Vec::new();
    for record in nul_records(paths.metadata()?)? {
        let path = record.splitn(3, '\t').nth(2).ok_or(FORMAT_ERROR)?;
        let inside = path.strip_prefix(prefix.as_str()).unwrap_or("");
        if inside.is_empty()
            || excluded_from_deliverable(inside)
            || !review_path_allowed(path)
            || check_path(&top, path).is_err()
        {
            return Err("The attempt touches protected or linked paths.".into());
        }
        changed.push(inside.to_owned());
    }
    for args in [
        &["apply", "--check", "--whitespace=nowarn", "-"][..],
        &["apply", "--whitespace=nowarn", "-"],
    ] {
        execute(
            git_command(&top, false),
            &with(args),
            METADATA_LIMIT,
            Some(patch),
        )
        .await?
        .check("apply")
        .map_err(|error| format!("The attempt no longer applies to the project: {error}"))?;
    }
    Ok(changed)
}

struct Manifest<'a> {
    excluded: Vec<String>,
    objects: BTreeSet<&'a str>,
    index: Vec<u8>,
}

fn entries<'a>(tree: &'a str, prefix: &str) -> Result<Manifest<'a>, String> {
    let mut records = Vec::new();
    let mut protected_objects = BTreeSet::new();
    let mut excluded = Vec::new();
    let mut objects = BTreeSet::new();
    let mut index = Vec::new();
    for entry in tree.split_terminator('\0') {
        let (metadata, path) = entry.split_once('\t').ok_or(FORMAT_ERROR)?;
        let mut fields = metadata.split(' ');
        let mode = fields.next().ok_or(FORMAT_ERROR)?;
        let kind = fields.next().ok_or(FORMAT_ERROR)?;
        let oid = object_id(fields.next().ok_or(FORMAT_ERROR)?)?;
        if fields.next().is_some() {
            return Err(FORMAT_ERROR.into());
        }
        let lower = path.to_ascii_lowercase();
        let protected = path.split('/').any(crate::tools::blocked_context_name)
            || matches!(mode, "120000" | "160000")
            || lower.ends_with("/.agents/hooks.json")
            || lower.ends_with("/.agents/mcp.json")
            || matches!(lower.as_str(), ".agents/hooks.json" | ".agents/mcp.json");
        if protected {
            protected_objects.insert(oid);
        }
        if let Some(path) = path.strip_prefix(prefix) {
            records.push((path, mode, kind, oid));
        }
    }
    for (path, mode, kind, oid) in records {
        if protected_objects.contains(oid) {
            excluded.push(path.to_owned());
            continue;
        }
        if !path
            .split('/')
            .all(|part| crate::tools::valid_name(part, false))
        {
            return Err(FORMAT_ERROR.into());
        }
        crate::tools::check_rel(Path::new(path), false)?;
        if kind != "blob" || !matches!(mode, "100644" | "100755") {
            return Err(FORMAT_ERROR.into());
        }
        objects.insert(oid);
        index.extend_from_slice(format!("{mode} {oid}\t{path}\0").as_bytes());
    }
    Ok(Manifest {
        excluded,
        objects,
        index,
    })
}

fn isolated(root: &Path) -> Command {
    let mut command = git_command(root, false);
    command.env_clear();
    for name in [
        "PATH",
        "PATHEXT",
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "COMSPEC",
        "TEMP",
        "TMP",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "core.hooksPath=NUL", "-c", "protocol.allow=never"]);
    command
}

async fn command(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Output, String> {
    execute(isolated(root), args, METADATA_LIMIT, input)
        .await?
        .check(args[0])
}

/// The common directory can be outside the project for nested projects and linked checkouts.
async fn source_git_dirs(project: &Path) -> Result<Vec<PathBuf>, String> {
    let output = command(
        project,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
        None,
    )
    .await?;
    let mut dirs = output
        .metadata()?
        .lines()
        .map(|p| Path::new(p).canonicalize().map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    if dirs.len() != 2 {
        return Err(FORMAT_ERROR.into());
    }
    dirs.dedup();
    Ok(dirs)
}

pub(crate) async fn base(project: &Path) -> Result<String, String> {
    let output = command(project, &["rev-parse", "--verify", "HEAD^{commit}"], None).await?;
    Ok(object_id(output.metadata()?.trim())?.to_owned())
}

/// The destination must be a fresh, app-owned directory. Only blobs selected by the index
/// manifest enter its pack. In particular, the source tree and commit objects are never copied.
pub(crate) async fn create(project: &Path, base: &str, dest: &Path) -> Result<Snapshot, String> {
    let base = object_id(base)?;
    let prefix = command(project, &["rev-parse", "--show-prefix"], None).await?;
    let prefix = prefix.metadata()?.trim_end_matches(['\r', '\n']);
    let tree = format!("{base}^{{tree}}");
    let listing = command(project, &["ls-tree", "-rz", "--full-tree", &tree], None).await?;
    let Manifest {
        excluded,
        objects,
        index,
    } = entries(listing.metadata()?, prefix)?;
    let object_format = if base.len() == 64 {
        "--object-format=sha256"
    } else {
        "--object-format=sha1"
    };
    command(
        dest,
        &["init", "--bare", "--template=", object_format],
        None,
    )
    .await?;
    if !objects.is_empty() {
        let ids = objects
            .into_iter()
            .map(|oid| format!("{oid}\n"))
            .collect::<String>();
        transfer(project, dest, ids.as_bytes()).await?;
        command(dest, &["update-index", "-z", "--index-info"], Some(&index)).await?;
    }
    let tree = command(dest, &["write-tree"], None).await?;
    let tree = object_id(tree.metadata()?.trim())?;
    let commit = command(
        dest,
        &[
            "-c",
            "user.name=Progravity",
            "-c",
            "user.email=run@localhost",
            "-c",
            "commit.gpgSign=false",
            "commit-tree",
            tree,
            "-m",
            "Harness run base",
        ],
        None,
    )
    .await?;
    let commit = object_id(commit.metadata()?.trim())?.to_owned();
    command(dest, &["update-ref", "--no-deref", "HEAD", &commit], None).await?;
    Ok(Snapshot { excluded, commit })
}

async fn transfer(source: &Path, dest: &Path, ids: &[u8]) -> Result<(), String> {
    let mut pack = isolated(source);
    pack.args([
        "pack-objects",
        "--stdout",
        "--no-reuse-delta",
        "--no-reuse-object",
    ])
    .stdin(Stdio::piped())
    .stderr(Stdio::null());
    let mut index = isolated(dest);
    index
        .args(["index-pack", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut pack = crate::shell::create_process(|| pack.spawn()).map_err(|e| e.to_string())?;
    let mut index = crate::shell::create_process(|| index.spawn()).map_err(|e| e.to_string())?;
    let mut pack_input = pack.stdin.take().expect("pack input");
    let mut packed = pack
        .stdout
        .take()
        .expect("pack output")
        .take(MAX_PACK_BYTES + 1);
    let mut unpack = index.stdin.take().expect("index input");
    let result = timeout(Duration::from_secs(120), async {
        tokio::try_join!(
            async {
                pack_input.write_all(ids).await?;
                drop(pack_input);
                Ok(())
            },
            async {
                let bytes = tokio::io::copy(&mut packed, &mut unpack).await?;
                drop(unpack);
                Ok(bytes)
            },
            pack.wait(),
            index.wait(),
        )
    })
    .await
    .map_err(|_| "Building the private Git object pack timed out.")?
    .map_err(|e| format!("Could not transfer the private Git object pack: {e}"))?;
    if result.1 > MAX_PACK_BYTES {
        return Err("The private Git object pack exceeds 256 MiB.".into());
    }
    if !result.2.success() || !result.3.success() {
        return Err("Git could not build the private object pack.".into());
    }
    Ok(())
}

#[tokio::test]
async fn snapshot_copies_only_allowed_blobs_and_creates_one_commit() {
    let source = crate::test_dir::test_dir();
    let dest = crate::test_dir::test_dir();
    let git = source.path();
    command(git, &["init", "--template="], None).await.unwrap();
    command(
        git,
        &[
            "config",
            "remote.owner.url",
            "https://example.invalid/owner",
        ],
        None,
    )
    .await
    .unwrap();
    std::fs::write(git.join(".env"), "synthetic-protected-blob").unwrap();
    std::fs::write(git.join("same-content.txt"), "synthetic-protected-blob").unwrap();
    std::fs::write(git.join("visible.txt"), "public").unwrap();
    command(git, &["add", "--all"], None).await.unwrap();
    command(
        git,
        &[
            "-c",
            "user.name=H0",
            "-c",
            "user.email=h0@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-m",
            "Owner commit history",
        ],
        None,
    )
    .await
    .unwrap();
    let snapshot = create(git, &base(git).await.unwrap(), dest.path())
        .await
        .unwrap();
    assert_eq!(snapshot.excluded, [".env", "same-content.txt"]);
    let work = crate::test_dir::test_dir();
    checkout(dest.path(), work.path()).await.unwrap();
    assert_eq!(
        std::fs::read(work.path().join("visible.txt")).unwrap(),
        b"public"
    );
    for name in [".env", "same-content.txt", ".git"] {
        assert!(!work.path().join(name).exists());
    }
    let dest = dest.path();
    assert!(command(dest, &["show", "HEAD:.env"], None).await.is_err());
    let objects = command(dest, &["cat-file", "--batch-all-objects", "--batch"], None)
        .await
        .unwrap();
    let objects = String::from_utf8_lossy(&objects.stdout);
    assert!(objects.contains("public"));
    assert!(!objects.contains("synthetic-protected-blob"));
    let history = command(dest, &["log", "--all", "--format=%s"], None)
        .await
        .unwrap();
    assert_eq!(history.metadata().unwrap().trim(), "Harness run base");
    let mut status = isolated(dest);
    status
        .env("GIT_WORK_TREE", crate::browse::display_path(work.path()))
        .env("GIT_OPTIONAL_LOCKS", "0");
    assert!(
        execute(status, &["status", "--porcelain"], METADATA_LIMIT, None)
            .await
            .unwrap()
            .check("status")
            .unwrap()
            .stdout
            .is_empty()
    );
    assert!(
        command(dest, &["config", "--get", "remote.owner.url"], None)
            .await
            .is_err()
    );
    assert!(command(dest, &["for-each-ref"], None)
        .await
        .unwrap()
        .stdout
        .is_empty());
    command(dest, &["fsck", "--lost-found"], None)
        .await
        .unwrap();
}

#[tokio::test]
async fn deliverable_leaves_out_harness_and_protected_files_and_applies_once() {
    // apply_patch takes the app's Git mutation lock, like the git.rs tests that commit and stage.
    let _serial = super::TEST_MUTATION.lock().await;
    let source = crate::test_dir::test_dir();
    let dest = crate::test_dir::test_dir();
    let work = crate::test_dir::test_dir();
    let git = source.path();
    command(git, &["init", "--template="], None).await.unwrap();
    std::fs::write(git.join("visible.txt"), "one\n").unwrap();
    std::fs::write(git.join("AGENTS.md"), "rules\n").unwrap();
    std::fs::create_dir_all(git.join(".agents/rules")).unwrap();
    std::fs::write(git.join(".agents/rules/style.md"), "style\n").unwrap();
    command(git, &["add", "--all"], None).await.unwrap();
    command(
        git,
        &[
            "-c", "user.name=H2", "-c", "user.email=h2@example.invalid", "-c",
            "commit.gpgSign=false", "commit", "-m", "base",
        ],
        None,
    )
    .await
    .unwrap();
    create(git, &base(git).await.unwrap(), dest.path()).await.unwrap();
    checkout(dest.path(), work.path()).await.unwrap();
    let run = work.path();
    std::fs::write(run.join("visible.txt"), "one\ntwo\n").unwrap();
    std::fs::write(run.join("added.txt"), "new\n").unwrap();
    std::fs::write(run.join("AGENTS.md"), "changed rules\n").unwrap();
    std::fs::create_dir_all(run.join(".agents/skills/x")).unwrap();
    std::fs::write(run.join(".agents/skills/x/SKILL.md"), "skill\n").unwrap();
    std::fs::write(run.join(".env"), "synthetic-run-secret\n").unwrap();
    // A harness file the run deleted stays out too: the patch must never delete the owner's copy.
    std::fs::remove_file(run.join(".agents/rules/style.md")).unwrap();
    let patch = deliverable(dest.path(), run).await.unwrap();
    let text = String::from_utf8_lossy(&patch);
    assert!(text.contains("+two") && text.contains("b/added.txt"), "{text}");
    for hidden in ["AGENTS.md", "SKILL.md", "style.md", ".env", "synthetic-run-secret"] {
        assert!(!text.contains(hidden), "{hidden} leaked: {text}");
    }
    assert_eq!(apply_patch(git, &patch).await.unwrap(), ["added.txt", "visible.txt"]);
    // The project's own Git settings decide line endings (core.autocrlf on Windows).
    assert_eq!(std::fs::read_to_string(git.join("visible.txt")).unwrap().replace("\r\n", "\n"), "one\ntwo\n");
    assert_eq!(std::fs::read_to_string(git.join("AGENTS.md")).unwrap(), "rules\n");
    assert_eq!(std::fs::read_to_string(git.join(".agents/rules/style.md")).unwrap(), "style\n");
    // Applying again would overwrite what is now there, so it is refused.
    assert!(apply_patch(git, &patch).await.is_err());
    assert!(apply_patch(git, b"").await.is_err());
}
