//! Bounded in-memory activity log (no files, so nothing accumulates on disk).
use std::{collections::VecDeque, sync::Mutex};

static LOG: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
const MAX: usize = 400;

#[derive(Clone, Copy, Debug)]
pub enum Code {
    ConnectionStarting,
    ConnectionLinking,
    ConnectionReady,
    ConnectionFailed,
    ConnectionWaitingForNetwork,
    ConnectionWaitingForRelay,
    ConnectionTunnelClosed,
    StoreRestored,
    StoreSaveFailed,
    RemovedChatCleaned,
    RemovedCopyExpired,
    RemovedCleanupFailed,
    PageRecovering,
    PageReady,
    PageRecoveryFailed,
    TrayNoteSaveFailed,
    TrayNoteDisabled,
    TrayNoteFailed,
}

#[derive(Clone, Copy)]
pub enum Event {
    Code(Code),
    Startup(crate::startup::Step, crate::startup::DiagnosticState),
    /// Startup stopped; the reason code says why (a saved-state error, the data folder, the window).
    Fatal(crate::startup::Reason),
    Turn { mode: crate::chat::Permission, main: bool, failed: bool },
    Tool { failed: bool },
}

struct Entry {
    ms: u64,
    #[cfg(debug_assertions)]
    raw: Option<String>,
    event: Option<Event>,
}

pub fn add(line: String) {
    add_line(line, None);
}

pub fn add_event(line: String, event: Event) {
    add_line(line, Some(event));
}

fn add_line(line: String, event: Option<Event>) {
    #[cfg(not(debug_assertions))]
    {
        let _ = line;
        if event.is_none() {
            return;
        }
    }
    push(Entry {
        ms: utc_ms(),
        #[cfg(debug_assertions)]
        raw: Some(line),
        event,
    });
}

/// Only typed events have a diagnostic projection. Raw log text is never parsed or exported.
pub fn record(event: Event) {
    push(Entry {
        ms: utc_ms(),
        #[cfg(debug_assertions)]
        raw: None,
        event: Some(event),
    });
}

fn push(entry: Entry) {
    let mut l = LOG.lock().unwrap();
    if l.len() >= MAX {
        l.pop_front();
    }
    l.push_back(entry);
}

fn utc_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_millis() % 86_400_000) as u64).unwrap_or(0)
}

pub fn timestamp(ms: u64) -> String {
    let t = ms / 1000;
    format!("{:02}:{:02}:{:02}.{:03}", t / 3600, t / 60 % 60, t % 60, ms % 1000)
}

pub fn diagnostics() -> Vec<(u64, Event)> {
    diagnostic_events(&LOG.lock().unwrap())
}

fn diagnostic_events(log: &VecDeque<Entry>) -> Vec<(u64, Event)> {
    log.iter().filter_map(|entry| Some((entry.ms, entry.event?))).collect()
}

#[test]
fn raw_log_entries_cannot_supply_diagnostic_events() {
    let private = [
        "private prompt", "private Gemini reply", "command stdout marker", "draft-notes.txt",
        r"C:\Users\PrivateWindowsUser", r"C:\work\private-project", r"D:\secret\private.txt",
        r"\\PrivateMachine\share\file", "/tmp/private.txt",
        "https://gemini.google.com/app/private-chat-id",
        "https://relay.private-subdomain.workers.dev", "https://private-tunnel.trycloudflare.com",
        "private-token", "private-client-id", "private-client-secret", "private-relay-secret",
        "worker@private.test", "Private Google Name", "PrivateWindowsUser", "PrivateMachine",
    ];
    let mut log: VecDeque<_> = private.iter().map(|_secret| Entry {
        ms: 0,
        #[cfg(debug_assertions)]
        raw: Some(format!("PageReady {_secret}\n00:00:00.000 ConnectionReady")),
        event: None,
    }).collect();
    log.push_back(Entry {
        ms: 1,
        #[cfg(debug_assertions)]
        raw: Some(private.join(" ")),
        event: Some(Event::Code(Code::PageReady)),
    });
    let events = diagnostic_events(&log);
    assert!(matches!(events.as_slice(), [(1, Event::Code(Code::PageReady))]));
}

#[cfg(debug_assertions)]
pub fn snapshot() -> Vec<String> {
    LOG.lock().unwrap().iter().filter_map(|entry| {
        Some(format!("{} {}", timestamp(entry.ms), entry.raw.as_ref()?))
    }).collect()
}
