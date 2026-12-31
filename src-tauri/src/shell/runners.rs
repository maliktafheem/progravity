//! The desktop process observes a runner. Only the runner owns its job.
use super::*;
use crate::{bridge_proto as wire, bridge_windows as win, store};
use host::Task;
use std::{fs, io::{self, Write}, os::windows::process::CommandExt, process::{Command, Stdio}};

static HOME: std::sync::OnceLock<(PathBuf, File)> = std::sync::OnceLock::new();

fn claim(data: &Path) -> io::Result<(PathBuf, File)> {
    let root = data.join("runners");
    fs::create_dir_all(&root)?;
    if root.canonicalize()? != data.canonicalize()?.join("runners") { return Err(io::Error::other("Invalid runner directory")); }
    let file = win::open_plain(&root.join("owner"), File::options().create(true).truncate(false).write(true))?;
    file.try_lock().map_err(io::Error::other)?;
    Ok((root.canonicalize()?, file))
}

#[test]
fn one_owner_per_data_directory_and_no_foreign_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let (root, lock) = claim(dir.path()).unwrap();
    assert!(claim(dir.path()).is_err());
    let other = tempfile::tempdir().unwrap();
    let (second, _other_lock) = claim(other.path()).unwrap();
    let task = Task { folder: root.clone(), project: root.clone(), cwd: root.clone(), owner: "chat".into(), id: 1,
        started: 1, limit: 60000, command: "echo hi".into(), cleanup: None, config: json!({}), watch: None, accounts: vec![] };
    task.save().unwrap();
    fs::copy(root.join("task"), second.join("task")).unwrap();
    assert!(Task::load(&second).is_err());
    // An unclaimed record, even with a valid envelope and an active marker, cannot start cleanup.
    File::create_new(root.join("active")).unwrap();
    follow(root.clone()).unwrap();
    assert!(root.join("stop").exists());
    // One whose runner died goes, without its clean-up.
    let dead = root.join("dead");
    fs::create_dir(&dead).unwrap();
    Task { folder: dead.clone(), ..task }.save().unwrap();
    File::create_new(dead.join("active")).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(120)).unwrap();
    follow(dead.clone()).unwrap();
    assert!(!dead.exists());
    fs::write(root.join("status"), serde_json::to_vec(&host::Status::default()).unwrap()).unwrap();
    fs::hard_link(root.join("status"), root.join("alias")).unwrap();
    assert!(host::status(&root).is_err());
    drop(lock);
    assert!(claim(dir.path()).is_ok());
}

#[cfg(test)]
#[tokio::test]
#[ignore = "set PROGRAVITY_TEST_CLI to the freshly built CLI"]
async fn runner_is_independent_and_cleans_up_on_stop_timeout_and_crash() {
    let test = tempfile::tempdir().unwrap();
    let root = test.path().canonicalize().unwrap();
    let exe = root.join("cli.exe");
    fs::copy(program().unwrap(), &exe).unwrap();
    for end in ["stopped", "exit", "stop", "limit", "crash"] {
        let folder = root.join(end);
        fs::create_dir(&folder).unwrap();
        let task = Task { folder: folder.clone(), project: root.clone(), cwd: folder.clone(), owner: "chat".into(), id: 1,
            started: store::now(), limit: if end == "limit" { 2500 } else { 30000 },
            command: "Write-Output 'first'; Write-Output 'password=example'; 1..1000 | ForEach-Object { 'x' * 100 }; Write-Output 'last'; [Console]::In.ReadToEnd(); exit 7".into(),
            cleanup: Some("Set-Content cleaned ok".into()), config: json!({}), watch: None, accounts: vec![] };
        task.save().unwrap();
        if end == "stopped" {
            host::replace(&folder, "stop", b"user").unwrap();
            launch(&exe, &folder, false).unwrap();
        } else if end == "crash" {
            File::create_new(folder.join("active")).unwrap();
            launch(&exe, &folder, true).unwrap();
        } else {
            launch(&exe, &folder, false).unwrap();
            let start = Instant::now();
            while !fs::read_to_string(folder.join("output")).unwrap_or_default().contains("last") {
                assert!(start.elapsed().as_secs() < 15, "no output on {end}");
                tokio::time::sleep(UPDATE_INTERVAL).await;
            }
            assert!(running(&folder).unwrap());
            let output = fs::read_to_string(folder.join("output")).unwrap();
            assert!(output.len() <= MAX_BUF && output.contains("first") && output.contains("bytes omitted") && !output.contains("password=example"));
            if end == "exit" {
                let old = root.join("old.exe");
                fs::rename(&exe, &old).unwrap();
                fs::copy(program().unwrap(), &exe).unwrap();
                control(&folder, "answer", true, Some(60000)).await.unwrap();
            } else if end == "stop" { host::replace(&folder, "stop", b"user").unwrap(); }
        }
        let start = Instant::now();
        loop {
            if let Ok(status) = host::status(&folder) {
                if status.done && !running(&folder).unwrap() {
                    if end == "exit" {
                        assert_eq!(status.exit, Some(7));
                        assert_eq!(status.limit, 60000);
                        assert!(fs::read_to_string(folder.join("output")).unwrap().contains("answer"));
                    }
                    if end == "stopped" {
                        assert_eq!(status.stopped.as_deref(), Some("user"));
                        assert!(!folder.join("output").exists(), "a stopped job started");
                    }
                    assert_eq!(folder.join("cleaned").exists(), !matches!(end, "exit" | "stopped"), "{}", status.note);
                    break;
                }
            }
            assert!(start.elapsed().as_secs() < 20, "runner still busy on {end}");
            tokio::time::sleep(UPDATE_INTERVAL).await;
        }
    }
}

