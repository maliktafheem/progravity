use std::{
    ffi::{OsStr, OsString},
    io::{self, PipeReader, PipeWriter},
    os::windows::{ffi::{OsStrExt, OsStringExt}, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Mutex, OnceLock},
};
use windows::{core::{PCWSTR, PWSTR}, Win32::{
    Foundation::{SetHandleInformation, FILETIME, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0},
    System::{Diagnostics::ToolHelp::*, JobObjects::*, SystemInformation::GetSystemDirectoryW, Threading::*},
}};

pub(super) struct Job(OwnedHandle, Option<sandbox::Environment>);

impl Job {
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }?;
        let job = Self(unsafe { own(handle) }, None);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(raw(&job.0), JobObjectExtendedLimitInformation,
                (&raw const limits).cast(), size_of_val(&limits) as u32)?;
        }
        Ok(job)
    }

    pub(super) fn stop(&self) -> io::Result<()> {
        let outside = self.outside();
        let stopped = unsafe { TerminateJobObject(raw(&self.0), 1) };
        for process in &outside { let _ = unsafe { TerminateProcess(raw(process), 1) }; }
        Ok(stopped?)
    }

    /// What the job's processes started and Windows took out of the job: a program from the Microsoft Store (`pwsh`,
    /// `python`) starts in a job of its own, so Stop left it running (live 2026-12-31). Its parent still names it.
    // ponytail: one whose parent has ended is not found, and a crash of the app ends none of them.
    fn outside(&self) -> Vec<OwnedHandle> {
        let mut known: Vec<_> = self.ids().into_iter().flatten().filter_map(|pid| Some((pid, born(&open(pid)?)?))).collect();
        let mut found = vec![];
        let all = if known.is_empty() { vec![] } else { parents() };
        let mut next = 0;
        while let Some(&(parent, since)) = known.get(next) {
            next += 1;
            for &(pid, _) in all.iter().filter(|(_, of)| *of == parent) {
                if known.iter().any(|(k, _)| *k == pid) { continue; }
                // An older process only has the number of a parent that is gone.
                let Some((process, at)) = open(pid).and_then(|p| { let at = born(&p)?; Some((p, at)) }).filter(|(_, at)| *at >= since) else { continue };
                known.push((pid, at));
                found.push(process);
            }
        }
        found
    }

    /// A command runs while a process of its job runs, except the helpers Microsoft's linker
    /// leaves: VCTIP.EXE (Visual C++ telemetry) outlives link.exe by minutes, so every Rust or C++
    /// build in a Harness² sandbox, which keeps it in the job, looked unfinished (live, 2026-12-19; a plain job lets it out), and mspdbsrv.exe waits for more
    /// links. With only those left (and conhost.exe, the console host Windows adds to the job for
    /// them), the command has ended; closing its job ends them too.
    pub(super) fn active(&self) -> io::Result<bool> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        unsafe {
            QueryInformationJobObject(Some(raw(&self.0)), JobObjectBasicAccountingInformation,
                (&raw mut info).cast(), size_of_val(&info) as u32, None)?;
        }
        Ok(info.ActiveProcesses != 0 && !self.ids().is_some_and(|ids| ids.iter().all(|pid| image_name(*pid).is_some_and(|name| {
            ["vctip.exe", "mspdbsrv.exe", "conhost.exe"].iter().any(|helper| name.eq_ignore_ascii_case(helper))
        }))))
    }

    fn ids(&self) -> Option<Vec<u32>> {
        // The list's two u32 counts take the first usize; a longer list fails and counts as running.
        let mut list = [0usize; 512];
        let listed = unsafe {
            QueryInformationJobObject(Some(raw(&self.0)), JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(), size_of_val(&list) as u32, None)
        };
        let header = list.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        let (assigned, shown) = unsafe { ((*header).NumberOfAssignedProcesses, (*header).NumberOfProcessIdsInList) };
        if listed.is_err() || shown == 0 || assigned != shown {
            return None;
        }
        let ids = unsafe { std::slice::from_raw_parts((&raw const (*header).ProcessIdList).cast::<usize>(), shown as usize) };
        Some(ids.iter().map(|&pid| pid as u32).collect())
    }

    /// Report a shell exit without guessing which remaining children can be killed.
    pub(super) fn remaining(&self, root: &OwnedHandle, last: &mut tokio::time::Instant, output: bool) -> Option<String> {
        let exit = wait_exit_timeout(root, 0).ok()?;
        if output || exit.is_none() { *last = tokio::time::Instant::now(); }
        let code = exit?;
        if last.elapsed() < std::time::Duration::from_secs(5) { return None; }
        let mut names: Vec<_> = self.ids()?.into_iter().filter_map(image_name).collect();
        if names.is_empty() { return None; }
        names.sort_unstable();
        names.dedup();
        names.truncate(6);
        Some(format!("The shell exited with code {code}. Still running: {}.", names.join(", ")))
    }
}

