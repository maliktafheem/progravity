//! Temporary folders for tests that are really gone when the test ends.
//!
//! `tempfile::TempDir` tries once to remove its folder on drop and ignores a failure. Windows
//! cannot remove a folder while a process still runs in it, and a killed child (a shell, a hook,
//! a ConPTY session, an MCP server) can take a moment to end after its job closes. Its files go
//! but the folder stays, which left empty `.tmpXXXXXX` folders piling up in `%TEMP%`. These folders
//! retry for a while instead, and a test fails if a process still holds its folder after that.
//! The `progravity-test-` prefix makes any folder that is still left behind easy to trace.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a folder may stay busy after its test ends. A process still running in it after
/// this is a teardown bug, not a slow exit.
const GRACE: Duration = Duration::from_secs(10);

pub struct TestDir(PathBuf, Duration);

pub fn test_dir() -> TestDir {
    let dir = tempfile::Builder::new().prefix("progravity-test-").tempdir().unwrap().keep();
    TestDir(real(dir), GRACE)
}

/// The app saves the real path a folder picker gives and refuses a path that resolves to another
/// one, so the tests use the real path too. Windows may give TEMP in its short 8.3 form
/// (C:\Users\RUNNER~1\...), which resolves to the long name.
fn real(dir: PathBuf) -> PathBuf {
    #[cfg(windows)]
    let dir = PathBuf::from(crate::browse::display_path(&dir.canonicalize().unwrap()));
    dir
}

/// The user folder that holds the app's data folder in tests: one per test run, made on first use.
/// Nothing runs when a test process ends, so the next run removes those of runs that are over.
pub fn home() -> std::ffi::OsString {
    const PREFIX: &str = "progravity-test-home-";
    static HOME: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        for entry in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age.as_secs() > 3600));
            if old && entry.file_name().to_string_lossy().starts_with(PREFIX) { let _ = std::fs::remove_dir_all(entry.path()); }
        }
        let home = tempfile::Builder::new().prefix(PREFIX).tempdir().unwrap().keep();
        std::fs::create_dir(home.join(crate::agent_files::HOME_DIR)).unwrap();
        real(home)
    });
    HOME.clone().into_os_string()
}

impl TestDir {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if let Err(error) = remove(&self.0, self.1) {
            let message = format!("test folder {} still in use after {:?}: {error}", self.0.display(), self.1);
            // A second panic while the test is already failing would abort the whole run.
            if std::thread::panicking() { eprintln!("{message}") } else { panic!("{message}") }
        }
    }
}

fn remove(path: &Path, grace: Duration) -> io::Result<()> {
    let deadline = Instant::now() + grace;
    loop {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            // The test removed it itself.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_the_folder_and_its_contents_on_drop() {
        let dir = test_dir();
        let path = dir.path().to_owned();
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("progravity-test-"));
        std::fs::create_dir(path.join("inner")).unwrap();
        std::fs::write(path.join("inner").join("file.txt"), "x").unwrap();
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn a_folder_the_test_already_removed_is_fine() {
        let dir = test_dir();
        std::fs::remove_dir_all(dir.path()).unwrap();
        drop(dir);
    }

    #[test]
    fn panics_when_the_folder_cannot_be_removed() {
        let dir = test_dir();
        let file = dir.path().join("file.txt");
        std::fs::write(&file, "x").unwrap();
        // A guard on a file: removing it as a folder keeps failing until the grace period ends.
        let grace = Duration::from_millis(200);
        let stuck = TestDir(file, grace);
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(stuck)));
        assert!(result.is_err());
        assert!(started.elapsed() >= grace);
    }

    #[cfg(windows)]
    #[test]
    fn waits_for_a_process_that_is_still_ending_in_the_folder() {
        let dir = test_dir();
        let path = dir.path().to_owned();
        // `ping` keeps the folder as its working folder for about a second after the test is done.
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "ping -n 2 127.0.0.1 >NUL"])
            .current_dir(&path)
            .spawn()
            .unwrap();
        drop(dir);
        assert!(!path.exists());
        child.wait().unwrap();
    }
}
