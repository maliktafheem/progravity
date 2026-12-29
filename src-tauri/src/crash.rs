//! Non-secret crash breadcrumbs for release builds (`panic = "abort"`).
//! Writes only version, thread name, source basename:line:col (for panics) or Windows exception
//! code to `%USERPROFILE%\.progravity\last-crash.txt` — never panic payloads, paths, or user text.
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::OnceLock,
};

const FILE_NAME: &str = "last-crash.txt";
const MAX_READ: usize = 512;

static CRASH_PATH: OnceLock<PathBuf> = OnceLock::new();
#[cfg(windows)]
static CRASH_PATH_UTF16: OnceLock<Vec<u16>> = OnceLock::new();

pub fn install() {
    if let Ok(dir) = crate::store::data_dir() {
        let path = dir.join(FILE_NAME);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            wide.push(0);
            let _ = CRASH_PATH_UTF16.set(wide);
        }
        let _ = CRASH_PATH.set(path);
    }

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = sanitize_token(thread.name().unwrap_or("unnamed"), 40);
        let location = info.location().map_or_else(
            || "unknown".to_string(),
            |loc| {
                let base = loc
                    .file()
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("unknown");
                format!("{}:{}:{}", sanitize_token(base, 48), loc.line(), loc.column())
            },
        );
        let breadcrumb = format!(
            "kind=panic\nversion={}\nthread={thread_name}\nlocation={location}\ntime={}\n",
            env!("CARGO_PKG_VERSION"),
            crate::store::now()
        );
        if let Some(path) = CRASH_PATH.get() {
            if let Ok(mut file) = fs::File::create(path) {
                let _ = file.write_all(breadcrumb.as_bytes());
            }
        }
        crate::gemini::hollow::append_hollow_log(&format!("crash: panic at {location} thread={thread_name}"));
        previous(info);
    }));

    #[cfg(windows)]
    install_seh();
}

fn sanitize_token(input: &str, limit: usize) -> String {
    let cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(limit)
        .collect();
    if cleaned.is_empty() { "unknown".into() } else { cleaned }
}

/// Read the last crash breadcrumb, strictly filtered to safe ASCII diagnostic lines.
pub(crate) fn read_sanitized() -> Option<String> {
    let dir = crate::store::data_dir().ok()?;
    read_sanitized_from(&dir.join(FILE_NAME))
}

pub(crate) fn read_sanitized_from(path: &std::path::Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = std::str::from_utf8(&bytes[..bytes.len().min(MAX_READ)]).ok()?;
    sanitize_breadcrumb(text)
}

fn sanitize_breadcrumb(text: &str) -> Option<String> {
    let mut out = String::new();
    for line in text.lines().take(8) {
        let Some((key, val)) = line.split_once('=') else { continue };
        if !matches!(key, "kind" | "version" | "thread" | "location" | "time" | "code") {
            continue;
        }
        let val: String = val
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
            .take(64)
            .collect();
        if val.is_empty() { continue; }
        if !out.is_empty() { out.push('\n'); }
        out.push_str(key);
        out.push('=');
        out.push_str(&val);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(windows)]
fn install_seh() {
    #[repr(C)]
    struct ExceptionRecord {
        exception_code: u32,
        _flags: u32,
        _record: *mut std::ffi::c_void,
        _address: *mut std::ffi::c_void,
    }
    #[repr(C)]
    struct ExceptionPointers {
        exception_record: *mut ExceptionRecord,
        _context_record: *mut std::ffi::c_void,
    }
    type FilterFn = unsafe extern "system" fn(*mut ExceptionPointers) -> i32;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetUnhandledExceptionFilter(filter: Option<FilterFn>) -> Option<FilterFn>;
    }
    unsafe extern "system" fn handler(pointers: *mut ExceptionPointers) -> i32 {
        use windows::Win32::{
            Foundation::CloseHandle,
            Storage::FileSystem::{CreateFileW, WriteFile, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ},
        };
        let code = if !pointers.is_null() && !(*pointers).exception_record.is_null() {
            (*(*pointers).exception_record).exception_code
        } else {
            0
        };
        if let Some(wide) = CRASH_PATH_UTF16.get() {
            // Stack-only formatting: zero heap allocations inside an unhandled exception filter.
            let mut buf = [0u8; 96];
            let mut len = 0usize;
            let push = |buf: &mut [u8; 96], len: &mut usize, bytes: &[u8]| {
                let n = bytes.len().min(buf.len().saturating_sub(*len));
                buf[*len..*len + n].copy_from_slice(&bytes[..n]);
                *len += n;
            };
            push(&mut buf, &mut len, b"kind=exception\nversion=");
            push(&mut buf, &mut len, env!("CARGO_PKG_VERSION").as_bytes());
            push(&mut buf, &mut len, b"\ncode=0x");
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let mut hex = [0u8; 8];
            for i in 0..8 {
                hex[i] = HEX[((code >> ((7 - i) * 4)) & 0xf) as usize];
            }
            push(&mut buf, &mut len, &hex);
            push(&mut buf, &mut len, b"\n");
            let handle = CreateFileW(
                windows::core::PCWSTR(wide.as_ptr()),
                0x4000_0000, // GENERIC_WRITE
                FILE_SHARE_READ,
                None,
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                None,
            );
            if let Ok(h) = handle {
                let mut written = 0u32;
                let _ = WriteFile(h, Some(&buf[..len]), Some(&mut written), None);
                let _ = CloseHandle(h);
            }
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    unsafe {
        SetUnhandledExceptionFilter(Some(handler));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumb_sanitizer_keeps_only_allowlisted_keys_and_safe_characters() {
        let raw = "kind=panic\nversion=1.4.0\nthread=main\nlocation=chat.rs:42:9\nsecret=SAPISID=abc\npath=C:\\Users\\owner\\secret.txt\ncode=0xc0000005\n";
        let clean = sanitize_breadcrumb(raw).unwrap();
        assert_eq!(
            clean,
            "kind=panic\nversion=1.4.0\nthread=main\nlocation=chat.rs:42:9\ncode=0xc0000005"
        );
        assert!(!clean.contains("SAPISID"));
        assert!(!clean.contains("Users"));
        assert_eq!(sanitize_breadcrumb("arbitrary text\nno keys here"), None);
    }
}
