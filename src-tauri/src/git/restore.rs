//! A private Git snapshot before a reply's first command. Only verified bytes go to Git.
use super::{copies, execute_within, object_id, worktrees::plain_dir, METADATA_LIMIT};
use crate::{agent_files::ProjectIgnores, store, tools};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{Read, Write}, path::{Path, PathBuf}, time::Duration};

const MAX_FILE: u64 = 20 << 20;
const MAX_POINT: usize = 96 << 20;
const MAX_TOTAL: u64 = 512 << 20;
/// A folder with more in it, such as a home folder, would keep its first command waiting for many seconds.
const MAX_ENTRIES: usize = 100_000;
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize, Deserialize)]
struct Point {
    root: PathBuf,
    chat: String,
    reply: String,
    #[serde(default)]
    preview_of: Option<String>,
    skipped: Vec<String>,
}

fn home(data: &Path) -> Result<PathBuf, String> {
    let dir = data.join("restore-points");
    if !plain_dir(&dir)? { fs::create_dir_all(&dir).map_err(|e| e.to_string())?; }
    dir.canonicalize().map_err(|e| e.to_string())
}

fn points(dir: &Path) -> Result<Vec<(String,Point)>, String> {
    let mut all = vec![];
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(id) = path.file_name().and_then(|n| n.to_str()).filter(|id| store::valid_chat_id(id)) else { continue };
        if !plain_dir(&path)? { continue; }
        if let Some(point) = store::load_json::<Point>(&path.join("point.json"), METADATA_LIMIT as u64)? {
            all.push((id.to_owned(),point));
        }
    }
    Ok(all)
}

async fn git(dir: &Path, args: &[&str], input: Option<&[u8]>, limit: usize) -> Result<Vec<u8>, String> {
    let mut cmd = copies::git(dir,None);
    cmd.env("GIT_CONFIG_NOSYSTEM","1").env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_NO_REPLACE_OBJECTS","1").env("GIT_NO_LAZY_FETCH","1")
        .args(["-c","protocol.allow=never","-c","gc.auto=0","-c","core.compression=1"]);
    let result = execute_within(Duration::from_secs(60),cmd,args,limit,input).await?.check(args[0])?;
    if result.stdout.len() > limit { return Err("The restore point is too large.".into()); }
    Ok(result.stdout)
}

fn collect(root: &Path, prior: BTreeMap<String, Option<Vec<u8>>>) -> Result<(Vec<u8>,Vec<String>),String> {
    let ignores = ProjectIgnores::new(root);
    let mut skipped = vec![];
    let mut dirs = vec![(root.to_owned(), Vec::<std::sync::Arc<ignore::gitignore::Gitignore>>::new())];
    let mut input = b"commit refs/heads/saved\ncommitter Progravity <progravity@localhost> 1700000000 +0000\ndata 5\nFiles\n".to_vec();
    let mut prior = prior;
    let mut files = Vec::new();
    let (mut remaining, mut entries) = (MAX_POINT - input.len(), 0);
    while let Some((dir, mut rules)) = dirs.pop() {
        if let Some(rule) = tools::search::ignore_rules(&dir, &[".gitignore"])? { rules.push(rule.into()); }
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            entries += 1;
            if entries > MAX_ENTRIES { return Err("The folder has too many files.".into()); }
            let path = entry.path();
            let Some(name) = path.strip_prefix(root).unwrap().to_str().map(|n| n.replace('\\',"/")) else { skipped.push(path.to_string_lossy().into_owned()); continue };
            let meta = entry.metadata().map_err(|e| e.to_string())?;
            let directory = meta.is_dir();
            let ignored = rules.iter().rev().map(|r| r.matched(&path,directory)).find(|m| !m.is_none()).is_some_and(|m| m.is_ignore());
            if ignored || !tools::may_write(&name) || ignores.check(&path,directory).is_err() || tools::check_link(&path,&meta).is_err()
                || (directory && path.join(".git").exists()) {
                skipped.push(name);
                continue;
            }
            if directory { dirs.push((path,rules.clone())); continue; }
            if !meta.is_file() || meta.len() > MAX_FILE {
                skipped.push(name); continue;
            }
            let original = prior.remove(&name);
            if matches!(original, Some(None)) { continue; }
            let original = original.flatten();
            let len = original.as_ref().map_or(meta.len() as usize, Vec::len);
            let Some(left) = remaining.checked_sub(len + name.len() + 64) else { skipped.push(name); continue; };
            remaining = left;
            files.push((name, path, len, original));
        }
    }
    // Let independent reads overlap. Keep at most one point's worth of bytes in flight.
    std::thread::scope(|scope| {
        let chunk = files.len().div_ceil(4).max(1);
        for group in files.chunks_mut(chunk) {
            scope.spawn(|| {
                for (_,path,len,bytes) in group {
                    if bytes.is_some() { continue; }
                    // The directory entry already passed the name and reparse checks.
                    // Verify the handle too, including its final path and hard-link count.
                    #[cfg(windows)]
                    let file = {
                        use std::os::windows::fs::OpenOptionsExt;
                        let Ok(file) = fs::File::options().read(true).share_mode(1).open(&*path) else { continue };
                        if tools::check_file_handle(path,&file).is_err() { continue; }
                        file
                    };
                    #[cfg(not(windows))]
                    let Ok((file,_)) = tools::open_plain_file(path,1) else { continue };
                    let mut data = Vec::with_capacity(*len + 1);
                    if file.take(*len as u64 + 1).read_to_end(&mut data).ok() == Some(*len) { *bytes = Some(data); }
                }
            });
        }
    });
    let mut add = |name: &str, bytes: &[u8]| {
        if input.len() + bytes.len() + name.len() + 64 > MAX_POINT { return false; }
        writeln!(input, "M 100644 inline {name}\ndata {}", bytes.len()).unwrap();
        input.extend_from_slice(bytes);
        input.push(b'\n');
        true
    };
    for (name,_,_,bytes) in files {
        if !bytes.is_some_and(|b| add(&name,&b)) { skipped.push(name); }
    }
    for (name,bytes) in prior {
        let Some(bytes) = bytes else {continue};
        if !tools::may_write(&name) || ignores.check(&root.join(&name),false).is_err() || !add(&name,&bytes) { skipped.push(name); }
    }
    input.extend_from_slice(b"\ndone\n");
    skipped.sort();
    Ok((input,skipped))
}

