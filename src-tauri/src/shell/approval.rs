/// Auto's ask list handles visible command names and simple command chains. A script or
/// executable on disk can still do anything the user can do.
pub(crate) fn command_needs_approval(command: &str) -> bool {
    parse_segments(command, false).is_none_or(|segments| segments.iter().any(|s| segment_needs_approval(s)))
}

/// The commands of a line as Auto reads them, or None for one it cannot read (which then asks).
pub(crate) fn visible_segments(command: &str) -> Option<Vec<Vec<String>>> {
    parse_segments(command, false)
}

pub(crate) fn command_segments(command: &str) -> Option<Vec<Vec<String>>> {
    parse_segments(command, true)
}

fn parse_segments(command: &str, strict: bool) -> Option<Vec<Vec<String>>> {
    if command.len() > 32 * 1024 || (strict && command.chars().any(char::is_control)) {
        return None;
    }
    let mut segments = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut closed_quote = false;
    let mut guards = 0;
    let mut after_semicolon = false;
    let mut body_has_command = false;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if matches!(c, '\u{2013}'..='\u{2015}' | '\u{2018}'..='\u{201e}') {
            return None;
        }
        if let Some(end) = quote {
            if c == end {
                quote = None;
                closed_quote = true;
            } else if (strict || end == '"') && matches!(c, '$' | '`') {
                return None;
            } else {
                word.push(c);
            }
            continue;
        }
        // PowerShell 5.1 uses `a; if ($?) { b }` for a successful-command chain.
        if let (true, 'i', Some(body)) = (after_semicolon, c, chars.as_str().strip_prefix("f ($?) {")) {
            if strict { return None; }
            guards += 1;
            body_has_command = false;
            after_semicolon = false;
            chars = body.chars();
            continue;
        }
        if !matches!(c, ' ' | '\t') {
            after_semicolon = false;
        }
        match c {
            '\'' | '"' if word.is_empty() && !closed_quote => quote = Some(c),
            ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&' => {
                if closed_quote || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                    closed_quote = false;
                }
                if matches!(c, '\n' | '\r' | ';' | '|' | '&') {
                    if matches!(c, '&' | '|') {
                        if let Some(rest) = chars.as_str().strip_prefix(c) {
                            chars = rest.chars();
                        } else if c == '&' {
                            return None;
                        }
                    }
                    after_semicolon = c == ';' && !words.is_empty();
                    body_has_command |= !words.is_empty();
                    if !words.is_empty() { segments.push(std::mem::take(&mut words)); }
                }
            }
            '}' if guards > 0 => {
                if closed_quote || !word.is_empty() {
                    words.push(word);
                }
                // Every open guard must close at the end of the chain, with no other syntax.
                let mut closes = 1;
                for c in chars {
                    match c {
                        '}' => closes += 1,
                        ' ' | '\t' | '\r' | '\n' => {}
                        _ => return None,
                    }
                }
                if closes != guards || (!body_has_command && words.is_empty()) { return None; }
                if !words.is_empty() { segments.push(words); }
                return Some(segments);
            }
            // `2>&1` only joins error output to normal output; it writes no file. Exactly that token.
            '>' if !strict && word == "2" && !closed_quote && chars.as_str().strip_prefix("&1").is_some_and(|rest| {
                rest.chars().next().is_none_or(|n| matches!(n, ' ' | '\t' | '\r' | '\n' | ';' | '|' | '}'))
            }) => {
                word.clear();
                chars = chars.as_str()[2..].chars();
            }
            // Expansion, script blocks, splats, comments, redirection and ambiguous quoting ask.
            '$' | '`' | '(' | ')' | '{' | '}' | '@' | '#' | '<' | '>' | '\'' | '"' => return None,
            _ if closed_quote || c.is_control() || c.is_whitespace() => return None,
            _ => word.push(c),
        }
    }
    if quote.is_some() || guards != 0 {
        return None;
    }
    if closed_quote || !word.is_empty() {
        words.push(word);
    }
    if !words.is_empty() { segments.push(words); }
    if strict && segments.iter().flatten().any(|word| word == "--%") { return None; }
    Some(segments)
}

