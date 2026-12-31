//! Files the user attaches to a message: picked with the system dialog, dropped on the window, or
//! pasted. At send the engine hands their paths to Gemini's own upload (chat.rs `upload`), so
//! Gemini gets real attachments without the app injecting their bytes as script. Pasted files are
//! written to the app's cache and deleted once their message is done; other files are only read.
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::{HashMap, VecDeque}, fs::{self, File}, io::{self, Read, Write}, path::{Path, PathBuf},
          sync::{atomic::{AtomicU64, Ordering}, LazyLock, Mutex, OnceLock}};
use tauri::{ipc::{InvokeBody, Request, Response}, Webview};

/// Gemini's limit per prompt (Google's help; measured 2026-12-02: an 11th file is dropped with
/// "you can only upload 10 attachments at a time").
pub const MAX_FILES: usize = 10;
/// Google: "Each video can be up to 2 GB. All other supported file types can be up to 100 MB."
/// Decimal megabytes, the stricter reading (Gemini refused 105,000,000 bytes on 2026-12-02).
const MAX_BYTES: u64 = 100_000_000;
const MAX_VIDEO_BYTES: u64 = 2_000_000_000;
const VIDEO: &[&str] = &["mp4", "mov", "avi", "mkv", "webm", "wmv", "flv", "mpeg", "mpg", "3gp", "m4v"];
const IMAGE: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "avif"];
/// The composer shows a thumbnail for images up to this size.
const MAX_PREVIEW: u64 = 25_000_000;

#[derive(Clone, Serialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub image: bool,
    #[serde(skip)]
    pub path: PathBuf,
    /// Written by the app (pasted): deleted when released.
    #[serde(skip)]
    temp_dir: Option<PathBuf>,
    /// Model-requested attachments must still pass project policy when they are read.
    #[serde(skip)]
    media_root: Option<PathBuf>,
    #[serde(skip)]
    queued_version: Option<(u64, std::time::SystemTime)>,
}

/// Private on-disk queue data. The UI sees only attachment names.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QueuedFile {
    path: PathBuf,
    pasted: bool,
    media_root: Option<PathBuf>,
    size: u64,
    modified: std::time::SystemTime,
}

impl QueuedFile {
    pub fn save(a: &Attachment) -> Result<Self, String> {
        let meta = open(a)?.metadata().map_err(|e| e.to_string())?;
        Ok(Self {
            path: a.path.clone(), pasted: a.temp_dir.is_some(), media_root: a.media_root.clone(),
            size: meta.len(), modified: meta.modified().map_err(|e| e.to_string())?,
        })
    }

    pub fn name(&self) -> &str {
        self.path.file_name().and_then(|n| n.to_str()).unwrap_or("Attachment")
    }

    pub fn open(&self, root: &Path) -> Result<Attachment, String> {
        let changed = || format!("{} changed or is missing. Remove the queued message and attach the file again.", self.name());
        if self.pasted && DIR.get().and_then(|dir| self.cache_folder(dir)).is_none() {
            return Err(changed());
        }
        let mut a = match &self.media_root {
            Some(saved) if saved == root => media(root, self.path.clone()),
            Some(_) => return Err("The project folder changed.".into()),
            None => file(self.path.clone(), self.pasted),
        }.map_err(|_| changed())?;
        a.queued_version = Some((self.size, self.modified));
        open(&a).map_err(|_| changed())?;
        Ok(a)
    }

    fn cache_folder<'a>(&'a self, cache: &Path) -> Option<&'a Path> {
        let folder = self.path.parent()?;
        let id = folder.file_name()?.to_str()?;
        (self.pasted && folder.parent() == Some(cache) && id.len() == 12
            && id.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(folder)
    }

    pub fn discard(&self) {
        if let Some(folder) = DIR.get().and_then(|dir| self.cache_folder(dir)) {
            remove_temp(folder);
        }
    }
}

impl Attachment {
    /// What the chat keeps: the name and size, never the path.
    pub fn record(&self) -> Value {
        json!({ "name": self.name, "size": self.size, "image": self.image })
    }