async fn save(dir: &Path, root: &Path, chat: &str, reply: &str, preview_of: Option<&str>, prior: BTreeMap<String,Option<Vec<u8>>>) -> Result<(String,Point),String> {
    let id = store::new_id();
    let stage = tempfile::Builder::new().prefix(".saving-").tempdir_in(dir).map_err(|e| e.to_string())?;
    let root = root.to_owned();
    let collect_root = root.clone();
    let work = tokio::task::spawn_blocking(move || collect(&collect_root,prior));
    git(stage.path(), &["init","--bare","--quiet","--template="],None,1024).await?;
    let (input,skipped) = work.await.map_err(|e| e.to_string())??;
    git(stage.path(), &["fast-import","--quiet","--done"],Some(&input),1024).await?;
    let point = Point { root, chat:chat.into(), reply:reply.into(), preview_of:preview_of.map(str::to_owned), skipped };
    store::write_atomic(&stage.path().join("point.json"),&serde_json::to_vec(&point).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    fs::rename(stage.path(),dir.join(&id)).map_err(|e| e.to_string())?;
    Ok((id,point))
}

fn prune(dir: &Path, keep: &[&str]) -> Result<(),String> {
    let mut folders = vec![];
    for (id,_) in points(dir)? {
        let path = dir.join(&id);
        let modified = path.metadata().and_then(|m| m.modified()).map_err(|e| e.to_string())?;
        folders.push((keep.contains(&id.as_str()),modified,path));
    }
    folders.sort_unstable();
    let mut size = 0;
    for (i,(_,_,path)) in folders.into_iter().rev().enumerate() {
        size += crate::storage::size(&path).0;
        if i >= 20 || size > MAX_TOTAL { fs::remove_dir_all(&path).map_err(|e|e.to_string())?; }
    }
    Ok(())
}

// Only plain, single inspection commands can skip a snapshot. Unknowns and scripts need one.
pub(crate) fn needed(command: &str) -> bool {
    if command.chars().any(|c| !c.is_alphanumeric() && !" -_./\\:".contains(c)) { return true; }
    let mut words = command.split_whitespace();
    let Some(name) = words.next() else { return true };
    match name.to_ascii_lowercase().as_str() {
        "pwd" | "get-location" | "get-date" | "get-childitem" | "get-content" | "test-path" |
        "get-item" | "get-command" | "get-process" | "write-output" | "echo" => false,
        "git" => !matches!(words.next(), Some("status" | "rev-parse" | "ls-files" | "version" | "--version")),
        _ => true,
    }
}

pub(crate) async fn before(chat: &str, reply: &str, root: &Path) -> Result<(), String> {
    let _save = SAVING.lock().await;
    let dir = home(&store::data_dir()?)?;
    if points(&dir)?.iter().any(|(_,p)| p.chat == chat && p.reply == reply && p.root == root) { return Ok(()); }
    let prior = tools::checkpoints::originals(chat,reply,root)?;
    let (id,_) = save(&dir,root,chat,reply,None,prior).await?;
    prune(&dir,&[&id])
}

/// The chat's replies with a restore point in this folder.
pub(crate) fn replies(chat: &str, root: &Path) -> Result<BTreeSet<String>, String> {
    Ok(points(&home(&store::data_dir()?)?)?.into_iter().map(|(_, p)| p).filter(|p| p.chat == chat && p.root == root && !p.reply.is_empty()).map(|p| p.reply).collect())
}

async fn tree(repo: &Path) -> Result<BTreeMap<String,String>,String> {
    let bytes = git(repo,&["ls-tree","-rz","refs/heads/saved"],None,METADATA_LIMIT).await?;
    let rows = super::nul_records(std::str::from_utf8(&bytes).map_err(|_|super::FORMAT_ERROR)?)?;
    rows.map(|row| {
        let (id,path) = row.strip_prefix("100644 blob ").and_then(|s|s.split_once('\t')).ok_or(super::FORMAT_ERROR)?;
        Ok((path.into(),object_id(id)?.into()))
    }).collect()
}

async fn blobs(repo: &Path, ids: &[&String]) -> Result<Vec<Vec<u8>>,String> {
    if ids.is_empty() { return Ok(vec![]); }
    let input = ids.iter().map(|s| format!("{s}\n")).collect::<String>();
    let data = git(repo,&["cat-file","--batch"],Some(input.as_bytes()),MAX_POINT+METADATA_LIMIT).await?;
    let mut left = data.as_slice();
    ids.iter().map(|id| {
        let n = left.iter().position(|b| *b == b'\n').ok_or(super::FORMAT_ERROR)?;
        let len: usize = std::str::from_utf8(&left[..n]).ok().and_then(|s|s.strip_prefix(&format!("{id} blob ")))
            .and_then(|v|v.parse().ok()).filter(|n| *n <= MAX_FILE as usize).ok_or(super::FORMAT_ERROR)?;
        left = &left[n+1..];
        if left.get(len) != Some(&b'\n') { return Err(super::FORMAT_ERROR.into()); }
        let bytes = left[..len].to_vec();
        left = &left[len+1..];
        Ok(bytes)
    }).collect()
}

#[derive(Serialize)]
pub struct Preview {
    files: Vec<String>,
    skipped: Vec<String>,
    preview: String,
    applied: bool,
}

async fn restore(dir: &Path, root: &Path, chat: &str, reply: &str, undo: Option<&str>, confirm: Option<&str>) -> Result<Preview,String> {
    let all = points(dir)?;
    let (id, point) = all.iter().find(|(id,p)| p.chat == chat && p.root == root && match undo {
        Some(undo) => undo == id && p.reply.is_empty(),
        None => !reply.is_empty() && p.reply == reply,
    }).ok_or("There is no restore point for this reply in this folder.")?;
    let (preview,now) = match confirm {
        Some(key) => {
            let (_, current) = all.iter().find(|(k,p)| k == key && p.chat == chat && p.root == root && p.preview_of.as_ref() == Some(id))
                .ok_or("Preview these changes again before restoring.")?;
            (key.to_owned(),current.skipped.clone())
        }
        None => {
            let (key,p) = save(dir,root,chat,"",Some(id),BTreeMap::new()).await?;
            (key,p.skipped)
        }
    };
    let (target,current) = (dir.join(id),dir.join(&preview));
    let (old,new) = tokio::try_join!(tree(&target),tree(&current))?;
    let skipped = point.skipped.iter().chain(&now).cloned().collect::<BTreeSet<_>>();
    let files = old.keys().chain(new.keys()).filter(|name| old.get(*name) != new.get(*name)
        && !Path::new(name).ancestors().any(|p| skipped.contains(&p.to_string_lossy().replace('\\',"/"))))
        .cloned().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    if confirm.is_some() {
        let mut before = blobs(&current,&files.iter().filter_map(|p| new.get(p)).collect::<Vec<_>>()).await?.into_iter();
        let mut after = blobs(&target,&files.iter().filter_map(|p| old.get(p)).collect::<Vec<_>>()).await?.into_iter();
        let changes = files.iter().map(|p| copies::Change { path:p.clone(), old:new.get(p).and_then(|_|before.next()), new:old.get(p).and_then(|_|after.next()) }).collect();
        tools::incoming::restore(chat,root,changes).await?;
    } else {
        prune(dir,&[&preview,id])?;
    }
    Ok(Preview { files,skipped:skipped.into_iter().collect(),preview,applied:confirm.is_some() })
}

#[tauri::command]
pub async fn restore_reply_files(webview: tauri::Webview, chat: String, reply: String, undo: Option<String>, confirm: Option<String>) -> Result<Preview,String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let _git = super::mutation()?;
    let project = store::chat_project(&chat).ok_or("The chat is gone.")?;
    let _idle = crate::chat::reserve_workspace(&project,None)?;
    if crate::shell::running_for(&chat) { return Err("Wait for the command to finish before restoring.".into()); }
    let root = crate::files::workspace_root(&project,Some(&chat))?;
    let _save = SAVING.lock().await;
    restore(&home(&store::data_dir()?)?,&root,&chat,&reply,undo.as_deref(),confirm.as_deref()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_inspections_skip_a_restore_point() {
        assert!(!needed("Get-Content src/main.rs"));
        for command in ["echo hi > result", "Get-Content x; del x", "Get-Item $(rm x)", "python run.py", "git reset"] {
            assert!(needed(command));
        }
    }

    #[tokio::test]
    async fn restore_previews_and_can_be_undone() {
        let dir = crate::test_dir::test_dir();
        let data = home(dir.path()).unwrap();
        let root = dir.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for (name,text) in [("a","original"),("b","two"),("c","three"),(".gitignore","out\n"),("out","ignore"),(".env","hidden")] {
            fs::write(root.join(name),text).unwrap();
        }
        let big = fs::File::create_new(root.join("big")).unwrap();
        big.set_len(MAX_FILE+1).unwrap();
        let (_,point) = save(&data,&root,"chat","reply",None,BTreeMap::new()).await.unwrap();
        assert_eq!(point.skipped,[".env","big","out"]);
        fs::write(root.join("a"),"edited").unwrap();
        fs::remove_file(root.join("b")).unwrap();
        fs::rename(root.join("c"),root.join("new")).unwrap();
        let act = async |undo: Option<&str>, confirm: Option<&str>| restore(&data,&root,"chat","reply",undo,confirm).await;
        let preview = act(None,None).await.unwrap();
        assert_eq!(preview.files,["a","b","c","new"]);
        fs::write(root.join("a"),"changed after preview").unwrap();
        assert!(act(None,Some(&preview.preview)).await.is_err());
        assert!(!root.join("b").exists());
        fs::write(root.join("a"),"edited").unwrap();
        act(None,Some(&preview.preview)).await.unwrap();
        assert_eq!(fs::read(root.join("a")).unwrap(),b"original");
        assert_eq!(fs::read(root.join("b")).unwrap(),b"two");
        assert_eq!(fs::read(root.join("c")).unwrap(),b"three");
        assert!(!root.join("new").exists());
        assert!(act(Some(&preview.preview),Some(&preview.preview)).await.is_err());
        let undo = act(Some(&preview.preview),None).await.unwrap();
        act(Some(&preview.preview),Some(&undo.preview)).await.unwrap();
        assert_eq!(fs::read(root.join("new")).unwrap(),b"three");
        assert_eq!(fs::read(root.join("a")).unwrap(),b"edited");
        assert!(!root.join("b").exists() && !root.join(".git").exists());
    }

    #[tokio::test]
    #[ignore = "disk timing"]
    async fn measure_restore_point() {
        let dir = crate::test_dir::test_dir();
        let data = home(dir.path()).unwrap();
        let root = dir.path().join("project");
        for i in 0..100 {
            let path = root.join(format!("folder{i}"));
            fs::create_dir_all(&path).unwrap();
            for j in 0..200 { fs::write(path.join(format!("file{j}.txt")),format!("{i} {j} {}", "sample line\n".repeat(80))).unwrap(); }
        }
        let root = root.canonicalize().unwrap();
        for i in 0..3 {
            let start = std::time::Instant::now();
            let (id,p) = save(&data,&root,"chat",&i.to_string(),None,BTreeMap::new()).await.unwrap();
            prune(&data,&[&id]).unwrap();
            println!("20,000 files in {:?}, {} skipped",start.elapsed(),p.skipped.len());
            assert_eq!(tree(&data.join(id)).await.unwrap().len(),20000);
        }
    }
}