pub(crate) fn executable_name(head: &str) -> String {
    let name = head
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(head)
        .to_ascii_lowercase();
    name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".cmd"))
        .or_else(|| name.strip_suffix(".bat"))
        .unwrap_or(&name).to_owned()
}

pub(crate) fn shell_wrapper(name: &str) -> bool {
    matches!(name, "." | "iex" | "invoke-expression" | "icm" | "invoke-command" | "start-process"
        | "start" | "saps" | "cmd" | "pwsh" | "powershell" | "wsl" | "bash" | "sh" | "call"
        | "for" | "if" | "switch" | "while" | "do" | "function" | "trap" | "foreach-object"
        | "%" | "foreach" | "env" | "sudo" | "doas" | "runas" | "npx" | "pnpx" | "bunx" | "eval" | "parallel")
}

/// Only a literal invocation with a known read-only verb. No shell syntax, paths, expansions or nested wrappers.
pub(crate) fn plain_inner(words: &[String]) -> Option<&[String]> {
    let (head, args) = words.split_first()?;
    if head.contains(['/', '\\', ':']) { return None; }
    let inner = match executable_name(head).as_str() {
        "cmd" if args.first()?.eq_ignore_ascii_case("/c") => &args[1..],
        "powershell" | "pwsh" => {
            let args = if args.first()?.eq_ignore_ascii_case("-noprofile") { &args[1..] } else { args };
            let (flag, rest) = args.split_first()?;
            if !matches!(flag.to_ascii_lowercase().as_str(), "-command" | "-c") { return None; }
            rest
        }
        "wsl" => args,
        _ => return None,
    };
    match inner {
        [program, verb] if program == "git" && matches!(verb.as_str(), "status" | "--version" | "ls-files") => Some(inner),
        [program, verb] if matches!(program.as_str(), "cargo" | "node" | "python") && verb == "--version" => Some(inner),
        _ => None,
    }
}

pub(crate) fn segment_needs_approval(words: &[String]) -> bool {
    let Some((head, args)) = words.split_first() else { return false };
    let name = executable_name(head);
    if shell_wrapper(&name) { return plain_inner(words).is_none_or(segment_needs_approval); }
    if args.iter().any(|arg| arg == "--%") { return true; }
    if words.iter().any(|arg| owner_path(arg)) { return true; }
    if super::asks::also_asks(words) { return true; }
    // `nohup rm x`, `CI=1 git push`: what counts is the command that starts.
    if super::programs::started(words).is_some_and(|inner| inner.len() < words.len() && segment_needs_approval(inner)) { return true; }
    if super::asks::run_by_find(words).iter().any(|inner| segment_needs_approval(inner)) { return true; }
    match name.as_str() {
        "remove-item" | "clear-content" | "rm" | "del" | "erase" | "rd" | "rmdir" | "ri"
        | "remove" | "clc" | "unlink" | "shred" | "deltree" => true,
        "robocopy" => args.iter().any(|arg| {
            matches!(
                arg.to_ascii_lowercase().as_str(),
                "/purge" | "/mir" | "/mov" | "/move"
            )
        }),
        "install-module"
        | "install-script"
        | "install-package"
        | "install-psresource"
        | "install-packageprovider"
        | "add-appxpackage"
        | "add-appxprovisionedpackage"
        | "apt"
        | "apt-get"
        | "dnf"
        | "yum"
        | "msiexec" => true,
        "git" => git_needs_approval(args),
        "npm" if args.iter().any(|arg| matches!(arg.to_ascii_lowercase().as_str(), "rm" | "un" | "unlink" | "r")) => true,
        "winget" if args.iter().any(|arg| arg.eq_ignore_ascii_case("import")) => true,
        "winget" | "choco" | "chocolatey" | "scoop" | "npm" | "pnpm" | "yarn" | "bun" | "pip"
        | "pip3" | "pipx" | "uv" | "cargo" | "dotnet" | "brew" => args.iter().any(|arg| {
            matches!(
                arg.to_ascii_lowercase().as_str(),
                "install"
                    | "i"
                    | "add"
                    | "ci"
                    | "upgrade"
                    | "update"
                    | "uninstall"
                    | "remove"
                    | "reinstall"
                    | "up"
                    | "global"
                    | "exec"
                    | "dlx"
            )
        }),
        "py" | "python" | "python3" | "node" | "ruby" | "perl" => args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "-c" | "-e" | "-m" | "-eval" | "--eval" | "-p" | "--print"
            ) || arg.starts_with("--eval=")
        }),
        // A quoted executable name is opaque to this scanner if it contains arguments.
        _ => head.is_empty() || name.chars().any(char::is_whitespace),
    }
}