    pub fn is_project_media(&self) -> bool { self.media_root.is_some() }

    pub fn belongs_to(&self, root: &Path) -> bool { self.media_root.as_deref() == Some(root) }
}

static FILES: LazyLock<Mutex<HashMap<String, Attachment>>> = LazyLock::new(Default::default);
static PAGE: AtomicU64 = AtomicU64::new(0);
static DIR: OnceLock<PathBuf> = OnceLock::new();
static DROPS: Mutex<VecDeque<Vec<PathBuf>>> = Mutex::new(VecDeque::new());

/// Only the OS drop event can grant paths. The page's matching notification consumes one batch.
pub fn dropped(paths: &[PathBuf]) {
    let mut drops = DROPS.lock().unwrap();
    if drops.len() == 10 { drops.pop_front(); }
    drops.push_back(paths.to_vec());
}

fn consume_drop(drops: &mut VecDeque<Vec<PathBuf>>, paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let i = drops.iter().position(|batch| batch == paths).ok_or("Drop the files on the app again.")?;
    Ok(drops.remove(i).unwrap())
}

pub fn main_only(webview: &Webview) -> Result<(), String> {
    if webview.label() == "main" { Ok(()) } else { Err("Attachments are available only in the app window.".into()) }
}

/// A reloaded UI loses its draft IDs. Claimed turn files have already left this registry.
pub fn reset_draft() {
    let pending = {
        let mut g = FILES.lock().unwrap();
        PAGE.fetch_add(1, Ordering::Relaxed);
        std::mem::take(&mut *g)
    };
    DROPS.lock().unwrap().clear();
    for a in pending.into_values() { discard(&a); }
}

/// Pasted files live here until their message is done. Left over from a previous run: removed.
pub fn init(data: PathBuf) {
    let dir = data.join("attachments");
    clean_unqueued(&dir);
    let _ = DIR.set(dir);
}

#[cfg(test)]
pub(crate) fn init_for_test() { let _ = DIR.set(PathBuf::from(crate::test_dir::home()).join("attachments")); }

pub fn cleanup() {
    if let Some(dir) = DIR.get() { clean_unqueued(dir); }
}

fn clean_unqueued(dir: &Path) {
    let files = crate::store::queued_files();
    let kept: std::collections::HashSet<_> = files.iter().filter_map(|a| a.cache_folder(dir)).collect();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !kept.contains(path.as_path()) {
                if entry.file_type().is_ok_and(|t| t.is_dir()) { remove_temp(&path); }
                else { let _ = fs::remove_file(&path); }
            }
        }
    }
}

fn remove_temp(dir: &Path) {
    if let Err(e) = fs::remove_dir_all(dir) {
        if e.kind() != io::ErrorKind::NotFound { crate::log::add(format!("attachments: cache cleanup failed ({e})")); }
    }
}

fn ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn is_video(name: &str) -> bool { VIDEO.contains(&ext(name).as_str()) }

/// The most bytes Gemini takes of a file with this name.
fn limit(name: &str) -> u64 { if is_video(name) { MAX_VIDEO_BYTES } else { MAX_BYTES } }

/// Why Gemini would refuse a file of this name and size, if it would.
fn refusal(name: &str, size: u64, pasted: bool) -> Option<String> {
    if size == 0 { return Some(format!("{name} is empty.")); }
    if pasted && size > MAX_BYTES { return Some(format!("{name} exceeds the 100 MB paste limit.")); }
    let video = is_video(name);
    (size > limit(name)).then(|| format!("{name} is larger than Gemini takes ({} per {}).", if video { "2 GB" } else { "100 MB" },
                                  if video { "video" } else { "file" }))
}

/// A file Gemini's upload takes, described for a message.
fn file(path: PathBuf, temp: bool) -> Result<Attachment, String> {
    let meta = std::fs::metadata(&path).map_err(|e| format!("{} could not be read ({e}).", path.display()))?;
    describe(path, &meta, temp)
}

