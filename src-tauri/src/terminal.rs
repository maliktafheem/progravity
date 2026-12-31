//! Integrated interactive project terminal backed by native Windows ConPTY.
//! Scoped strictly to saved project folders, main-window-only IPC and events, bounded scrollback,
//! non-blocking bounded input queue, and Windows job objects so every shell tree exits cleanly.
use crate::{attach, store, tools};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender, TrySendError},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Webview};

const MAX_TERMINALS: usize = 4;
const BUFFER_CAP: usize = 128 * 1024;
const MAX_WRITE_BYTES: usize = 64 * 1024;
const WRITE_QUEUE_DEPTH: usize = 64;
const OUTPUT_QUEUE_DEPTH: usize = 128;
const OUTPUT_FLUSH_INTERVAL: Duration = Duration::from_millis(16);
const OUTPUT_FLUSH_BYTES: usize = 16 * 1024;
const MIN_COLS: i16 = 20;
const MAX_COLS: i16 = 300;
const MIN_ROWS: i16 = 5;
const MAX_ROWS: i16 = 120;

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

#[derive(Serialize)]
pub struct TerminalSnapshot {
    pub id: u32,
    pub project: String,
    pub chat: Option<String>,
    pub running: bool,
    pub buffer: String,
    pub dropped_bytes: usize,
    pub exit_code: Option<i32>,
}

struct Scrollback {
    data: String,
    dropped_bytes: usize,
    running: bool,
    exit_code: Option<i32>,
}

impl Scrollback {
    fn new() -> Self {
        Self { data: String::new(), dropped_bytes: 0, running: true, exit_code: None }
    }

    fn push(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        self.data.push_str(chunk);
        if self.data.len() > BUFFER_CAP {
            let excess = self.data.len() - BUFFER_CAP;
            let cut = self.data.ceil_char_boundary(excess);
            self.data.drain(..cut);
            self.dropped_bytes = self.dropped_bytes.saturating_add(cut);
        }
    }

    fn clear(&mut self) {
        self.data.clear();
        self.dropped_bytes = 0;
    }
}

/// Incremental UTF-8 decoder that preserves incomplete multi-byte characters split across pipe reads.
struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    fn new() -> Self {
        Self { pending: Vec::new() }
    }

    fn decode(&mut self, input: &[u8]) -> String {
        // Fast path: when no incomplete trailing bytes are carried over and the chunk is valid UTF-8,
        // avoid an intermediate Vec<u8> copy completely.
        if self.pending.is_empty() {
            if let Ok(valid) = std::str::from_utf8(input) {
                return valid.to_owned();
            }
        }
        let mut out = String::with_capacity(input.len());
        let mut buf: Vec<u8> = if self.pending.is_empty() {
            input.to_vec()
        } else {
            let mut merged = std::mem::take(&mut self.pending);
            merged.extend_from_slice(input);
            merged
        };
        let mut offset = 0;
        while offset < buf.len() {
            match std::str::from_utf8(&buf[offset..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    if good > 0 {
                        out.push_str(std::str::from_utf8(&buf[offset..offset + good]).unwrap());
                        offset += good;
                    }
                    match e.error_len() {
                        Some(bad_len) => {
                            out.push('\u{FFFD}');
                            offset += bad_len;
                        }
                        None => {
                            // Incomplete multi-byte sequence at the end of this chunk: hold for next read.
                            self.pending.extend_from_slice(&buf[offset..]);
                            break;
                        }
                    }
                }
            }
        }
        buf.clear();
        out
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        self.pending.clear();
        "\u{FFFD}".into()
    }
}

fn clamp_size(cols: u16, rows: u16) -> (i16, i16) {
    let c = i16::try_from(cols).unwrap_or(MAX_COLS).clamp(MIN_COLS, MAX_COLS);
    let r = i16::try_from(rows).unwrap_or(MAX_ROWS).clamp(MIN_ROWS, MAX_ROWS);
    (c, r)
}

/// Validates that a saved project root still resolves to the exact approved folder and passes
/// project-root policy (blocks replaced junctions/symlinks pointing elsewhere).
fn validate_project_root(saved: &str) -> Result<PathBuf, String> {
    let saved_path = Path::new(saved);
    if !saved_path.is_absolute() {
        return Err("That project folder is invalid.".into());
    }
    let meta = std::fs::symlink_metadata(saved_path)
        .map_err(|_| "That project folder is unavailable.")?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("That project folder is no longer a regular folder.".into());
    }
    let canonical = std::fs::canonicalize(saved_path)
        .map_err(|_| "That project folder is unavailable.")?;
    let resolved = crate::browse::display_path(&canonical);
    let saved = crate::browse::display_path(saved_path);
    let same = if cfg!(windows) {
        resolved.eq_ignore_ascii_case(&saved)
    } else {
        resolved == saved
    };
    if !same {
        return Err("That project folder moved or points outside its approved location.".into());
    }
    tools::check_workspace_root(&canonical)?;
    Ok(canonical)
}