fn launch(exe: &Path, folder: &Path, recover: bool) -> io::Result<()> {
    let mut child = create_process(|| Command::new(exe).arg("job-host").creation_flags(0x08000000)
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn())?;
    let mut input = child.stdin.take().unwrap();
    input.write_all(&serde_json::to_vec(&(folder, recover))?)?;
    drop(input);
    Ok(())
}

fn program() -> io::Result<PathBuf> {
    #[cfg(test)]
    return std::env::var_os("PROGRAVITY_TEST_CLI").map(PathBuf::from).ok_or(io::ErrorKind::NotFound.into());
    #[cfg(not(test))]
    Ok(std::env::current_exe()?.with_file_name("progravity-cli.exe"))
}

pub(super) fn start(cmd: &str, dir: &Path, owner: &str, project: &Path, turn: Option<u64>, config: Config, options: RuntimeOptions) -> Result<Arc<Session>, String> {
    let mut registry = COMMANDS.lock().unwrap();
    slots(&registry, owner, &options)?;
    #[cfg(test)]
    if HOME.get().is_none() { let _ = HOME.set(claim(&store::data_dir()?).map_err(|e| e.to_string())?); }
    let (home, _) = HOME.get().ok_or("This instance does not own the command runners.")?;
    let folder = home.join(store::new_id());
    let task = Task { folder: folder.clone(), project: project.into(), cwd: dir.canonicalize().map_err(|e| e.to_string())?,
        owner: owner.into(), id: NEXT_ID.fetch_add(1, Ordering::Relaxed), started: store::now(),
        limit: total_limit(&options).as_millis() as u64, config: json!(config), command: cmd.into(), cleanup: options.cleanup,
        watch: options.watch.as_ref().map(watch::Asked::pattern), accounts: crate::chat::account_details() };
    fs::create_dir(&folder).map_err(|e| e.to_string())?;
    let session = register(&mut registry, &task, turn, config, options.watch);
    drop(registry);
    // The chat must be able to claim the job even if this app dies immediately after spawn.
    if let Err(e) = task.save().and_then(|_| wake::save_kept(owner, session.kept()).map_err(io::Error::other))
        .and_then(|_| launch(&program()?, &folder, false)) {
        COMMANDS.lock().unwrap().running.retain(|s| !Arc::ptr_eq(&session, s));
        wake::unkeep(owner, &session.recall_id);
        let _ = fs::remove_dir_all(folder);
        return Err(format!("The command runner could not start: {e}"));
    }
    session.event("started");
    if let Some(app) = crate::chat::app() { crate::awake::look(&app); }
    tokio::spawn(observe(session.clone(), task));
    Ok(session)
}