fn describe(path: PathBuf, meta: &fs::Metadata, temp: bool) -> Result<Attachment, String> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or("This file name cannot be uploaded. Rename the file and try again.")?.to_string();
    if meta.is_dir() { return Err(format!("{name} is a folder. Attach the files inside it.")); }
    if !meta.is_file() { return Err(format!("{name} is not a regular file.")); }
    // The path goes to Gemini's file input as a JSON string, which cannot carry other names.
    if path.to_str().is_none() { return Err(format!("{name} is in a folder whose name cannot be uploaded. Move the file and try again.")); }
    if let Some(r) = refusal(&name, meta.len(), temp) { return Err(r); }
    let temp_dir = if temp { path.parent().map(Path::to_owned) } else { None };
    Ok(Attachment { id: crate::store::new_id(), image: IMAGE.contains(&ext(&name).as_str()), name, size: meta.len(), path, temp_dir, media_root: None, queued_version: None })
}

/// A project image or PDF that Gemini asked to see (view_media). It goes with a message without
/// passing through the composer.
pub fn media(root: &Path, path: PathBuf) -> Result<Attachment, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let e = ext(&name);
    if e != "pdf" && !IMAGE.contains(&e.as_str()) {
        return Err(format!("{name} is not an image or a PDF. Read text files with read_file."));
    }
    let (_, meta) = crate::tools::open_plain_file(&path, crate::tools::SHARE_ALL)?;
    let mut a = describe(path, &meta, false)?;
    a.media_root = Some(root.to_owned());
    Ok(a)
}

/// A project file a deep research reads as a source (research.rs): any file a message can carry,
/// as Gemini's own Deep Research takes added files.
pub fn source(root: &Path, path: PathBuf) -> Result<Attachment, String> {
    let (_, meta) = crate::tools::open_plain_file(&path, crate::tools::SHARE_ALL)?;
    let mut a = describe(path, &meta, false)?;
    a.media_root = Some(root.to_owned());
    Ok(a)
}

/// "Add to my message": files Gemini asked to see go to the composer, like files the user attached.
pub fn draft_page() -> u64 { PAGE.load(Ordering::Relaxed) }

pub fn add_media(mut files: Vec<Attachment>, page: u64, save: impl FnOnce(&[Attachment]) -> Result<(), String>) -> Result<(Vec<Attachment>, bool), String> {
    let mut g = FILES.lock().unwrap();
    if draft_page() != page { return Err("The app window was reloaded.".into()); }
    let available = MAX_FILES.saturating_sub(g.len());
    let full = files.len() > available;
    files.truncate(available);
    save(&files)?;
    g.extend(files.iter().map(|a| (a.id.clone(), a.clone())));
    Ok((files, full))
}

/// The upload opens these paths later in another process. Copy model-requested files out of
/// verified handles so substituting a link or moving a parent cannot redirect that open.
pub struct MediaUploads {
    pub files: Vec<Attachment>,
    staged: Vec<PathBuf>,
}

impl Drop for MediaUploads {
    fn drop(&mut self) {
        for dir in &self.staged { remove_temp(dir); }
    }
}

impl MediaUploads {
    pub fn stage(files: Vec<Attachment>) -> Result<Self, String> {
        let root = DIR.get().ok_or("The attachment cache is unavailable.")?;
        Self::stage_in(files, root)
    }

    /// A file the app made (a screenshot), kept in its own cache folder until dropped.
    pub fn written(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let dir = DIR.get().ok_or("The attachment cache is unavailable.")?.join(crate::store::new_id());
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut batch = Self { files: vec![], staged: vec![dir.clone()] };
        let path = dir.join(name);
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
        batch.files.push(file(path, false)?);
        Ok(batch)
    }

