//! The Git calls the app makes by itself, when a project opens, a reply ends or the window comes back.
//! Git can run a program while it only compares files: a clean filter named in the repository's own
//! settings. A folder from a ZIP file or a USB stick brings those settings along, so here such filters
//! are off. Git LFS's own filter stays on. The owner's actions (stage, commit, push) run as always.
use super::{execute, git_command, nul_records, read, run, Output, METADATA_LIMIT};
use std::{collections::BTreeSet, path::{Path, PathBuf}};
use tokio::process::Command;

/// Past this many submodules their settings are not read, and changes inside them not looked for.
const MODULES: usize = 32;

pub(super) struct Guarded {
    pub root: PathBuf,
    /// The filters that do not run here, for the panel to say so.
    pub off: Vec<String>,
    /// Submodules keep settings of their own. When those could not be read, Git stays out of them.
    pub skips_submodules: bool,
}

impl Guarded {
    pub(super) async fn new(root: &Path) -> Result<Self, String> {
        let mut off = BTreeSet::new();
        let (mut folders, mut seen, mut skips_submodules) = (vec![root.to_owned()], 0, false);
        while let Some(folder) = folders.pop() {
            match settings(&folder, &mut skips_submodules).await {
                Ok((filters, modules)) => {
                    off.extend(filters);
                    folders.extend(modules);
                }
                Err(error) if folder == root => return Err(error),
                Err(_) => skips_submodules = true,
            }
            seen += 1;
            if seen > MODULES && !folders.is_empty() {
                skips_submodules = true;
                break;
            }
        }
        // `-c` ends a name at its first "=", so such a filter could not be turned off.
        if off.iter().any(|name| name.contains('=')) {
            return Err("This repository's own settings name a Git filter that Progravity cannot turn off, so its changes are not shown.".into());
        }
        Ok(Self { root: root.to_owned(), off: off.into_iter().collect(), skips_submodules })
    }

    pub(super) fn command(&self) -> Command {
        let mut command = git_command(&self.root, true);
        for name in &self.off {
            for setting in ["clean=", "process=", "required=false"] {
                command.arg("-c").arg(format!("filter.{name}.{setting}"));
            }
        }
        command
    }

    pub(super) async fn run(&self, args: &[&str], limit: usize) -> Result<Output, String> {
        let mut args = args.to_vec();
        if self.skips_submodules {
            args.insert(1, "--ignore-submodules=dirty");
        }
        execute(self.command(), &args, limit, None).await
    }

    pub(super) async fn read(&self, args: &[&str]) -> Result<Output, String> {
        self.run(args, METADATA_LIMIT).await?.check(args[0])
    }
}

/// The filters a repository's own settings bring, and its submodules that are checked out.
async fn settings(root: &Path, skips_submodules: &mut bool) -> Result<(Vec<String>, Vec<PathBuf>), String> {
    let (config, index) = tokio::try_join!(
        run(root, &["config", "--show-scope", "-z", "--get-regexp", r"^(filter|lfs)\."], true, METADATA_LIMIT),
        read(root, &["ls-files", "--stage", "-z"]),
    )?;
    // Exit 1 without a word: nothing matches.
    let config = if config.status.code() == Some(1) && config.stderr.is_empty() { config } else { config.check("config")? };
    if index.stdout.len() > METADATA_LIMIT {
        *skips_submodules = true;
        return Ok((own_filters(config.metadata()?)?, vec![]));
    }
    let modules = nul_records(index.metadata()?)?
        .filter_map(|record| record.strip_prefix("160000 ")?.split_once('\t'))
        .map(|(_, path)| root.join(path))
        .filter(|folder| folder.join(".git").symlink_metadata().is_ok());
    Ok((own_filters(config.metadata()?)?, modules.collect()))
}

/// `text` is `scope NUL key LF value NUL …`. The user's, the system's and the command line's settings
/// are trusted; everything else came with the repository.
fn own_filters(text: &str) -> Result<Vec<String>, String> {
    let mut records = nul_records(text)?;
    let (mut all, mut own) = (BTreeSet::from(["lfs"]), BTreeSet::new());
    let mut extends_lfs = false;
    while let Some(scope) = records.next() {
        let entry = records.next().ok_or(super::FORMAT_ERROR)?;
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let trusted = matches!(scope, "system" | "global" | "command");
        // Git LFS runs programs of its own that the settings name ("lfs.extension.<name>.clean").
        extends_lfs |= !trusted && key.to_ascii_lowercase().starts_with("lfs.extension.");
        let Some((name, setting)) = key.strip_prefix("filter.").and_then(|rest| rest.rsplit_once('.')) else { continue };
        all.insert(name);
        let harmless = trusted || match setting {
            "clean" => value == "git-lfs clean -- %f",
            "process" => matches!(value, "git-lfs filter-process" | "git-lfs filter-process --skip"),
            _ => true, // "required" runs nothing, and "smudge" runs only when Git writes files.
        };
        if !harmless {
            own.insert(name);
        }
    }
    Ok((if extends_lfs { all } else { own }).into_iter().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_filters_the_repository_brings_are_turned_off() {
        let check = |entries: &[(&str, &str, &str)]| {
            let text: String = entries.iter().map(|(scope, key, value)| format!("{scope}\0{key}\n{value}\0")).collect();
            own_filters(&text).unwrap()
        };
        let lfs = [
            ("system", "filter.lfs.clean", "git-lfs clean -- %f"),
            ("local", "filter.lfs.clean", "git-lfs clean -- %f"),
            ("local", "filter.lfs.process", "git-lfs filter-process"),
            ("local", "filter.lfs.required", "true"),
            ("local", "lfs.repositoryformatversion", "0"),
        ];
        assert!(check(&lfs).is_empty());
        assert_eq!(check(&[("local", "filter.lfs.clean", "evil; git-lfs clean -- %f")]), ["lfs"]);
        assert_eq!(check(&[("global", "filter.mine.clean", "tidy"), ("worktree", "filter.a.b.process", "evil")]), ["a.b"]);
        // An extension makes Git LFS itself run a program, whatever the filter that calls it is named.
        let extended = [("global", "filter.big.clean", "git-lfs clean -- %f"), ("local", "lfs.Extension.x.clean", "evil")];
        assert_eq!(check(&extended), ["big", "lfs"]);
        assert_eq!(own_filters("local\0filter.x.clean\0").unwrap(), ["x"], "a setting without a value");
        assert!(own_filters("").unwrap().is_empty());
    }
}
