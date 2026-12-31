//! The changes of a subagent or chat that worked in a copy of the project (git/copies.rs), written into the project
//! folder: all of them or none, each file as it was a moment ago, and with a record for Undo before the first one.
use super::*;
use crate::git::copies::{self, Came, Change};
use crate::store::{self, ChatWorktree};
use std::io::Read;

/// What became of the changes in a copy. In the last three nothing is in the project, and Gemini has to go on there.
pub(crate) enum Brought {
    Files { files: Vec<String>, left: Vec<String> },
    Branch(String),
    /// Not all of its work is committed on that branch.
    Uncommitted(String),
    /// These still have the marks of a clash.
    Marks(Vec<String>),
    /// These clash. The copy has the project as it is now, with the changes in it.
    Clash(Vec<String>),
    /// Another running chat is still changing one of these files: why they wait in the copy.
    Held(String),
}

/// Bring what `chat` changed in `copy` into the folder of `home`, the chat it belongs to, as the work of `reply`. The
/// copy stays until the caller deletes it.
pub(crate) async fn bring(chat: &str, reply: &str, project: &str, home: Option<&str>, copy: &ChatWorktree) -> Result<Brought, String> {
    let folder = crate::files::workspace_root(project, home)?;
    let root = copies::root(&store::folder()?, project, copy)?;
    let marks = copies::unsettled(&root, &copy.clashed);
    if !marks.is_empty() { return Ok(Brought::Marks(marks)); }
    let mut tries = 0;
    loop {
        match copies::look(&folder, copy).await? {
            Came::Branch { name, open } => return Ok(if open { Brought::Uncommitted(name) } else { Brought::Branch(name) }),
            Came::Clash(clash) => {
                let files = clash.files.clone();
                // Settled once the other chat is done with them, not while it still changes them.
                let owner = home.unwrap_or(chat);
                if let Some(why) = crate::chat::apart::claimed(owner, &folder, &files) { return Ok(Brought::Held(why)); }
                store::set_copy(chat, Some(ChatWorktree { base: clash.into_copy(&root).await?, clashed: files.clone(), ..copy.clone() }))?;
                crate::log::add(format!("copies: changes clash with the project in {} files", files.len()));
                return Ok(Brought::Clash(files));
            }
            Came::Files { changes, left } => {
                let files: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
                // A chat's or subagent's changes never land in a file another chat's reply is still changing.
                let owner = home.unwrap_or(chat);
                if let Some(why) = crate::chat::apart::claimed(owner, &folder, &files) { return Ok(Brought::Held(why)); }
                if !changes.is_empty() {
                    let (_, own) = store::workspace(project, home)?;
                    let _git = crate::git::wait_for_mutation().await;
                    crate::checks::invalidate_workspace(project, own.as_deref())?;
                    match write(chat, reply, folder.clone(), Some(Path::new(&copy.path)), changes).await {
                        Ok(()) => {
                            if let Some(allowed) = store::project(project).and_then(|p| p.type_errors) {
                                crate::type_errors::returned(owner, &folder, &files, allowed);
                            }
                        }
                        Err(Failed::Moved) if tries < 3 => { tries += 1; continue; }
                        Err(Failed::Moved) => return Err("The project's files changed again and again while the app wrote.".into()),
                        Err(Failed::Not(e)) => return Err(e),
                    }
                }
                crate::log::add(format!("copies: {} files came back", files.len()));
                return Ok(Brought::Files { files, left });
            }
        }
    }
}

/// Why nothing was written.
#[derive(Debug, PartialEq)]
enum Failed {
    /// A file is not as it was when its change was worked out.
    Moved,
    Not(String),
}
impl From<String> for Failed { fn from(e: String) -> Self { Self::Not(e) } }

/// One change with its file held open, so that nobody writes it meanwhile (Windows).
struct Held { change: Change, file: PathBuf, open: Option<std::fs::File>, rename_to: Option<PathBuf> }

fn read_all(file: &mut std::fs::File) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::io::Seek::rewind(file).and_then(|()| file.read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn hold(root: &Path, ignores: &crate::agent_files::ProjectIgnores, change: Change) -> Result<Held, Failed> {
    let rel = Path::new(&change.path);
    if !may_write(&change.path) { return Err(format!("{} is a file that only the user changes.", change.path).into()); }
    let file = resolve_at(root, rel, true)?;
    ignores.check(&file, false)?;
    let limit = if REPLY.try_with(|_| ()).is_ok() { MAX_UNDO_BYTES } else { 20 * 1024 * 1024 };
    if change.old.iter().chain(&change.new).any(|bytes| bytes.len() > limit) {
        return Err(format!("{} exceeds the 16 MB Undo limit. Its changes remain in the copy.", change.path).into());
    }
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ};
        if change.new.is_none() { options.access_mode(FILE_GENERIC_READ.0 | DELETE.0).share_mode(1); } else { options.share_mode(SHARE_EDIT); }
    }
    let mut open = match open_verified(&file, &options) {
        Ok(open) => Some(open),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", change.path).into()),
    };
    if open.as_mut().map(read_all).transpose()? != change.old { return Err(Failed::Moved); }
    Ok(Held { change, file, open, rename_to: None })
}