#[cfg(windows)]
mod pty {
    use std::{
        ffi::{c_void, OsStr},
        io::{self, PipeReader, PipeWriter},
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::Path,
        sync::Mutex,
    };
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::{
            Foundation::HANDLE,
            System::{
                Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON},
                JobObjects::{
                    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
                    JobObjectExtendedLimitInformation, QueryInformationJobObject,
                    SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
                    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                },
                Threading::{
                    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
                    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess,
                    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_SUSPENDED,
                    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
                    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
                    STARTUPINFOW,
                },
            },
        },
    };

    fn raw(h: &impl AsRawHandle) -> HANDLE {
        HANDLE(h.as_raw_handle())
    }

    unsafe fn own(h: HANDLE) -> OwnedHandle {
        unsafe { OwnedHandle::from_raw_handle(h.0) }
    }

    pub(super) struct PtyHandle(Mutex<Option<isize>>);

    impl PtyHandle {
        fn new(h: HPCON) -> Self {
            Self(Mutex::new(Some(h.0)))
        }

        pub(super) fn resize(&self, cols: i16, rows: i16) -> io::Result<()> {
            let guard = self.0.lock().unwrap();
            let Some(h) = *guard else {
                return Err(io::Error::other("Terminal is already closed."));
            };
            unsafe { ResizePseudoConsole(HPCON(h), COORD { X: cols, Y: rows }) }
                .map_err(|e| io::Error::other(format!("Resize terminal: {e}")))
        }

        pub(super) fn close(&self) {
            let taken = self.0.lock().unwrap().take();
            if let Some(h) = taken {
                unsafe { ClosePseudoConsole(HPCON(h)) };
            }
        }
    }

    impl Drop for PtyHandle {
        fn drop(&mut self) {
            self.close();
        }
    }

    pub(super) struct Job(OwnedHandle);

    impl Job {
        fn new() -> io::Result<Self> {
            let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }?;
            let job = Self(unsafe { own(handle) });
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                SetInformationJobObject(
                    raw(&job.0),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )?;
            }
            Ok(job)
        }

        fn assign(&self, process: HANDLE) -> io::Result<()> {
            unsafe { AssignProcessToJobObject(raw(&self.0), process) }
                .map_err(|e| io::Error::other(format!("Assign terminal to job: {e}")))
        }

        pub(super) fn terminate(&self) {
            let _ = unsafe { TerminateJobObject(raw(&self.0), 1) };
        }

        /// Processes still running in the job: the shell and everything it started (children
        /// join the job; ConPTY's own host runs outside it).
        pub(super) fn active_processes(&self) -> io::Result<u32> {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            unsafe {
                QueryInformationJobObject(
                    Some(raw(&self.0)),
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_of_val(&info) as u32,
                    None,
                )
            }
            .map_err(|e| io::Error::other(format!("Query terminal job: {e}")))?;
            Ok(info.ActiveProcesses)
        }
    }

    struct AttrList {
        list: LPPROC_THREAD_ATTRIBUTE_LIST,
        _buf: Vec<usize>,
    }

    impl AttrList {
        fn new() -> io::Result<Self> {
            let mut bytes = 0;
            let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut bytes) };
            let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast());
            unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut bytes) }?;
            Ok(Self { list, _buf: buf })
        }
    }

    impl Drop for AttrList {
        fn drop(&mut self) {
            unsafe { DeleteProcThreadAttributeList(self.list) };
        }
    }

    // Field order matters on drop: drop `output` and `input` BEFORE `pty` so ClosePseudoConsole
    // never blocks waiting on an unread pipe end.
    pub(super) struct Spawned {
        pub(super) output: PipeReader,
        pub(super) input: PipeWriter,
        pub(super) process: OwnedHandle,
        pub(super) job: Job,
        pub(super) pty: PtyHandle,
    }

    fn interactive_env() -> Vec<u16> {
        let overrides = [
            ("TERM", Some("xterm-256color")),
            ("COLORTERM", Some("truecolor")),
            ("PROGRAVITY_DEV_BRIDGE_TOKEN", None),
            ("GOS_DEV_BRIDGE_TOKEN", None),
        ];
        let mut vars: Vec<_> = std::env::vars_os()
            .filter(|(name, _)| {
                !overrides
                    .iter()
                    .any(|(key, _)| name.eq_ignore_ascii_case(OsStr::new(key)))
            })
            .collect();
        vars.extend(
            overrides
                .into_iter()
                .filter_map(|(key, value)| Some((key.into(), value?.into()))),
        );
        crate::shell::user_path::refresh(&mut vars);
        vars.sort_by_cached_key(|(key, _)| key.to_string_lossy().to_uppercase());
        let mut block = Vec::new();
        for (key, value) in vars {
            block.extend(key.encode_wide());
            block.push(b'=' as u16);
            block.extend(value.encode_wide());
            block.push(0);
        }
        block.push(0);
        block
    }

    fn terminate_and_reap(proc_handle: &OwnedHandle) {
        unsafe {
            let _ = TerminateProcess(raw(proc_handle), 1);
            let _ = WaitForSingleObject(raw(proc_handle), 5_000);
        }
    }

    pub(super) fn spawn(cwd: &Path, cols: i16, rows: i16) -> io::Result<Spawned> {
        let shell = crate::shell::shell_path()?;
        let job = Job::new().map_err(|e| io::Error::other(format!("Create job: {e}")))?;
        let (pty_in_read, input) = io::pipe()?;
        let (output, pty_out_write) = io::pipe()?;
        let hpcon = unsafe {
            CreatePseudoConsole(
                COORD { X: cols, Y: rows },
                raw(&pty_in_read),
                raw(&pty_out_write),
                0,
            )
        }
        .map_err(|e| io::Error::other(format!("Create ConPTY: {e}")))?;
        // ConPTY duplicated its pipe ends; close ours so EOF fires when the shell exits.
        drop(pty_in_read);
        drop(pty_out_write);
        let pty = PtyHandle::new(hpcon);

        let result = (|| -> io::Result<OwnedHandle> {
            let attrs = AttrList::new()?;
            unsafe {
                // Win32 expects the HPCON handle value directly as lpValue.
                UpdateProcThreadAttribute(
                    attrs.list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    Some(hpcon.0 as *const c_void),
                    size_of::<HPCON>(),
                    None,
                    None,
                )
                .map_err(|e| io::Error::other(format!("Attach ConPTY attribute: {e}")))?;
            }

            let startup = STARTUPINFOEXW {
                StartupInfo: STARTUPINFOW {
                    cb: size_of::<STARTUPINFOEXW>() as u32,
                    // Zeroed std handles with STARTF_USESTDHANDLES prevent CreateProcessW from
                    // copying a parent process's redirected pipes instead of attaching ConPTY.
                    dwFlags: STARTF_USESTDHANDLES,
                    ..Default::default()
                },
                lpAttributeList: attrs.list,
            };
            let exe_str = crate::browse::display_path(shell);
            let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<_>>();
            let exe = wide(OsStr::new(&exe_str));
            let mut cmd_line = wide(OsStr::new(&format!("\"{exe_str}\" -NoLogo")));
            let cwd_wide = wide(OsStr::new(&crate::browse::display_path(cwd)));
            let env = interactive_env();

            crate::shell::create_process(|| {
                let mut info = PROCESS_INFORMATION::default();
                unsafe {
                    CreateProcessW(
                        PCWSTR(exe.as_ptr()),
                        Some(PWSTR(cmd_line.as_mut_ptr())),
                        None,
                        None,
                        false,
                        EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                        Some(env.as_ptr().cast()),
                        PCWSTR(cwd_wide.as_ptr()),
                        &startup.StartupInfo,
                        &mut info,
                    )
                    .map_err(|e| io::Error::other(format!("Launch terminal shell: {e}")))?;
                    let proc_handle = own(info.hProcess);
                    let thread_handle = own(info.hThread);
                    if let Err(e) = job.assign(raw(&proc_handle)) {
                        // Terminate & reap the suspended child directly; it never joined `job`.
                        terminate_and_reap(&proc_handle);
                        return Err(e);
                    }
                    if ResumeThread(raw(&thread_handle)) == u32::MAX {
                        let e = io::Error::last_os_error();
                        terminate_and_reap(&proc_handle);
                        job.terminate();
                        return Err(e);
                    }
                    Ok(proc_handle)
                }
            })
        })();

        match result {
            Ok(process) => Ok(Spawned { output, input, process, job, pty }),
            Err(e) => {
                // Close unread pipes BEFORE closing ConPTY so ClosePseudoConsole cannot stall.
                drop(output);
                drop(input);
                pty.close();
                Err(e)
            }
        }
    }

    pub(super) fn wait_exit_code(process: &OwnedHandle) -> Option<i32> {
        unsafe {
            let _ = WaitForSingleObject(raw(process), INFINITE);
            let mut code = 0u32;
            GetExitCodeProcess(raw(process), &mut code).ok().map(|()| code as i32)
        }
    }
}

