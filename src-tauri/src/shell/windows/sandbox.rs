//! PSEC 1.1 fields and ABI, as published in Microsoft MXC 1.2.0's schema and secenv.rs.
use flatbuffers::FlatBufferBuilder;
use std::{ffi::c_void, io, path::PathBuf, sync::OnceLock};
use windows::{
    core::{s, w, HRESULT},
    Win32::{
        Foundation::{FreeLibrary, HANDLE, HMODULE},
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
            Threading::{UpdateProcThreadAttribute, LPPROC_THREAD_ATTRIBUTE_LIST},
        },
    },
};

use std::{ffi::OsString, path::Path};

pub(in crate::shell) struct Launch {
    pub shell: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub policy: Policy,
}

pub(in crate::shell) fn launch(chat: &str, root: &Path) -> Result<Option<Launch>, String> {
    let Some(run) = crate::store::chat_harness(chat) else {
        return Ok(None);
    };
    let saved = crate::store::chat(chat).ok_or("The harness chat disappeared.")?;
    let path = crate::harness::run_dir(&saved.project, &run)?.join(chat);
    crate::tools::entry_metadata(&path)?;
    let workspace = crate::store::load_json::<crate::harness::Workspace>(
        &path.join("workspace.json"),
        16 * 1024,
    )?
    .ok_or("The harness sandbox workspace is missing.")?;
    if workspace.root != root || crate::files::workspace_root(&saved.project, Some(chat))? != root {
        return Err("The harness worktree changed.".into());
    }
    let snapshot = path.join("git");
    let temp = path.join("temp");
    for dir in [&snapshot, &temp] {
        if !crate::tools::entry_metadata(dir)?.is_dir() {
            return Err("A harness folder changed.".into());
        }
    }
    let system =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows system folder unavailable.")?);
    let main = crate::files::project_root(&saved.project)?;
    let mut denied = vec![main];
    denied.extend(workspace.source_git);
    let home =
        PathBuf::from(std::env::var_os("USERPROFILE").ok_or("Windows user profile unavailable.")?);
    let rust = home.join(".rustup");
    // Cargo runs offline on the user's own Cargo folder, read-only: only the toolchain, the
    // downloaded crates and the MSVC linker are readable, so its config and credentials are not.
    let cargo_home = home.join(".cargo");
    let cargo_bin = cargo_home.join("bin");
    let mut readable = vec![system.clone(), snapshot.clone()];
    let mut shell = system.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut paths = vec![system.join("System32"), system.clone()];
    for name in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(directory) = std::env::var_os(name) {
            let directory = PathBuf::from(directory);
            for (tool, bin) in [("Git", "cmd"), ("nodejs", ""), ("PowerShell", "7")] {
                let tool = directory.join(tool);
                if tool.is_dir() {
                    let bin = tool.join(bin);
                    if bin.join("pwsh.exe").is_file() && bin.ends_with("7") {
                        shell = bin.join("pwsh.exe");
                    }
                    paths.push(bin);
                    readable.push(tool);
                }
            }
        }
    }
    let mut tools = vec![
        rust.join("settings.toml"),
        rust.join("toolchains"),
        cargo_bin.clone(),
        cargo_home.join("registry"),
        cargo_home.join("git"),
    ];
    for name in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(directory) = std::env::var_os(name) {
            let directory = PathBuf::from(directory);
            tools.extend([directory.join("Microsoft Visual Studio"), directory.join("Windows Kits")]);
        }
    }
    if let Some(data) = std::env::var_os("ProgramData") {
        // Visual Studio's install list, which Rust reads to find link.exe.
        tools.push(PathBuf::from(data).join("Microsoft/VisualStudio"));
    }
    readable.extend(tools.into_iter().filter(|path| path.exists()));
    if cargo_bin.is_dir() {
        paths.push(cargo_bin);
    }
    let path = std::env::join_paths(paths).map_err(|e| e.to_string())?;
    let display = |path: &Path| OsString::from(crate::browse::display_path(path));
    let env = vec![
        ("PATH".into(), path),
        ("SystemRoot".into(), display(&system)),
        ("WINDIR".into(), display(&system)),
        (
            "SystemDrive".into(),
            std::env::var_os("SystemDrive").ok_or("Windows system drive unavailable.")?,
        ),
        ("COMSPEC".into(), display(&system.join("System32/cmd.exe"))),
        ("PATHEXT".into(), ".COM;.EXE;.BAT;.CMD".into()),
        ("TEMP".into(), display(&temp)),
        ("TMP".into(), display(&temp)),
        ("LOCALAPPDATA".into(), display(&temp)),
        ("APPDATA".into(), display(&temp)),
        ("USERPROFILE".into(), display(&temp)),
        ("HOME".into(), display(&temp)),
        ("XDG_CONFIG_HOME".into(), display(&temp)),
        ("CARGO_HOME".into(), display(&cargo_home)),
        ("RUSTUP_HOME".into(), display(&rust)),
        ("RUSTUP_AUTO_INSTALL".into(), "0".into()),
        ("CARGO_NET_OFFLINE".into(), "true".into()),
        ("GIT_CONFIG_GLOBAL".into(), display(&temp.join("gitconfig"))),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_DIR".into(), display(&snapshot)),
        ("GIT_WORK_TREE".into(), display(root)),
        ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
    ];
    Ok(Some(Launch {
        shell,
        env,
        policy: Policy {
            writable: vec![root.to_owned(), temp],
            readable,
            denied,
        },
    }))
}