fn register(registry: &mut Registry, task: &Task, turn: Option<u64>, config: Config, watch: Option<watch::Asked>) -> Arc<Session> {
    NEXT_ID.fetch_max(task.id.saturating_add(1), Ordering::Relaxed);
    let elapsed = Duration::from_millis(store::now().saturating_sub(task.started).min(task.limit));
    let now = Instant::now();
    let started = now.checked_sub(elapsed).unwrap_or(now);
    let s = Arc::new(Session {
        id: task.id, runner: Some(task.folder.clone()), owner: task.owner.clone(), project: task.project.clone(),
        recall_id: task.folder.file_name().unwrap().to_string_lossy().into_owned(), turn,
        command: task.command.clone(), action: false, check_id: None, folder: crate::browse::display_path(&task.cwd),
        started_at: task.started, started, estimate: None, keep_running: false, background: AtomicBool::new(true),
        taken_back: AtomicBool::new(false), asked: Mutex::new(Some(config)),
        state: Mutex::new(State { force_at: None, job: None, slept: Duration::ZERO, output: Output::default(), stop_reason: None, finished: None,
            last_output: started, expires: Some(Expiry::new(started, task.started, Duration::from_millis(task.limit), StopReason::TotalLimit)),
            watch: watch.map(|a| watch::Watch::new(a, action_scrub(&task.project), turn)) }),
        cursor: Arc::new(tokio::sync::Mutex::new(Cursor { yielded: turn == Some(0), ..Default::default() })),
        stdin: Default::default(), done: Notify::new(),
    });
    registry.running.push(s.clone());
    s
}

pub(super) async fn control(folder: &Path, chars: &str, close: bool, limit: Option<u64>) -> Result<(), String> {
    let task = Task::load(folder).map_err(|e| e.to_string())?;
    let sid = win::current_sid()?;
    let mut pipe = win::connect_pipe(&task.pipe(&sid), &sid)?;
    tokio::time::timeout(Duration::from_secs(5), async {
        wire::write(&mut pipe, &json!({"chars":chars,"close_input":close,"limit":limit})).await?;
        let ack = wire::read(&mut tokio::io::BufReader::new(pipe)).await?;
        if ack.as_deref() == Some(b"true") { Ok(()) } else { Err(io::Error::other("Input not confirmed")) }
    }).await.map_err(|_| "The runner did not confirm input. Check the command before retrying.")?.map_err(|e| e.to_string())
}