/// Every process with its parent.
fn parents() -> Vec<(u32, u32)> {
    let mut all = vec![];
    let Ok(list) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return all };
    let list = unsafe { own(list) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut more = unsafe { Process32FirstW(raw(&list), &mut entry) };
    while more.is_ok() {
        all.push((entry.th32ProcessID, entry.th32ParentProcessID));
        more = unsafe { Process32NextW(raw(&list), &mut entry) };
    }
    all
}

fn open(pid: u32) -> Option<OwnedHandle> {
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) }.ok().map(|p| unsafe { own(p) })
}

/// When the process started.
fn born(process: &OwnedHandle) -> Option<u64> {
    let [mut at, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe { GetProcessTimes(raw(process), &mut at, &mut ended, &mut kernel, &mut user) }.ok()?;
    Some(u64::from(at.dwHighDateTime) << 32 | u64::from(at.dwLowDateTime))
}

/// The file name of a running process, if Windows lets the app read it.
fn image_name(pid: u32) -> Option<String> {
    let process = unsafe { own(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?) };
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    unsafe { QueryFullProcessImageNameW(raw(&process), PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len) }.ok()?;
    let path = PathBuf::from(OsString::from_wide(&path[..len as usize]));
    path.file_name()?.to_str().map(str::to_owned)
}

/// Ends a long-lived helper (cloudflared) whenever Progravity ends, also when it is killed or
/// crashes: Windows closes the app's handle to this kill-on-close job, which ends its processes.
pub(crate) fn end_with_app(process: std::os::windows::io::RawHandle) -> io::Result<()> {
    let job = match APP_JOB.get() {
        Some(job) => job,
        None => { let Job(handle, _) = Job::new()?; APP_JOB.get_or_init(|| handle) }
    };
    unsafe { AssignProcessToJobObject(raw(job), HANDLE(process)) }?;
    Ok(())
}

static APP_JOB: OnceLock<OwnedHandle> = OnceLock::new();

#[test]
fn a_helper_joins_the_app_job() {
    let mut child = Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >NUL"]).spawn().unwrap();
    end_with_app(child.as_raw_handle()).unwrap();
    let mut inside = windows::core::BOOL(0);
    let checked = unsafe { IsProcessInJob(raw(&child), Some(raw(APP_JOB.get().unwrap())), &mut inside) };
    let _ = child.kill();
    checked.unwrap();
    assert!(inside.as_bool());
}

fn raw(handle: &impl AsRawHandle) -> HANDLE { HANDLE(handle.as_raw_handle()) }

unsafe fn own(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

struct Attributes {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &mut bytes) };
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        unsafe { InitializeProcThreadAttributeList(Some(list), 2, None, &mut bytes) }?;
        Ok(Self { list, _storage: storage })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

pub(super) struct Process {
    pub(super) job: Job,
    pub(super) process: OwnedHandle,
    pub(super) output: PipeReader,
    pub(super) input: PipeWriter,
    pub(super) stderr: Option<PipeReader>,
}

pub(super) fn shell() -> io::Result<&'static Path> {
    static PWSH: OnceLock<Option<PathBuf>> = OnceLock::new();
    if let Some(path) = PWSH.get_or_init(|| {
        std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths)
            .filter(|dir| dir.is_absolute() && !in_windows_apps(dir))
            .filter_map(|dir| dir.join("pwsh.exe").canonicalize().ok())
            .find(|path| !in_windows_apps(path) && path.is_file()))
    }) {
        return Ok(path);
    }
    static SYSTEM_SHELL: OnceLock<PathBuf> = OnceLock::new();
    if let Some(path) = SYSTEM_SHELL.get() { return Ok(path); }
    let mut directory = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut directory)) } as usize;
    if len == 0 || len >= directory.len() { return Err(io::Error::last_os_error()); }
    let path = PathBuf::from(OsString::from_wide(&directory[..len]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    Ok(SYSTEM_SHELL.get_or_init(|| path))
}

// Store aliases and the packaged executable fail to launch with PROC_THREAD_ATTRIBUTE_JOB_LIST.
fn in_windows_apps(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str().eq_ignore_ascii_case(OsStr::new("WindowsApps")))
}