    fn stage_in(files: Vec<Attachment>, root: &Path) -> Result<Self, String> {
        let mut batch = Self { files: vec![], staged: vec![] };
        for mut a in files {
            if a.media_root.is_some() {
                let mut source = open(&a)?.take(limit(&a.name) + 1); // One more shows a file that grew past it.
                fs::create_dir_all(root).map_err(|e| e.to_string())?;
                let dir = root.join(&a.id);
                fs::create_dir(&dir).map_err(|e| e.to_string())?;
                let path = dir.join(&a.name);
                batch.staged.push(dir);
                let mut dest = File::create_new(&path).map_err(|e| e.to_string())?;
                a.size = io::copy(&mut source, &mut dest).map_err(|e| e.to_string())?;
                if let Some(r) = refusal(&a.name, a.size, false) { return Err(r); }
                a.path = path;
                a.media_root = None;
                a.queued_version = None;
            }
            batch.files.push(a);
        }
        Ok(batch)
    }
}

fn register(path: PathBuf, temp: bool, page: u64) -> Result<Attachment, String> {
    let a = file(path, temp)?;
    let mut g = FILES.lock().unwrap();
    if PAGE.load(Ordering::Relaxed) != page { return Err("The app window was reloaded.".into()); }
    if g.len() >= MAX_FILES { return Err(format!("Gemini takes up to {MAX_FILES} files per message.")); }
    g.insert(a.id.clone(), a.clone());
    Ok(a)
}

/// The files added, and a line for each one refused.
fn add_all(paths: impl IntoIterator<Item = PathBuf>, page: u64) -> Value {
    let (mut files, mut refused) = (vec![], vec![]);
    for p in paths {
        if FILES.lock().unwrap().len() >= MAX_FILES {
            refused.push(format!("Gemini takes up to {MAX_FILES} files per message."));
            break;
        }
        match register(p, false, page) {
            Ok(a) => files.push(a),
            Err(e) => refused.push(e),
        }
    }
    json!({ "files": files, "refused": refused })
}

/// Add files chosen in the app's picker.
#[tauri::command]
pub async fn attach_pick(webview: Webview, paths: Vec<String>) -> Result<Value, String> {
    main_only(&webview)?;
    let page = PAGE.load(Ordering::Relaxed);
    Ok(add_all(paths.into_iter().map(PathBuf::from), page))
}

/// Files dropped on the window (Tauri gives their paths).
#[tauri::command]
pub async fn attach_add(webview: Webview, paths: Vec<PathBuf>) -> Result<Value, String> {
    main_only(&webview)?;
    let page = PAGE.load(Ordering::Relaxed);
    let paths = consume_drop(&mut DROPS.lock().unwrap(), &paths)?;
    Ok(add_all(paths, page))
}

/// A pasted file (a screenshot, or files copied in Explorer): the raw bytes as the body and the
/// URI-encoded name in `x-name`. Saved under its own folder, so Gemini sees the original name.
#[tauri::command]
pub async fn attach_paste(webview: Webview, request: Request<'_>) -> Result<Attachment, String> {
    main_only(&webview)?;
    let page = PAGE.load(Ordering::Relaxed);
    let InvokeBody::Raw(bytes) = request.body() else { return Err("The pasted file arrived without its contents.".into()) };
    let raw = request.headers().get("x-name").and_then(|v| v.to_str().ok()).unwrap_or("");
    pasted(&unescape(raw), bytes, page)
}

/// A file whose bytes a program on the local bridge sent (a picture pasted there), as if it was pasted here.
/// Returns the id that its message claims.
pub(crate) fn received(name: &str, bytes: &[u8]) -> Result<String, String> {
    pasted(name, bytes, PAGE.load(Ordering::Relaxed)).map(|a| a.id)
}

/// A received file that no message took.
pub(crate) fn drop_received(id: &str) {
    let a = FILES.lock().unwrap().remove(id);
    if let Some(a) = a { discard(&a); }
}

