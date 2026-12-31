//! The job belongs to this process even when the desktop app is updated or closed.
use crate::{bridge_proto as wire, bridge_windows as win, host::{self, Status, Task}};
use std::{fs, io::{self, Read}, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};
use tokio::{io::{AsyncWriteExt, BufReader}, time::{timeout, Instant}};
#[path = "../../shell/script.rs"]
mod script;
#[path = "../../shell/scrub.rs"]
mod scrub;
#[path = "../../shell/user_path.rs"]
mod user_path;
mod platform {
    include!("../../shell/windows/plain.rs");
    include!("../../shell/windows.rs");
}

fn pwsh(shell: &Path) -> bool {
    shell.file_name().is_some_and(|n| n.eq_ignore_ascii_case("pwsh.exe"))
}

use host::HALF;
#[derive(Default)]
struct Log {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    total: u64,
}

impl Log {
    fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len() as u64;
        let n = (HALF - self.head.len()).min(chunk.len());
        self.head.extend_from_slice(&chunk[..n]);
        self.tail.extend(&chunk[n..]);
        self.tail.drain(..self.tail.len().saturating_sub(HALF));
    }

    fn snapshot(&self) -> Vec<u8> {
        let lost = self.total - (self.head.len() + self.tail.len()) as u64;
        let mut out = self.head.clone();
        if lost > 0 { out.extend_from_slice(format!("\n[... {lost} bytes omitted ...]\n").as_bytes()); }
        out.extend(&self.tail);
        out
    }
}

fn drain(mut reader: io::PipeReader, log: Arc<Mutex<Log>>, filter: scrub::Scrub) {
    let mut chunk = [0; 8192];
    let mut private = false;
    let mut line = Vec::new();
    let mut long = false;
    while let Ok(n) = reader.read(&mut chunk) {
        for part in chunk[..n].split_inclusive(|&b| b == b'\n').chain((n == 0).then_some(&[][..])) {
            if line.len() + part.len() > 64 * 1024 { long = true; }
            if !long { line.extend_from_slice(part); }
            if n != 0 && !part.ends_with(b"\n") { continue; }
            let text = if long { "[Output line longer than 64 KiB omitted]\n".into() }
                else { filter.record_line(&String::from_utf8_lossy(&line), &mut private) };
            log.lock().unwrap().push(text.as_bytes());
            line.clear();
            long = false;
        }
        if n == 0 { break; }
    }
}

fn cleanup(task: &Task) -> String {
    let Some(line) = &task.cleanup else { return String::new() };
    if task.cwd.canonicalize().ok().as_ref() != Some(&task.cwd) { return "Cleanup folder changed.".into(); }
    let Ok(child) = platform::spawn(line, &task.cwd) else { return "Cleanup could not start.".into() };
    drop(child.input);
    let mut output = child.output;
    let drain = std::thread::spawn(move || io::copy(&mut output, &mut io::sink()));
    let code = platform::wait_exit_timeout(&child.process, 120_000);
    drop(child.job);
    let _ = drain.join();
    match code {
        Ok(Some(code)) => format!("Cleanup exited with code {code}."),
        _ => "Cleanup did not finish within two minutes.".into(),
    }
}

pub async fn run() -> io::Result<()> {
    let (folder, recover): (PathBuf, bool) = serde_json::from_reader(io::stdin().take(65536))?;
    let task = Task::load(&folder)?;
    let active = folder.join("active");
    let lock = if recover { win::open_plain(&active, fs::File::options().read(true))? } else { fs::File::create_new(active)? };
    lock.try_lock().map_err(io::Error::other)?;
    if recover && host::status(&folder).is_ok_and(|s| s.done) { return Ok(()); }
    let mut status = Status { limit: task.limit, ..Default::default() };
    if recover {
        status.elapsed = host::status(&folder).map_or(0, |s| s.elapsed);
        status.note = format!("The command runner was interrupted. {}", cleanup(&task));
    } else if let Some(reason) = stop_reason(&folder)? {
        status.stopped = Some(reason);
    } else if let Err(e) = execute(&task, &mut status).await {
        status.note = format!("The runner failed ({}). {}", e.kind(), cleanup(&task));
    }
    status.done = true;
    status.ended = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64);
    host::replace(&folder, "status", &serde_json::to_vec(&status)?)
}