#[cfg(windows)]
struct Session {
    id: u32,
    project: String,
    chat: Option<String>,
    cwd: PathBuf,
    pty: Arc<pty::PtyHandle>,
    job: Arc<pty::Job>,
    writer: Arc<Mutex<Option<SyncSender<Vec<u8>>>>>,
    scrollback: Arc<Mutex<Scrollback>>,
}

#[cfg(windows)]
impl Session {
    fn snapshot(&self) -> TerminalSnapshot {
        let sb = self.scrollback.lock().unwrap();
        TerminalSnapshot {
            id: self.id,
            project: self.project.clone(),
            chat: self.chat.clone(),
            running: sb.running,
            buffer: sb.data.clone(),
            dropped_bytes: sb.dropped_bytes,
            exit_code: sb.exit_code,
        }
    }

    fn shutdown(&self) {
        // Terminate the job FIRST (independent of any writer lock) so blocked writes unblock immediately.
        self.job.terminate();
        let _ = self.writer.lock().unwrap().take();
        let pty = Arc::clone(&self.pty);
        let _ = std::thread::Builder::new()
            .name("progravity-pty-close".into())
            .spawn(move || pty.close());
    }
}

#[cfg(windows)]
enum Slot {
    Opening,
    Active(Arc<Session>),
}

/// A terminal belongs to one folder: the project's (no chat), or that of a chat with a folder of its
/// own (a worktree, or a chat without a project). Another chat's terminal goes on in the background.
#[cfg(windows)]
type Workspace = (String, Option<String>);

#[cfg(windows)]
static SESSIONS: LazyLock<Mutex<HashMap<Workspace, Slot>>> = LazyLock::new(Mutex::default);

