//! POSIX shell process-group runner for Linux/macOS (mirrors `shell/windows.rs`).
use std::{
    ffi::{OsStr, OsString},
    io::{self, PipeReader, PipeWriter},
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::{Arc, Mutex},
};

struct ChildState {
    child: Child,
    code: Option<i32>,
}

impl ChildState {
    fn poll_exit(&mut self) -> Option<i32> {
        if let Some(c) = self.code {
            return Some(c);
        }
        if let Ok(Some(status)) = self.child.try_wait() {
            let c = status.code().unwrap_or(-1);
            self.code = Some(c);
            return Some(c);
        }
        None
    }
}

pub(super) struct Job {
    pgid: libc::pid_t,
    state: Arc<Mutex<ChildState>>,
}

impl Job {
    pub(super) fn stop(&self) -> io::Result<()> {
        if self.pgid <= 0 {
            return Ok(());
        }
        let rc = unsafe { libc::kill(-self.pgid, libc::SIGKILL) };
        if rc == 0 {
            Ok(())
        } else {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(err)
            }
        }
    }

    pub(super) fn active(&self) -> io::Result<bool> {
        if self.pgid <= 0 {
            return Ok(false);
        }
        // Reap the session leader if it has exited so it does not stay a zombie
        // (kill(-pgid, 0) still reports a zombie as alive until waitpid reaps it).
        let leader_done = self.state.lock().unwrap().poll_exit().is_some();
        let rc = unsafe { libc::kill(-self.pgid, 0) };
        if rc == 0 {
            return Ok(true);
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            Ok(!leader_done && false)
        } else {
            Ok(true)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub(super) struct ProcessHandle(Arc<Mutex<ChildState>>);

pub(super) struct Process {
    pub(super) job: Job,
    pub(super) process: ProcessHandle,
    pub(super) output: PipeReader,
    pub(super) input: PipeWriter,
    pub(super) stderr: Option<PipeReader>,
}

pub(super) fn shell() -> io::Result<&'static Path> {
    if Path::new("/bin/bash").is_file() {
        Ok(Path::new("/bin/bash"))
    } else {
        Ok(Path::new("/bin/sh"))
    }
}

pub(crate) fn create_process<T>(launch: impl FnOnce() -> T) -> T {
    launch()
}

pub(crate) fn capture_process(command: &mut Command) -> io::Result<Output> {
    command.output()
}

pub(super) fn spawn(cmd: &str, cwd: &Path) -> io::Result<Process> {
    let sh = shell()?;
    spawn_program(sh, &["-c", cmd], cwd)
}

pub(super) fn spawn_program(
    program: &Path,
    args: &[impl AsRef<OsStr>],
    cwd: &Path,
) -> io::Result<Process> {
    spawn_program_io(program, args, cwd, false, None)
}

pub(super) fn spawn_program_io(
    program: &Path, args: &[impl AsRef<OsStr>], cwd: &Path, split_stderr: bool,
    env: Option<&[(OsString, OsString)]>,
) -> io::Result<Process> {
    let (out_read, out_write) = io::pipe()?;
    let (stderr, out_write_err) = if split_stderr {
        let (reader, writer) = io::pipe()?;
        (Some(reader), writer)
    } else { (None, out_write.try_clone()?) };
    let (in_read, in_write) = io::pipe()?;

    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::from(in_read))
        .stdout(Stdio::from(out_write))
        .stderr(Stdio::from(out_write_err));
    if let Some(env) = env { command.env_clear().envs(env.iter().map(|(key, value)| (key, value))); }
    else { command.envs(super::script::missing_defaults(|name| std::env::var_os(name).is_some())); }
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    let pgid = child.id() as libc::pid_t;
    let state = Arc::new(Mutex::new(ChildState { child, code: None }));
    Ok(Process {
        job: Job { pgid, state: state.clone() },
        process: ProcessHandle(state),
        output: out_read,
        input: in_write,
        stderr,
    })
}

pub(super) use exit_code as wait_exit;

pub(super) fn exit_code(process: &ProcessHandle) -> io::Result<i32> {
    let mut guard = process.0.lock().unwrap();
    if let Some(c) = guard.code {
        return Ok(c);
    }
    let status = guard.child.wait()?;
    let c = status.code().unwrap_or(-1);
    guard.code = Some(c);
    Ok(c)
}

/// A `pre_exec` hook that has Linux end the child with SIGTERM when the thread that spawned it
/// exits, so a crashed or killed app leaves no child running (Windows uses a job object). Spawn
/// from a thread that lives as long as the app, such as a tokio worker. Only async-signal-safe
/// calls run in the child.
#[cfg(target_os = "linux")]
pub(crate) fn die_with_parent() -> impl FnMut() -> io::Result<()> + Send + Sync + 'static {
    let parent = unsafe { libc::getpid() };
    move || {
        if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong, 0, 0, 0) } == -1 {
            return Err(io::Error::last_os_error());
        }
        // The parent may have gone between fork and prctl; then no signal would ever come.
        if unsafe { libc::getppid() } != parent {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod death_tests {
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    #[test]
    fn a_child_ends_when_the_thread_that_spawned_it_ends() {
        let child = std::thread::spawn(|| {
            let mut cmd = std::process::Command::new("/bin/sleep");
            cmd.arg("30");
            unsafe { cmd.pre_exec(super::die_with_parent()) };
            cmd.spawn().unwrap()
        })
        .join()
        .unwrap();
        let mut child = child;
        let started = std::time::Instant::now();
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