/// A path whose change outlasts Auto, or a secret: the app's own folder (global hooks and MCP
/// servers run in every later chat), hook and MCP settings, `.agents/ignore`, Git's folder and
/// `.env` files (security review 2026-12-13). Matched by path
/// component, so `.gitignore`, `.github` and `.env.example` stay free.
pub(super) fn owner_path(arg: &str) -> bool {
    let arg = arg.to_ascii_lowercase();
    let parts: Vec<&str> = arg.split(['/', '\\']).collect();
    parts.iter().any(|p| {
        matches!(*p, ".progravity" | ".git" | "hooks.json" | "mcp.json" | ".env")
            || (p.starts_with(".env.") && !matches!(*p, ".env.example" | ".env.sample" | ".env.template"))
    }) || parts.windows(2).any(|w| w == [".agents", "ignore"])
}

pub(crate) fn git_command_args(mut args: &[String]) -> &[String] {
    // Skip only global options whose meaning is known. Options such as -c can change
    // which executable Git will run. Unknown subcommands can be aliases or helpers.
    while let Some((head, rest)) = args.split_first() {
        args = match head.as_str() {
            "--no-pager" | "--paginate" | "-p" => rest,
            "-C" if !rest.is_empty() => &rest[1..],
            _ if head.starts_with("--git-dir=") || head.starts_with("--work-tree=") => rest,
            _ => break,
        };
    }
    args
}

/// Commands whose effects can extend beyond the files of one reply.
/// This does not grant permission. Auto still checks the original command.
pub(crate) fn folder_wide(command: &str) -> bool {
    visible_segments(command).is_none_or(|parts| parts.iter().any(|words| wide(words)))
}

pub(crate) fn wide_action(preview: &serde_json::Value) -> bool {
    let action = &preview["definition"];
    let words: Vec<_> = action["program"].as_str().into_iter().chain(action["args"].as_array()
        .into_iter().flatten().filter_map(|v| v.as_str())).map(str::to_owned).collect();
    wide(&words)
}

