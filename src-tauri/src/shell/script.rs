//! What a command gets beside its own text: PowerShell's text encoding and its real exit code. Text
//! files and programs here speak UTF-8; without this, PowerShell 5.1 writes UTF-16 with `>`, reads
//! and writes other files in the old Windows code page, and puts a byte order mark before text piped
//! to a program.

/// Settings for programs that speak another encoding or wait for an answer nobody can give. One
/// that the user has set stays as it is.
const DEFAULTS: &[(&str, &str)] = &[
    ("PYTHONIOENCODING", "utf-8"),
    // A sign-in, a missing `-m` or a rebase message then fails or goes on at once. `:` is Git's own
    // word for no editor.
    ("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never"), ("GH_PROMPT_DISABLED", "1"), ("GIT_EDITOR", ":"),
];

pub(super) fn missing_defaults(set: impl Fn(&str) -> bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    DEFAULTS.iter().copied().filter(move |(name, _)| !set(name))
}

/// The script PowerShell runs for a command; `old` is Windows PowerShell 5.1.
#[cfg(any(windows, test))]
pub(super) fn powershell(cmd: &str, old: bool) -> String {
    const UTF8: &str = "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $OutputEncoding=[Text.UTF8Encoding]::new($false); ";
    // 5.1 has no UTF-8 without a byte order mark for files; PowerShell 7 needs none of this.
    const FILES: &str = "$PSDefaultParameterValues=@{'Out-File:Encoding'='utf8';'Set-Content:Encoding'='utf8';'Add-Content:Encoding'='utf8';'Get-Content:Encoding'='utf8'}; ";
    // PowerShell itself reports only 0 or 1, from `$?`. After a program failed, its own code says more
    // (cargo's 101). 5.1 also turns `$?` false when `2>&1` meets error output of a program that
    // succeeded; the last error is then that output (a RemoteException), so the code is 0. The session
    // ends by itself after this, since `exit` would lose a table that is still being laid out.
    //
    // It may not change what the command means, however that ends. The new line ends a comment, `--%`
    // and a here-string; `;` ends a line continued with a backtick and refuses what is unfinished (`a,`
    // or `a |`), as the end of the text did. An open quote, bracket or comment stays open, because
    // nothing here has a quote, `#>` or an unpaired bracket.
    const EXIT: &str = "\n;if (!$?) { $host.SetShouldExit($(if ($LASTEXITCODE) { $LASTEXITCODE } elseif ($error.Count -and $error[0].Exception -is [Management.Automation.RemoteException]) { 0 } else { 1 })) }";
    format!("{UTF8}{}$global:LASTEXITCODE=0\n{cmd}{EXIT}", if old { FILES } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_of_the_user_wins() {
        assert!(missing_defaults(|_| false).any(|(name, value)| (name, value) == ("PYTHONIOENCODING", "utf-8")));
        assert!(!missing_defaults(|name| name == "PYTHONIOENCODING").any(|(name, _)| name == "PYTHONIOENCODING"));
    }

    #[tokio::test]
    async fn git_does_not_wait_for_an_editor() {
        let dir = crate::test_dir::test_dir();
        let cmd = "git init -q; git -c user.name=a -c user.email=a@example.com -c core.editor='sleep 30' commit --allow-empty";
        let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let result = crate::shell::capture_script(cmd, dir.path(), Vec::new(), end, 4096).await.unwrap();
        assert_eq!(result.exit_code, Some(1), "{}", result.stderr);
        assert!(result.stderr.contains("empty commit message"), "{}", result.stderr);
    }

    #[test]
    fn only_the_old_powershell_gets_file_encodings_and_the_command_stays_whole() {
        let cmd = "git log --format='%h' # last";
        for old in [true, false] {
            let script = powershell(cmd, old);
            assert_eq!(script.lines().nth(1), Some(cmd));
            assert_eq!(script.contains("Set-Content:Encoding"), old);
        }
        // The end cannot close anything the command left open, or be read as a part of it.
        let script = powershell("", true);
        let end = script.split_once("\n\n;").unwrap().1;
        assert!(!end.contains(['\'', '"', '#', '\u{60}', '\n']));
        for (open, close) in [('(', ')'), ('{', '}'), ('[', ']')] {
            let mut depth = 0;
            for c in end.chars() {
                if c == open { depth += 1; } else if c == close { depth -= 1; }
                assert!(depth >= 0, "{end}");
            }
            assert_eq!(depth, 0, "{end}");
        }
    }
}
