//! Shared framing for the local bridge and its console clients.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME: usize = 1024 * 1024;
/// The tasks that go on after the app ended by itself, in the data folder. Quit empties it.
#[cfg_attr(test, allow(dead_code))]
pub const OPEN_TASKS: &str = "open-tasks.json";

#[derive(Deserialize, Serialize)]
pub struct Request {
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Error {
    pub code: String,
    pub message: String,
}

impl Error {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum Frame {
    Error { id: String, error: Error },
    Result { id: String, result: Value },
    Event { id: String, event: String, data: Value },
}

pub fn parse<T: serde::de::DeserializeOwned>(line: &[u8]) -> io::Result<T> {
    serde_json::from_slice(line).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid JSON frame."))
}

pub fn encode<T: Serialize>(value: &T) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value)?;
    if line.len() > MAX_FRAME { return Err(oversized()); }
    line.push(b'\n');
    Ok(line)
}

fn oversized() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "JSON frame exceeds 1 MiB.")
}

pub async fn read(reader: &mut (impl AsyncBufRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            return if line.is_empty() { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        let end = bytes.iter().position(|&byte| byte == b'\n');
        let count = end.unwrap_or(bytes.len());
        if line.len() + count > MAX_FRAME { return Err(oversized()); }
        line.extend_from_slice(&bytes[..count]);
        reader.consume(count + usize::from(end.is_some()));
        if end.is_some() { return Ok(Some(line)); }
    }
}

pub async fn write(writer: &mut (impl AsyncWrite + Unpin), frame: &impl Serialize) -> io::Result<()> {
    writer.write_all(&encode(frame)?).await?;
    writer.flush().await
}
