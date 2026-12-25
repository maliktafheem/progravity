//! The PATH a new command or terminal gets on Windows. The app keeps the environment it started with
//! for days in the tray, so a program installed since then (Node, Git) was "not recognized" until it
//! was quit. Folders that the user's or the machine's saved PATH has gained are added at the end; the
//! rest stays as it is, in its order.

/// The longest value Windows keeps in one variable is 32,767 characters.
const MOST: usize = 32_000;

/// The folders of `saved` that `current` lacks, each once, as text to append.
fn gained(current: &str, saved: &[String]) -> String {
    let plain = |folder: &str| folder.trim().trim_matches('"').trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    let mut known: std::collections::HashSet<_> = current.split(';').map(plain).collect();
    let mut added = String::new();
    for folder in saved.iter().flat_map(|path| path.split(';')).map(str::trim) {
        let name = plain(folder);
        // Only whole paths: a relative one would mean the project's own folder, and one with a
        // variable Windows did not know here leads nowhere.
        let absolute = name.as_bytes().get(1..3) == Some(br":\") || name.starts_with(r"\\") || (name.len() == 2 && name.ends_with(':'));
        if absolute && !name.contains('%') && current.len() + added.len() + folder.len() < MOST && known.insert(name) {
            added.push(';');
            added.push_str(folder);
        }
    }
    added
}

#[cfg(windows)]
pub(crate) fn refresh(vars: &mut [(std::ffi::OsString, std::ffi::OsString)]) {
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    type UserPathCache = Option<(Instant, Vec<String>)>;
    static CACHE: LazyLock<Mutex<UserPathCache>> = LazyLock::new(|| Mutex::new(None));
    let Some((_, path)) = vars.iter_mut().find(|(name, _)| name.eq_ignore_ascii_case("PATH")) else { return };
    let saved = {
        let mut cache = CACHE.lock().unwrap();
        if let Some((at, entries)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(30) {
                entries.clone()
            } else {
                let fresh: Vec<_> = [
                    (HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
                    (HKEY_CURRENT_USER, "Environment"),
                ].into_iter().filter_map(|(root, key)| saved(root, key)).collect();
                *cache = Some((Instant::now(), fresh.clone()));
                fresh
            }
        } else {
            let fresh: Vec<_> = [
                (HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
                (HKEY_CURRENT_USER, "Environment"),
            ].into_iter().filter_map(|(root, key)| saved(root, key)).collect();
            *cache = Some((Instant::now(), fresh.clone()));
            fresh
        }
    };
    let added = gained(&path.to_string_lossy(), &saved);
    path.push(added);
}

/// `Path` under a registry key, with its variables filled in by Windows.
#[cfg(windows)]
fn saved(root: windows::Win32::System::Registry::HKEY, key: &str) -> Option<String> {
    use windows::{core::{w, HSTRING}, Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ}};
    let mut value = vec![0u16; 32_768];
    let mut bytes = (value.len() * 2) as u32;
    // An expandable value counts as REG_SZ here, because it arrives expanded.
    let read = unsafe {
        RegGetValueW(root, &HSTRING::from(key), w!("Path"), RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut bytes))
    };
    if read.is_err() { return None; }
    let end = value.iter().position(|&unit| unit == 0)?;
    String::from_utf16(&value[..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_whole_folders_are_added_at_the_end() {
        let current = r#"C:\Windows\system32;C:\Program Files\Git\cmd\;"D:\tools";"#;
        let saved = |paths: &[&str]| gained(current, &paths.iter().map(|p| p.to_string()).collect::<Vec<_>>());
        assert_eq!(saved(&[r"c:\windows\System32\;C:/Program Files/Git/cmd;D:\tools"]), "", "the same folders");
        assert_eq!(saved(&[r"C:\Windows\system32; C:\Program Files\nodejs\ ", r"C:\Program Files\nodejs;C:\Users\me\AppData\Roaming\npm"]),
            r";C:\Program Files\nodejs\;C:\Users\me\AppData\Roaming\npm");
        assert_eq!(saved(&[r".;bin;;\tools;%NVM_HOME%;C:\%LATER%\bin", r"\\server\bin;E:\"]), r";\\server\bin;E:\");
        assert_eq!(gained(&"x".repeat(MOST), &[r"C:\new".into()]), "", "never past what Windows keeps");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_missing_from_the_app_s_path_comes_back_from_the_saved_one() {
        let mut vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![("Path".into(), r"C:\only".into()), ("OTHER".into(), "x".into())];
        refresh(&mut vars);
        let path = vars[0].1.to_string_lossy().to_lowercase();
        assert!(path.starts_with(r"c:\only;") && path.contains(r"\system32"), "{path}");
        assert_eq!(vars[1].1, "x");
    }
}