pub(in crate::shell) struct Policy {
    pub writable: Vec<PathBuf>,
    pub readable: Vec<PathBuf>,
    pub denied: Vec<PathBuf>,
}

impl Policy {
    pub(super) fn check_program(&self, program: &Path) -> io::Result<()> {
        let program = program.canonicalize()?;
        let within = |root: &PathBuf| {
            root.canonicalize()
                .is_ok_and(|root| program.starts_with(root))
        };
        if self.denied.iter().any(within)
            || self
                .readable
                .iter()
                .chain(&self.writable)
                .all(|root| !within(root))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Executable is outside the sandbox",
            ));
        }
        Ok(())
    }

    fn encode(&self) -> Vec<u8> {
        let mut builder = FlatBufferBuilder::with_capacity(1024);
        let paths = |builder: &mut FlatBufferBuilder<'_>, values: &[PathBuf]| {
            let strings = values
                .iter()
                .map(|p| builder.create_string(&crate::browse::display_path(p)))
                .collect::<Vec<_>>();
            builder.create_vector(&strings).value()
        };
        let rw = paths(&mut builder, &self.writable);
        let ro = paths(&mut builder, &self.readable);
        let deny = paths(&mut builder, &self.denied);
        // EndpointPolicy.default_action and host loopback are deny by default.
        let egress = builder.start_table();
        let egress = builder.end_table(egress);
        let network = builder.start_table();
        builder.push_slot_always(6, egress);
        let network = builder.end_table(network);
        let root = builder.start_table();
        // SchemaVersion is two consecutive little-endian u16 values (major, minor).
        builder.push_slot_always(4, 0x0001_0001u32);
        builder.push_slot_always(10, 0xffu64); // Windows Job Object UI limits.
        for (slot, offset) in [(12, rw), (14, ro), (16, deny)] {
            builder.push_slot_always(
                slot,
                flatbuffers::WIPOffset::<flatbuffers::Vector<'_, u8>>::new(offset),
            );
        }
        builder.push_slot_always(18, network);
        let root = builder.end_table(root);
        builder.finish(root, Some("PSEC"));
        builder.finished_data().to_vec()
    }
}

type Create = unsafe extern "system" fn(*const c_void, u32, u32, *mut HANDLE) -> HRESULT;
type Close = unsafe extern "system" fn(HANDLE);
type Query = unsafe extern "system" fn(*mut u64) -> HRESULT;