/// The session `id` of `project`, whichever of its folders it runs in.
#[cfg(windows)]
fn workspace_of(map: &HashMap<Workspace, Slot>, project: &str, id: u32) -> Option<Workspace> {
    map.iter()
        .find(|((of, _), slot)| of == project && matches!(slot, Slot::Active(s) if s.id == id))
        .map(|(workspace, _)| workspace.clone())
}

/// At the limit the oldest terminal with nothing running makes room. One that runs a command, or
/// whose state cannot be read, is never closed for another. `open` holds (id, a command runs).
#[cfg_attr(not(windows), allow(dead_code))]
fn makes_room(open: impl Iterator<Item = (u32, Option<bool>)>) -> Option<u32> {
    open.filter(|(_, busy)| *busy == Some(false)).map(|(id, _)| id).min()
}

#[cfg(windows)]
fn spawn_session(
    project: String,
    chat: Option<String>,
    cwd: &Path,
    cols: i16,
    rows: i16,
    app: Option<AppHandle>,
) -> Result<Arc<Session>, String> {
    let spawned = pty::spawn(cwd, cols, rows).map_err(|e| format!("Could not start terminal: {e}"))?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let pty = Arc::new(spawned.pty);
    let job = Arc::new(spawned.job);
    let scrollback = Arc::new(Mutex::new(Scrollback::new()));

    let (write_tx, write_rx) = mpsc::sync_channel::<Vec<u8>>(WRITE_QUEUE_DEPTH);
    let writer_holder = Arc::new(Mutex::new(Some(write_tx)));
    let mut input_pipe = spawned.input;

    // 1) Dedicated non-blocking writer thread: drains bounded channel so terminal_write never blocks UI.
    let writer_thread = std::thread::Builder::new()
        .name(format!("progravity-pty-write-{id}"))
        .spawn(move || {
            while let Ok(bytes) = write_rx.recv() {
                if input_pipe.write_all(&bytes).is_err() || input_pipe.flush().is_err() {
                    break;
                }
            }
        });
    if let Err(e) = writer_thread {
        let _ = writer_holder.lock().unwrap().take();
        job.terminate();
        drop(spawned.output);
        pty.close();
        return Err(format!("Could not start terminal writer: {e}"));
    }

    // 2) Timed coalescing flusher thread: delivers main-window-only events at <= 20 Hz without
    //    stalling quiet final prompts, and flushes all trailing output before exit is announced.
    let (flush_tx, flush_rx) = mpsc::sync_channel::<String>(OUTPUT_QUEUE_DEPTH);
    let flush_app = app.clone();
    let flush_project = project.clone();
    let flusher = std::thread::Builder::new()
        .name(format!("progravity-pty-flush-{id}"))
        .spawn(move || {
            let emit_chunk = |data: &mut String| {
                if data.is_empty() {
                    return;
                }
                if let Some(ref handle) = flush_app {
                    let _ = handle.emit_to(
                        "main",
                        "terminal-output",
                        json!({ "project": flush_project, "id": id, "data": data.as_str() }),
                    );
                }
                data.clear();
            };

            let mut pending = String::new();
            let mut last_emit: Option<Instant> = None;
            loop {
                if pending.is_empty() {
                    match flush_rx.recv() {
                        Ok(chunk) => {
                            pending.push_str(&chunk);
                            // Flush immediately when idle (>16 ms since last emit) for <2 ms keystroke echo;
                            // coalesce rapid bursts within the 16 ms frame budget.
                            if pending.len() >= OUTPUT_FLUSH_BYTES
                                || last_emit.is_none_or(|t| t.elapsed() >= OUTPUT_FLUSH_INTERVAL)
                            {
                                emit_chunk(&mut pending);
                                last_emit = Some(Instant::now());
                            }
                        }
                        Err(_) => break,
                    }
                } else {
                    let deadline = Instant::now() + OUTPUT_FLUSH_INTERVAL;
                    loop {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() || pending.len() >= OUTPUT_FLUSH_BYTES {
                            emit_chunk(&mut pending);
                            last_emit = Some(Instant::now());
                            break;
                        }
                        match flush_rx.recv_timeout(remaining) {
                            Ok(chunk) => {
                                pending.push_str(&chunk);
                                if pending.len() >= OUTPUT_FLUSH_BYTES {
                                    emit_chunk(&mut pending);
                                    last_emit = Some(Instant::now());
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => {
                                emit_chunk(&mut pending);
                                last_emit = Some(Instant::now());
                                break;
                            }
                            Err(RecvTimeoutError::Disconnected) => {
                                emit_chunk(&mut pending);
                                return;
                            }
                        }
                    }
                }
            }
            emit_chunk(&mut pending);
        });
    let flusher = match flusher {
        Ok(h) => h,
        Err(e) => {
            let _ = writer_holder.lock().unwrap().take();
            job.terminate();
            drop(spawned.output);
            pty.close();
            return Err(format!("Could not start terminal output flusher: {e}"));
        }
    };

    // 3) Reader thread: incremental UTF-8 carry decoder + bounded scrollback + flusher feed.
    let read_sb = Arc::clone(&scrollback);
    let mut reader = spawned.output;
    let reader_handle = std::thread::Builder::new()
        .name(format!("progravity-pty-read-{id}"))
        .spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            let mut carry = Utf8Carry::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let text = carry.decode(&buf[..n]);
                        if text.is_empty() {
                            continue;
                        }
                        {
                            let mut sb = read_sb.lock().unwrap();
                            sb.push(&text);
                        }
                        let _ = flush_tx.send(text);
                    }
                }
            }
            let tail = carry.finish();
            if !tail.is_empty() {
                read_sb.lock().unwrap().push(&tail);
                let _ = flush_tx.send(tail);
            }
            drop(flush_tx);
            let _ = flusher.join();
        });
    let reader_handle = match reader_handle {
        Ok(h) => h,
        Err(e) => {
            let _ = writer_holder.lock().unwrap().take();
            job.terminate();
            pty.close();
            return Err(format!("Could not start terminal reader: {e}"));
        }
    };

    // 4) Exit watcher: on natural shell exit, terminate job (killing detached descendants),
    //    release input writer, close ConPTY so reader reaches EOF, join reader/flusher so final
    //    output is emitted FIRST, then publish `terminal-exit` strictly to `"main"`.
    let exit_sb = Arc::clone(&scrollback);
    let exit_pty = Arc::clone(&pty);
    let exit_job = Arc::clone(&job);
    let exit_writer = Arc::clone(&writer_holder);
    let exit_app = app;
    let exit_project = project.clone();
    let process = spawned.process;
    let watcher = std::thread::Builder::new()
        .name(format!("progravity-pty-wait-{id}"))
        .spawn(move || {
            let code = pty::wait_exit_code(&process);
            let _ = exit_writer.lock().unwrap().take();
            // Give ConPTY a brief beat to push the last console bytes before tearing down descendants.
            std::thread::sleep(Duration::from_millis(60));
            exit_job.terminate();
            exit_pty.close();
            let _ = reader_handle.join();
            {
                let mut sb = exit_sb.lock().unwrap();
                sb.running = false;
                sb.exit_code = code;
            }
            if let Some(app) = exit_app {
                let _ = app.emit_to(
                    "main",
                    "terminal-exit",
                    json!({ "project": exit_project, "id": id, "exit_code": code }),
                );
            }
        });
    if let Err(e) = watcher {
        let _ = writer_holder.lock().unwrap().take();
        job.terminate();
        pty.close();
        return Err(format!("Could not start terminal watcher: {e}"));
    }

    Ok(Arc::new(Session {
        id,
        project,
        chat,
        cwd: cwd.into(),
        pty,
        job,
        writer: writer_holder,
        scrollback,
    }))
}