fn wide(words: &[String]) -> bool {
    let Some((head, args)) = words.split_first() else { return true };
    let name = executable_name(head);
    let has = |options: &[&str]| args.iter().any(|a| options.iter().any(|o| a.eq_ignore_ascii_case(o)));
    match name.as_str() {
        "git" => {
            let mut args = git_command_args(args);
            while args.len() >= 2 && args[0] == "-c" { args = git_command_args(&args[2..]); }
            if let Some((sub, rest)) = args.split_first() {
                match sub.as_str() {
                    "branch" if rest.is_empty() || rest.iter().any(|a| matches!(a.as_str(), "--show-current" | "--list" | "-a" | "-r")) => return false,
                    "remote" if rest.is_empty() || rest[0] == "-v" || rest[0] == "get-url" => return false,
                    "config" => return git_config_writes(rest),
                    _ => {}
                }
            }
            !matches!(args.first().map(String::as_str), Some("status" | "diff" | "log" | "show" | "grep" | "blame"
                | "ls-files" | "ls-tree" | "rev-parse" | "rev-list" | "describe" | "shortlog" | "cat-file" | "help"))
        }
        "rm" | "del" | "erase" | "remove-item" | "ri" | "rmdir" | "rd" | "mv" | "move" | "move-item" | "mi"
        | "rename-item" | "ren" | "rimraf" | "robocopy" => true,
        "npx" | "pnpx" | "bunx" => wide(args),
        "npm" | "pnpm" | "yarn" | "bun" | "cargo" | "pip" | "pip3" | "uv" | "poetry" | "pipenv" | "dotnet" => {
            has(&["install", "i", "ci", "add", "uninstall", "un", "remove", "rm", "update", "upgrade", "sync",
                "link", "unlink", "prune", "dedupe", "rebuild", "clean", "up"])
                || args.is_empty() && matches!(name.as_str(), "yarn" | "pnpm")
                || has(&["fmt", "format", "format:write", "lint:fix"]) && !has(&["--check", "--verify-no-changes"])
                || has(&["--write", "--fix", "--apply"])
        }
        "python" | "python3" | "py" if has(&["-m"]) => args.iter().position(|s| s == "-m").is_none_or(|i| wide(&args[i+1..])),
        "black" | "isort" | "rustfmt" => !has(&["--check", "--check-only", "--diff"]),
        "ruff" | "deno" => has(&["--fix", "--fix-only"]) || has(&["format", "fmt"]) && !has(&["--check"]),
        "prettier" | "biome" | "eslint" | "stylelint" | "gofmt" | "goimports" | "clang-format" | "sed" =>
            has(&["--write", "--fix", "--apply", "-w", "-i", "--in-place"]),
        "go" => has(&["get", "install", "fmt", "mod", "clean"]),
        // Gemini on Windows often wraps a plain command: judge what runs inside. A script file or anything else
        // the wrapper takes still counts as one that writes.
        "powershell" | "pwsh" | "cmd" => {
            let flag = |a: &String| if name == "cmd" { matches!(a.to_ascii_lowercase().as_str(), "/c" | "/k") }
                else { matches!(a.to_ascii_lowercase().as_str(), "-command" | "-c") };
            match args.iter().position(flag) {
                Some(i) if i + 1 < args.len() => folder_wide(&args[i + 1..].join(" ")),
                _ => true,
            }
        }
        _ => shell_wrapper(&name),
    }
}

#[test]
fn folder_changes_and_checks_have_different_scopes() {
    for cmd in ["git -C repo switch main", "git -c user.name=T commit -am test", "git status && git restore .",
        "git clean -fd", "git cherry-pick abc", "npm.cmd --prefix ui ci", "pnpm -C ui add vite", "yarn", "bun remove x",
        "python -m pip install -r requirements.txt", "cargo add serde", "cargo fmt --all", "npx prettier --write .",
        "ruff check --fix .", "Remove-Item -Recurse src", "mv src lib", "rm -rf build", "echo $unknown", "git 'status",
        "powershell -Command \"git checkout main\"", "cmd /c \"npm install\"", "powershell -File build.ps1", "pwsh"] {
        assert!(folder_wide(cmd), "{cmd}");
    }
    for cmd in ["git branch --show-current", "git -C repo status", "git diff | rg test", "npm --prefix ui run build", "cargo test --locked",
        "cargo fmt --all -- --check", "npx prettier --check .", "pnpm test", "python -m pytest", "Get-Content a.txt",
        "powershell -NoProfile -Command \"Start-Sleep -Seconds 45\"", "cmd /c npm test", "pwsh -c \"cargo test\""] {
        assert!(!folder_wide(cmd), "{cmd}");
    }
}

fn git_needs_approval(args: &[String]) -> bool {
    let args = git_command_args(args);
    let Some((verb, args)) = args.split_first() else {
        return false;
    };
    if args.iter().take_while(|a| *a != "--").any(|a| {
        let flag = a.split('=').next().unwrap_or("");
        flag.starts_with("--") && flag.len() > 2 && ["--output", "--upload-pack", "--open-files-in-pager"]
            .iter().any(|name| name.starts_with(flag))
            || verb == "grep" && a.starts_with('-') && !a.starts_with("--") && a.contains('O')
    }) { return true; }
    match verb.as_str() {
        "reset" => has_git_flag(args, &["--hard", "--merge", "--keep"]),
        "branch" => {
            has_git_flag(args, &["--delete", "--force"])
                || args.iter().any(|a| {
                    // -M and -C rename or copy over a branch that is there.
                    a.starts_with('-') && !a.starts_with("--") && a.contains(['d', 'D', 'f', 'M', 'C'])
                })
        }
        "stash" => args
            .iter()
            .any(|a| matches!(a.as_str(), "drop" | "clear" | "branch" | "pop")),
        "switch" => {
            has_git_flag(
                args,
                &["--discard-changes", "--force", "--force-create", "--orphan"],
            ) || args
                .iter()
                .any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(['f', 'C']))
        }
        "config" => git_config_writes(args),
        "add" | "commit" | "diff" | "fetch" | "grep" | "init" | "log" | "ls-files"
        | "ls-tree" | "merge-base" | "pull" | "remote" | "rev-parse" | "show" | "status"
        | "tag" | "--version" | "--help" => false,
        // Includes checkout (which can restore paths), clean, restore, push and git rm.
        _ => true,
    }
}