fn stop_reason(folder: &Path) -> io::Result<Option<String>> {
    match host::read(&folder.join("stop"), 64) {
        Ok(bytes) => Ok(Some(String::from_utf8(bytes).map_err(io::Error::other)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

async fn execute(task: &Task, status: &mut Status) -> io::Result<()> {
    let sid = win::current_sid().map_err(io::Error::other)?;
    let mut server = win::create_pipe(&task.pipe(&sid), &sid, true).map_err(io::Error::other)?;
    let child = platform::spawn(&task.command, &task.cwd)?;
    let mut stdin = Some(tokio::fs::File::from_std(std::os::windows::io::OwnedHandle::from(child.input).into()));
    let user = std::env::var("USERNAME").ok();
    let filter = scrub::Scrub::new(true, &task.project, std::env::var_os("USERPROFILE").map(PathBuf::from).as_deref(),
        &task.accounts, user.as_deref(), &[]);
    let log = Arc::new(Mutex::new(Log::default()));
    let output = log.clone();
    let read = std::thread::spawn(move || drain(child.output, output, filter));
    let mut saved = 0;
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut last_saved = last;
    let mut stopping = None;
    let mut last_busy = last;
    host::replace(&task.folder, "status", &serde_json::to_vec(status)?)?;
    loop {
        tokio::select! {
            biased;
            _ = tick.tick() => {},
            connected = server.connect() => {
                connected?;
                let _ = timeout(Duration::from_secs(3), async {
                    let line = wire::read(&mut BufReader::new(&mut server)).await?.ok_or(io::ErrorKind::UnexpectedEof)?;
                    let request: serde_json::Value = serde_json::from_slice(&line)?;
                    if let Some(ms) = request["limit"].as_u64() {
                        status.limit = status.limit.max(ms.min(86_400_000));
                        host::replace(&task.folder, "status", &serde_json::to_vec(status)?)?;
                    }
                    if let Some(text) = request["chars"].as_str().filter(|s| !s.is_empty()) {
                        let file = stdin.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
                        file.write_all(text.as_bytes()).await?;
                        file.flush().await?;
                    }
                    if request["close_input"] == true { stdin.take(); }
                    wire::write(&mut server, &true).await?;
                    // Wait for the client to consume the acknowledgement before disconnecting.
                    wire::read(&mut BufReader::new(&mut server)).await.map(|_| ())
                }).await;
                server.disconnect()?;
            }
        }
        let now = Instant::now();
        let gap = now.duration_since(last);
        last = now;
        if gap <= Duration::from_secs(30) { elapsed += gap; }
        status.elapsed = elapsed.as_millis() as u64;
        if last_saved.elapsed() >= Duration::from_secs(5) {
            host::replace(&task.folder, "status", &serde_json::to_vec(status)?)?;
            last_saved = now;
        }
        if !child.job.active()? { break; }
        if status.remaining.is_none() {
            status.remaining = child.job.remaining(&child.process, &mut last_busy, log.lock().unwrap().total != saved);
            if status.remaining.is_some() { host::replace(&task.folder, "status", &serde_json::to_vec(status)?)?; }
        }
        if stopping.is_none() && (status.elapsed >= status.limit || task.folder.join("stop").exists()) {
            status.stopped = Some(stop_reason(&task.folder)?.unwrap_or_else(|| "total_limit".into()));
            stdin.take();
            stopping = Some(now);
        }
        if stopping.is_some_and(|at| at.elapsed() >= Duration::from_secs(2) || task.folder.join("force").exists()) {
            child.job.stop()?;
            break;
        }
        let snapshot = {
            let log = log.lock().unwrap();
            (saved != log.total).then(|| { saved = log.total; log.snapshot() })
        };
        if let Some(bytes) = snapshot { host::replace(&task.folder, "output", &bytes)?; }
    }
    status.exit = platform::wait_exit_timeout(&child.process, 2000)?;
    drop(child.job);
    let _ = read.join();
    let bytes = log.lock().unwrap().snapshot();
    host::replace(&task.folder, "output", &bytes)?;
    if status.stopped.is_some() { status.note = cleanup(task); }
    Ok(())
}
