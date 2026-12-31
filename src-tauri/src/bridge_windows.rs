use sha2::{Digest, Sha256};
use std::{fs::{File, OpenOptions}, io::{Read, Write}, os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle}}, path::{Path, PathBuf}};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
use windows::{
    core::{BSTR, Interface, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree},
        Security::{Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW},
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser},
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetFileInformationByHandle,
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, SECURITY_IDENTIFICATION},
        System::{Com::{CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IServiceProvider}, Variant::VARIANT,
            Pipes::GetNamedPipeServerProcessId, Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION}},
        UI::Shell::{IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows},
    },
};

pub const TOKEN_FILE: &str = "bridge.token";
const SECURITY_ERROR: &str = "Could not verify Windows user identity for the local bridge.";
const TOKEN_ERROR: &str = "Could not access the local bridge token.";

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) { let _ = unsafe { CloseHandle(self.0) }; }
}

struct Local(HLOCAL);
impl Drop for Local {
    fn drop(&mut self) { unsafe { LocalFree(Some(self.0)); } }
}

fn sid(process: HANDLE) -> windows::core::Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token)?; }
    let token = Handle(token);
    let mut length = 0;
    unsafe { let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut length); }
    // A word-aligned allocation holds TOKEN_USER plus its variable-length SID.
    let mut bytes = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    unsafe {
        GetTokenInformation(token.0, TokenUser, Some(bytes.as_mut_ptr().cast()), length, &mut length)?;
        let mut value = PWSTR::null();
        ConvertSidToStringSidW((*bytes.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut value)?;
        let _memory = Local(HLOCAL(value.0.cast()));
        value.to_string().map_err(Into::into)
    }
}

pub fn current_sid() -> Result<String, String> {
    sid(unsafe { GetCurrentProcess() }).map_err(|_| SECURITY_ERROR.into())
}

pub fn pipe_name(sid: &str) -> String {
    let digest = Sha256::digest(sid.as_bytes());
    let prefix: String = digest[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    format!(r"\\.\pipe\progravity-bridge-{prefix}")
}

fn wide(path: &Path) -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() }

fn user_security<T>(sid: &str, use_attrs: impl FnOnce(&mut SECURITY_ATTRIBUTES) -> T) -> Result<T, String> {
    // Owner-only DACL plus Medium-Integrity Mandatory Label (No Write Up + No Read Up) so Low-Integrity / AppContainer
    // processes running as the same user cannot connect to the local bridge pipe or read/write the token.
    let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})S:(ML;;NWNR;;;ME)").encode_utf16().chain([0]).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), 1, &mut sd, None) }
        .map_err(|_| SECURITY_ERROR)?;
    let _descriptor = Local(HLOCAL(sd.0));
    Ok(use_attrs(&mut SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    }))
}

pub fn create_pipe(name: &str, sid: &str, first: bool) -> Result<NamedPipeServer, String> {
    user_security(sid, |attrs| unsafe {
        ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true)
            .create_with_security_attributes_raw(name, std::ptr::from_mut(attrs).cast())
    })?.map_err(|_| "Could not open the owner-only local bridge pipe.".into())
}

pub const NOT_THERE: &str = "Open Progravity and turn on Let other apps connect in Settings, Connection.";

pub fn connect_pipe(name: &str, user: &str) -> Result<NamedPipeClient, String> {
    let mut tries = 0;
    let pipe = loop {
        match ClientOptions::new().security_qos_flags(SECURITY_IDENTIFICATION.0).open(name) {
            Ok(pipe) => break pipe,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(NOT_THERE.into()),
            // ERROR_PIPE_BUSY: between two connections every pipe is taken for a moment.
            Err(error) if error.raw_os_error() == Some(231) && tries < 80 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(error) => return Err(format!("Progravity runs, but it could not be reached. Try again in a moment. ({error})")),
        }
    };
    let mut pid = 0;
    unsafe {
        GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid).map_err(|_| SECURITY_ERROR)?;
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(|_| SECURITY_ERROR)?);
        if sid(process.0).map_err(|_| SECURITY_ERROR)? != user { return Err(SECURITY_ERROR.into()); }
    }
    Ok(pipe)
}

fn token_path(data: &Path) -> Result<PathBuf, String> {
    let info = std::fs::symlink_metadata(data).map_err(|_| TOKEN_ERROR)?;
    use std::os::windows::fs::MetadataExt;
    if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 { return Err(TOKEN_ERROR.into()); }
    Ok(data.join(TOKEN_FILE))
}

pub fn open_plain(path: &Path, options: &mut OpenOptions) -> std::io::Result<File> {
    let file = options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)?; }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || info.nNumberOfLinks != 1 {
        return Err(std::io::Error::other("Expected a private file without links."));
    }
    Ok(file)
}

fn open_token(path: &Path) -> Result<File, String> {
    open_plain(path, OpenOptions::new().read(true)).map_err(|_| TOKEN_ERROR.into())
}

pub fn read_token(data: &Path) -> Result<String, String> {
    let path = token_path(data)?;
    let mut value = String::new();
    open_token(&path)?.take(65).read_to_string(&mut value).map_err(|_| TOKEN_ERROR)?;
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) { Ok(value) }
    else { Err(TOKEN_ERROR.into()) }
}