/// `git config` that changes a setting (core.fsmonitor or a hook path runs code later); a read
/// such as `git config user.name` or `--get` does not ask.
fn git_config_writes(args: &[String]) -> bool {
    const WRITES: &[&str] = &["--unset", "--unset-all", "--add", "--replace-all", "--edit", "-e", "--rename-section",
        "--remove-section", "set", "unset", "edit", "rename-section", "remove-section"];
    const READS: &[&str] = &["--get", "--get-all", "--get-regexp", "--get-urlmatch", "--list", "-l", "get", "list"];
    if args.iter().any(|a| WRITES.contains(&a.as_str())) { return true; }
    if args.iter().any(|a| READS.contains(&a.as_str())) { return false; }
    args.iter().filter(|a| !a.starts_with('-')).count() >= 2
}

fn has_git_flag(args: &[String], flags: &[&str]) -> bool {
    args.iter()
        .any(|a| a.starts_with("--") && a.len() > 2 && flags.iter().any(|flag| flag.starts_with(a)))
}

#[cfg(test)]
mod tests {
    use super::command_needs_approval;

    #[test]
    fn auto_asks_for_visible_risks_and_unclear_commands() {
        for command in [
            "REMOVE-ITEM -LiteralPath 'temp file'",
            "Microsoft.PowerShell.Management\\Remove-Item scratch",
            "rm scratch",
            "del scratch",
            "erase scratch",
            "rd scratch",
            "rmdir scratch",
            "ri scratch",
            "cmd.exe /d /c del scratch",
            "Write-Output ready; del scratch",
            "Get-ChildItem | Remove-Item",
            "git status && git push",
            "echo ready\ngit clean -fd",
            "git -C 'test repo' --no-pager reset --hard",
            "git reset --har HEAD",
            "git checkout -- scratch",
            "git restore scratch",
            "git branch -D old",
            "git stash drop",
            "git stash clear",
            "git switch --discard-changes main",
            "git switch -fq main",
            "git switch --orphan empty",
            "winget install Example.App",
            "winget import packages.json",
            "choco i example",
            "scoop install example",
            "npm --prefix ./ui i -g example",
            "npm ci",
            "pip install example",
            "cargo install example",
            "Install-Module Example",
            "Install-PSResource Example",
            "py -m pip install example",
            "iex 'Remove-Item scratch'",
            "Invoke-Expression 'example'",
            "pwsh -EncodedCommand ZXhhbXBsZQ==",
            "& { Remove-Item scratch }",
            "Get-ChildItem | ForEach-Object Delete",
            "git -c alias.action=push action",
            "git unknown-alias",
            "git 're'set --hard",
            "echo \"unterminated",
            "echo \"$(Get-Item scratch)\"",
            "echo foo`\nbar",
            "Remove-Item\u{00a0}scratch",
            "echo \"text”; del scratch #\"",
            "robocopy a b /MIR",
            "npm test 2>&1 > out.txt",
            "npm test 2>&12",
            "npm test x2>&1",
            "del scratch 2>&1",
            "npm test 2>&1>out.txt",
            "npm run build; if ($?) { git push }",
            "npm test; if ($?) { npm run build; if ($?) { del dist } }",
            "npm test; if ($?) { npm run build } else { del dist }",
            "npm test; if ($?) { & { del dist } }",
            "git 'if ($?) {' status }",
            "Write-Output if ($?) { Write-Output text }",
            "npm test; if ($?) { Write-Output '}' }; Write-Output done",
            "npm test; if ($?) { Write-Output done } }",
            "npm test; if ($?) { Write-Output done # }",
            "npm test; if ($?) { <# ignored #> Write-Output done }",
            "npm test; if ($?) { Write-Output @'\n}\n'@\n}",
            "npm test; if ($?) { Write-Output done > output.txt }",
            "npm test; if ($?) { Write-Output `\n continued }",
            "npm test; if\u{00a0}($?) { npm run build }",
            "npm test; if ($?) { npm run build; if ($?) { npm test }",
            "npm test; if ($?) { }",
            "Get-Content .env",
            "type config\\.env.local",
            "./.progravity/check.ps1",
            "Set-Content $HOME\\.progravity\\hooks.json '{}'",
            "Copy-Item evil.ps1 .git\\hooks\\pre-commit",
            "Write-Output '' > .agents/ignore",
            "notepad .agents\\mcp.json",
            "git config core.fsmonitor ./run.ps1",
            "git config --global user.name someone",
            "git config --unset core.hooksPath",
            // Behind what only starts another command, and behind variables.
            "nohup rm scratch",
            "Get-ChildItem | xargs rm",
            "find . -name '*.tmp' | xargs -n 1 -P 4 rm -f",
            "time git push",
            "time -f %e git push",
            "CI=1 git push origin main",
            "A=1 B=2 nohup nice -n 10 rm scratch",
            "exec rm scratch",
            "command rm scratch",
            "timeout --signal KILL 10s git push",
            "timeout 60 npm install example",
            "cross-env NODE_ENV=production npm ci",
            "eval 'rm scratch'",
            "parallel rm",
            "doas ls",
            // What a file search deletes or runs, and what goes over something that is there.
            "find . -name '*.log' -delete",
            "find . -name '*.log' -exec rm -f '{}' +",
            "find . -type f -execdir chmod 600 .env +",
            "find . -name a -exec wc -l '{}' + -exec rm '{}' +",
            "nohup find . -exec git push +",
            "fd -e log -x rm",
            "fd -e log --exec-batch rm",
            "fd -e log --exec=rm",
            "git branch -M main",
            "git branch -C old new",
            "git tag -f v1",
            "git tag --force v1",
            "git tag -af v1 -m x",
        ] {
            assert!(command_needs_approval(command), "{command}");
        }
        for command in [
            "Get-ChildItem | Select-Object Name",
            "git -C 'test repo' status --short",
            "git switch main",
            "git branch --list",
            "git reset --soft HEAD~1",
            "git stash list",
            "git log --oneline; git status",
            "git diff -- 'git push.txt'",
            "cargo test",
            "npm run build",
            "pip list",
            "node ./check.mjs",
            "echo 'git push; rm x'",
            "Get-Content ./install-notes.md",
            "npm test 2>&1",
            "cargo build 2>&1 | Select-Object -Last 20",
            "npm test; if ($?) { npm run build 2>&1 }",
            "npm run build; if ($?) { npm test }",
            "npm test; if ($?) {npm run build}",
            "cargo build; if ($?) { cargo test; if ($?) { git status } }",
            "Write-Output 'if ($?) {'; if ($?) { Write-Output '}>#' }",
            "npm test;\tif ($?) {\r\n npm run build\r\n}\r\n",
            "git config user.name",
            "git config --get remote.origin.url",
            "Get-Content .gitignore",
            "Get-ChildItem .github/workflows",
            "Get-Content .env.example",
            "echo 'see .env for details'",
            "nohup npm run dev",
            "time cargo test",
            "CI=1 npm test",
            "git ls-files | xargs wc -l",
            "timeout 60 npm test",
            "command -v rm",
            "find . -name '*.log' -exec wc -l '{}' +",
            "find . -name 'rm'",
            "fd -e ts -x wc -l",
            "git branch -m new-name",
            "git tag -a v1 -m 'first -f'",
            "git tag -l 'v*'",
        ] {
            assert!(!command_needs_approval(command), "{command}");
        }
        let mut command = "npm test; if ($?) { npm test }".to_owned();
        command.extend(std::iter::repeat_n(' ', 32 * 1024));
        assert!(command_needs_approval(&command));
    }
}