/// A command runs when the shell's job holds more processes than the shell itself. With the shell
/// gone (0) nothing runs either.
#[cfg_attr(not(windows), allow(dead_code))]
fn command_running(active_processes: u32) -> bool {
    active_processes > 1
}

/// A terminal that is opening or cannot be queried is unsafe to close without asking.
pub(crate) fn any_command_running() -> bool {
    #[cfg(windows)]
    { SESSIONS.lock().unwrap().values().any(|slot| match slot {
        Slot::Opening => true,
        Slot::Active(s) => s.job.active_processes().map(command_running).unwrap_or(true),
    }) }
    #[cfg(not(windows))]
    { false }
}

#[cfg(windows)]
fn get_session(project: &str, id: u32) -> Result<Arc<Session>, String> {
    let map = SESSIONS.lock().unwrap();
    match workspace_of(&map, project, id).and_then(|workspace| map.get(&workspace)) {
        Some(Slot::Active(s)) => Ok(Arc::clone(s)),
        _ => Err("That terminal session is no longer open.".into()),
    }
}

#[cfg(windows)]
#[tauri::command]
pub async fn terminal_open(
    app: AppHandle,
    webview: Webview,
    project: String,
    chat: Option<String>,
    cols: u16,
    rows: u16,
    restart: Option<bool>,
) -> Result<TerminalSnapshot, String> {
    attach::main_only(&webview)?;
    open_workspace(project, chat, clamp_size(cols, rows), restart.unwrap_or(false), Some(app)).await
}

#[cfg(windows)]
async fn open_workspace(
    project: String, chat: Option<String>, size: (i16, i16), restart: bool, app: Option<AppHandle>,
) -> Result<TerminalSnapshot, String> {
    if chat.as_deref().is_some_and(|id| store::chat_harness(id).is_some()) {
        return Err("Harness commands must start through their run.".into());
    }
    let git = crate::git::wait_for_mutation().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _git = git;
        let (proj, chat) = store::workspace(&project, chat.as_deref())?;
        let root = validate_project_root(&proj.path)?;
        open_session(project, chat, &root, size, restart, app)
    })
    .await
    .map_err(|e| format!("Terminal startup failed: {e}"))?
}

