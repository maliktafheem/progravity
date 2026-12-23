//! What command and tool output must not carry to Google, and what stands in for it. Lines stay
//! whole, so Gemini still sees where a test failed and copies code as it is.
use regex::Regex;
use std::{path::Path, sync::LazyLock};

/// The project folder becomes `.`, the user's folder `~`, another user's `[home]`, and an email, the
/// Google name or the account name of the computer `[account]`.
pub(super) struct Scrub {
    windows: bool,
    paths: Vec<(String, &'static str)>,
    /// Emails, the Google name and the account name, hidden wherever they stand as a word.
    private: Vec<String>,
    /// An account name that is also an ordinary word (`test`, `admin`): hiding it everywhere would
    /// spoil the output, so it is hidden only where it can only be the account.
    named: Option<Regex>,
}

impl Scrub {
    /// `domains` are the names that can stand before the account name, as in `DESKTOP-1\alice`.
    pub(super) fn new(windows: bool, project: &Path, home: Option<&Path>, accounts: &[String], user: Option<&str>, domains: &[String]) -> Self {
        let mut paths = Vec::new();
        for (path, with) in [(Some(project), "."), (home, "~")] {
            let Some(path) = path else { continue };
            let display = crate::browse::display_path(path);
            let text = display.trim_end_matches(['\\', '/']).to_ascii_lowercase();
            if text.len() < 4 { continue; } // never a bare drive
            let verbatim = match text.strip_prefix(r"\\") {
                Some(unc) => format!(r"\\?\unc\{unc}"),
                None => format!(r"\\?\{text}"),
            };
            paths.push((verbatim.replace('/', "\\"), with));
            paths.push((verbatim.replace('\\', "/"), with));
            paths.push((text.replace('/', "\\"), with));
            paths.push((text.replace('\\', "/"), with));
        }
        let folder = home.map(crate::browse::display_path);
        let folder = folder.as_deref().and_then(|home| home.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next());
        let (ordinary, own): (Vec<_>, Vec<_>) = user.into_iter().chain(folder).filter(|name| !name.is_empty())
            .map(str::to_lowercase).partition(|name| ordinary_word(name));
        let any = |names: Vec<&str>| names.into_iter().map(regex::escape).collect::<Vec<_>>().join("|");
        let named = (!ordinary.is_empty()).then(|| {
            let domains = domains.iter().map(String::as_str).filter(|domain| !domain.is_empty()).chain(["AzureAD"]).collect();
            Regex::new(&format!(r"(?i)\b((?:{})\\+)(?:{})\b", any(domains), any(ordinary.iter().map(String::as_str).collect())))
                .expect("escaped names")
        });
        let private = accounts.iter().map(|value| value.to_lowercase()).chain(own).filter(|value| !value.is_empty()).collect();
        Self { windows, paths, private, named }
    }

    /// For text that is saved: also without lines that hold a key, a token or a password.
    pub(super) fn text(&self, text: &str) -> String {
        let mut private_key = false;
        text.split_inclusive('\n').map(|line| self.record_line(line, &mut private_key)).collect()
    }

    pub(super) fn record_line(&self, line: &str, private_key: &mut bool) -> String {
        let lower = line.to_ascii_lowercase();
        if lower.contains("-----begin ") && lower.contains("private key-----") { *private_key = true; }
        if *private_key {
            if lower.contains("-----end ") && lower.contains("private key-----") { *private_key = false; }
            return hidden_line(line, "[A line with credentials was left out]");
        }
        // Saved history only: Gemini's live output keeps such lines (`token: string` in a grep is code).
        static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:\b(?:authorization|cookie|set-cookie|(?:[a-z0-9_]+_)?(?:api[_-]?key|token|secret|password))\s*['\x22]?\s*[:=]\s*\S|\bbearer\s+[a-z0-9._~+/=-]{8,}|\b(?:gh[pousr]_|github_pat_|AIza|sk-|ya29\.)[a-z0-9_-]{12,}|\beyJ[a-z0-9_-]+\.[a-z0-9_-]+\.[a-z0-9_-]+)").unwrap()
        });
        if CREDENTIAL.is_match(line) { return hidden_line(line, "[A line with credentials was left out]"); }
        self.line(line)
    }

