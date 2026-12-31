//! On-disk handoff between a command and its owning chat. Paths in the protected
//! record bind it to this installation's data folder, including in test runs.
use serde::{Deserialize, Serialize};
use std::{fs, io::{self, Read, Write}, path::{Path, PathBuf}};
use super::dpapi;

/// Leave room for a count of the missing bytes between both halves.
pub const HALF: usize = 32 * 1024 - 40;

#[derive(Serialize, Deserialize)]
pub struct Task {
    pub folder: PathBuf,
    pub project: PathBuf,
    pub cwd: PathBuf,
    pub owner: String,
    pub id: u32,
    pub started: u64,
    pub limit: u64,
    pub command: String,
    pub cleanup: Option<String>,
    pub config: serde_json::Value,
    pub watch: Option<String>,
    pub accounts: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Status {
    pub ended: Option<u64>,
    #[serde(default)]
    pub remaining: Option<String>,
    pub elapsed: u64,
    pub limit: u64,
    pub done: bool,
    pub exit: Option<i32>,
    pub stopped: Option<String>,
    pub note: String,
}

impl Task {
    pub fn pipe(&self, sid: &str) -> String {
        use sha2::{Digest, Sha256};
        let hash = Sha256::digest(self.folder.as_os_str().as_encoded_bytes());
        let suffix: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        format!("{}-job-{suffix}", crate::bridge_windows::pipe_name(sid))
    }

    pub fn load(folder: &Path) -> io::Result<Self> {
        let path = folder.join("task");
        if folder.canonicalize()? != folder {
            return Err(io::Error::other("Invalid runner folder"));
        }
        let bytes = dpapi::crypt(&read(&path, 512 * 1024)?, false).map_err(io::Error::other)?;
        let task: Self = serde_json::from_slice(&bytes)?;
        if task.folder != folder || task.limit == 0 || task.limit > 86_400_000 {
            return Err(io::Error::other("Mismatched command record"));
        }
        Ok(task)
    }

    pub fn save(&self) -> io::Result<()> {
        let data = dpapi::crypt(&serde_json::to_vec(self)?, true).map_err(io::Error::other)?;
        replace(&self.folder, "task", &data)
    }
}

pub fn replace(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.persist(folder.join(name))?;
    Ok(())
}

pub fn read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = crate::bridge_windows::open_plain(path, fs::File::options().read(true))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit { return Err(io::Error::other("Oversized command record")); }
    Ok(bytes)
}

pub fn status(folder: &Path) -> io::Result<Status> {
    Ok(serde_json::from_slice(&read(&folder.join("status"), 64 * 1024)?)?)
}