#[cfg(windows)]
fn open_session(
    project: String, chat: Option<String>, root: &Path, (cols, rows): (i16, i16),
    restart: bool, app: Option<AppHandle>,
) -> Result<TerminalSnapshot, String> {
    let workspace = (project.clone(), chat.clone());
    // Atomic slot admission under SESSIONS lock so concurrent opens cannot exceed MAX_TERMINALS.
    let existing = {
        let mut map = SESSIONS.lock().unwrap();
        match map.get(&workspace) {
            Some(Slot::Opening) => unreachable!("Terminal opens hold the Git mutation guard"),
            Some(Slot::Active(cur)) => {
                let alive = cur.scrollback.lock().unwrap().running;
                if alive && !restart && cur.cwd == root {
                    return Ok(cur.snapshot());
                }
                match map.insert(workspace.clone(), Slot::Opening) {
                    Some(Slot::Active(s)) => Some(s),
                    _ => None,
                }
            }
            None => {
                let mut closing = None;
                if map.len() >= MAX_TERMINALS {
                    let idle = makes_room(map.values().filter_map(|slot| match slot {
                        Slot::Active(s) => Some((s.id, s.job.active_processes().ok().map(command_running))),
                        Slot::Opening => None,
                    }));
                    let idle = idle.and_then(|id| map.extract_if(|_, slot| matches!(slot, Slot::Active(s) if s.id == id)).next());
                    let Some((_, Slot::Active(session))) = idle else {
                        return Err(format!(
                            "At most {MAX_TERMINALS} terminals can stay open at once, and each still runs a command. Close another terminal first."
                        ));
                    };
                    closing = Some(session);
                }
                map.insert(workspace.clone(), Slot::Opening);
                closing
            }
        }
    };

    if let Some(old) = existing {
        old.shutdown();
    }

    match spawn_session(project, chat, root, cols, rows, app) {
        Ok(session) => {
            let snap = session.snapshot();
            {
                let mut map = SESSIONS.lock().unwrap();
                if matches!(map.get(&workspace), Some(Slot::Opening)) {
                    map.insert(workspace, Slot::Active(session));
                    return Ok(snap);
                }
            }
            session.shutdown();
            Err("The terminal was closed during startup.".into())
        }
        Err(e) => {
            let mut map = SESSIONS.lock().unwrap();
            if matches!(map.get(&workspace), Some(Slot::Opening)) {
                map.remove(&workspace);
            }
            Err(e)
        }
    }
}

#[cfg(windows)]
#[tauri::command]
pub fn terminal_write(
    webview: Webview,
    project: String,
    id: u32,
    data: String,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    if data.len() > MAX_WRITE_BYTES {
        return Err("Input is too large for one terminal write.".into());
    }
    let session = get_session(&project, id)?;
    let guard = session.writer.lock().unwrap();
    let tx = guard.as_ref().ok_or("That terminal session has ended.")?;
    match tx.try_send(data.into_bytes()) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) => {
            Err("Terminal input buffer is full; wait a moment and try again.".into())
        }
        Err(TrySendError::Disconnected(_)) => Err("That terminal session has ended.".into()),
    }
}