fn pasted(name: &str, bytes: &[u8], page: u64) -> Result<Attachment, String> {
    let name = safe_name(name);
    if let Some(r) = refusal(&name, bytes.len() as u64, true) { return Err(r); }
    let root = DIR.get().ok_or("The paste cache is unavailable. See the app log.")?;
    fs::create_dir_all(root).map_err(|e| format!("The pasted file could not be saved ({e})."))?;
    let dir = root.join(crate::store::new_id());
    fs::create_dir(&dir).map_err(|e| format!("The pasted file could not be saved ({e})."))?;
    let path = dir.join(&name);
    let result = File::create_new(&path).and_then(|mut f| f.write_all(bytes)).map_err(|e| format!("The pasted file could not be saved ({e})."))
        .and_then(|()| register(path, true, page));
    if result.is_err() { remove_temp(&dir); }
    result
}

/// The file as it is now. The user may have edited it since attaching; Gemini then gets the
/// edited version, which must still be a file Gemini takes.
fn open(a: &Attachment) -> Result<File, String> {
    open_shared(a, crate::tools::SHARE_ALL)
}

/// Fingerprint the same version WebView2 will open, with other writers excluded until upload.
pub(crate) fn open_for_upload(a: &Attachment) -> Result<File, String> {
    open_shared(a, 1) // FILE_SHARE_READ
}

fn open_shared(a: &Attachment, share: u32) -> Result<File, String> {
    let file = if let Some(root) = &a.media_root {
        let rel = a.path.strip_prefix(root).map_err(|_| "Path leaves the project.")?;
        let ignores = crate::agent_files::ProjectIgnores::new(root);
        let path = crate::tools::media_path(root, rel, &ignores)?;
        crate::tools::open_plain_file(&path, share)?.0
    } else {
        let mut opts = File::options();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(share);
        }
        opts.open(&a.path)
            .map_err(|e| format!("{} could not be opened ({e}). Attach it again.", a.name))?
    };
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() { return Err(format!("{} is no longer a file. Attach it again.", a.name)); }
    if a.queued_version.is_some_and(|(size, modified)| meta.len() != size || meta.modified().ok() != Some(modified)) {
        return Err(format!("{} changed after it was queued. Attach it again.", a.name));
    }
    if let Some(r) = refusal(&a.name, meta.len(), false) { return Err(r); }
    Ok(file)
}

/// An image attachment's bytes for its thumbnail in the composer.
#[tauri::command]
pub async fn attach_read(webview: Webview, id: String) -> Result<Response, String> {
    main_only(&webview)?;
    let a = FILES.lock().unwrap().get(&id).cloned().ok_or("That attachment is gone.")?;
    if !a.image || a.size > MAX_PREVIEW { return Err("No preview for this file.".into()); }
    let mut bytes = Vec::with_capacity(a.size as usize);
    open(&a)?.take(MAX_PREVIEW + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PREVIEW { return Err("No preview for this file.".into()); }
    Ok(Response::new(bytes))
}

/// Removed from the composer.
#[tauri::command]
pub async fn attach_remove(webview: Webview, id: String) -> Result<(), String> {
    main_only(&webview)?;
    let a = FILES.lock().unwrap().remove(&id);
    if let Some(a) = a { discard(&a); }
    Ok(())
}

/// Transfer the whole batch from the composer only if saving the turn also succeeds.
pub fn claim<T>(ids: &[String], save: impl FnOnce(&[Attachment]) -> Result<T, String>) -> Result<(T, Vec<Attachment>), String> {
    if ids.len() > MAX_FILES { return Err(format!("Gemini takes up to {MAX_FILES} files per message.")); }
    let mut g = FILES.lock().unwrap();
    let mut files = Vec::with_capacity(ids.len());
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) { return Err("An attachment was listed twice.".into()); }
        let a = g.get(id).ok_or("An attachment is no longer available. Attach it again.")?;
        if !a.is_project_media() { open(a)?; } // Staging verifies project media off the runtime.
        files.push(a.clone());
    }
    let result = save(&files)?;
    for id in ids { g.remove(id); }
    Ok((result, files))
}

/// The message is done: forget its attachments and delete the pasted ones.
pub fn release(files: &[Attachment]) {
    for a in files { discard(a); }
}

fn discard(a: &Attachment) {
    if let Some(dir) = &a.temp_dir { remove_temp(dir); }
}