fn running(folder: &Path) -> io::Result<bool> {
    match win::open_plain(&folder.join("active"), File::options().read(true))?.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Decode only the runner's fixed-position marker. A command cannot supply it.
fn snapshot(bytes: &[u8]) -> Option<Output> {
    use host::HALF;
    if bytes.len() <= 2 * HALF {
        let mut out = Output::default();
        out.push(bytes);
        return Some(out);
    }
    let marker = std::str::from_utf8(&bytes[HALF..bytes.len()-HALF]).ok()?;
    let omitted = marker.strip_prefix("\n[... ")?.strip_suffix(" bytes omitted ...]\n")?.parse::<u64>().ok()?;
    Some(Output { head: bytes[..HALF].to_vec(), bytes: bytes[bytes.len()-HALF..].iter().copied().collect(), total: omitted.checked_add(2 * HALF as u64)? })
}

async fn observe(session: Arc<Session>, task: Task) {
    let folder = &task.folder;
    let mut last = None;
    let mut previous = Instant::now();
    let mut reminders = Reminders::default();
    let mut waiting = previous;
    let mut recovering = false;
    let mut status = host::Status::default();
    let mut reported = false;
    loop {
        #[cfg(test)]
        if !COMMANDS.lock().unwrap().running.iter().any(|s| Arc::ptr_eq(s, &session)) { return; }
        let now = Instant::now();
        if let Ok(next) = host::status(folder) { status = next; }
        let path = folder.join("output");
        let stamp = path.metadata().and_then(|m| m.modified()).ok();
        if (stamp != last || status.done) && stamp.is_some() {
            if let Some(output) = host::read(&path, MAX_BUF).ok().and_then(|b| snapshot(&b)) {
                last = stamp;
                let mut state = session.state.lock().unwrap();
                if output.total > state.output.total {
                    let from = state.output.total;
                    if let Some(w) = &mut state.watch {
                        let fresh = output.total.saturating_sub(from).min(output.bytes.len() as u64) as usize;
                        let chunk: Vec<_> = output.bytes.iter().skip(output.bytes.len() - fresh).copied().collect();
                        w.read(&chunk, output.total, now);
                    }
                    state.output = output;
                    state.last_output = now;
                }
                drop(state);
                session.event("output");
            }
        }
        if status.done { break; }
        if let Some(note) = status.remaining.as_deref().filter(|_| !reported) {
            session.remind(&one_line(&session.project, note, 300));
            reported = true;
        }
        if running(folder).unwrap_or(false) { waiting = now; }
        else if now.duration_since(waiting) > Duration::from_secs(5) {
            if !recovering && folder.join("active").exists() && program().and_then(|exe| launch(&exe, folder, true)).is_ok() {
                recovering = true;
                waiting = now;
            } else {
                status.note = "The command runner stopped without an exit code. Check cleanup before restarting.".into();
                break;
            }
        }
        session.tick(&mut previous, &mut reminders);
        tokio::time::sleep(UPDATE_INTERVAL).await;
    }
    if let Some(stopped) = status.stopped {
        session.state.lock().unwrap().stop_reason = Some(match stopped.as_str() {
            "total_limit" => StopReason::TotalLimit, "tool" => StopReason::Tool, _ => StopReason::User,
        });
    }
    let at = status.ended.unwrap_or_else(store::now);
    session.state.lock().unwrap().slept = Duration::from_millis(at.saturating_sub(task.started).saturating_sub(status.elapsed));
    finish(session, status.exit, at, status.elapsed / 1000, None, status.note).await;
}

pub(crate) fn resume(data: &Path) -> io::Result<()> {
    HOME.set(claim(data)?).map_err(|_| io::Error::other("Runner folder already claimed"))?;
    attach()
}

#[cfg(test)]
pub(crate) fn reconnect_for_test(owner: &str) {
    COMMANDS.lock().unwrap().running.retain(|s| s.owner != owner);
    attach().unwrap();
}

fn attach() -> io::Result<()> {
    let (home, _) = HOME.get().unwrap();
    for entry in fs::read_dir(home)?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        // One that cannot be read or followed must not keep the others, or the app, from starting.
        if let Err(e) = follow(entry.path()) { crate::log::add(format!("A command record was left as it is ({}).", e.kind())); }
    }
    Ok(())
}

fn follow(folder: PathBuf) -> io::Result<()> {
    let task = Task::load(&folder)?;
    let id = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let known = store::read_chat(&task.owner, |c| c.background.iter().any(|k| k.id == id)).unwrap_or(false);
    if !known || store::chat_is_archived(&task.owner) {
        // A marker nobody holds is a runner that died. A fresh one may only just be starting.
        let died = || folder.join("active").metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t.as_secs() > 60)) && !running(&folder).unwrap_or(true);
        if host::status(&folder).is_ok_and(|s| s.done) || died() { return fs::remove_dir_all(folder); }
        // A record without a matching chat may stop an existing job, never launch its cleanup.
        return host::replace(&folder, "stop", b"user");
    }
    let config = serde_json::from_value(task.config.clone())?;
    let watch = watch::Asked::of(&json!({"watch":task.watch})).map_err(io::Error::other)?;
    let session = register(&mut COMMANDS.lock().unwrap(), &task, Some(0), config, watch);
    if let Ok(status) = host::status(&folder) {
        let mut state = session.state.lock().unwrap();
        let elapsed = Duration::from_millis(status.elapsed);
        state.slept = session.started.elapsed().saturating_sub(elapsed);
        let left = Duration::from_millis(status.limit.saturating_sub(status.elapsed));
        state.expires = Some(Expiry::new(Instant::now(), store::now(), left, StopReason::TotalLimit));
    }
    session.event("started");
    tauri::async_runtime::spawn(observe(session, task));
    Ok(())
}