/// Quote one Windows argv argument, including backslashes before a quote or the closing quote.
fn quote(arg: &OsStr, line: &mut Vec<u16>) {
    const SLASH: u16 = b'\\' as u16;
    const QUOTE: u16 = b'"' as u16;
    line.push(QUOTE);
    let mut slashes = 0;
    for c in arg.encode_wide() {
        if c == SLASH { slashes += 1; continue; }
        line.extend(std::iter::repeat_n(SLASH, if c == QUOTE { 2 * slashes + 1 } else { slashes }));
        slashes = 0;
        line.push(c);
    }
    line.extend(std::iter::repeat_n(SLASH, 2 * slashes));
    line.push(QUOTE);
}

fn environment(explicit: Option<&[(OsString, OsString)]>) -> Vec<u16> {
    let overrides = [
        ("NO_COLOR", Some("1")), ("GIT_PAGER", Some("cat")), ("PAGER", Some("cat")),
        ("PROGRAVITY_DEV_BRIDGE_TOKEN", None), ("GOS_DEV_BRIDGE_TOKEN", None),
    ];
    let source = explicit.map_or_else(|| std::env::vars_os().collect(), <[_]>::to_vec);
    let mut vars: Vec<_> = source.into_iter().filter(|(name, _)| {
        !overrides.iter().any(|(key, _)| name.eq_ignore_ascii_case(OsStr::new(key)))
    }).collect();
    vars.extend(overrides.into_iter().filter_map(|(key, value)| Some((key.into(), value?.into()))));
    if explicit.is_none() {
        let set = |name: &str| vars.iter().any(|(key, _)| key.eq_ignore_ascii_case(OsStr::new(name)));
        let missing: Vec<(OsString, OsString)> = super::script::missing_defaults(set).map(|(key, value)| (key.into(), value.into())).collect();
        vars.extend(missing);
        super::user_path::refresh(&mut vars);
    }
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

// Rust's Command inherits all inheritable handles on Windows. Its internal lock does not
// cover our CreateProcessW call, so app-owned launches share this lock with the shell.
static PROCESS_CREATION: Mutex<()> = Mutex::new(());

pub(crate) fn create_process<T>(launch: impl FnOnce() -> T) -> T {
    let _creation = PROCESS_CREATION.lock().unwrap();
    launch()
}

pub(crate) fn capture_process(command: &mut Command) -> io::Result<Output> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    create_process(|| command.spawn())?.wait_with_output()
}

pub(super) fn spawn(cmd: &str, cwd: &Path) -> io::Result<Process> {
    let shell = shell()?;
    spawn_program(shell, &["-NoLogo", "-NoProfile", "-Command", &script(shell, cmd)], cwd)
}

pub(super) fn script(shell: &Path, cmd: &str) -> String { super::script::powershell(cmd, !super::pwsh(shell)) }

pub(super) fn spawn_program(program: &Path, args: &[impl AsRef<OsStr>], cwd: &Path) -> io::Result<Process> {
    spawn_program_io(program, args, cwd, false, None)
}

pub(super) fn spawn_program_io(
    program: &Path, args: &[impl AsRef<OsStr>], cwd: &Path, split_stderr: bool,
    env: Option<&[(OsString, OsString)]>,
) -> io::Result<Process> {
    spawn_program_with_policy(program, args, cwd, split_stderr, env, None)
}

pub(super) fn spawn_program_with_policy(
    program: &Path, args: &[impl AsRef<OsStr>], cwd: &Path, split_stderr: bool,
    env: Option<&[(OsString, OsString)]>, policy: Option<sandbox::Policy>,
) -> io::Result<Process> {
    if let Some(policy) = &policy { policy.check_program(program)?; }
    let mut job = Job::new().map_err(|e| io::Error::other(format!("Create job: {e}")))?;
    job.1 = policy.as_ref().map(sandbox::Environment::create).transpose()?;
    let (child_in, input) = io::pipe()?;
    let (output, child_out) = io::pipe()?;
    let (stderr, child_err) = if split_stderr {
        let (reader, writer) = io::pipe()?;
        (Some(reader), Some(writer))
    } else { (None, None) };
    let process = with_child_pipe_handles(child_in, child_out, child_err, |pipes| spawn_in_job(program, &job, pipes, args, cwd, env))?;
    Ok(Process { job, process, output, input, stderr })
}

