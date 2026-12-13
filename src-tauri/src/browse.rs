//! Metadata for the main window's folder and file picker.
use serde::Serialize;
use std::{fs, path::Path, time::UNIX_EPOCH};
use tauri::Webview;

#[derive(Serialize)]
pub struct Place {
    name: String,
    path: String,
    kind: &'static str,
}

#[tauri::command]
pub async fn browse_places(webview: Webview) -> Result<Vec<Place>, String> {
    crate::attach::main_only(&webview)?;
    let mut places = system_places();
    places.extend(crate::store::projects().into_iter().map(|project| Place {
        name: project.name,
        path: project.path,
        kind: "project",
    }));
    Ok(places)
}

#[cfg(not(windows))]
fn system_places() -> Vec<Place> {
    let mut places = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home_path = std::path::PathBuf::from(&home);
        if home_path.is_dir() {
            places.push(Place { name: "Home".into(), path: home.clone(), kind: "home" });
            for (sub, name, kind) in [
                ("Desktop", "Desktop", "desktop"),
                ("Documents", "Documents", "documents"),
                ("Downloads", "Downloads", "downloads"),
                ("Pictures", "Pictures", "pictures"),
            ] {
                let p = home_path.join(sub);
                if p.is_dir() {
                    places.push(Place { name: name.into(), path: p.to_string_lossy().into(), kind });
                }
            }
        }
    }
    places.push(Place { name: "/".into(), path: "/".into(), kind: "drive" });
    places
}

#[cfg(windows)]
fn system_places() -> Vec<Place> {
    use windows::{
        core::PCWSTR,
        Win32::{
            Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives},
            System::Com::CoTaskMemFree,
            UI::Shell::{
                FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures,
                FOLDERID_Profile, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
            },
        },
    };
    let mut places = Vec::new();
    let drives = unsafe { GetLogicalDrives() };
    for (index, letter) in (b'A'..=b'Z').enumerate() {
        if drives & (1 << index) == 0 {
            continue;
        }
        let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
        // DRIVE_FIXED
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == 3 {
            let path = format!("{}:\\", char::from(letter));
            if Path::new(&path).is_dir() {
                places.push(Place {
                    name: format!("{}:", char::from(letter)),
                    path,
                    kind: "drive",
                });
            }
        }
    }
    for (folder, name, kind) in [
        (FOLDERID_Profile, "Home", "home"),
        (FOLDERID_Desktop, "Desktop", "desktop"),
        (FOLDERID_Documents, "Documents", "documents"),
        (FOLDERID_Downloads, "Downloads", "downloads"),
        (FOLDERID_Pictures, "Pictures", "pictures"),
    ] {
        if let Ok(raw) = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None) } {
            let path = unsafe { raw.to_string() };
            unsafe { CoTaskMemFree(Some(raw.0.cast())) };
            if let Ok(path) = path {
                places.push(Place {
                    name: name.into(),
                    path,
                    kind,
                });
            }
        }
    }
    places
}

#[derive(Serialize)]
struct Entry {
    name: String,
    dir: bool,
    size: Option<u64>,
    modified: Option<u64>,
}

#[derive(Serialize)]
pub struct Listing {
    path: String,
    parent: Option<String>,
    entries: Vec<Entry>,
    truncated: bool,
}

pub fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(&path).into()
}

fn list(path: &Path, files: bool) -> std::io::Result<Listing> {
    const LIMIT: usize = 5_000;
    let path = path.canonicalize()?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for child in fs::read_dir(&path)? {
        let child = child?;
        let Ok(name) = child.file_name().into_string() else {
            continue;
        };
        #[cfg(not(windows))]
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = child.metadata() else { continue };
        #[cfg(windows)]
        let dir = {
            use std::os::windows::fs::MetadataExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
            };
            let attrs = meta.file_attributes();
            if attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 {
                continue;
            }
            let dir = meta.is_dir();
            if !dir && (!files || !meta.is_file()) {
                continue;
            }
            if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                && (!dir || crate::tools::check_link(&child.path(), &meta).is_err())
            {
                continue;
            }
            dir
        };
        #[cfg(not(windows))]
        let dir = {
            if meta.file_type().is_symlink() {
                continue;
            }
            let dir = meta.is_dir();
            if !dir && (!files || !meta.is_file()) {
                continue;
            }
            dir
        };
        if entries.len() == LIMIT {
            truncated = true;
            break;
        }
        entries.push(Entry {
            name,
            dir,
            size: (!dir).then_some(meta.len()),
            modified: meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|duration| duration.as_millis().try_into().ok()),
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.dir, entry.name.to_lowercase()));
    Ok(Listing {
        path: display_path(&path),
        parent: path.parent().map(display_path),
        entries,
        truncated,
    })
}

#[tauri::command]
pub async fn browse_list(webview: Webview, path: String, files: bool) -> Result<Listing, String> {
    crate::attach::main_only(&webview)?;
    list(Path::new(&path), files).map_err(|_| "This folder could not be opened.".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN},
    };

    #[test]
    fn lists_folders_first_and_filters_files_and_hidden_entries() {
        let root =
            std::env::temp_dir().join(format!("progravity-browse-{}", crate::store::new_id()));
        fs::create_dir(&root).unwrap();
        for name in ["Zoo", "apple", "hidden"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let hidden: Vec<_> = root
            .join("hidden")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        unsafe { SetFileAttributesW(PCWSTR(hidden.as_ptr()), FILE_ATTRIBUTE_HIDDEN) }.unwrap();
        fs::write(root.join("aardvark.txt"), b"hello").unwrap();
        let all = list(&root, true);
        let folders = list(&root, false);
        let missing = list(&root.join("missing"), true);
        fs::remove_dir_all(root).unwrap();
        let all = all.unwrap();
        let names = |listing: Listing| {
            listing
                .entries
                .into_iter()
                .map(|e| e.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(all.entries[2].size, Some(5));
        assert!(!all.path.starts_with(r"\\?\"));
        assert_eq!(names(all), ["apple", "Zoo", "aardvark.txt"]);
        assert_eq!(names(folders.unwrap()), ["apple", "Zoo"]);
        assert!(missing.is_err());
    }
}
