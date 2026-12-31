//! A started program together with everything it starts, so that ending it early leaves nothing
//! behind. Git runs hooks as programs of their own: killing only Git let a slow hook go on.
use std::io;
use tokio::process::{Child, Command};

/// Dropped before `finished`, it ends the program and all it started.
pub(crate) struct Tree {
    #[cfg(windows)]
    job: std::os::windows::io::OwnedHandle,
    #[cfg(unix)]
    group: libc::pid_t,
    finished: bool,
}

impl Tree {
    /// Starts the program as the leader of a process group of its own.
    #[cfg(unix)]
    pub(crate) fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        command.process_group(0);
        let child = super::create_process(|| command.spawn())?;
        let group = child.id().ok_or_else(|| io::Error::other("The program has no process id."))? as libc::pid_t;
        Ok((child, Self { group, finished: false }))
    }

    /// Starts the program and puts it in a job before it has loaded, so what it starts is in the job
    /// too. The job has no limits: closing its handle ends nothing.
    #[cfg(windows)]
    pub(crate) fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows::{core::PCWSTR, Win32::{Foundation::HANDLE, System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW}}};
        let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0) };
        let mut child = super::create_process(|| command.spawn())?;
        if let Some(process) = child.raw_handle() {
            let assigned = unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process)) };
            // Windows refuses a program that has already ended, and that one needs no job.
            if let Err(error) = assigned {
                if child.try_wait()?.is_none() {
                    let _ = child.start_kill();
                    return Err(error.into());
                }
            }
        }
        Ok((child, Self { job, finished: false }))
    }

    /// Git for Windows can have a launcher between us and the process that owns a lock.
    pub(crate) fn contains(&self, pid: u32) -> bool {
        #[cfg(unix)]
        { pid == self.group as u32 }
        #[cfg(windows)]
        {
            use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
            use windows::Win32::{Foundation::HANDLE, System::{JobObjects::IsProcessInJob, Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}}};
            let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
            let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
            let mut inside = Default::default();
            unsafe { IsProcessInJob(HANDLE(process.as_raw_handle()), Some(HANDLE(self.job.as_raw_handle())), &mut inside) }.is_ok() && inside.as_bool()
        }
    }

    /// The program ended by itself: what it left running on purpose (a signing agent) stays.
    pub(crate) fn finished(mut self) { self.finished = true; }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if self.finished { return; }
        #[cfg(unix)]
        unsafe { libc::kill(-self.group, libc::SIGKILL); }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{Foundation::HANDLE, System::JobObjects::TerminateJobObject};
            let _ = unsafe { TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1) };
        }
    }
}