fn with_child_pipe_handles<T>(
    child_in: PipeReader,
    child_out: PipeWriter,
    child_err: Option<PipeWriter>,
    launch: impl FnOnce(&[HANDLE]) -> io::Result<T>,
) -> io::Result<T> {
    create_process(move || {
        // Drop both inheritable handles before releasing the creation lock, including on error.
        let (child_in, child_out, child_err) = (child_in, child_out, child_err);
        let mut pipes = vec![raw(&child_in), raw(&child_out)];
        pipes.extend(child_err.as_ref().map(raw));
        for &pipe in &pipes {
            unsafe { SetHandleInformation(pipe, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
                .map_err(|e| io::Error::other(format!("Mark pipe for inheritance: {e}")))?;
        }
        launch(&pipes)
    })
}

fn spawn_in_job(
    program: &Path, job: &Job, pipes: &[HANDLE], args: &[impl AsRef<OsStr>], cwd: &Path,
    env: Option<&[(OsString, OsString)]>,
) -> io::Result<OwnedHandle> {
    let jobs = [raw(&job.0)];
    let sandbox = job.1.as_ref();
    let attributes = Attributes::new()?;
    // The attribute arrays stay live through CreateProcessW and attribute-list destruction.
    unsafe {
        UpdateProcThreadAttribute(attributes.list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(pipes.as_ptr().cast()), size_of_val(pipes), None, None)
            .map_err(|e| io::Error::other(format!("Set pipe attributes: {e}")))?;
        if let Some(sandbox) = sandbox {
            sandbox.attach(attributes.list)?;
        } else {
            UpdateProcThreadAttribute(attributes.list, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                Some(jobs.as_ptr().cast()), size_of_val(&jobs), None, None)
                .map_err(|e| io::Error::other(format!("Set job attributes: {e}")))?;
        }
    }
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32, dwFlags: STARTF_USESTDHANDLES,
            hStdInput: pipes[0], hStdOutput: pipes[1], hStdError: *pipes.last().expect("stdout handle"),
            ..Default::default()
        },
        lpAttributeList: attributes.list,
    };
    let mut line = Vec::new();
    let program = crate::browse::display_path(program);
    let program = OsStr::new(&program);
    quote(program, &mut line);
    for arg in args {
        line.push(b' ' as u16);
        quote(arg.as_ref(), &mut line);
    }
    if line.len() >= 32_767 {
        return Err(io::Error::other("The program and arguments exceed the Windows command line limit."));
    }
    line.push(0);
    let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<_>>();
    let exe = wide(program);
    // Never the `\\?\` form canonicalize gives: cmd.exe (npm runs scripts with it) rejects it as a
    // UNC path and starts in the Windows folder instead.
    let cwd = wide(OsStr::new(&crate::browse::display_path(cwd)));
    let env = environment(env);
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
        let flags = if sandbox.is_some() { flags | CREATE_SUSPENDED } else { flags };
        CreateProcessW(PCWSTR(exe.as_ptr()), Some(PWSTR(line.as_mut_ptr())), None, None, true,
            flags,
            Some(env.as_ptr().cast()), PCWSTR(cwd.as_ptr()), &startup.StartupInfo, &mut info)
            .map_err(|e| io::Error::other(format!("Create process in job: {e}")))?;
        let thread = own(info.hThread);
        let process = own(info.hProcess);
        if sandbox.is_some() {
            let assigned = AssignProcessToJobObject(raw(&job.0), raw(&process));
            let launched = assigned.map_err(io::Error::from).and_then(|()| {
                match ResumeThread(raw(&thread)) {
                    1 => Ok(()),
                    u32::MAX => Err(io::Error::last_os_error()),
                    _ => Err(io::Error::other("The sandbox process did not resume as expected.")),
                }
            });
            if let Err(error) = launched {
                if TerminateProcess(raw(&process), 1).is_ok() {
                    let _ = WaitForSingleObject(raw(&process), 5_000);
                }
                return Err(error);
            }
        }
        Ok(process)
    }
}

pub(super) fn exit_code(process: &OwnedHandle) -> io::Result<i32> {
    let mut code = 0;
    unsafe { GetExitCodeProcess(raw(process), &mut code) }?;
    Ok(code as i32)
}