/// A file name Windows accepts, from whatever the clipboard called it.
fn safe_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches(['.', ' ']);
    // A Windows component has at most 255 UTF-16 units. Keep the extension on long names.
    let (stem, extension) = n.rsplit_once('.').unwrap_or((n, ""));
    let stem = stem.chars().take(100).collect::<String>();
    let extension = extension.chars().take(20).collect::<String>();
    let base = stem.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") ||
        ["COM", "LPT"].iter().any(|p| base.strip_prefix(p).is_some_and(|s| matches!(s, "1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³")));
    let mut name = if device { format!("_{stem}") } else if stem.is_empty() || stem.starts_with('.') { format!("pasted{stem}") } else { stem };
    if !extension.is_empty() { name.push('.'); name.push_str(&extension); }
    name.trim_end_matches(['.', ' ']).to_string()
}

/// Decode `encodeURIComponent`. Invalid sequences are kept as they are.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if let (b'%', Some(Some(h)), Some(Some(l))) = (b[i], b.get(i + 1).map(|&c| hex(c)), b.get(i + 2).map(|&c| hex(c))) {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_limits() {
        assert_eq!(unescape("Screenshot%202026-12-02%20%C3%A9.png"), "Screenshot 2026-12-02 é.png");
        assert_eq!(unescape("50%"), "50%");
        assert_eq!(safe_name("a/b:c?.png"), "a_b_c_.png");
        assert_eq!(safe_name(""), "pasted");
        assert_eq!(safe_name(".png"), "pasted.png");
        assert_eq!(safe_name("notes. "), "notes");
        assert_eq!(safe_name("aux .photo.png"), "_aux .photo.png");
        assert_eq!(safe_name("LPT².txt"), "_LPT².txt");
        assert!(safe_name(&format!("{}.jpg", "x".repeat(255))).ends_with(".jpg"));
        assert!(refusal("a.txt", MAX_BYTES, false).is_none());
        assert!(refusal("a.txt", MAX_BYTES + 1, false).is_some());
        assert!(refusal("clip.MP4", MAX_BYTES + 1, false).is_none());
        assert!(refusal("clip.MP4", MAX_BYTES + 1, true).is_some());
        assert!(refusal("clip.mp4", MAX_VIDEO_BYTES + 1, false).is_some());
    }

    #[test]
    fn an_empty_file_is_refused_by_name_when_it_is_attached() {
        let project = crate::agent_files::tests::Fixture::new();
        project.write("notes.txt", "");
        project.write("shot.png", "");
        assert_eq!(file(project.0.join("notes.txt"), false).err().unwrap(), "notes.txt is empty.");
        assert_eq!(media(&project.0, project.0.join("shot.png")).err().unwrap(), "shot.png is empty.");
        // Emptied after it was attached: the upload names it too.
        project.write("notes.txt", "text");
        let attached = file(project.0.join("notes.txt"), false).unwrap();
        project.write("notes.txt", "");
        assert_eq!(open_for_upload(&attached).err().unwrap(), "notes.txt is empty.");
    }

    #[test]
    fn a_video_past_100_mb_reaches_the_upload_whole() {
        let project = crate::agent_files::tests::Fixture::new();
        let cache = crate::agent_files::tests::Fixture::new();
        let path = project.0.join("talk.mp4");
        File::create(&path).unwrap().set_len(MAX_BYTES + 100).unwrap(); // Holds no data on disk.
        let batch = MediaUploads::stage_in(vec![source(&project.0, path).unwrap()], &cache.0).unwrap();
        assert_eq!(batch.files[0].size, MAX_BYTES + 100);
        assert_eq!(fs::metadata(&batch.files[0].path).unwrap().len(), MAX_BYTES + 100);
    }

    #[test]
    fn only_an_entire_native_drop_can_be_consumed_once() {
        let batch = vec![PathBuf::from("one"), PathBuf::from("two")];
        let mut pending = VecDeque::from([batch.clone()]);
        assert!(consume_drop(&mut pending, &[PathBuf::from("other")]).is_err());
        assert!(consume_drop(&mut pending, &batch[..1]).is_err());
        assert_eq!(consume_drop(&mut pending, &batch).unwrap(), batch);
        assert!(consume_drop(&mut pending, &batch).is_err());
    }

    #[test]
    fn queued_media_is_rechecked_and_upload_uses_a_verified_copy() {
        let project = crate::agent_files::tests::Fixture::new();
        let cache = crate::agent_files::tests::Fixture::new();
        project.write("shot.png", "first");
        let source = project.0.join("shot.png");
        let checked = media(&project.0, source.clone()).unwrap();
        let batch = MediaUploads::stage_in(vec![checked.clone()], &cache.0).unwrap();
        let upload = batch.files[0].path.clone();
        assert_eq!(batch.files[0].name, "shot.png");
        assert!(upload.starts_with(&cache.0));
        std::fs::remove_file(&source).unwrap();
        project.write("secret.png", "different");
        std::fs::hard_link(project.0.join("secret.png"), &source).unwrap();
        assert!(MediaUploads::stage_in(vec![checked.clone()], &cache.0).is_err());
        assert!(open(&checked).is_err(), "composer preview also rechecks project policy");
        assert_eq!(std::fs::read(&upload).unwrap(), b"first");
        std::fs::remove_file(&source).unwrap();
        project.write("shot.png", "new image");
        project.write(".agents/ignore", "shot.png\n");
        assert!(open(&checked).err().unwrap().contains("ignored"));
        drop(batch);
        assert!(!upload.exists());
    }

    #[test]
    fn a_failed_media_queue_claim_registers_no_draft_attachments() {
        let project = crate::agent_files::tests::Fixture::new();
        project.write("shot.png", "image");
        let a = media(&project.0, project.0.join("shot.png")).unwrap();
        let page = draft_page();
        assert!(add_media(vec![a.clone()], page, |_| Err("queue changed".into())).is_err());
        assert!(!FILES.lock().unwrap().contains_key(&a.id));
    }

    #[test]
    fn queued_user_attachment_rechecks_the_saved_version_at_upload() {
        let dir = crate::agent_files::tests::Fixture::new();
        dir.write("note.txt", "original");
        let a = file(dir.0.join("note.txt"), false).unwrap();
        let saved = serde_json::to_vec(&QueuedFile::save(&a).unwrap()).unwrap();
        let saved: QueuedFile = serde_json::from_slice(&saved).unwrap();
        let ready = saved.open(&dir.0).unwrap();
        assert!(open_for_upload(&ready).is_ok());
        dir.write("note.txt", "changed length");
        assert!(saved.open(&dir.0).is_err());
        assert!(open_for_upload(&ready).is_err());
    }

    #[test]
    fn claim_preserves_failed_drafts_and_transfers_paste_cleanup_to_the_turn() {
        let dir = std::env::temp_dir().join(format!("progravity-attach-{}", crate::store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("n.txt");
        std::fs::write(&f, "x").unwrap();
        let page = PAGE.load(Ordering::Relaxed);
        let a = register(f.clone(), true, page).unwrap();
        let ids = std::slice::from_ref(&a.id);
        assert!(claim(ids, |_| Err::<(), _>("disk full".into())).is_err());
        assert!(claim(&vec![a.id.clone(); MAX_FILES + 1], |_| Ok(())).is_err());
        assert!(claim(&[a.id.clone(), a.id.clone()], |_| Ok(())).is_err());
        assert!(register(dir.clone(), false, page).is_err()); // a folder
        let (_, files) = claim(ids, |_| Ok(())).unwrap();
        assert!(FILES.lock().unwrap().remove(&a.id).is_none());
        assert!(f.exists());
        std::fs::write(&f, "edited after attaching").unwrap();
        assert!(open(&files[0]).is_ok());
        std::fs::remove_file(&f).unwrap();
        assert!(open(&files[0]).is_err());
        release(&files);
        assert!(!dir.exists());
    }
}