struct Api {
    _dll: Library,
    create: Create,
    close: Close,
}
struct Library(isize);
impl Drop for Library {
    fn drop(&mut self) {
        // The module is unloaded only on initialization failure. A successful Api stays resident.
        let _ = unsafe { FreeLibrary(HMODULE(self.0 as *mut c_void)) };
    }
}
static API: OnceLock<Result<Api, (i32, &'static str)>> = OnceLock::new();

fn api() -> io::Result<&'static Api> {
    API.get_or_init(|| unsafe {
        let dll = LoadLibraryExW(w!("processmodel.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| (e.code().0, "LoadLibraryExW(processmodel.dll)"))?;
        let library = Library(dll.0 as isize);
        let missing = |func| (0x8007007fu32 as i32, func);
        let query: Query = std::mem::transmute(
            GetProcAddress(dll, s!("QueryProcessSecurityEnvironmentSupport"))
                .ok_or_else(|| missing("QueryProcessSecurityEnvironmentSupport"))?,
        );
        let mut features = 0;
        let code = query(&mut features);
        if code.is_err() {
            return Err((code.0, "QueryProcessSecurityEnvironmentSupport"));
        }
        if features & 1 == 0 {
            return Err((0x80070032u32 as i32, "PSEC native deny paths"));
        }
        let create: Create = std::mem::transmute(
            GetProcAddress(dll, s!("CreateProcessSecurityEnvironment"))
                .ok_or_else(|| missing("CreateProcessSecurityEnvironment"))?,
        );
        let close: Close = std::mem::transmute(
            GetProcAddress(dll, s!("CloseProcessSecurityEnvironment"))
                .ok_or_else(|| missing("CloseProcessSecurityEnvironment"))?,
        );
        Ok(Api {
            _dll: library,
            create,
            close,
        })
    })
    .as_ref()
    .map_err(|&(code, api)| native_error(api, code))
}

fn native_error(operation: &str, code: i32) -> io::Error {
    io::Error::other(format!("{operation} failed (HRESULT {code:#010x})"))
}

pub(in crate::shell) struct Environment {
    // PSEC handles can be closed on the worker that reaps the command, like the job handle.
    handle: usize,
    close: Close,
}

impl Environment {
    pub fn create(policy: &Policy) -> io::Result<Self> {
        let api = api()?;
        let spec = policy.encode();
        let bytes = u32::try_from(spec.len()).map_err(io::Error::other)?;
        let mut handle = HANDLE::default();
        // The loaded system DLL stays resident and the FlatBuffer lives through the call.
        let code = unsafe { (api.create)(spec.as_ptr().cast(), bytes, 0, &mut handle) };
        if code.is_err() || handle.is_invalid() {
            if !handle.is_invalid() {
                unsafe { (api.close)(handle) };
            }
            return Err(native_error(
                "CreateProcessSecurityEnvironment",
                if code.is_err() {
                    code.0
                } else {
                    0x8000ffffu32 as i32
                },
            ));
        }
        Ok(Self {
            handle: handle.0 as usize,
            close: api.close,
        })
    }

    pub fn attach(&self, attributes: LPPROC_THREAD_ATTRIBUTE_LIST) -> io::Result<()> {
        // The handle-sized value remains borrowed through process creation.
        unsafe {
            UpdateProcThreadAttribute(
                attributes,
                0,
                0x0002_0023,
                Some((&raw const self.handle).cast()),
                size_of::<usize>(),
                None,
                None,
            )
        }
        .map_err(|e| native_error("UpdateProcThreadAttribute(SecurityEnvironment)", e.code().0))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        unsafe { (self.close)(HANDLE(self.handle as *mut c_void)) };
    }
}

#[test]
fn native_container_launches_in_job_and_fails_closed_on_invalid_policy() {
    use std::io::Read;
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    let fixture = crate::test_dir::test_dir();
    let root = fixture.path().canonicalize().unwrap();
    let work = root.join("run");
    let scratch = root.join("temp");
    let readonly = root.join("git");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&scratch).unwrap();
    std::fs::create_dir(&readonly).unwrap();
    std::fs::write(readonly.join("head"), "private-base").unwrap();
    std::fs::write(root.join("owner.txt"), "owner-data").unwrap();
    std::fs::write(work.join(".env"), "test-secret").unwrap();
    let path = |p: &Path| OsString::from(crate::browse::display_path(p));
    let env = [
        ("SystemRoot".into(), path(&system)),
        (
            "SystemDrive".into(),
            std::env::var_os("SystemDrive").unwrap(),
        ),
        ("LOCALAPPDATA".into(), path(&scratch)),
        ("TEMP".into(), path(&scratch)),
    ];
    let policy = |deny| Policy {
        readable: vec![system.clone(), readonly.clone()],
        writable: vec![work.clone(), scratch.clone()],
        denied: vec![deny],
    };
    let cmd = system.join("System32/cmd.exe");
    let args = [
        "/d",
        "/c",
        r"type .env & type ..\owner.txt & type ..\git\head & (echo no>..\git\new) & echo contained>ok.txt",
    ];
    if api().is_ok() {
        let mut child = super::spawn_program_with_policy(
            &cmd,
            &args,
            &work,
            false,
            Some(&env),
            Some(policy(work.join(".env"))),
        )
        .unwrap();
        let mut output = String::new();
        child.output.read_to_string(&mut output).unwrap();
        assert!(!output.contains("test-secret"));
        assert!(!output.contains("owner-data"));
        assert!(output.contains("private-base"));
        assert!(!readonly.join("new").exists());
        eprintln!(
            "Native PSEC allowed worktree writes and snapshot reads, and denied the canaries."
        );
        assert_eq!(super::wait_exit(&child.process).unwrap(), 0);
        assert!(work.join("ok.txt").is_file());
        std::fs::remove_file(work.join("ok.txt")).unwrap();
    }
    let failed = super::spawn_program_with_policy(
        &cmd,
        &args,
        &work,
        false,
        Some(&env),
        Some(policy(work.join(".env*"))),
    );
    assert!(failed.is_err());
    assert!(!work.join("ok.txt").exists());
}
