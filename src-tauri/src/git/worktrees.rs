//! Lifecycle of the linked Git checkouts owned by chat records.
use super::*;
use crate::store::{Chat, ChatWorktree};
use std::{fs, io::ErrorKind};

/// The chats' own ones, below the app's data folder.
const FOLDER: &str = "worktrees";
const PATCH_LIMIT: usize = 16 * 1024 * 1024;

pub(super) fn plain_dir(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            crate::tools::check_link(path, &meta).map_err(|e| e.to_string())?;
            if !meta.is_dir() {
                return Err("A managed worktree path is not a folder.".into());
            }
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn managed_path(
    data: &Path,
    folder: &str,
    project: &str,
    chat: &str,
    create_parent: bool,
) -> Result<PathBuf, String> {
    if ![project, chat]
        .into_iter()
        .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err("Invalid project or chat ID for a worktree.".into());
    }
    if !plain_dir(data)? {
        return Err("The Progravity data folder is unavailable.".into());
    }
    let mut path = data.canonicalize().map_err(|e| e.to_string())?;
    for part in [folder, project] {
        path.push(part);
        if !plain_dir(&path)? && create_parent {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
            if !plain_dir(&path)? {
                return Err("The worktree directory disappeared.".into());
            }
        }
    }
    path.push(chat);
    plain_dir(&path)?;
    Ok(path)
}

pub(crate) fn managed_worktree_root(
    data: &Path,
    project: &str,
    chat: &str,
    worktree: &ChatWorktree,
) -> Result<PathBuf, String> {
    let expected = managed_path(data, FOLDER, project, chat, false)?;
    if Path::new(&worktree.root) != expected {
        return Err("The checkout is outside this chat's managed worktree folder.".into());
    }
    Ok(expected)
}

pub(super) async fn project_prefix(project: &Path) -> Result<(PathBuf, PathBuf), String> {
    let main = work_tree(project)
        .await?
        .ok_or("This project is not in a Git work tree.")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let project = project.canonicalize().map_err(|e| e.to_string())?;
    let prefix = project
        .strip_prefix(&main)
        .map_err(|_| "This project is outside its Git work tree.")?;
    let git_prefix = read(&project, &["rev-parse", "--show-prefix"]).await?;
    let git_prefix = git_prefix.metadata()?.trim_end_matches(['\r', '\n']);
    let prefix_text = prefix
        .to_str()
        .ok_or("The project path is not Unicode.")?
        .replace('\\', "/");
    if git_prefix.strip_suffix('/').unwrap_or(git_prefix) != prefix_text {
        return Err("The project folder does not match its Git prefix.".into());
    }
    crate::tools::check_rel(prefix, false)?;
    Ok((main, prefix.into()))
}

async fn branch_ref(main: &Path, branch: &str) -> Result<String, String> {
    if branch.is_empty()
        || branch.starts_with('-')
        || branch.contains("..")
        || branch
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err("Enter a valid Git branch name.".into());
    }
    let output = run(
        main,
        &["check-ref-format", "--branch", branch],
        true,
        OUTPUT_LIMIT,
    )
    .await?;
    // Git expands @{-1}. Accept only the exact branch supplied by the user.
    if !output.status.success() || output.metadata()?.trim_end_matches(['\r', '\n']) != branch {
        return Err("Enter a valid Git branch name.".into());
    }
    Ok(format!("refs/heads/{branch}"))
}

async fn branch_exists(main: &Path, reference: &str) -> Result<bool, String> {
    let output = run(
        main,
        &["show-ref", "--verify", "--quiet", reference],
        true,
        OUTPUT_LIMIT,
    )
    .await?;
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    output.check("show-ref").map(|_| true)
}