    pub(super) fn line(&self, line: &str) -> String {
        let mut line = strip_controls(line);
        for (path, with) in &self.paths { line = replace_whole(&line, path, with, path_ends); }
        // Another user's folder. On Windows it needs its drive (`/c/` in Git Bash, `/mnt/c/` in WSL),
        // so the web routes `/users/123` and `/home/x` stay. A name with spaces ends at a separator.
        static WINDOWS: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!(
            r#"(?i)(^|[^a-z0-9])(?:[a-z][:$][\\/]+|/(?:mnt/|cygdrive/)?[a-z]/)(?:users|documents and settings)[\\/]+"#,
            r#"(?:[^\\/"'\s:*?<>|]+([\\/])|[^\\/"'\r\n:*?<>|]{1,64}(\\)|[\p{L}.-]+(?: [\p{L}.-]+){1,2}(/)|[^\\/"'\s:*?<>|,;)\]]+)"#)).unwrap());
        static UNIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(^|[^A-Za-z0-9])/(?:home|Users)/[^/"'\s:;,)\]]+"#).unwrap());
        let folders: &Regex = if self.windows { &WINDOWS } else { &UNIX };
        if let std::borrow::Cow::Owned(redacted) = folders.replace_all(&line, "${1}[home]${2}${3}${4}") { line = redacted; }
        for value in &self.private { line = replace_whole(&line, value, "[account]", word_ends); }
        if let Some(named) = &self.named { line = named.replace_all(&line, "${1}[account]").into_owned(); }
        // A name with non-ASCII capitals that ASCII matching missed: leave the line out.
        let lower = line.to_lowercase();
        if self.private.iter().any(|value| !value.is_ascii() && find_whole(&lower, value, 0, word_ends).is_some()) {
            return hidden_line(&line, "[A line with account details was left out]");
        }
        // Other absolute paths stay (C:\Program Files\…, URLs): the user name, the one private part a
        // path can hold, is already replaced above.
        line
    }

    /// For output of programs the app does not know (typed `!` commands, MCP servers): saved text,
    /// and also without lines that hold a session key or an absolute path.
    pub(super) fn private_text(&self, text: &str) -> String {
        self.text(text).split_inclusive('\n').map(|line| {
            let lower = line.to_ascii_lowercase();
            if ["sapisid", "__secure-", "d2zjae", "snlmoe", "qkiaye", "ylro7b",
                "pi9wob", "fdrfje", "gsessionid"].iter().any(|key| lower.contains(key)) {
                hidden_line(line, "[A line with session data was left out]")
            } else if self.absolute_path(line) {
                hidden_line(line, "[A line with an absolute path was left out]")
            } else {
                line.to_owned()
            }
        }).collect()
    }

    /// A path from a drive or a network share, or on Unix from a folder of the system. A `// comment`
    /// and a web route (`/api/x`) are neither.
    fn absolute_path(&self, line: &str) -> bool {
        static WINDOWS: LazyLock<Regex> = LazyLock::new(|| Regex::new(
            r"(?i)(?:^|[^a-z0-9])[a-z]:[\\/]|(?:^|[^\\a-z0-9\]~.])\\{2,4}(?:[?.]\\{1,2}[a-z][a-z:]|[a-z0-9][a-z0-9._-]+\\{1,2}[a-z0-9])").unwrap());
        static UNIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!(
            r#"(?:^|[\s'"\[(=:,])/(?:bin|boot|dev|etc|home|lib|lib64|media|mnt|nix|opt|private|proc|root|run|sbin|snap|srv|sys|tmp|usr|var"#,
            r#"|Applications|Library|System|Users|Volumes)(?:$|[/\s'"\]),:;])"#)).unwrap());
        WINDOWS.is_match(line) || (!self.windows && UNIX.is_match(line))
    }
}

/// Whether hiding this account name everywhere would spoil ordinary output.
fn ordinary_word(name: &str) -> bool {
    const WORDS: &[&str] = &["account", "admin", "administrator", "agent", "android", "apple", "apps", "backup", "base", "build", "builder", "case",
        "client", "code", "coder", "computer", "core", "data", "default", "demo", "desktop", "developer", "devel", "docker", "example", "game",
        "github", "gitlab", "grant", "guest", "home", "host", "info", "java", "jenkins", "laptop", "linux", "local", "localhost", "login",
        "main", "manager", "mark", "master", "media", "microsoft", "model", "name", "node", "none", "null", "office", "owner", "page", "print",
        "project", "projects", "public", "python", "root", "ruby", "runner", "runneradmin", "rust", "school", "server", "service", "shell",
        "source", "space", "staff", "student", "studio", "support", "system", "teacher", "team", "temp", "terminal", "test", "tester", "testing", "tests",
        "type", "ubuntu", "user", "username", "users", "vagrant", "value", "version", "will", "windows", "work", "worker", "workspace"];
    name.chars().count() <= 3 || WORDS.contains(&name)
}

pub(super) fn hidden_line(line: &str, message: &str) -> String {
    format!("{message}{}", if line.ends_with('\n') { "\n" } else { "" })
}

/// Whether a match with this text before and after it is a word of its own.
fn word_ends(before: &str, after: &str, _: &str) -> bool {
    !before.ends_with(char::is_alphanumeric) && !after.starts_with(char::is_alphanumeric)
}

/// Whether a folder's path ends where it was found: `C:\app` is not in `C:\app-old`. A path of one
/// name (`/root`) must also start there, or `src/root` would hold it.
fn path_ends(before: &str, after: &str, path: &str) -> bool {
    let mut next = after.chars();
    let ends = match next.next() {
        Some('.') => !next.next().is_some_and(char::is_alphanumeric),
        Some(c) => !c.is_alphanumeric() && !matches!(c, '_' | '-'),
        None => true,
    };
    let one_name = path.starts_with(['/', '\\']) && !path[1..].contains(['/', '\\']);
    ends && !(one_name && before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '*' | ')' | ']' | '}')))
}

fn find_whole(hay: &str, needle: &str, mut at: usize, ends: fn(&str, &str, &str) -> bool) -> Option<usize> {
    while let Some(i) = hay[at..].find(needle).map(|i| i + at) {
        if ends(&hay[..i], &hay[i + needle.len()..], needle) { return Some(i); }
        at = i + needle.chars().next()?.len_utf8();
    }
    None
}

/// Case-insensitive for ASCII letters, as Windows paths are; byte offsets stay valid because only
/// ASCII bytes change case.
fn replace_whole(hay: &str, needle: &str, with: &str, ends: fn(&str, &str, &str) -> bool) -> String {
    let lower = hay.to_ascii_lowercase();
    let mut out = String::with_capacity(hay.len());
    let mut at = 0;
    while let Some(i) = find_whole(&lower, needle, at, ends) {
        out.push_str(&hay[at..i]);
        out.push_str(with);
        at = i + needle.len();
    }
    out.push_str(&hay[at..]);
    out
}

/// Terminal colour and cursor codes and other control characters, removed (tab and line ends stay).
pub(super) fn strip_controls(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => { chars.next(); for c in chars.by_ref() { if ('\x40'..='\x7e').contains(&c) { break; } } }
                Some(']') => { chars.next(); while let Some(c) = chars.next() { if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) { break; } } }
                _ => { chars.next(); }
            }
        } else if !c.is_control() || matches!(c, '\t' | '\r' | '\n') {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn windows(user: &str) -> Scrub {
        Scrub::new(true, Path::new(&format!(r"\\?\C:\Users\{user}\project")), Some(Path::new(&format!(r"C:\Users\{user}"))),
            &["alice@example.com".into(), "Alice Example".into()], Some(user), &["DESKTOP-1".into()])
    }

    #[test]
    fn code_and_web_routes_stay_as_they_are() {
        for user in ["ali", "alina", "test"] {
            let scrub = windows(user);
            for kept in [
                "src/initialize.ts:3: validateUser(alinaeon)", "running 5 tests", "test result: ok. 5 passed", "GET /users/123 200 OK in 5ms",
                r#"router.get("/users/:id", h)"#, "GET /home/settings 200", "  -> Local: http://localhost:5180/users/9", r"tests\test.rs", r"src\test",
                r"D:\cache\file", r"C:\Program Files\nodejs\node.exe", "// a comment", "a = b // c",
            ] {
                assert_eq!(scrub.line(kept), kept, "{user}");
            }
        }
    }

    #[test]
    fn the_account_its_folder_and_its_email_stay_hidden() {
        for user in ["ali", "alina", "test", "Jane Doe"] {
            let scrub = windows(user);
            for (line, shown) in [
                (format!(r"C:\Users\{user}\PROJECT\x.js:5"), r".\x.js:5"), (format!(r"\\?\C:\Users\{user}\project\x.rs"), r".\x.rs"),
                (format!("c:/users/{user}/other/y.js"), "~/other/y.js"), (format!(r"C:\Users\{user}\project-old\a"), r"~\project-old\a"),
                (format!(r"desktop-1\{user}"), r"desktop-1\[account]"), (r"C:\Users\Bob\file".into(), r"[home]\file"),
                (r"C:\Users\Bob Ross\file".into(), r"[home]\file"), (r"C:\Users\Bob: denied".into(), "[home]: denied"),
                (r"at C:\\Users\\Bob\\file".into(), r"at [home]\\file"), ("/c/Users/Bob/file".into(), "[home]/file"),
                ("mail ALICE@example.com now".into(), "mail [account] now"), ("by Alice Example.".into(), "by [account]."),
            ] {
                assert_eq!(scrub.line(&line), shown, "{user}");
            }
        }
        // A name of its own is hidden wherever it stands as a word; an ordinary word is not.
        assert_eq!(windows("alina").line("owner: Alina, alina_backup"), "owner: [account], [account]_backup");
        assert_eq!(windows("test").line(r"src\users\test.ts \\pc\C$\Users\test\a"), r"src\users\test.ts \\pc\[home]\a");
        let scrub = windows("José");
        assert_eq!(scrub.line("josé did it"), "[account] did it");
        assert_eq!(scrub.line("JOSÉ did it\n"), "[A line with account details was left out]\n");
    }

    #[test]
    fn unix_homes_stay_hidden() {
        let scrub = Scrub::new(false, Path::new("/home/test/project"), Some(Path::new("/home/test")), &[], Some("test"), &[]);
        for (line, shown) in [("/home/test/project/a.rs", "./a.rs"), ("cc -I/home/test/include", "cc -I~/include"), ("cd /home/bob/x", "cd [home]/x"),
            ("GET /users/123 200", "GET /users/123 200"), ("running 5 tests", "running 5 tests")]
        {
            assert_eq!(scrub.line(line), shown);
        }
        let root = Scrub::new(false, Path::new("/srv/app"), Some(Path::new("/root")), &[], Some("root"), &[]);
        assert_eq!(root.line("src/root/a.rs /root/.bashrc root"), "src/root/a.rs ~/.bashrc root");
        assert_eq!(root.private_text("see /etc/passwd\nGET /api/x\n"), "[A line with an absolute path was left out]\nGET /api/x\n");
    }

    #[test]
    fn unknown_programs_lose_only_lines_with_real_absolute_paths() {
        let scrub = windows("alina");
        let kept = "// comment\n/api/x 200\n  //! docs\nlet re = \"^\\\\d+\\\\.\\\\d+$\";\n.\\src\\a.ts\nhttps://example.com/a\n";
        assert_eq!(scrub.private_text(kept), kept);
        assert_eq!(scrub.private_text(r"C:\Users\alina\project\a.ts:3"), r".\a.ts:3");
        for left_out in [r"D:\work\a", "d:/work/a", r"\\server\share\a", r#"{"p":"\\\\server\\share"}"#, r"\\?\Volume{1}\a"] {
            assert_eq!(scrub.private_text(left_out), "[A line with an absolute path was left out]", "{left_out}");
        }
        assert_eq!(scrub.private_text("SAPISID=x"), "[A line with session data was left out]");
    }
}