#[cfg(windows)]
#[tauri::command]
pub async fn terminal_resize(
    webview: Webview,
    project: String,
    id: u32,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    attach::main_only(&webview)?;
    let session = get_session(&project, id)?;
    let (c, r) = clamp_size(cols, rows);
    tauri::async_runtime::spawn_blocking(move || session.pty.resize(c, r).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(windows)]
#[tauri::command]
pub fn terminal_clear(webview: Webview, project: String, id: u32) -> Result<(), String> {
    attach::main_only(&webview)?;
    let session = get_session(&project, id)?;
    session.scrollback.lock().unwrap().clear();
    Ok(())
}

/// Whether a command runs in the terminal: `None` when the core cannot tell (the job query
/// failed), so the UI falls back to its guess from the output.
#[cfg(windows)]
#[tauri::command]
pub fn terminal_busy(webview: Webview, project: String, id: u32) -> Result<Option<bool>, String> {
    attach::main_only(&webview)?;
    let session = get_session(&project, id)?;
    Ok(session.job.active_processes().ok().map(command_running))
}

#[cfg(windows)]
#[tauri::command]
pub fn terminal_close(webview: Webview, project: String, id: u32) -> Result<(), String> {
    attach::main_only(&webview)?;
    let removed = {
        let mut map = SESSIONS.lock().unwrap();
        match workspace_of(&map, &project, id).and_then(|workspace| map.remove(&workspace)) {
            Some(Slot::Active(s)) => Some(s),
            _ => None,
        }
    };
    if let Some(session) = removed {
        session.shutdown();
    }
    Ok(())
}

#[cfg(windows)]
pub fn close_all() {
    let all: Vec<_> = SESSIONS
        .lock()
        .unwrap()
        .drain()
        .filter_map(|(_, slot)| match slot {
            Slot::Active(s) => Some(s),
            Slot::Opening => None,
        })
        .collect();
    for s in all {
        s.shutdown();
    }
}

#[cfg(windows)]
pub(crate) fn close_workspace(project: &str, root: &Path) {
    let removed: Vec<_> = SESSIONS.lock().unwrap()
        .extract_if(|(of, _), slot| of == project && matches!(slot, Slot::Active(s) if s.cwd.starts_with(root)))
        .collect();
    for (_, slot) in removed {
        if let Slot::Active(session) = slot { session.shutdown(); }
    }
}

#[cfg(not(windows))]
pub(crate) fn close_workspace(_project: &str, _root: &Path) {}

/// Before a project (or, with `chat`, that chat) is removed: an idle terminal closes with it, and one running a command (or
/// whose state cannot be read) stops the removal, so no hidden shell keeps a slot and no work is
/// killed by surprise (review row 35, decided 2026-12-13).
#[cfg(windows)]
pub(crate) fn close_for_removal(project: &str, chat: Option<&str>) -> Result<(), String> {
    let mut map = SESSIONS.lock().unwrap();
    let concerned = |(of, owner): &Workspace| of == project && (chat.is_none() || owner.as_deref() == chat);
    if map.iter().any(|(workspace, slot)| concerned(workspace)
        && matches!(slot, Slot::Active(s) if s.job.active_processes().ok().map(command_running) != Some(false))) {
        if chat.is_some() { return Err("A command is still running in this chat's terminal. Stop it or close the terminal first.".into()); }
        return Err("A command is still running in this project's terminal. Stop it or close the terminal, then remove the project.".into());
    }
    let removed: Vec<_> = map
        .extract_if(|workspace, slot| concerned(workspace) && matches!(slot, Slot::Active(_)))
        .collect();
    drop(map);
    for (_, slot) in removed {
        if let Slot::Active(session) = slot { session.shutdown(); }
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn close_for_removal(_project: &str, _chat: Option<&str>) -> Result<(), String> { Ok(()) }

#[cfg(not(windows))]
#[tauri::command]
pub async fn terminal_open(
    _app: AppHandle,
    _webview: Webview,
    _project: String,
    _chat: Option<String>,
    _cols: u16,
    _rows: u16,
    _restart: Option<bool>,
) -> Result<TerminalSnapshot, String> {
    Err("The integrated ConPTY terminal is available on Windows.".into())
}

#[cfg(not(windows))]
#[tauri::command]
pub fn terminal_write(_webview: Webview, _project: String, _id: u32, _data: String) -> Result<(), String> {
    Err("The integrated ConPTY terminal is available on Windows.".into())
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn terminal_resize(_webview: Webview, _project: String, _id: u32, _cols: u16, _rows: u16) -> Result<(), String> {
    Err("The integrated ConPTY terminal is available on Windows.".into())
}

#[cfg(not(windows))]
#[tauri::command]
pub fn terminal_clear(_webview: Webview, _project: String, _id: u32) -> Result<(), String> {
    Err("The integrated ConPTY terminal is available on Windows.".into())
}

#[cfg(not(windows))]
#[tauri::command]
pub fn terminal_busy(_webview: Webview, _project: String, _id: u32) -> Result<Option<bool>, String> {
    Ok(None)
}

#[cfg(not(windows))]
#[tauri::command]
pub fn terminal_close(_webview: Webview, _project: String, _id: u32) -> Result<(), String> {
    Err("The integrated ConPTY terminal is available on Windows.".into())
}

#[cfg(not(windows))]
pub fn close_all() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollback_caps_size_and_tracks_dropped_bytes() {
        let mut sb = Scrollback::new();
        let big = "a".repeat(BUFFER_CAP + 2048);
        sb.push(&big);
        assert_eq!(sb.data.len(), BUFFER_CAP);
        assert_eq!(sb.dropped_bytes, 2048);
        sb.clear();
        assert!(sb.data.is_empty());
        assert_eq!(sb.dropped_bytes, 0);
    }

    #[test]
    fn a_command_runs_only_when_the_job_holds_more_than_the_shell() {
        assert!(!command_running(0), "the shell has exited");
        assert!(!command_running(1), "the shell waits at its prompt");
        assert!(command_running(2), "the shell started a command");
        assert!(command_running(5));
    }

    #[test]
    fn clamp_size_enforces_safe_conpty_bounds() {
        assert_eq!(clamp_size(1, 1), (MIN_COLS, MIN_ROWS));
        assert_eq!(clamp_size(120, 30), (120, 30));
        assert_eq!(clamp_size(9999, 9999), (MAX_COLS, MAX_ROWS));
    }

    #[test]
    fn utf8_carry_preserves_split_multibyte_chars() {
        let mut carry = Utf8Carry::new();
        // "héllo 🚀" split mid-sequence across three reads.
        let bytes = "héllo 🚀".as_bytes();
        let mut out = String::new();
        out.push_str(&carry.decode(&bytes[..2])); // splits 'é'
        out.push_str(&carry.decode(&bytes[2..8])); // finishes 'é', splits '🚀'
        out.push_str(&carry.decode(&bytes[8..])); // finishes '🚀'
        out.push_str(&carry.finish());
        assert_eq!(out, "héllo 🚀");

        // Invalid byte produces U+FFFD while preserving following valid ASCII.
        assert_eq!(carry.decode(&[0xFF, b'o', b'k']), "\u{FFFD}ok");
    }

    #[test]
    fn retargeted_project_root_is_rejected() {
        assert!(validate_project_root("relative/path").is_err());
        let dir = crate::test_dir::test_dir();
        let real = dir.path().canonicalize().unwrap();
        let display = crate::browse::display_path(&real);
        assert!(validate_project_root(&display).is_ok());

        // A dot-segment path that does not match canonical display form is rejected.
        let non_canonical = format!("{display}\\.");
        assert!(validate_project_root(&non_canonical).is_err());

        #[cfg(windows)]
        {
            // A junction pointing to another folder must be rejected by symlink_metadata / canonical check.
            let target = crate::test_dir::test_dir();
            let link = dir.path().join("retargeted");
            let status = crate::shell::capture_process(
                std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link)
                    .arg(target.path()),
            )
            .unwrap();
            assert!(status.status.success());
            assert!(validate_project_root(&link.to_string_lossy()).is_err());
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Current-thread test runtime serializes global TEST_STORE across test threads.
    async fn each_folder_keeps_its_own_terminal_while_another_chat_is_open() {
        let _git_tests = crate::git::TEST_MUTATION.lock().await;
        let _store = store::TEST_STORE.lock().unwrap();
        let data = crate::test_dir::test_dir();
        let main = crate::test_dir::test_dir();
        let main = main.path().canonicalize().unwrap();
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::add_project(crate::browse::display_path(&main)).id;
        let chat = store::new_id();
        let worktree = data.path().join("worktrees").join(&project).join(&chat);
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: fixture").unwrap();
        let root = worktree.canonicalize().unwrap();
        let path = root.to_str().unwrap().to_owned();
        store::create_worktree_chat(
            chat.clone(), &project, "Worktree", crate::accounts::DEFAULT,
            store::ChatWorktree { root: path.clone(), path, branch: "worktree".into(), base: String::new(), ..Default::default() },
        ).unwrap();
        let worker = store::start_turn(None, &[], Some(&chat), &project, "Worker", Default::default(), None).unwrap();

        let open = |chat| open_workspace(project.clone(), chat, (100, 28), false, None);
        let (original, switched) = tokio::join!(biased; open(None), open(Some(worker)));
        let original = original.unwrap();
        let switched = switched.unwrap();
        assert_eq!(original.chat, None);
        assert_eq!(switched.chat.as_deref(), Some(chat.as_str()));
        assert_ne!(switched.id, original.id);
        // The project's own terminal went on, and going back finds it again.
        assert!(get_session(&project, original.id).is_ok());
        assert_eq!(open(None).await.unwrap().id, original.id);
        assert!(open(Some("missing".into())).await.is_err());
        assert_eq!(open(Some(chat.clone())).await.unwrap().id, switched.id);
        close_for_removal(&project, Some("another")).unwrap();
        assert!(get_session(&project, switched.id).is_ok());
        close_workspace(&project, &root);
        assert!(get_session(&project, switched.id).is_err());
        assert!(get_session(&project, original.id).is_ok());

        // Removing the project closes every terminal it has.
        let again = open(Some(chat)).await.unwrap();
        close_for_removal(&project, None).unwrap();
        assert!(get_session(&project, again.id).is_err());
        assert!(get_session(&project, original.id).is_err());
    }

    #[test]
    fn at_the_limit_only_an_idle_terminal_makes_room() {
        assert_eq!(makes_room([(7, Some(false)), (3, Some(true)), (5, Some(false)), (2, None)].into_iter()), Some(5));
        assert_eq!(makes_room([(1, Some(true)), (2, None)].into_iter()), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_job_counts_an_external_command_as_running() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path().canonicalize().unwrap();
        let session = spawn_session("test-busy".into(), None, &root, 100, 28, None).unwrap();
        let wait_for = |want: bool, what: &str| {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                let active = session.job.active_processes().unwrap();
                if command_running(active) == want {
                    return;
                }
                assert!(Instant::now() < deadline, "{what}: {active} processes in the job");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait_for(false, "the idle shell");
        let send = |line: &[u8]| session.writer.lock().unwrap().as_ref().unwrap().try_send(line.to_vec()).unwrap();
        // ping.exe is a separate process; a PowerShell cmdlet such as Start-Sleep would not be.
        send(b"ping -n 6 127.0.0.1 > $null\r\n");
        wait_for(true, "ping running");
        // Project removal refuses while the command runs and closes the idle terminal after.
        let workspace = || ("test-busy".to_owned(), None);
        SESSIONS.lock().unwrap().insert(workspace(), Slot::Active(session.clone()));
        assert!(crate::chat::reserve_update().is_err());
        assert!(close_for_removal("test-busy", None).unwrap_err().contains("still running"));
        assert!(SESSIONS.lock().unwrap().contains_key(&workspace()), "the busy terminal stays");
        wait_for(false, "back at the prompt");
        close_for_removal("test-busy", None).unwrap();
        assert!(!SESSIONS.lock().unwrap().contains_key(&workspace()), "the idle terminal closed");
        assert!(close_for_removal("test-busy", None).is_ok(), "no terminal, nothing to stop");
        session.shutdown();
    }

    #[cfg(windows)]
    #[test]
    fn conpty_runs_interactive_command_resizes_and_exits_cleanly() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path().canonicalize().unwrap();
        let session = spawn_session("test-proj".into(), None, &root, 100, 28, None).unwrap();
        session.pty.resize(120, 32).unwrap();

        {
            let guard = session.writer.lock().unwrap();
            let tx = guard.as_ref().unwrap();
            tx.try_send(b"Write-Output 'PROGRAVITY_CONPTY_OK'\r\nexit 0\r\n".to_vec())
                .unwrap();
        }

        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            let snap = session.snapshot();
            if !snap.running && snap.buffer.contains("PROGRAVITY_CONPTY_OK") {
                assert_eq!(snap.exit_code, Some(0));
                // Natural exit must also release the input channel so writes fail cleanly.
                assert!(session.writer.lock().unwrap().is_none());
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let snap = session.snapshot();
        session.shutdown();
        let start = snap.buffer.ceil_char_boundary(snap.buffer.len().saturating_sub(400));
        panic!(
            "ConPTY session did not finish with marker (running={}, exit={:?}, len={}): {:?}",
            snap.running,
            snap.exit_code,
            snap.buffer.len(),
            &snap.buffer[start..]
        );
    }
}