pub(super) async fn create(
    project_dir: &Path,
    data: &Path,
    project: &str,
    chat: &str,
    branch: &str,
) -> Result<(PathBuf, ChatWorktree), String> {
    let (main, prefix) = project_prefix(project_dir).await?;
    let head = run(
        &main,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        true,
        128,
    )
    .await?;
    let base =
        head_oid(head)?.ok_or("Create the repository's first commit before adding a worktree.")?;
    let reference = branch_ref(&main, branch).await?;
    if branch_exists(&main, &reference).await? {
        return Err("That Git branch already exists.".into());
    }
    let checkout = managed_path(data, FOLDER, project, chat, true)?;
    if plain_dir(&checkout)? {
        return Err("This chat's worktree destination already exists.".into());
    }
    let root = checkout
        .to_str()
        .ok_or("The worktree path is not Unicode.")?
        .to_owned();
    let mut worktree = ChatWorktree {
        root,
        path: String::new(),
        branch: branch.into(),
        base,
        ..Default::default()
    };
    let dest = crate::browse::display_path(&checkout);
    let result = change(
        &main,
        &["worktree", "add", "-b", branch, "--", &dest, &worktree.base],
    )
    .await;
    if let Err(error) = result {
        if plain_dir(&checkout)?
            && verify_linked(&main, &checkout).await.is_ok()
            && on_branch(&checkout, &reference).await.is_ok()
        {
            return Err(rollback_creation(&main, &worktree, error).await);
        }
        remove_empty_parent(&checkout);
        return Err(error);
    }
    let path = match crate::tools::resolve_at(&checkout, &prefix, false) {
        Ok(path) if path.is_dir() => path,
        _ => {
            return Err(rollback_creation(
                &main,
                &worktree,
                "The selected project subfolder is missing from the committed worktree.".into(),
            )
            .await)
        }
    };
    worktree.path = path.to_str().expect("Unicode root and Git prefix").into();
    Ok((main, worktree))
}

async fn change(root: &Path, args: &[&str]) -> Result<Output, String> {
    execute(change_command(root), args, OUTPUT_LIMIT, None)
        .await?
        .check(args[0])
}

fn change_command(root: &Path) -> Command {
    // Lifecycle operations may run checkout and merge hooks. They only need Git's own operations.
    let mut command = git_command(root, false);
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    command.args([
        "-c",
        &format!("core.hooksPath={null}"),
        "-c",
        "submodule.recurse=false",
        "-c", "core.longpaths=true",
    ]);
    command
}

pub(super) async fn rollback_creation(
    main: &Path,
    worktree: &ChatWorktree,
    error: String,
) -> String {
    let root = Path::new(&worktree.root);
    let rollback = async {
        remove_checkout(main, root, true).await?;
        change(main, &["branch", "-D", "--", &worktree.branch]).await?;
        Ok::<_, String>(())
    }
    .await;
    match rollback {
        Ok(()) => error,
        Err(cleanup) => format!("{error} Worktree rollback was incomplete: {cleanup}"),
    }
}

pub(super) async fn git_dir(root: &Path, arg: &str) -> Result<PathBuf, String> {
    let output = read(root, &["rev-parse", "--path-format=absolute", arg]).await?;
    let path = Path::new(output.metadata()?.trim_end_matches(['\r', '\n']));
    if !path.is_absolute() {
        return Err(FORMAT_ERROR.into());
    }
    path.canonicalize().map_err(|e| e.to_string())
}

async fn verify_linked(main: &Path, root: &Path) -> Result<(), String> {
    let dot_git = root.join(".git");
    let top = work_tree(root)
        .await?
        .ok_or("The managed folder is no longer a Git worktree.")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let common = git_dir(main, "--git-common-dir").await?;
    if !crate::tools::entry_metadata(&dot_git)?.is_file()
        || root != top
        || git_dir(root, "--git-common-dir").await? != common
        || git_dir(root, "--absolute-git-dir").await?.parent() != Some(&common.join("worktrees"))
    {
        return Err(
            "The managed checkout is no longer linked to this project's Git repository.".into(),
        );
    }
    Ok(())
}

async fn on_branch(root: &Path, reference: &str) -> Result<(), String> {
    let head = read(root, &["symbolic-ref", "--quiet", "HEAD"])
        .await
        .map_err(|_| "Switch the managed worktree back to its original branch first.")?;
    if head.metadata()?.trim_end_matches(['\r', '\n']) != reference {
        return Err("Switch the managed worktree back to its original branch first.".into());
    }
    Ok(())
}

pub(crate) struct Checkout {
    pub(super) root: PathBuf,
    pub(super) branch: String,
    main: PathBuf,
    prefix: PathBuf,
    reference: String,
    base: String,
}

pub(super) fn owner(chat: &str) -> Result<Chat, String> {
    let chat = store::owner_chat(chat).ok_or("That chat no longer exists.")?;
    if chat.parent.is_some() || chat.worktree.as_ref().is_none_or(ChatWorktree::is_copy) {
        return Err("This chat has no worktree of its own.".into());
    }
    Ok(chat)
}