impl Held {
    fn write(&mut self) -> Result<(), String> {
        if let Some(target) = &self.rename_to {
            if let (Some(new), Some(open)) = (&self.change.new, self.open.take()) {
                if self.change.old.as_deref() != Some(new.as_slice()) {
                    commit_edit(&self.file, &open, new)?;
                }
                drop(open);
            }
            std::fs::rename(&self.file, target).map_err(|e| e.to_string())?;
            return Ok(());
        }
        match (&self.change.new, self.open.take()) {
            (Some(new), Some(open)) => commit_edit(&self.file, &open, new),
            (Some(new), None) => commit_new(&self.file, new),
            (None, Some(open)) => checkpoints::delete_verified(&self.file, open),
            (None, None) => Ok(()),
        }
    }

    /// Back to what it was, unless somebody else changed the file since.
    fn take_back(&self) -> Result<(), String> {
        if let Some(target) = &self.rename_to {
            let _ = std::fs::rename(target, &self.file);
        }
        let mut options = std::fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ};
            if self.change.old.is_none() { options.access_mode(FILE_GENERIC_READ.0 | DELETE.0).share_mode(1); }
            else { options.share_mode(SHARE_EDIT); }
        }
        let now = match open_verified(&self.file, &options) {
            Ok(mut open) => Some((read_all(&mut open)?, open)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        let bytes = now.as_ref().map(|n| &n.0);
        if bytes == self.change.old.as_ref() { return Ok(()); }
        if bytes != self.change.new.as_ref() { return Err("The file changed since.".into()); }
        match (&self.change.old, now) {
            (Some(old), Some((_, open))) => commit_edit(&self.file, &open, old),
            (Some(old), None) => commit_new(&self.file, old),
            (None, Some((_, open))) => checkpoints::delete_verified(&self.file, open),
            (None, None) => Ok(()),
        }
    }
}

/// Write `changes` into `root`. The records for Undo are those of `reply` in `chat`.
async fn write(chat: &str, reply: &str, root: PathBuf, forget_copy: Option<&Path>, changes: Vec<Change>) -> Result<(), Failed> {
    let _files = FILES.lock().await;
    check_workspace_root(&root)?;
    let forget = forget_copy.map(|p| (chat.to_owned(), p.to_path_buf()));
    OWNER.scope(chat.into(), REPLY.scope(reply.into(), ROOT.scope(root.clone(), async move { all(&root, forget.as_ref(), changes) }))).await
}

pub(crate) async fn restore(chat: &str, root: &Path, changes: Vec<Change>) -> Result<(),String> {
    let _files = FILES.lock().await;
    check_workspace_root(root)?;
    OWNER.scope(chat.into(), ROOT.scope(root.to_owned(), async {
        all(root,None,changes).map_err(|error| match error {
            Failed::Moved => "Files changed after the preview. Preview again.".into(),
            Failed::Not(reason) => reason,
        })
    })).await
}

