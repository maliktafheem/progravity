//! Which programs a command would start for the first time in a project. Auto asks about each of those once
//! and remembers what the user allowed (`store::Project::known_programs`). Ordinary developer tools, everyday
//! shell commands and the project's own programs never ask for this reason. It only adds a question: what
//! `approval.rs` and `asks.rs` ask about stays theirs, and a line they cannot read asks already.
use super::approval::{executable_name, segment_needs_approval, visible_segments};
use serde_json::Value;
use std::{collections::HashSet, path::Path, sync::LazyLock};

/// Tools that need no introduction. One is listed when it is made for work on code or files, or when its
/// risky uses ask for their own reason every time (`npm install`, `git push`, `kubectl delete`). Left out on
/// purpose, so they ask once: what reaches into databases, services, phones or other computers, other
/// agents, and Windows tools known for running downloaded code (`certutil`, `rundll32`, `mshta`).
const ORDINARY: &[(&str, &str)] = &[
    ("Languages: runtimes, compilers and their own tools",
        "node nodejs deno bun ts-node tsx tsc swc esbuild python python2 python3 py pythonw pypy pypy3 ipython jupyter ruby irb perl php lua luajit
         julia rscript r java javac jar javap jshell javadoc kotlin kotlinc scala scalac groovy clojure clj ghc ghci runghc stack cabal ocaml dune opam
         erl erlc elixir mix rebar3 go gofmt goimports gofumpt rustc rustup cargo rustdoc rustfmt dotnet csc fsc msbuild swift swiftc xcodebuild xcrun
         gcc g++ cc c++ clang clang++ clang-cl cl link lib ld lld ar ranlib nm objdump objcopy strip readelf as nasm gdb lldb valgrind strace perf zig
         nim nimble dart flutter crystal gleam racket sbcl wasm-pack wasm-bindgen wasm-opt emcc emcmake emmake protoc buf thrift flatc"),
    ("Package and version managers",
        "npm pnpm yarn corepack pip pip3 pipx pipenv uv poetry pdm hatch flit rye virtualenv conda mamba micromamba gem bundle bundler composer nuget
         conan vcpkg winget choco chocolatey scoop brew apt-cache dpkg rpm pacman apk zypper nix nvm fnm n volta asdf mise sdk rbenv pyenv direnv"),
    ("Building and serving",
        "make gmake nmake cmake ctest cpack ninja meson autoconf automake autoreconf pkg-config scons just task rake ant mvn mvnw gradle gradlew sbt
         lein bazel bazelisk buck2 pants turbo nx lerna rush changeset gulp grunt webpack webpack-cli vite rollup rolldown parcel tsup next nuxt nuxi
         astro remix gatsby ng vue vue-tsc svelte-kit svelte-check storybook expo electron electron-builder electron-forge tauri rails flask
         django-admin uvicorn gunicorn hypercorn fastapi streamlit artisan symfony mkdocs sphinx-build hugo jekyll vitepress docusaurus typedoc jsdoc
         doxygen pdoc mdbook godoc nodemon concurrently npm-run-all serve http-server live-server tailwindcss
         postcss sass lessc svgo templ sqlc mockgen act cargo-nextest cargo-tauri cargo-watch pip-compile pip-sync pip-audit prisma drizzle-kit graphql-codegen openapi-generator"),
    ("Tests, linters and formatters",
        "jest vitest mocha ava tap playwright cypress karma nyc c8 pytest py.test tox nox coverage unittest rspec minitest phpunit pest bats ginkgo
         gotestsum k6 newman eslint prettier biome oxlint oxfmt stylelint standard xo tslint knip depcheck madge cspell codespell typos commitlint
         lint-staged husky pre-commit ruff black isort flake8 pylint mypy pyright basedpyright ty bandit autopep8 yapf golangci-lint staticcheck
         govulncheck gopls shellcheck shfmt hadolint yamllint markdownlint markdownlint-cli2 clang-format clang-tidy cppcheck ktlint detekt rubocop
         standardrb phpcs phpcbf phpstan psalm php-cs-fixer swiftlint swiftformat dprint taplo actionlint tflint sqlfluff cloc scc tokei hyperfine"),
    ("Version control and review",
        "git git-lfs gh glab hg svn fossil jj tig lazygit gitk difft delta"),
    ("Containers and cloud, whose changes ask each time (asks.rs)",
        "docker docker-compose podman nerdctl kubectl oc helm kustomize kind minikube k3d terraform tofu terragrunt pulumi aws az gcloud gsutil bq doctl
         eksctl oci rclone s3cmd azcopy vercel netlify wrangler firebase fly flyctl heroku railway supabase serverless sam cdk eb vsce ovsx jsr"),
    ("Everyday Unix",
        "ls cat bat cp mkdir touch ln head tail less more wc sort uniq cut paste tr sed awk gawk mawk grep egrep fgrep rg ag ack fd fdfind find xargs tee
         split join comm column fold fmt nl tac rev expand unexpand echo printf pwd cd pushd popd dirs which whereis type command hash test [ [[ true
         false yes seq sleep wait date cal uname arch hostname whoami id groups users printenv export unset set shopt source alias unalias read local
         declare typeset let return exit exec builtin umask ulimit getconf basename dirname realpath readlink mktemp stat file du df free uptime ps top
         htop btop pgrep pkill kill killall jobs bg fg disown nohup time timeout gtimeout nice ionice setsid stdbuf watch diff colordiff sdiff cmp patch
         tar gzip gunzip zcat zgrep bzip2 bunzip2 xz unxz zstd zip unzip zipinfo 7z 7za 7zz md5 md5sum sha1sum sha256sum sha512sum shasum cksum b2sum
         base64 base32 xxd hexdump od strings iconv dos2unix unix2dos jq yq xq xmllint tidy tree eza exa fzf lsof netstat ss ip ifconfig ping dig
         nslookup host traceroute curl wget http https openssl open xdg-open pbcopy pbpaste xclip wl-copy clear reset tput stty tty man info help history
         chmod chown chgrp sync nproc lscpu lsblk uuidgen shuf bc expr sqlite3 cross-env dotenv"),
    ("Everyday Windows and PowerShell's short names",
        "dir copy xcopy robocopy ren rename md cls ver where findstr fc chcp tasklist taskkill ipconfig systeminfo tracert arp getmac clip choice
         explorer expand winpty reg schtasks netsh icacls cacls attrib wmic gci gc sl gl gi gp gm gcm gps gsv gu ghy ps kill sleep h select sort measure group
         compare ft fl fw fhx tee sls ac cpi ii ni rni rnp mi rvpa cvpa epcsv ipcsv ogv oh irm iwr tnc write throw break continue"),
    ("Editors", "code code-insiders cursor windsurf zed subl notepad vim vi nvim nano emacs idea webstorm pycharm rider devenv"),
];

/// Commands that start the program named after their options, with the options that take the next word.
const STARTERS: &[(&str, &str)] = &[
    ("nohup", ""), ("time", "-f -o --format --output"), ("timeout", "-k -s --kill-after --signal"), ("gtimeout", "-k -s --kill-after --signal"),
    ("nice", "-n --adjustment"), ("ionice", "-c -n -p --class --classdata"), ("setsid", ""), ("stdbuf", "-e -i -o --error --input --output"),
    ("watch", "-n --interval"), ("xargs", "-a -d -E -I -L -n -P -s --arg-file --delimiter --max-args --max-chars --max-lines --max-procs"),
    ("exec", "-a"), ("builtin", ""), ("command", ""), ("winpty", ""), ("cross-env", ""), ("source", ""),
];

/// The approved verbs of PowerShell: `Get-ChildItem` is a cmdlet, `yt-dlp` is a program.
const VERBS: &str = "add approve assert backup block build checkpoint clear close compare complete compress confirm connect convert convertfrom
    convertto copy debug deny deploy disable disconnect dismount edit enable enter exit expand export find foreach format get grant group hide import
    initialize install invoke join limit lock measure merge mount move new open optimize out ping pop protect publish push read receive redo register
    remove rename repair request reset resize resolve restart restore resume revoke save search select send set show skip sort split start step stop
    submit suspend switch sync tee test trace unblock undo uninstall unlock unprotect unpublish unregister update use wait watch where write";

static ORDINARY_NAMES: LazyLock<HashSet<&str>> = LazyLock::new(|| ORDINARY.iter().flat_map(|(_, names)| names.split_whitespace()).collect());
static CMDLET_VERBS: LazyLock<HashSet<&str>> = LazyLock::new(|| VERBS.split_whitespace().collect());

fn ordinary(name: &str) -> bool {
    if ORDINARY_NAMES.contains(name) { return true; }
    // `python3.12`, `gcc-13`: the same tool in one version.
    let plain = name.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-'));
    plain.len() > 2 && plain != name && ORDINARY_NAMES.contains(plain)
}

fn cmdlet(name: &str) -> bool {
    name.split_once('-').is_some_and(|(verb, noun)| CMDLET_VERBS.contains(verb)
        && noun.starts_with(|c: char| c.is_ascii_alphabetic()) && noun.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The programs this `exec_command` call would start that are neither ordinary, nor the project's own, nor in
/// `known`, in the order they come. `covered`: an Allow rule of the user already lets this command run.
pub(crate) fn first_uses(args: &Value, root: &Path, known: &[String], covered: impl Fn(&[String]) -> bool) -> Vec<String> {
    let Some(cmd) = args["cmd"].as_str() else { return vec![] };
    first_uses_in(cfg!(windows), cmd, args["workdir"].as_str().unwrap_or(""), &crate::browse::display_path(root), known, covered)
}

fn first_uses_in(powershell: bool, cmd: &str, workdir: &str, root: &str, known: &[String], covered: impl Fn(&[String]) -> bool) -> Vec<String> {
    // What cannot be read asks for that reason, and names nothing.
    let Some(mut commands) = visible_segments(cmd) else { return vec![] };
    if !powershell { commands.extend(commands.iter().flat_map(|words| super::asks::run_by_find(words)).collect::<Vec<_>>()); }
    let root = join(&[], root);
    let same = |a: &str, b: &str| if powershell { a.eq_ignore_ascii_case(b) } else { a == b };
    // The folder each command stands in, followed through `cd`. None: not known any more.
    let mut at = Some(join(&root, workdir));
    let mut left = vec![];
    let texts = if powershell { quoted_heads(cmd) } else { vec![] };
    let mut found: Vec<String> = vec![];
    for (i, words) in commands.iter().enumerate() {
        let words = super::approval::plain_inner(words).unwrap_or(words);
        // `'a text' | Out-File x`: PowerShell reads a quoted word there as a value.
        if texts.len() == commands.len() && texts[i] { continue; }
        let Some((head, rest)) = started(words).and_then(<[String]>::split_first) else { continue };
        let name = executable_name(head);
        match name.as_str() {
            "cd" | "chdir" | "sl" | "set-location" | "pushd" | "push-location" => {
                if name.starts_with("push") { left.push(at.clone()); }
                at = match rest.iter().rfind(|word| !word.starts_with(['-', '+'])) {
                    Some(folder) => at.map(|at| join(&at, folder)),
                    None if rest.is_empty() => Some(vec!["~".into()]),
                    None => None,
                };
            }
            "popd" | "pop-location" => at = left.pop().flatten(),
            _ => {}
        }
        let program = if head.contains(['/', '\\']) {
            let Some(path) = at.as_ref().map(|at| join(at, head)).or_else(|| absolute(head).then(|| join(&[], head))) else {
                note(&mut found, known, head.clone());
                continue;
            };
            if path.len() > root.len() && path.iter().zip(&root).all(|(a, b)| same(a, b)) { continue; }
            // A tool where the system installs them goes by its name, any other copy by its place.
            if installed(&path) { name } else { path.join("/") }
        } else {
            name
        };
        // A command that asks for a reason of its own is left to it.
        if ordinary(&program) || cmdlet(&program) && !head.contains('.') || segment_needs_approval(words) || covered(words) { continue; }
        note(&mut found, known, program);
    }
    found
}

/// The remembered programs of a project as saved. What is not a list of names (a damaged file) counts as
/// none, so Auto asks again.
pub(crate) fn saved<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    use serde::Deserialize;
    Ok(Value::deserialize(d)?.as_array().into_iter().flatten().filter_map(Value::as_str)
        .filter(|name| !name.is_empty()).map(str::to_owned).collect())
}

/// Adds programs the user allowed to a project's list. A full list lets its oldest go: Auto asks about it again.
pub(crate) fn remember(project: &str, programs: &[String]) -> Result<(), String> {
    const MOST: usize = 200;
    crate::store::update_known_programs(project, |known| {
        let before = known.len();
        for program in programs { note(known, &[], program.clone()); }
        let changed = known.len() != before;
        known.drain(..known.len().saturating_sub(MOST));
        changed
    })
}

fn note(found: &mut Vec<String>, known: &[String], program: String) {
    if !known.iter().chain(&*found).any(|seen| seen.eq_ignore_ascii_case(&program)) { found.push(program); }
}

/// The part of a command that begins with the program it starts, behind variables (`CI=1 x`), a `!` and commands
/// like `nohup`. None when it starts none (`command -v x`, a number, a .NET type).
pub(crate) fn started(mut words: &[String]) -> Option<&[String]> {
    loop {
        let (head, rest) = words.split_first()?;
        if head == "!" || variable(head) { words = rest; continue; }
        if head.starts_with(['[', '-']) && head.len() > 2 || !head.contains(|c: char| c.is_alphabetic()) { return None; }
        let name = executable_name(head);
        let Some((_, values)) = STARTERS.iter().find(|(starter, _)| *starter == name) else { return Some(words) };
        if name == "command" && rest.first().is_some_and(|word| matches!(word.as_str(), "-v" | "-V")) { return None; }
        let mut value = false;
        let next = rest.iter().position(|word| {
            let option = word.starts_with('-') || word.starts_with('/') && word.len() < 4;
            // `timeout 10s x`, `watch -n 2 x`
            let number = word.trim_end_matches(['s', 'm', 'h', 'd']).bytes().all(|b| b.is_ascii_digit() || b == b'.');
            let skip = option || value || number;
            value = option && values.split(' ').any(|takes| takes == word);
            !skip
        });
        match next {
            Some(next) => words = &rest[next..],
            None => return Some(words),
        }
    }
}

/// `nohup` and its like with no program behind them, as in a rule that ends there.
pub(crate) fn only_starts(words: &[String]) -> bool {
    started(words).and_then(<[String]>::first).is_some_and(|head| STARTERS.iter().any(|(starter, _)| *starter == executable_name(head)))
}

/// `CI=1` before a command.
fn variable(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

fn absolute(path: &str) -> bool {
    path.starts_with(['/', '\\', '~']) || path.as_bytes().get(1) == Some(&b':')
}

/// The parts of `path` as seen from the folder `at`, without looking at the disk.
fn join(at: &[String], path: &str) -> Vec<String> {
    let mut parts: Vec<String> = if absolute(path) { vec![] } else { at.to_vec() };
    for (i, part) in path.split(['/', '\\']).enumerate() {
        match part {
            "" if i == 0 && absolute(path) => parts.push(String::new()),
            "" | "." => {}
            ".." => { if parts.len() > 1 { parts.pop(); } }
            _ => parts.push(part.into()),
        }
    }
    parts
}

/// Whether a program stands where only an installer with the administrator's rights puts it.
fn installed(path: &[String]) -> bool {
    let part = |i: usize| path.get(i).map(|part| part.to_ascii_lowercase()).unwrap_or_default();
    match (part(0).as_str(), part(1).as_str(), part(2).as_str()) {
        ("", "usr" | "bin" | "sbin", _) | ("", "opt", "homebrew") => true,
        (drive, "windows" | "program files" | "program files (x86)", _) | (drive, "programdata", "chocolatey") => drive.ends_with(':'),
        _ => false,
    }
}

/// For each command of a line that could be read, whether it starts with a quote.
fn quoted_heads(cmd: &str) -> Vec<bool> {
    let (mut heads, mut quote, mut start) = (vec![], None, true);
    for c in cmd.replace("if ($?) {", ";").replace("2>&1", " ").chars() {
        match (quote, c) {
            (Some(end), _) => { if c == end { quote = None; } }
            (None, ';' | '|' | '&' | '\r' | '\n' | '}') => start = true,
            (None, ' ' | '\t') => {}
            _ => {
                let quotes = matches!(c, '\'' | '"');
                if start { heads.push(quotes); }
                if quotes { quote = Some(c); }
                start = false;
            }
        }
    }
    heads
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "C:/Users/me/code/shop";

    fn asked(powershell: bool, cmd: &str) -> Vec<String> { first_uses_in(powershell, cmd, "", ROOT, &[], |_| false) }

    #[test]
    fn the_table_names_each_tool_once_and_as_commands_are_compared() {
        let mut seen = HashSet::new();
        let odd: Vec<_> = ORDINARY.iter().flat_map(|(_, names)| names.split_whitespace())
            .filter(|name| name.to_lowercase() != **name || executable_name(name) != **name || (!seen.insert(*name) && !matches!(*name, "ps" | "kill" | "sleep" | "sort" | "tee" | "expand")))
            .collect();
        assert!(odd.is_empty(), "{odd:?}");
    }

    #[test]
    fn everyday_commands_never_ask_about_a_first_use() {
        let powershell = [
            "npm test", "npm run build 2>&1 | Select-Object -Last 20", "npm.cmd run dev", "pnpm --filter web build", "yarn", "bun test", "deno test",
            "node build.mjs --watch", "node --version", "python tool.py", "py -3 tool.py", "python3.12 -V", "pip list", "uv run pytest", "poetry run pytest",
            "cargo build --release; if ($?) { cargo test }", "cargo clippy --all-targets", "rustc --version", "dotnet test", "msbuild app.sln",
            "go test ./...", "java -jar build/libs/app.jar", "mvn clean package", ".\\gradlew.bat build", "./gradlew test", "cmake --build build",
            "tsc --noEmit", "eslint .", "prettier --check .", "vitest run", "ruff check .", "git status --short", "git log --oneline -5", "gh pr list",
            "docker ps -a", "kubectl get pods", "terraform plan", "aws s3 ls",
            // Cmdlets, aliases and console tools.
            "Get-ChildItem -Recurse -Filter *.json", "Get-Content src/a.ts | Select-String TODO", "Set-Location src; Get-ChildItem", "Test-Path a.txt",
            "New-Item -ItemType Directory out", "Invoke-WebRequest http://localhost:3000", "ConvertFrom-Json", "Measure-Object -Line", "Compress-Archive out out.zip",
            "gci src", "ls", "dir", "cat a.txt", "type a.txt", "echo done", "cls", "where.exe node", "findstr /s TODO *.ts", "tasklist", "ipconfig",
            "C:\\Windows\\System32\\where.exe node", "robocopy a b /E", "Stop-Process -Name node", "Start-Sleep 2", "reg query HKCU\\Software",
            // The project's own programs, also from another folder and by their full path.
            ".\\build.ps1", "node_modules\\.bin\\vite build", ".venv\\Scripts\\mytool.exe", ".\\target\\release\\shop.exe --help",
            "cd ui; ..\\tools\\pack.cmd", "Push-Location ui; npm test; Pop-Location; .\\tools\\pack.cmd", "C:\\Users\\me\\code\\shop\\tools\\pack.cmd",
            // Values and types, not programs.
            "'print(1)' | Set-Content a.py", "\"Hello there\" | Add-Content a.txt", "Get-Date; 'done'", "1..3 | Write-Output", "npm test; if ($?) { 'passed' }",
            "npm test 2>&1; 'text'",
            // A line nobody can read asks for that, and names nothing.
            "& 'C:\\Tools\\ffmpeg.exe' -i a", "Get-ChildItem | ForEach-Object { ffmpeg $_ }",
        ];
        let sh = [
            "ls -la", "cat package.json | jq .scripts", "grep -rn TODO src", "rg -n key src", "find . -name '*.rs'", "sed -n '1,20p' src/main.rs",
            "awk -F: '{print $1}' /etc/passwd", "head -n 5 f && tail -n 5 f", "wc -l src/a.rs", "sort a | uniq -c", "chmod +x a.sh", "mkdir -p out && cp a out",
            "[ -f package.json ]", "test -d src && echo yes", "! test -f lock", "CI=1 npm test", "NODE_ENV=test FOO=a,b npm run build", "export A=1", "A=1",
            "make -j8 test", "gcc-13 -o a a.c", "clang++ --version", "./configure --prefix=out", "./scripts/check.sh", "source .venv/bin/activate",
            "/usr/bin/git log", "/usr/local/bin/python3 a.py", "command -v ffmpeg", "which ffmpeg", "type ffmpeg", "nohup npm run dev", "time cargo test",
            "timeout 10s npm test", "timeout -k 5 30 ./run.sh", "nice -n 10 make", "find . -name '*.ts' | xargs -n 1 wc -l", "xargs -0 grep x", "watch -n 2 ls",
            "curl -s http://localhost:3000", "tar xzf a.tgz", "unzip -l a.zip", "sqlite3 a.db .schema", "python3 -u tool.py", "rails test", "php artisan test",
        ];
        let odd: Vec<_> = powershell.iter().map(|cmd| (true, cmd)).chain(sh.iter().map(|cmd| (false, cmd)))
            .filter_map(|(ps, cmd)| Some((cmd, asked(ps, cmd))).filter(|(_, new)| !new.is_empty())).collect();
        assert!(odd.is_empty(), "{odd:#?}");
        assert!(powershell.len() + sh.len() > 120);
    }

    #[test]
    fn a_program_new_to_the_project_is_named() {
        for (powershell, cmd, new) in [
            (true, "ffmpeg -i a.mov a.mp4", &["ffmpeg"][..]),
            (true, "FFmpeg.exe -version", &["ffmpeg"]),
            (true, "magick a.png a.webp", &["magick"]),
            (true, "pandoc README.md -o a.docx", &["pandoc"]),
            (true, "yt-dlp https://example.com/v", &["yt-dlp"]),
            (true, "npm run build; if ($?) { ffmpeg -i a b }", &["ffmpeg"]),
            (true, "ffprobe a.mp4 2>&1 | Select-Object -First 5", &["ffprobe"]),
            (true, "ffprobe a.mp4 | python stats.py | gnuplot plot.gp; ffprobe b.mp4", &["ffprobe", "gnuplot"]),
            (true, "psql -c 'select 1'", &["psql"]),
            (true, "mysql shop", &["mysql"]),
            (true, "redis-cli ping", &["redis-cli"]),
            (true, "adb devices", &["adb"]),
            (true, "ngrok http 3000", &["ngrok"]),
            (true, "claude -p hi", &["claude"]),
            (true, "certutil -hashfile a.zip SHA256", &["certutil"]),
            (true, "rundll32 a.dll,Run", &["rundll32"]),
            // Named like a cmdlet, but an .exe is a program.
            (true, "get-tool.exe x", &["get-tool"]),
            // Outside the project a copy goes by its place, also of a tool whose name is ordinary.
            (true, "C:\\Users\\me\\Downloads\\node.exe a.js", &["C:/Users/me/Downloads/node.exe"]),
            (true, "..\\other\\run.cmd", &["C:/Users/me/code/other/run.cmd"]),
            (true, "cd C:\\Tools; .\\pack.exe", &["C:/Tools/pack.exe"]),
            (true, "cd ..; .\\shop2\\x.exe", &["C:/Users/me/code/shop2/x.exe"]),
            (true, "C:\\Tools\\FFmpeg\\bin\\ffmpeg.exe -version", &["C:/Tools/FFmpeg/bin/ffmpeg.exe"]),
            (false, "ffmpeg -i a.mov a.mp4 && rsync -a out/ web/", &["ffmpeg", "rsync"]),
            (false, "CI=1 ffmpeg -version", &["ffmpeg"]),
            (false, "nohup ffmpeg -i a b", &["ffmpeg"]),
            (false, "timeout -k 5 10s ffmpeg -i a b", &["ffmpeg"]),
            (false, "ls *.wav | xargs -n 1 -P 4 lame", &["lame"]),
            (false, "! terraformer x", &["terraformer"]),
            (false, "find . -name '*.wav' -exec lame '{}' +", &["lame"]),
            (false, "fd -e wav -x lame", &["lame"]),
            (false, "'ffmpeg' -version", &["ffmpeg"]),
            (false, "source ~/tools/env.sh", &["~/tools/env.sh"]),
            (false, "~/bin/deployer --check", &["~/bin/deployer"]),
            (false, "/opt/acme/bin/acme status", &["/opt/acme/bin/acme"]),
            (false, "systemctl status web", &["systemctl"]),
            // What asks for a reason of its own is left to it; the new program beside it is still named.
            (true, "Remove-Item a; ffmpeg -version", &["ffmpeg"]),
        ] {
            assert_eq!(asked(powershell, cmd), new, "{cmd}");
        }
    }

    #[test]
    fn a_known_program_and_one_a_rule_allows_are_not_asked_about() {
        let known = ["ffmpeg".to_owned(), "C:/Tools/pack.exe".to_owned()];
        let new = |cmd: &str| first_uses_in(true, cmd, "ui", ROOT, &known, |words| words[0] == "pandoc");
        assert_eq!(new("ffmpeg -i a b; ffprobe a; pandoc a; c:\\tools\\PACK.exe"), ["ffprobe"]);
        // The call's folder counts: from ui, one step up is still the project, two are not.
        assert!(new("..\\pack.cmd").is_empty());
        assert_eq!(new("..\\..\\pack.cmd"), ["C:/Users/me/code/pack.cmd"]);
    }
}