pub(crate) async fn attached(chat: &Chat) -> Result<Checkout, String> {
    let worktree = chat
        .worktree
        .as_ref()
        .ok_or("This chat has no Git worktree.")?;
    let project = crate::files::project_root(&chat.project)?;
    locate(
        &project,
        &store::data_dir()?,
        &chat.project,
        &chat.id,
        worktree, false,
    )
    .await
}

pub(super) async fn locate(
    project_dir: &Path,
    data: &Path,
    project: &str,
    chat: &str,
    worktree: &ChatWorktree,
    removing: bool,
) -> Result<Checkout, String> {
    let root = managed_worktree_root(data, project, chat, worktree)?;
    let (main, prefix) = project_prefix(project_dir).await?;
    let reference = branch_ref(&main, &worktree.branch).await?;
    object_id(&worktree.base)?;
    if plain_dir(&root)? && !(removing && forgotten(&main, &root).await?) {
        verify_linked(&main, &root).await?;
    }
    Ok(Checkout {
        main,
        root,
        prefix,
        reference,
        branch: worktree.branch.clone(),
        base: worktree.base.clone(),
    })
}

async fn checkout_status(root: &Path, ignored: bool) -> Result<Output, String> {
    let mut args = vec![
        "status",
        "--porcelain=v1",
        "--no-renames",
        "--untracked-files=normal",
        "--ignore-submodules=none",
        "-z",
    ];
    if ignored {
        args.push("--ignored=matching");
    }
    read(root, &args).await
}

async fn clean(root: &Path) -> Result<bool, String> {
    Ok(checkout_status(root, false).await?.stdout.is_empty())
}

async fn is_ancestor(root: &Path, from: &str, to: &str) -> Result<bool, String> {
    let output = run(
        root,
        &["merge-base", "--is-ancestor", from, to],
        true,
        OUTPUT_LIMIT,
    )
    .await?;
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    output.check("merge-base").map(|_| true)
}

async fn git_idle(root: &Path) -> Result<(), String> {
    let dir = git_dir(root, "--absolute-git-dir").await?;
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_LOG",
    ] {
        if dir.join(name).try_exists().map_err(|e| e.to_string())? {
            return Err(
                "Finish or abort the Git operation already in progress before handing off.".into(),
            );
        }
    }
    Ok(())
}

impl Checkout {
    fn check_path(&self, path: &str) -> Result<(), String> {
        let relative = Path::new(path)
            .strip_prefix(&self.prefix)
            .map_err(|_| "The worktree has changes outside the selected project folder.")?;
        if relative.as_os_str().is_empty()
            || !review_path_allowed(path)
            || check_path(&self.root, path).is_err()
            || check_path(&self.main, path).is_err()
        {
            return Err("The worktree changes include protected or linked paths.".into());
        }
        Ok(())
    }

    pub(super) async fn handoff(
        &self,
        mode: &str,
    ) -> Result<(String, Option<AppliedPatch>), String> {
        if !matches!(mode, "apply" | "merge") {
            return Err("Choose apply or merge for the worktree handoff.".into());
        }
        if !plain_dir(&self.root)? {
            return Err("The chat's worktree folder is missing.".into());
        }
        on_branch(&self.root, &self.reference).await?;
        git_idle(&self.main).await?;
        git_idle(&self.root).await?;
        if mode == "apply" {
            let patch = self.apply().await?;
            Ok(("Applied the net committed, staged and unstaged tracked changes to the original checkout. Ignored files were excluded.".into(), Some(patch)))
        } else {
            self.merge().await?;
            Ok((
                "Merged the worktree's commits into the original checkout.".into(),
                None,
            ))
        }
    }

    async fn net_patch(&self) -> Result<Vec<u8>, String> {
        if !read(
            &self.root,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )
        .await?
        .stdout
        .is_empty()
        {
            return Err(
                "Stage or commit untracked files in the worktree before applying the handoff."
                    .into(),
            );
        }
        let patch = run(
            &self.root,
            &[
                "diff",
                "--binary",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--ignore-submodules=none",
                &self.base,
                "--",
            ],
            true,
            PATCH_LIMIT,
        )
        .await?
        .check("diff")?
        .stdout;
        if patch.len() > PATCH_LIMIT {
            return Err(
                "The worktree patch exceeds 16 MiB. Commit the changes and use merge.".into(),
            );
        }
        Ok(patch)
    }