#[cfg(test)]
pub(super) fn wait_exit(process: &OwnedHandle) -> io::Result<i32> {
    if unsafe { WaitForSingleObject(raw(process), u32::MAX) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    exit_code(process)
}

/// Wait for `process` up to `timeout`; returns `Ok(None)` if still running so the thread never leaks on drop.
pub(super) fn wait_exit_timeout(process: &OwnedHandle, timeout_ms: u32) -> io::Result<Option<i32>> {
    match unsafe { WaitForSingleObject(raw(process), timeout_ms) } {
        WAIT_OBJECT_0 => exit_code(process).map(Some),
        w if w == windows::Win32::Foundation::WAIT_TIMEOUT => Ok(None),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Duplicate the current thread's handle so another thread can cancel its blocking synchronous ReadFile/WriteFile.
pub(super) fn current_thread_handle() -> Option<OwnedHandle> {
    use windows::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread};
    let mut dup = HANDLE::default();
    unsafe { DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(), &mut dup, 0, false, DUPLICATE_SAME_ACCESS).ok()? };
    Some(unsafe { own(dup) })
}

pub(super) fn cancel_thread_io(thread: &OwnedHandle) {
    let _ = unsafe { windows::Win32::System::IO::CancelSynchronousIo(raw(thread)) };
}

#[test]
fn another_child_cannot_keep_a_shell_pipe_open() {
    use std::{io::Read, os::windows::process::CommandExt, sync::{mpsc, TryLockError}, thread, time::Duration};

    let (child_in, _input) = io::pipe().unwrap();
    let (mut output, child_out) = io::pipe().unwrap();
    let (checked, check) = mpsc::channel();
    let (launch, blocked) = with_child_pipe_handles(child_in, child_out, None, |_| {
        let launch = thread::spawn(move || {
            let blocked = matches!(PROCESS_CREATION.try_lock(), Err(TryLockError::WouldBlock));
            checked.send(blocked).unwrap();
            let mut command = Command::new(shell().unwrap());
            command.args(["-NoLogo", "-NoProfile", "-Command", "[Console]::ReadLine()"])
                .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0);
            create_process(|| command.spawn()).unwrap()
        });
        Ok((launch, check.recv().unwrap()))
    }).unwrap();

    let mut child = launch.join().unwrap();
    let (read, eof) = mpsc::channel();
    let reader = thread::spawn(move || read.send(output.read(&mut [0])).unwrap());
    let result = eof.recv_timeout(Duration::from_secs(2));
    let was_running = child.try_wait().unwrap().is_none();
    drop(child.stdin.take());
    child.wait().unwrap();
    reader.join().unwrap();
    assert!(blocked, "another process must wait while the pipes can be inherited");
    assert!(was_running);
    assert_eq!(result.unwrap().unwrap(), 0);
}