pub fn save_token(data: &Path, sid: &str, token: &str) -> Result<(), String> {
    let path = token_path(data)?;
    match path.symlink_metadata() {
        Ok(_) => { open_token(&path)?; }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(TOKEN_ERROR.into()),
    }
    let mut random = [0; 12];
    getrandom::fill(&mut random).map_err(|_| TOKEN_ERROR)?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let stage = path.with_extension(format!("token.{suffix}.tmp"));
    let stage_name = wide(&stage);
    let target = wide(&path);
    let handle = user_security(sid, |attrs| unsafe {
        CreateFileW(PCWSTR(stage_name.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_READ, Some(attrs), CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, None)
    })?.map_err(|_| TOKEN_ERROR)?;
    let mut file = unsafe { File::from_raw_handle(handle.0) };
    let written = file.write_all(token.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let moved = written.is_ok() && unsafe {
        MoveFileExW(PCWSTR(stage_name.as_ptr()), PCWSTR(target.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
    }.is_ok();
    if moved { Ok(()) } else {
        let _ = std::fs::remove_file(stage);
        Err(TOKEN_ERROR.into())
    }
}

pub fn remove_token(data: &Path) {
    if let Ok(path) = token_path(data).and_then(|path| { open_token(&path)?; Ok(path) }) {
        let _ = std::fs::remove_file(path);
    }
}

/// Both executables check the saved opt-in before a background launch.
pub fn background_enabled(data: &Path) -> bool {
    data.is_absolute() && std::fs::read(data.join("settings.json")).ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|settings| settings["localBridgeEnabled"] == true)
}

/// Has the Windows desktop start a program, as a double click does. T3 Code keeps each adapter in a job that no
/// program can leave and ends that job when its thread is idle, with everything in it.
fn start_from_desktop(program: &Path, argument: &str) -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let nothing = VARIANT::default();
        let desktop: IServiceProvider = windows.FindWindowSW(&nothing, &nothing, SWC_DESKTOP, &mut 0, SWFO_NEEDDISPATCH)?.cast()?;
        let view = desktop.QueryService::<IShellBrowser>(&SID_STopLevelBrowser)?.QueryActiveShellView()?;
        let shell: IShellDispatch2 = view.GetItemObject::<windows::Win32::System::Com::IDispatch>(SVGIO_BACKGROUND)?.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
        shell.ShellExecute(&BSTR::from(program.to_string_lossy().as_ref()), &VARIANT::from(argument), &nothing, &nothing, &nothing)
    }
}

/// Starts a program that goes on when the one that asked for it ends, also where that one's children end with it.
pub fn start_detached(program: &Path, argument: &str) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // A thread of its own: COM stays set up on it.
    let started = std::thread::scope(|s| s.spawn(|| start_from_desktop(program, argument).is_ok()).join().unwrap_or(false));
    if started { return Ok(()); }
    let start = |flags: u32| std::process::Command::new(program).arg(argument).stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).creation_flags(flags).spawn().map(|_| ());
    let flags = DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0;
    // Without a desktop, as over SSH. Not every job lets its programs leave.
    start(flags | CREATE_BREAKAWAY_FROM_JOB.0).or_else(|_| start(flags))
}

/// T3 Code's job, as its files make it: no program can leave it, and its end is the end of everything in it.
#[cfg(test)]
#[test]
fn a_detached_program_outlives_the_job_of_its_starter() {
    use windows::Win32::System::{JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject}, Threading::{PROCESS_SET_QUOTA, PROCESS_TERMINATE}};
    let dir = std::env::temp_dir().join(format!("progravity-detached-{}", std::process::id()));
    if let Some(into) = std::env::var_os("PROGRAVITY_TEST_DETACH") {
        std::thread::sleep(std::time::Duration::from_secs(1)); // Until it is in the job.
        let script = Path::new(&into).join("on.cmd");
        std::fs::write(&script, "ping -n 5 127.0.0.1 >nul\r\necho on > \"%~dp0on.txt\"\r\n").unwrap();
        start_detached(&script, "x").unwrap();
        std::fs::write(Path::new(&into).join("started"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
        return;
    }
    std::fs::create_dir_all(&dir).unwrap();
    let mut starter = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["a_detached_program_outlives_the_job_of_its_starter", "--nocapture"]).env("PROGRAVITY_TEST_DETACH", &dir).spawn().unwrap();
    let wait = |name: &str| (0..150).any(|_| { std::thread::sleep(std::time::Duration::from_millis(100)); dir.join(name).exists() });
    unsafe {
        let job = Handle(CreateJobObjectW(None, None).unwrap());
        let process = Handle(OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, starter.id()).unwrap());
        AssignProcessToJobObject(job.0, process.0).unwrap();
        assert!(wait("started"));
        TerminateJobObject(job.0, 1).unwrap();
    }
    starter.wait().unwrap();
    assert!(!dir.join("on.txt").exists() && wait("on.txt"));
    std::fs::remove_dir_all(dir).unwrap();
}