    async fn apply(&self) -> Result<AppliedPatch, String> {
        let patch = self.net_patch().await?;
        if patch.is_empty() {
            return Err("This worktree has no changes to bring back.".into());
        }
        // Hunk lines are prefixed with a marker. Only these Git headers can set file modes.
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
                return Err(
                    "The worktree changes include symbolic links or submodule entries.".into(),
                );
            }
        }
        let paths = execute(
            git_command(&self.main, true),
            &["apply", "--numstat", "-z", "-"],
            METADATA_LIMIT,
            Some(&patch),
        )
        .await?
        .check("apply")?;
        let mut copied = std::collections::HashSet::new();
        for record in nul_records(paths.metadata()?)? {
            let path = record.splitn(3, '\t').nth(2).ok_or(FORMAT_ERROR)?;
            self.check_path(path)?;
            copied.insert(path.to_owned());
        }
        for args in [
            &["apply", "--check", "--whitespace=nowarn", "-"][..],
            &["apply", "--whitespace=nowarn", "-"],
        ] {
            execute(
                git_command(&self.main, false),
                args,
                OUTPUT_LIMIT,
                Some(&patch),
            )
            .await?
            .check("apply")
            .map_err(|error| format!("The worktree patch could not be applied: {error}"))?;
        }
        Ok(AppliedPatch { patch, copied })
    }

    async fn merge(&self) -> Result<(), String> {
        if !clean(&self.root).await? {
            return Err("Commit your changes in the worktree before merging.".into());
        }
        if !clean(&self.main).await? {
            return Err("Commit or stash changes in the original checkout before merging.".into());
        }
        let branch = read(&self.main, &["symbolic-ref", "--quiet", "HEAD"])
            .await
            .map_err(|_| "Switch the original checkout to a branch before merging.")?;
        let branch = branch
            .metadata()?
            .trim_end()
            .strip_prefix("refs/heads/")
            .ok_or(FORMAT_ERROR)?;
        let head = read(&self.main, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
        let head = object_id(head.metadata()?.trim_end())?;
        let tip = read(&self.root, &["rev-parse", "--verify", &self.reference]).await?;
        let tip = object_id(tip.metadata()?.trim_end())?;
        if is_ancestor(&self.main, tip, head).await? {
            return Ok(());
        }
        self.check_merge_changes(&[&format!("{head}...{tip}")])
            .await?;
        let proposed = read(&self.main, &["merge-tree", "--write-tree", head, tip])
            .await
            .map_err(|error| format!("The worktree could not be merged: {error}"))?;
        let tree = object_id(proposed.metadata()?.lines().next().ok_or(FORMAT_ERROR)?)?;
        self.check_merge_changes(&[head, tree]).await?;
        // Install the validated tree without rerunning rename resolution or merge drivers.
        let merge_commit;
        let next = if is_ancestor(&self.main, head, tip).await? {
            tip
        } else {
            merge_commit = change(
                &self.main,
                &[
                    "commit-tree",
                    tree,
                    "-p",
                    head,
                    "-p",
                    tip,
                    "-m",
                    &format!("Merge branch '{}'", self.branch),
                ],
            )
            .await?;
            object_id(merge_commit.metadata()?.trim_end())?
        };
        on_branch(&self.main, &format!("refs/heads/{branch}")).await?;
        let current = read(&self.main, &["rev-parse", "--verify", "HEAD"]).await?;
        if current.metadata()?.trim_end() != head {
            return Err(
                "The original checkout changed during merge preparation. Try the handoff again."
                    .into(),
            );
        }
        let mut command = change_command(&self.main);
        command
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", format!("branch.{branch}.mergeOptions"))
            .env("GIT_CONFIG_VALUE_0", "");
        execute(
            command,
            &[
                "merge",
                "--ff-only",
                "--no-edit",
                "--no-autostash",
                "--no-squash",
                "--no-overwrite-ignore",
                "--",
                next,
            ],
            OUTPUT_LIMIT,
            None,
        )
        .await?
        .check("merge")
        .map_err(|error| format!("The worktree could not be merged: {error}"))?;
        Ok(())
    }

    async fn check_merge_changes(&self, revisions: &[&str]) -> Result<(), String> {
        let mut args = vec![
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=none",
        ];
        args.extend_from_slice(revisions);
        args.push("--");
        let changes = read(&self.main, &args).await?;
        let mut records = nul_records(changes.metadata()?)?;
        while let Some(header) = records.next() {
            let mut modes = header.strip_prefix(':').ok_or(FORMAT_ERROR)?.split(' ');
            for _ in 0..2 {
                let mode = modes.next().ok_or(FORMAT_ERROR)?;
                if mode != "000000" && !plain_mode(mode) {
                    return Err(
                        "The worktree changes include symbolic links or submodule entries.".into(),
                    );
                }
            }
            self.check_path(records.next().ok_or(FORMAT_ERROR)?)?;
        }
        Ok(())
    }

    async fn merged(&self) -> Result<bool, String> {
        if !branch_exists(&self.main, &self.reference).await? {
            return Ok(true);
        }
        is_ancestor(&self.main, &self.reference, "HEAD").await
    }

    pub(crate) async fn check_clean_for_delete(&self) -> Result<(), String> {
        self.check_unlocked().await?;
        if plain_dir(&self.root)? && !forgotten(&self.main, &self.root).await? {
            on_branch(&self.root, &self.reference).await?;
            self.check_local_changes(None).await?;
        }
        Ok(())
    }

    async fn check_unlocked(&self) -> Result<(), String> {
        if registration(&self.main, &self.root).await? == Some(true) {
            return Err("The Git worktree is locked. Unlock it in Git before removing it.".into());
        }
        Ok(())
    }

    async fn check_local_changes(&self, applied: Option<&AppliedPatch>) -> Result<(), String> {
        let output = checkout_status(&self.root, true).await?;
        let mut unpreserved = false;
        let mut staged = false;
        for record in nul_records(output.metadata()?)? {
            let (status, path) = record.split_at_checked(3).ok_or(FORMAT_ERROR)?;
            match status.as_bytes() {
                b"!! " => return Err("The worktree contains ignored files. Move them out of the checkout or choose to lose them.".into()),
                b"?? " => unpreserved = true,
                &[index, worktree, b' '] => {
                    let copied = applied.is_some_and(|patch| patch.copied.contains(path));
                    staged |= index != b' ' && (!copied || worktree != b' ');
                    unpreserved |= !copied;
                }
                _ => return Err(FORMAT_ERROR.into()),
            }
        }
        if staged {
            return Err("The worktree contains staged changes that would be lost. Commit them or choose to lose them.".into());
        }
        if unpreserved {
            return Err("The worktree has uncommitted changes that would be lost. Commit them or choose to lose them.".into());
        }
        let tagged = read(&self.root, &["ls-files", "-v", "-z"]).await?;
        if nul_records(tagged.metadata()?)?.any(|entry| {
            entry
                .as_bytes()
                .first()
                .is_some_and(|tag| tag.is_ascii_lowercase() || *tag == b'S')
        }) {
            return Err("The worktree has files marked assume-unchanged or skip-worktree. Clear those flags to check their local changes, or choose to lose them.".into());
        }
        Ok(())
    }

    pub(super) async fn check_applied_removal(&self, applied: &AppliedPatch) -> Result<(), String> {
        self.check_unlocked().await?;
        on_branch(&self.root, &self.reference).await?;
        self.check_local_changes(Some(applied)).await?;
        if self.net_patch().await? != applied.patch {
            return Err("The worktree changed after the patch was applied. Preserve the new changes before removing it.".into());
        }
        execute(
            git_command(&self.main, true),
            &["apply", "--reverse", "--check", "--whitespace=nowarn", "-"],
            OUTPUT_LIMIT,
            Some(&applied.patch),
        )
        .await?
        .check("apply")
        .map_err(|error| {
            format!("The original checkout no longer contains the applied worktree patch: {error}")
        })?;
        Ok(())
    }

    pub(super) async fn check_removal(&self, force: bool) -> Result<(), String> {
        if !force {
            self.check_clean_for_delete().await?;
            if !self.merged().await? {
                return Err(
                    "The worktree has unmerged commits. Merge them or choose to lose them."
                        .into(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct AppliedPatch {
    patch: Vec<u8>,
    copied: std::collections::HashSet<String>,
}

fn remove_empty_parent(root: &Path) {
    if let Some(parent) = root.parent() {
        // Keep shared directories and concurrent worktrees. Git removes the checkout itself.
        let _ = fs::remove_dir(parent);
    }
}

// A missing checkout can still have a locked Git registration.
async fn registration(main: &Path, root: &Path) -> Result<Option<bool>, String> {
    let listed = read(main, &["worktree", "list", "--porcelain", "-z"]).await?;
    let dest = crate::browse::display_path(root).replace('\\', "/");
    let mut found = None;
    for entry in nul_records(listed.metadata()?)? {
        if let Some(path) = entry.strip_prefix("worktree ") {
            if found.is_some() {
                break;
            }
            if if cfg!(windows) {
                path.eq_ignore_ascii_case(&dest)
            } else {
                path == dest
            } {
                found = Some(false);
            }
        } else if found.is_some() && (entry == "locked" || entry.starts_with("locked ")) {
            return Ok(Some(true));
        }
    }
    Ok(found)
}

// Git on Windows can drop the registration and .git even when a file was busy.
async fn forgotten(main: &Path, root: &Path) -> Result<bool, String> {
    Ok(matches!(fs::symlink_metadata(root.join(".git")), Err(e) if e.kind() == ErrorKind::NotFound)
        && registration(main, root).await?.is_none())
}

pub(super) async fn remove_checkout(main: &Path, root: &Path, force: bool) -> Result<(), String> {
    crate::type_errors::let_go(root);
    let dest = crate::browse::display_path(root);
    let registered = plain_dir(root)? || registration(main, root).await?.is_some();
    if registered {
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.extend(["--", &dest]);
        if let Err(error) = change(main, &args).await {
            if !forgotten(main, root).await? { return Err(error); }
        }
        for attempt in 0..5 {
            if !plain_dir(root)? { break; }
            if !forgotten(main, root).await? { return Err("Git still owns this checkout.".into()); }
            match super::copies::unlink(root).and_then(|_| fs::remove_dir_all(root)) {
                Ok(()) => break,
                Err(e) if attempt == 4 => return Err(format!("Close programs using {} and retry removal: {e}", root.display())),
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
            }
        }
    }
    remove_empty_parent(root);
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum BranchCleanup {
    Keep,
    Merged,
    Force,
}

pub(super) async fn finish_cleanup(
    checkout: &Checkout,
    branch: BranchCleanup,
) -> Result<(), String> {
    let prune = change(&checkout.main, &["worktree", "prune"]).await;
    if !matches!(branch, BranchCleanup::Keep)
        && branch_exists(&checkout.main, &checkout.reference).await?
    {
        if matches!(branch, BranchCleanup::Merged) && !checkout.merged().await? {
            return Err(
                "The worktree was removed, but the branch has unmerged commits and was kept."
                    .into(),
            );
        }
        let flag = if matches!(branch, BranchCleanup::Force) {
            "-D"
        } else {
            "-d"
        };
        change(&checkout.main, &["branch", flag, "--", &checkout.branch]).await?;
    }
    prune.map(|_| ())
}

pub(super) async fn detach(
    checkout: &Checkout,
    chat: &Chat,
    force: bool,
    branch: BranchCleanup,
    applied: Option<&AppliedPatch>,
) -> Result<(), String> {
    let current = store::chat(&chat.id).ok_or("That chat no longer exists.")?;
    current
        .input
        .check_move()
        .map_err(|_| "Resolve queued messages and files before detaching this worktree.")?;
    if crate::chat::receipt::unresolved(&current).is_some() {
        return Err("Settle the chat's uncertain delivery before detaching its worktree.".into());
    }
    crate::terminal::close_workspace(&chat.project, &checkout.root);
    stop_shells(chat);
    if let Some(applied) = applied {
        checkout.check_applied_removal(applied).await?;
    } else if !force {
        checkout.check_clean_for_delete().await?;
    }
    remove_checkout(&checkout.main, &checkout.root, force || applied.is_some()).await?;
    store::set_chat_worktree(&chat.id, None)?;
    finish_cleanup(checkout, branch).await
}

fn stop_shells(chat: &Chat) {
    let ids = store::inspect_chats(|chats, _| {
        chats
            .iter()
            .filter(|child| child.id == chat.id || child.parent.as_deref() == Some(&chat.id))
            .map(|child| child.id.clone())
            .collect::<Vec<_>>()
    });
    for id in ids {
        crate::shell::stop_owned(&id);
    }
}

pub(crate) async fn cleanup_deleted_chat(checkout: Checkout, project: &str) -> Result<(), String> {
    crate::terminal::close_workspace(project, &checkout.root);
    remove_checkout(&checkout.main, &checkout.root, false).await?;
    let branch = if checkout.merged().await? {
        BranchCleanup::Merged
    } else {
        BranchCleanup::Keep
    };
    finish_cleanup(&checkout, branch).await
}

pub(crate) fn emit_chat(app: &tauri::AppHandle, chat: &str) {
    use tauri::Emitter;
    if let Some(chat) = store::chat(chat) {
        let _ = app.emit_to("main", "chat-organized", chat.summary());
    }
}