#[test]
fn a_child_starts_in_the_plain_form_of_a_verbatim_folder() {
    use std::io::Read;
    let dir = std::env::temp_dir().canonicalize().unwrap();
    assert!(dir.to_string_lossy().starts_with(r"\\?\"), "canonicalize gives the verbatim form");
    // The child's own working directory, as Windows gave it (cmd.exe refuses the verbatim form).
    let args = ["-NoLogo", "-NoProfile", "-Command", "[Environment]::CurrentDirectory"];
    // The job stays open while reading: closing it ends the child.
    let Process { output: mut out, process, job: _job, .. } = spawn_program(shell().unwrap(), &args, &dir).unwrap();
    let mut text = String::new();
    out.read_to_string(&mut text).unwrap();
    drop(process);
    assert_eq!(text.trim(), crate::browse::display_path(&dir), "{text}");
}

/// Only on a computer that has PowerShell from the Microsoft Store.
#[test]
fn stop_also_ends_a_store_program() {
    let paths = std::env::var_os("PATH").unwrap();
    let Some(pwsh) = std::env::split_paths(&paths).map(|dir| dir.join("pwsh.exe")).find(|p| in_windows_apps(p) && p.symlink_metadata().is_ok()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let command = spawn(&format!("& '{}' -NoProfile -Command \"Start-Sleep 60\"", pwsh.display()), dir.path()).unwrap();
    let start = std::time::Instant::now();
    let outside = loop {
        let outside = command.job.outside();
        if !outside.is_empty() { break outside; }
        assert!(start.elapsed().as_secs() < 30, "pwsh did not start outside the job");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    command.job.stop().unwrap();
    for process in &outside { assert!(wait_exit_timeout(process, 5_000).unwrap().is_some(), "it still runs"); }
}

#[test]
fn a_job_left_with_only_the_linker_s_telemetry_helper_has_ended() {
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let dir = tempfile::tempdir().unwrap();
    // A copy of PING.EXE stands in for the helper link.exe leaves behind.
    let run = |name: &str| {
        let helper = dir.path().join(name);
        std::fs::copy(system.join("PING.EXE"), &helper).unwrap();
        let child = spawn_program(&helper, &["-n", "30", "127.0.0.1"], dir.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let active = child.job.active().unwrap();
        assert!(child.job.ids().unwrap().into_iter().filter_map(image_name).any(|n| n.eq_ignore_ascii_case(name)));
        child.job.stop().unwrap();
        active
    };
    assert!(!run("VCTIP.EXE"), "only the helper is left, so the command has ended");
    assert!(!run("mspdbsrv.exe"));
    assert!(run("server.exe"), "any other process keeps the command running");
}

#[cfg(test)]
fn run_text(cmd: &str, dir: &Path) -> (String, i32) {
    use std::io::Read;
    // The job stays open while reading: closing it ends the child.
    let Process { output: mut out, process, job: _job, .. } = spawn(cmd, dir).unwrap();
    let mut bytes = Vec::new();
    out.read_to_end(&mut bytes).unwrap();
    (String::from_utf8(bytes).unwrap(), wait_exit(&process).unwrap())
}

#[test]
fn commands_write_and_read_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
    let text = |bytes: &[u8]| crate::tools::utf8_text(bytes.to_vec()).unwrap().trim_start_matches('\u{feff}').trim_end().to_owned();
    run_text("'caf\u{e9}' > out.txt; Set-Content set.txt 'caf\u{e9}'; Add-Content set.txt 'na\u{ef}ve'", dir.path());
    assert_eq!(text(&read("out.txt")), "caf\u{e9}");
    assert_eq!(text(&read("set.txt")).replace("\r\n", "\n"), "caf\u{e9}\nna\u{ef}ve");
    // A UTF-8 file without a mark survives a rewrite.
    std::fs::write(dir.path().join("a.ts"), "let x = 'caf\u{e9}';\n").unwrap();
    run_text("(Get-Content a.ts) -replace 'let','var' | Set-Content a.ts", dir.path());
    assert_eq!(text(&read("a.ts")), "var x = 'caf\u{e9}';");
    // Text piped to a program starts with the text.
    let (piped, _) = run_text("'x' | findstr /N .", dir.path());
    assert_eq!(piped.trim(), "1:x");
    assert_eq!(run_text("'caf\u{e9}'", dir.path()).0.trim(), "caf\u{e9}");
}

#[test]
fn a_command_reports_the_exit_code_of_its_program() {
    let dir = tempfile::tempdir().unwrap();
    for (cmd, code) in [
        ("cmd /c exit 101", 101), ("cmd /c exit 0", 0), ("exit 3", 3), ("Get-Item missing-file", 1), ("no-such-program", 1),
        ("'x' | findstr y", 1), ("cmd /c exit 5; Write-Output done", 0),
        // Error output of a program that succeeded, also joined to its output.
        ("cmd /c 'echo note 1>&2 & exit 0'", 0), ("cmd /c 'echo note 1>&2 & exit 0' 2>&1", 0), ("cmd /c 'echo note 1>&2 & exit 7' 2>&1", 7),
        ("cmd /c 'echo note 1>&2 & exit 0' 2>&1; Get-Item missing-file", 1),
        // Every way a command can end.
        ("cmd /c exit 5 # note", 5), ("cmd /c exit 5 `", 5), ("cmd /c exit 5;", 5), ("if ($true) { cmd /c exit 5 }", 5),
        ("cmd /c exit 5\n<# note #>", 5), ("$text = @'\nexit 9\n'@\ncmd /c exit 5", 5), ("@'\nabc\n'@", 0),
        ("Write-Output a,", 1), ("Write-Output a |", 1), ("if ($true) { Write-Output a", 1), ("Write-Output 'a", 1), ("Write-Output \"a", 1), ("Write-Output a <#", 1),
    ] {
        assert_eq!(run_text(cmd, dir.path()).1, code, "{cmd}");
    }
    // A table that is still being laid out is not lost when a program then fails.
    let (text, code) = run_text("[pscustomobject]@{ alpha = 'first' }; cmd /c exit 5", dir.path());
    assert!(text.contains("alpha") && text.contains("first"), "{text}");
    assert_eq!(code, 5);
}
