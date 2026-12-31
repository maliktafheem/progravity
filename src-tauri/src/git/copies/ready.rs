//! Copies that are made for a subagent or chat which has not started yet. Making one takes a moment, and the next look
//! at who can start asks again.
use super::*;
use std::time::Instant;

enum Ready { Making, There(ChatWorktree, Instant), Not(String) }
static READY: std::sync::Mutex<BTreeMap<String, Ready>> = std::sync::Mutex::new(BTreeMap::new());
/// The project goes on while its place is taken. An older copy is made anew.
const FRESH: Duration = Duration::from_secs(120);

pub(crate) enum Got { Copy(ChatWorktree), Making, Not(String) }

/// What is there for `key` already.
pub(crate) fn have(key: &str) -> Option<Got> {
    match READY.lock().unwrap().get(key)? {
        Ready::There(copy, made) => (made.elapsed() < FRESH).then(|| Got::Copy(copy.clone())),
        Ready::Making => Some(Got::Making),
        Ready::Not(why) => Some(Got::Not(why.clone())),
    }
}

/// Make a copy of the folder that `chat` works in, or of the project's. `then` runs when it is there.
pub(crate) fn make(key: &str, project: &str, chat: Option<&str>, then: impl FnOnce() + Send + 'static) {
    let old = {
        let mut ready = READY.lock().unwrap();
        if matches!(ready.get(key), Some(Ready::Making)) { return; }
        match ready.insert(key.into(), Ready::Making) { Some(Ready::There(copy, _)) => Some(copy), _ => None }
    };
    let (key, project, chat) = (key.to_owned(), project.to_owned(), chat.map(str::to_owned));
    tauri::async_runtime::spawn(async move {
        let made = async {
            let _work = crate::update::project_work()?;
            let home = crate::files::workspace_root(&project, chat.as_deref())?;
            if let Some(old) = old { remove(Some(&home), Path::new(&old.root)).await?; }
            super::make(&home, &crate::store::folder()?, &project, &crate::store::new_id()).await
        }.await;
        let ready = match made {
            Ok(copy) => Ready::There(copy, Instant::now()),
            Err(why) => { crate::log::add(format!("copies: none made, because {why}")); Ready::Not(why) }
        };
        READY.lock().unwrap().insert(key, ready);
        then();
    });
}

/// It started, with its copy or without.
pub(crate) fn taken(key: &str) { READY.lock().unwrap().remove(key); }

/// It did not start after all.
pub(crate) fn back(key: &str, copy: ChatWorktree) { READY.lock().unwrap().insert(key.into(), Ready::There(copy, Instant::now())); }

/// Delete those whose owner does not wait for one any more.
pub(crate) fn tidy(waits: impl Fn(&str) -> bool) {
    let mut ready = READY.lock().unwrap();
    let gone: Vec<Ready> = ready.extract_if(.., |key, r| !waits(key) && !matches!(r, Ready::Making)).map(|(_, r)| r).collect();
    for copy in gone.into_iter().filter_map(|r| match r { Ready::There(copy, _) => Some(copy), _ => None }) {
        tauri::async_runtime::spawn(async move { drop_folder(&copy).await; });
    }
}

/// Delete a copy's folder. One that cannot go now is swept away when the app starts next.
pub(crate) async fn drop_folder(copy: &ChatWorktree) {
    let root = Path::new(&copy.root);
    let home = root.parent().and_then(|p| p.file_name()).and_then(|id| id.to_str()).and_then(|id| crate::files::project_root(id).ok());
    if let Err(e) = remove(home.as_deref(), root).await { crate::log::add(format!("copies: one was not deleted ({e})")); }
}