fn all(root: &Path, forget_copy: Option<&(String, PathBuf)>, mut changes: Vec<Change>) -> Result<(), Failed> {
    let ignores = crate::agent_files::ProjectIgnores::new(root);
    // On case-insensitive Windows NTFS, git `--no-renames` splits a case-only rename (`foo.txt` -> `Foo.txt`)
    // into a delete + create pair that collide on open; collapse each pair into an atomic case-rename.
    let mut case_renames: Vec<(Change, String)> = Vec::new();
    #[cfg(windows)]
    {
        let mut i = 0;
        while i < changes.len() {
            if changes[i].old.is_some() && changes[i].new.is_none() {
                if let Some(j) = changes.iter().position(|c| {
                    c.old.is_none() && c.new.is_some()
                        && c.path.eq_ignore_ascii_case(&changes[i].path)
                        && c.path != changes[i].path
                }) {
                    let (del, add) = if i < j {
                        let add = changes.remove(j);
                        let del = changes.remove(i);
                        (del, add)
                    } else {
                        let del = changes.remove(i);
                        let add = changes.remove(j);
                        i -= 1;
                        (del, add)
                    };
                    let new_path = add.path;
                    case_renames.push((Change { path: del.path, old: del.old, new: add.new }, new_path));
                    continue;
                }
            }
            i += 1;
        }
    }
    let mut held = changes.into_iter().map(|c| hold(root, &ignores, c)).collect::<Result<Vec<_>, _>>()?;
    for (change, new_rel) in case_renames {
        if !may_write(&new_rel) { return Err(format!("{new_rel} is a file that only the user changes.").into()); }
        let target = root.join(new_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let mut h = hold(root, &ignores, change)?;
        h.rename_to = Some(target);
        held.push(h);
    }
    let mut made: Vec<PathBuf> = Vec::new();
    let result = (|| {
        for h in held.iter_mut().filter(|h| h.open.is_none() && h.change.new.is_some()) {
            made.extend(changes::missing_folders(&h.file).into_iter().rev());
            make_parents(root, h.file.parent().ok_or("File has no parent.".to_owned())?)?;
            h.file = resolve_at(root, Path::new(&h.change.path), true)?;
        }
        if let Some((chat, copy_path)) = forget_copy {
            checkpoints::forget_workspace(chat, copy_path);
        }
        for h in &held {
            if let Some(target) = &h.rename_to {
                checkpoints::before_change(&h.file, h.change.old.as_deref(), None)?;
                checkpoints::before_change(target, None, h.change.new.as_deref())?;
            } else {
                checkpoints::before_change(&h.file, h.change.old.as_deref(), h.change.new.as_deref())?;
            }
        }
        invalidate_checks()?;
        for i in 0..held.len() {
            #[cfg(test)]
            tests::before(&held[i].file);
            let Err(e) = held[i].write() else { continue };
            let stay: Vec<&str> = held[..=i].iter().rev().filter(|h| h.take_back().is_err()).map(|h| h.change.path.as_str()).collect();
            let now = if stay.is_empty() { "Nothing was changed.".into() } else { format!("Look at {} again: it may have changed.", stay.join(", ")) };
            return Err(Failed::Not(format!("{}: {e} {now}", held[i].change.path)));
        }
        Ok(())
    })();
    if result.is_err() { for dir in made.iter().rev() { let _ = std::fs::remove_dir(dir); } }
    for h in held.iter().filter(|_| result.is_ok()) {
        forget_file_version(&h.file);
        // Folders that a deletion emptied go too, as Git would do it.
        if h.change.new.is_none() { for dir in h.file.ancestors().skip(1).take_while(|dir| *dir != root) { if std::fs::remove_dir(dir).is_err() { break; } } }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! { static FAILS: RefCell<Option<&'static str>> = const { RefCell::new(None) }; }
    /// Another program writes the file that `FAILS` names just before its change.
    pub(super) fn before(file: &Path) {
        if FAILS.with(|f| f.borrow().is_some_and(|name| file.ends_with(name))) { let _ = std::fs::remove_file(file); std::fs::create_dir(file).unwrap(); }
    }

    fn change(path: &str, old: Option<&str>, new: Option<&str>) -> Change { Change { path: path.into(), old: old.map(Into::into), new: new.map(Into::into) } }

    #[test]
    fn all_changes_are_written_or_none() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path().canonicalize().unwrap();
        let put = |path: &str, text: &str| { std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap(); std::fs::write(root.join(path), text).unwrap(); };
        let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap_or_else(|_| "(none)".into());
        let run = |changes| OWNER.sync_scope("incoming".into(), || ROOT.sync_scope(root.clone(), || all(&root, None, changes)));
        put("a.txt", "a"); put("old/b.txt", "b"); put("c.bin", "\0\u{1}");
        run(vec![change("a.txt", Some("a"), Some("A")), change("old/b.txt", Some("b"), None), change("new/d.txt", None, Some("d")), change("c.bin", Some("\0\u{1}"), Some("\0"))]).unwrap();
        assert_eq!((read("a.txt"), read("new/d.txt"), read("c.bin"), root.join("old").exists()), ("A".into(), "d".into(), "\0".into(), false));

        // The user saved a.txt meanwhile, or made the new file: nothing is written.
        for moved in [change("a.txt", Some("a"), Some("B")), change("new/d.txt", None, Some("mine"))] {
            assert_eq!(run(vec![change("c.bin", Some("\0"), None), moved]), Err(Failed::Moved));
        }
        put(".agents/ignore", "private.txt");
        let rules = root.join(".agents/ignore");
        let stamp = std::fs::metadata(&rules).unwrap().modified().unwrap();
        assert!(run(vec![change("private.txt", None, Some("x"))]).is_err());
        put(".agents/ignore", "another.txt");
        std::fs::File::options().write(true).open(rules).unwrap().set_modified(stamp).unwrap();
        for refused in ["another.txt", "node_modules/pkg/x", ".env", ".agents/ignore", "../a.txt"] { assert!(matches!(run(vec![change(refused, None, Some("x"))]), Err(Failed::Not(_))), "{refused}"); }
        assert_eq!((read("a.txt"), read("c.bin")), ("A".into(), "\0".into()));

        // The third write fails: the first two go back.
        FAILS.with(|f| *f.borrow_mut() = Some("z/last.txt"));
        let failed = run(vec![change("a.txt", Some("A"), Some("C")), change("c.bin", Some("\0"), None), change("z/last.txt", None, Some("x"))]);
        FAILS.with(|f| *f.borrow_mut() = None);
        assert!(matches!(&failed, Err(Failed::Not(e)) if e.starts_with("z/last.txt: ")), "{failed:?}");
        assert_eq!((read("a.txt"), read("c.bin")), ("A".into(), "\0".into()));
    }
}
