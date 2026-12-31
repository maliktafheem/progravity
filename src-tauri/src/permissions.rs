use crate::{api, attach, chat::Permission, shell::{approval, asks}, store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Webview};

pub(crate) const MAX_PROJECT_RULES: usize = 100;
const MAX_GLOBAL_RULES: usize = 100;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleEffect { Allow, Deny }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind { Command, WebFetch, Tool, Mcp }

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PermissionRule {
    pub id: String,
    pub effect: RuleEffect,
    pub kind: RuleKind,
    pub pattern: String,
}

/// Saved rules. One with an effect this version does not know (a newer one wrote it) denies. One it cannot
/// read at all is left out, and the user is told: it never allows anything, and cannot be applied.
pub(crate) fn saved_rules<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<PermissionRule>, D::Error> {
    let mut unread = 0;
    let rules = Vec::<Value>::deserialize(d)?.into_iter().filter_map(|mut rule| {
        if !matches!(rule["effect"].as_str(), Some("allow" | "deny")) && rule.is_object() { rule["effect"] = "deny".into(); }
        serde_json::from_value(rule).map_err(|_| unread += 1).ok()
    }).collect();
    if unread > 0 {
        store::notify(&format!("{unread} permission rule{} made in a newer version of Progravity cannot be read by this one and {} not apply. Check Settings, Permissions.",
            if unread == 1 { "" } else { "s" }, if unread == 1 { "does" } else { "do" }));
    }
    Ok(rules)
}

#[derive(Serialize)]
pub struct PermissionRulesSnapshot {
    global: Vec<PermissionRule>,
    project: Vec<PermissionRule>,
    /// The programs Auto asked about in this project and the user allowed.
    programs: Vec<String>,
}

#[derive(Serialize)]
pub struct SuggestedRule {
    pub kind: RuleKind,
    pub pattern: String,
}

fn identifier(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn dns_host(value: &str) -> bool {
    value.len() <= 253 && value.split('.').all(|part| {
        !part.is_empty() && part.len() <= 63 && !part.starts_with('-') && !part.ends_with('-')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn normalize(effect: RuleEffect, kind: RuleKind, pattern: &str) -> Result<String, String> {
    let invalid = "Invalid permission rule pattern.";
    if pattern.chars().any(char::is_control) { return Err(invalid.into()); }
    let mut words = pattern.trim().split(' ').filter(|word| !word.is_empty());
    let head = words.next().ok_or(invalid)?;
    let normalized = match kind {
        RuleKind::Command => {
            if pattern.contains(['$', '`', ';', '|', '&', '<', '>', '(', ')', '{', '}', '#', '\'', '"', '@'])
                || pattern.contains("--%") || head.contains(['/', '\\', ':'])
                || pattern.chars().any(|c| c != ' ' && c.is_whitespace())
            {
                return Err(invalid.into());
            }
            let executable = approval::executable_name(head);
            if executable.is_empty() || (effect == RuleEffect::Allow && approval::shell_wrapper(&executable)) {
                return Err(invalid.into());
            }
            std::iter::once(executable.as_str()).chain(words).collect::<Vec<_>>().join(" ")
        }
        RuleKind::WebFetch if dns_host(head.strip_prefix("*.").unwrap_or(head))
            && words.next().is_none() => head.to_ascii_lowercase(),
        RuleKind::Tool if words.next().is_some() => return Err(invalid.into()),
        RuleKind::Tool if effect == RuleEffect::Deny && matches!(head,
            "read_file" | "read_many_files" | "grep_search" | "glob" | "list_files" | "view_media" | "save_image"
            | "generate_image" | "generate_video" | "generate_music" | "deep_research" | "run_script") => head.to_owned(),
        RuleKind::Tool if matches!(head, "exec_command" | "write_stdin"
            | "write_file" | "edit_file" | "edit_many_files" | "delete_file" | "move_file"
            | "web_fetch" | "run_action" | "screenshot" | "mcp_call" | "mcp_list_tools")
            && (head != "screenshot" || effect == RuleEffect::Deny) => head.to_owned(),
        RuleKind::Mcp if words.next().is_none() => {
            if let Some((server, tool)) = head.split_once('/') {
                if !identifier(server) || !identifier(tool) { return Err(invalid.into()); }
                format!("{}/{tool}", server.to_ascii_lowercase())
            } else {
                if !identifier(head) { return Err(invalid.into()); }
                head.to_ascii_lowercase()
            }
        }
        _ => return Err(invalid.into()),
    };
    if normalized.chars().count() > 160 { return Err(invalid.into()); }
    Ok(normalized)
}

fn insert(rules: &mut Vec<PermissionRule>, effect: RuleEffect, kind: RuleKind, pattern: String, cap: usize) -> Result<bool, String> {
    if rules.iter().any(|rule| rule.effect == effect && rule.kind == kind && rule.pattern == pattern) {
        return Ok(false);
    }
    if rules.len() >= cap { return Err(format!("This scope can have up to {cap} permission rules.")); }
    rules.push(PermissionRule { id: store::new_id(), effect, kind, pattern });
    Ok(true)
}

fn command_matches<'a>(pattern: &str, words: impl IntoIterator<Item = &'a str>) -> bool {
    let mut expected = pattern.split(' ');
    let Some(head) = expected.next() else { return false };
    let mut words = words.into_iter();
    words.next().is_some_and(|word| approval::executable_name(word).eq_ignore_ascii_case(head))
        && expected.all(|want| words.next().is_some_and(|word| word.eq_ignore_ascii_case(want)))
}

/// Whether a Deny rule covers this command. Options, and the word each may take as its value, can
/// stand before every word of the rule (`git -c a=b push`, `gh -R me/app pr merge`). `opaque` text was
/// split at `=` too, so a value there can be two words.
fn denied_words(pattern: &str, words: &[&str], opaque: bool) -> bool {
    let mut expected = pattern.split(' ');
    let head = expected.next().unwrap_or("");
    let Some((program, args)) = words.split_first() else { return false };
    if !approval::executable_name(program).eq_ignore_ascii_case(head) { return false; }
    let mut args = args.iter();
    expected.enumerate().all(|(i, want)| {
        // Git's own options are known, so `git --no-pager log push` still names no push.
        let git = i == 0 && head.eq_ignore_ascii_case("git");
        let mut values = 0;
        for word in args.by_ref() {
            if (values == 0 || !git || opaque) && word.eq_ignore_ascii_case(want) { return true; }
            if word.starts_with(['-', '+']) {
                let takes = word.starts_with('-') && !word.contains('=')
                    && (!git || matches!(*word, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env" | "--super-prefix"));
                values = match (takes, opaque) { (false, _) => 0, (true, false) => 1, (true, true) => 2 };
            } else if values > 0 {
                values -= 1;
            } else {
                return false;
            }
        }
        false
    })
}

/// A rule covers a command that Auto asks about only when its own words say what asks, whatever
/// follows them: `git push` does, `gh pr` and `python` do not. A protected file must be named too.
fn covers_risk(pattern: &str, words: &[String]) -> bool {
    let mut rule: Vec<String> = pattern.split(' ').map(str::to_owned).collect();
    if asks::names_protected(words) && !asks::names_protected(&rule) { return false; }
    ["a", "list", "ls", "view", "show", "status", "get", "query"].iter().all(|next| {
        rule.push((*next).into());
        let asks = approval::segment_needs_approval(&rule);
        rule.pop();
        asks
    })
}

/// A rule that ends at `nohup` or `time` says nothing about the program behind it.
fn starts_any(pattern: &str, words: &[String]) -> bool {
    let rule: Vec<String> = pattern.split(' ').map(str::to_owned).collect();
    crate::shell::programs::only_starts(&rule) && !crate::shell::programs::only_starts(words)
}

fn allow_executable(head: &str) -> bool {
    !head.contains(['/', '\\', ':']) && !approval::shell_wrapper(&approval::executable_name(head))
}

fn visible_denied_command(pattern: &str, command: &str) -> bool {
    // In opaque input a visible command can start inside a wrapper's argument or script block.
    let joined = command.replace("`\r\n", "").replace("`\n", "").replace('`', "");
    let unquoted = joined.replace(|c| matches!(c, '"' | '\'' | '\u{2018}'..='\u{201e}'), "");
    [joined, unquoted].into_iter().any(|text| {
        let words: Vec<_> = text.split(|c: char| c.is_whitespace()
        || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}' | '"' | '\''
            | '\u{2018}'..='\u{201e}' | '$' | '#' | ',' | '='))
            .filter(|word| !word.is_empty() && *word != "--%").collect();
        (0..words.len()).any(|start| denied_words(pattern, &words[start..], true))
    })
}

fn fetch_host(args: &Value) -> Option<String> {
    let url = url::Url::parse(args["url"].as_str()?).ok()?;
    let host = url.host_str()?.trim_end_matches('.');
    (matches!(url.scheme(), "http" | "https") && dns_host(host)).then(|| host.to_ascii_lowercase())
}

fn matches_noncommand(rule: &PermissionRule, tool: &str, args: &Value) -> bool {
    match rule.kind {
        RuleKind::Command => false,
        // Deny covers other ways to do the same operation. Never widen an Allow.
        RuleKind::Tool => rule.pattern == tool || rule.effect == RuleEffect::Deny && match rule.pattern.as_str() {
            "read_file" | "read_many_files" => matches!(tool, "read_file" | "read_many_files" | "grep_search" | "view_media"),
            "edit_file" | "edit_many_files" => matches!(tool, "edit_file" | "edit_many_files" | "write_file"),
            "write_file" => crate::tools::changes::makes_files(tool, args)
                || matches!(tool, "save_image" | "save_report" | "deep_research" | "move_file")
                || matches!(tool, "generate_image" | "generate_video" | "generate_music") && args.get("path").is_some(),
            "delete_file" => tool == "move_file",
            "exec_command" => tool == "run_action" || tool == "write_stdin" && args["kill"] != true
                && args["chars"].as_str().is_some_and(|s| !s.is_empty()),
            _ => false,
        },
        RuleKind::WebFetch => tool == "web_fetch" && fetch_host(args).is_some_and(|host| {
            if let Some(base) = rule.pattern.strip_prefix("*.") {
                host.strip_suffix(base).is_some_and(|prefix| prefix.ends_with('.'))
            } else { host == rule.pattern }
        }),
        RuleKind::Mcp => (tool == "mcp_call" || (tool == "mcp_list_tools" && rule.effect == RuleEffect::Deny))
            && args["server"].as_str().is_some_and(|server| {
            if let Some((name, tool)) = rule.pattern.split_once('/') {
                server.eq_ignore_ascii_case(name) && args["tool"].as_str() == Some(tool)
            } else { server.eq_ignore_ascii_case(&rule.pattern) }
        }),
    }
}

pub(crate) struct Rules {
    global: Vec<PermissionRule>,
    project: Vec<PermissionRule>,
}

impl Rules {
    pub(crate) fn active(project: &str) -> Self {
        Self { global: api::global_permission_rules(), project: store::project_permission_rules(project).unwrap_or_default() }
    }

    /// Tests only: these rules, as if saved for the project.
    #[cfg(test)]
    pub(crate) fn of(project: Vec<PermissionRule>) -> Self { Self { global: vec![], project } }

    fn iter(&self, effect: RuleEffect) -> impl Iterator<Item = &PermissionRule> {
        self.global.iter().chain(&self.project).filter(move |rule| rule.effect == effect)
    }

    pub(crate) fn deny(&self, tool: &str, args: &Value) -> Option<&str> {
        let commands = ["cmd", "cleanup"].into_iter().filter(|_| tool == "exec_command")
            .filter_map(|key| args[key].as_str()).map(|cmd| (cmd, approval::command_segments(cmd))).collect::<Vec<_>>();
        self.iter(RuleEffect::Deny).find(|rule| {
            if rule.kind != RuleKind::Command { return matches_noncommand(rule, tool, args); }
            if tool == "write_stdin" {
                return args["kill"] != true && args["chars"].as_str().is_some_and(|s| visible_denied_command(&rule.pattern, s));
            }
            if tool == "run_action" {
                let action = &args["action"]["definition"];
                let words: Vec<_> = action["program"].as_str().into_iter()
                    .chain(action["args"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect();
                return denied_words(&rule.pattern, &words, false);
            }
            commands.iter().any(|(cmd, parsed)| {
                let Some(segments) = parsed else { return visible_denied_command(&rule.pattern, cmd) };
                segments.iter().any(|seg| denied_words(&rule.pattern, &seg.iter().map(String::as_str).collect::<Vec<_>>(), false))
                    || (segments.iter().any(|seg| approval::shell_wrapper(&approval::executable_name(&seg[0]))
                        || crate::shell::programs::started(seg).is_none_or(|s| s.len() < seg.len())
                        || !crate::shell::asks::run_by_find(seg).is_empty())
                        && visible_denied_command(&rule.pattern, cmd))
            })
        }).map(|rule| rule.pattern.as_str())
    }

    /// Whether an Allow rule covers this one command of a line.
    pub(crate) fn covers(&self, words: &[String]) -> bool {
        let words = approval::plain_inner(words).unwrap_or(words);
        words.first().is_some_and(|head| allow_executable(head))
            && self.iter(RuleEffect::Allow).filter(|r| r.kind == RuleKind::Command)
                .any(|rule| command_matches(&rule.pattern, words.iter().map(String::as_str)) && !starts_any(&rule.pattern, words)
                    && (!approval::segment_needs_approval(words) || covers_risk(&rule.pattern, words)))
    }

    pub(crate) fn allows(&self, tool: &str, args: &Value) -> bool {
        let tool_allowed = self.iter(RuleEffect::Allow).any(|rule| matches_noncommand(rule, tool, args));
        if tool != "exec_command" { return tool_allowed; }
        if args.get("cleanup").is_some() { return false; }
        let Some(cmd) = args["cmd"].as_str() else { return false };
        if asks::names_ignore_rules(cmd, args["workdir"].as_str().unwrap_or("")) { return false; }
        approval::command_segments(cmd).is_some_and(|segments| {
            !segments.is_empty() && segments.iter().all(|seg| {
                (tool_allowed && segments.len() == 1 && allow_executable(&seg[0])) || self.covers(seg)
            })
        })
    }
}

pub(crate) fn suggest_rule(mode: Permission, tool: &str, args: &Value) -> Option<SuggestedRule> {
    let (kind, pattern) = match tool {
        "exec_command" => {
            if args.get("cleanup").is_some() { return None; }
            let segments = approval::command_segments(args["cmd"].as_str()?)?;
            let [segment] = segments.as_slice() else { return None };
            if !allow_executable(&segment[0]) || crate::shell::programs::started(segment)?.len() < segment.len() { return None; }
            let name = approval::executable_name(&segment[0]);
            let lower: Vec<_> = segment.iter().map(|word| word.to_ascii_lowercase()).collect();
            let verb = lower.get(1).map(String::as_str);
            if approval::segment_needs_approval(&lower) || (name == "git" && verb == Some("reset")) {
                return None;
            }
            let count = if matches!(name.as_str(), "git" | "cargo" | "npm" | "pnpm" | "yarn" | "bun"
                | "dotnet" | "docker" | "kubectl" | "uv" | "pip" | "pip3" | "go" | "rustup" | "gh"
                | "winget" | "scoop" | "choco") {
                let _ = verb.filter(|verb| !verb.starts_with('-'))?;
                if verb == Some("run") { 3 } else { 2 }
            } else { 1 };
            let args = segment.get(1..count)?;
            if args.iter().any(|word| word.contains(char::is_whitespace) || word.contains(['/', '\\', '=', ':'])) {
                return None;
            }
            (RuleKind::Command, std::iter::once(name.as_str()).chain(args.iter().map(String::as_str))
                .collect::<Vec<_>>().join(" "))
        }
        "web_fetch" => (RuleKind::WebFetch, fetch_host(args)?),
        // One rule covers either edits or new files, so a call with both offers none.
        "edit_many_files" | "delete_file" | "move_file" | "write_file" | "edit_file" if mode == Permission::Ask && !crate::tools::changes::makes_files(tool, args) => (RuleKind::Tool, tool.into()),
        "mcp_call" => {
            let server = args["server"].as_str()?;
            let tool = args["tool"].as_str()?;
            if !identifier(server) || !identifier(tool) { return None; }
            (RuleKind::Mcp, format!("{server}/{tool}"))
        }
        _ => return None,
    };
    let pattern = normalize(RuleEffect::Allow, kind, &pattern).ok()?;
    Some(SuggestedRule { kind, pattern })
}

pub(crate) fn changed(app: &AppHandle, project: Option<&str>) {
    let _ = app.emit_to("main", "permission-rules-changed", json!({ "project": project }));
}

pub(crate) fn remember(project: &str, rule: SuggestedRule) -> Result<bool, String> {
    store::update_project_rules(project, |rules| {
        insert(rules, RuleEffect::Allow, rule.kind, rule.pattern, MAX_PROJECT_RULES)
    })
}

fn snapshot(project: Option<&str>) -> Result<PermissionRulesSnapshot, String> {
    let local = match project {
        Some(id) => store::project_permission_rules(id).ok_or("That project no longer exists.")?,
        None => Vec::new(),
    };
    let programs = project.map(store::known_programs).unwrap_or_default();
    Ok(PermissionRulesSnapshot { global: api::global_permission_rules(), project: local, programs })
}

fn change(
    app: &AppHandle, scope: &str, project: Option<&str>,
    update: impl FnOnce(&mut Vec<PermissionRule>, usize) -> Result<bool, String>,
) -> Result<PermissionRulesSnapshot, String> {
    let target = match scope {
        "global" => {
            if project.is_some_and(|id| store::project_permission_rules(id).is_none()) {
                return Err("That project no longer exists.".into());
            }
            api::update_global_rules(|rules| update(rules, MAX_GLOBAL_RULES))?;
            None
        }
        "project" => {
            let id = project.ok_or("Choose a project first.")?;
            store::update_project_rules(id, |rules| update(rules, MAX_PROJECT_RULES))?;
            Some(id)
        }
        _ => return Err("Invalid permission rule scope.".into()),
    };
    changed(app, target);
    snapshot(project)
}

#[tauri::command]
pub fn permission_rules_list(webview: Webview, project: Option<String>) -> Result<PermissionRulesSnapshot, String> {
    attach::main_only(&webview)?;
    snapshot(project.as_deref())
}

#[tauri::command]
pub fn permission_rule_add(
    app: AppHandle, webview: Webview, scope: String, project: Option<String>,
    effect: String, kind: String, pattern: String,
) -> Result<PermissionRulesSnapshot, String> {
    attach::main_only(&webview)?;
    let effect = serde_json::from_value(json!(effect)).map_err(|_| "Invalid permission rule effect.")?;
    let kind = serde_json::from_value(json!(kind)).map_err(|_| "Invalid permission rule kind.")?;
    let pattern = normalize(effect, kind, &pattern)?;
    change(&app, &scope, project.as_deref(), |rules, cap| insert(rules, effect, kind, pattern, cap))
}

#[tauri::command]
pub fn permission_rule_remove(
    app: AppHandle, webview: Webview, scope: String, project: Option<String>, id: String,
) -> Result<PermissionRulesSnapshot, String> {
    attach::main_only(&webview)?;
    change(&app, &scope, project.as_deref(), |rules, _| {
        let before = rules.len();
        rules.retain(|rule| rule.id != id);
        Ok(before != rules.len())
    })
}

/// Auto asks about this program again the next time Gemini starts it here.
#[tauri::command]
pub fn permission_program_forget(app: AppHandle, webview: Webview, project: String, program: String) -> Result<PermissionRulesSnapshot, String> {
    attach::main_only(&webview)?;
    store::update_known_programs(&project, |known| {
        let before = known.len();
        known.retain(|name| *name != program);
        known.len() != before
    })?;
    changed(&app, Some(&project));
    snapshot(Some(&project))
}

#[cfg(test)]
mod tests {
    use super::*;
    use RuleEffect::{Allow, Deny};
    use RuleKind::{Command, Mcp, Tool, WebFetch};

    fn rule(effect: RuleEffect, kind: RuleKind, pattern: &str) -> PermissionRule {
        PermissionRule { id: "test".into(), effect, kind, pattern: normalize(effect, kind, pattern).unwrap() }
    }

    #[test]
    fn ambiguous_powershell_characters_never_hide_a_command() {
        let rules = Rules::of(vec![rule(Allow, Command, "write-output"), rule(Deny, Command, "git push")]);
        for c in ('\u{2018}'..='\u{201e}').chain('\u{2013}'..='\u{2015}') {
            let q = if c < '\u{201c}' { "'" } else { "\"" };
            let cmd = format!("Write-Output {q}ok{c}; git push #{q}");
            let args = json!({"cmd":cmd});
            assert!(approval::command_needs_approval(&cmd), "{cmd}");
            assert!(!rules.allows("exec_command", &args), "{cmd}");
            assert!(rules.deny("exec_command", &args).is_some(), "{cmd}");
        }
    }

    #[test]
    fn deny_applies_to_equivalent_operations() {
        for (pattern, tools) in [
            ("read_file", &["read_file", "read_many_files", "grep_search", "view_media"][..]),
            ("edit_file", &["edit_file", "edit_many_files", "write_file"]),
            ("edit_many_files", &["edit_file", "edit_many_files"]),
            ("write_file", &["write_file", "save_image", "generate_image", "generate_video", "generate_music", "deep_research"]),
            ("delete_file", &["delete_file", "move_file"]),
            ("move_file", &["move_file"]),
            ("exec_command", &["exec_command", "run_action", "write_stdin"]),
        ] {
            let rules = Rules::of(vec![rule(Deny, Tool, pattern)]);
            for tool in tools {
                assert!(rules.deny(tool, &json!({"chars":"x","path":"a"})).is_some(), "{pattern} {tool}");
            }
        }
        let rules = Rules::of(vec![rule(Deny, Command, "git push")]);
        assert!(rules.deny("write_stdin", &json!({"chars":"git push\n"})).is_some());
        assert!(rules.deny("exec_command", &json!({"cmd":"echo hi","cleanup":"git push"})).is_some());
        assert!(rules.deny("exec_command", &json!({"cmd":"nohup git push"})).is_some());
        assert!(rules.deny("run_action", &json!({"action":{"definition":{"program":"git","args":["push"]}}})).is_some());
    }

    #[test]
    fn only_plain_wrapped_commands_can_use_inner_rules() {
        let rules = Rules::of(vec![rule(Allow, Command, "git status"), rule(Deny, Command, "git push")]);
        for prefix in ["cmd /c", "powershell -NoProfile -Command", "pwsh -c", "wsl"] {
            let safe = format!("{prefix} git status");
            assert!(!approval::command_needs_approval(&safe));
            assert!(rules.allows("exec_command", &json!({"cmd":safe})));
            for rest in ["git push", "'git status & git push'", "git status %X%", "git status $x"] {
                let cmd = format!("{prefix} {rest}");
                assert!(approval::command_needs_approval(&cmd), "{cmd}");
                assert!(!rules.allows("exec_command", &json!({"cmd":cmd})));
                if rest.contains("push") { assert!(rules.deny("exec_command", &json!({"cmd":cmd})).is_some()); }
            }
        }
    }

    #[test]
    fn auto_asks_for_program_replacements_and_hidden_changes() {
        for cmd in ["New-Item Function:npm -Value x", "ni Alias:foo -Value x", "npm rm x", "npm un x",
            "git diff --output=file", "git log --output=file", "git grep -Oprogram", "git fetch --upload-pack=program"] {
            assert!(approval::command_needs_approval(cmd), "{cmd}");
        }
    }

    #[test]
    fn commands_require_every_segment_and_scan_opaque_denials() {
        let rules = Rules {
            global: vec![rule(Deny, Command, "git push")],
            project: vec![rule(Allow, Command, " Cargo.EXE   test "), rule(Allow, Command, "git status")],
        };
        assert_eq!(rules.project[0].pattern, "cargo test");
        for cmd in ["cargo test", "cargo TEST && git status", "cargo.exe test"] {
            assert!(rules.allows("exec_command", &json!({"cmd": cmd})), "{cmd}");
        }
        for cmd in ["cargo test; del file", "cargo test && evil", "cargo test 2>&1", r"C:\bin\cargo.exe test",
            "cargo test; if ($?) { cargo test }", "powershell -Command 'cargo test'",
            "cargo test --%", "cargo test\t--lib", "cargo test 'unfinished"]
        {
            assert!(!rules.allows("exec_command", &json!({"cmd": cmd})), "{cmd}");
        }
        for cmd in ["cargo test; git push", "git 'push' > log.txt", "(Git.exe push $target)",
            "& 'C:\\bin\\git.exe' push", "git pu`sh", "git 'pu'sh", "git --% push", "cmd /C 'git push'"]
        {
            assert_eq!(rules.deny("exec_command", &json!({"cmd": cmd})), Some("git push"), "{cmd}");
        }
        assert!(!rules.allows("write_stdin", &json!({"chars": "cargo test"})));
        assert!(normalize(Allow, Command, "PoWeRsHeLl.ExE").is_err());
        assert_eq!(normalize(Deny, Command, "PoWeRsHeLl.ExE").unwrap(), "powershell");
        assert!(normalize(Allow, Tool, "screenshot").is_err());
        assert!(normalize(Allow, Tool, "exec_command git").is_err());
        let tool_rule = Rules { global: vec![rule(Allow, Tool, "exec_command")], project: vec![] };
        assert!(tool_rule.allows("exec_command", &json!({"cmd": "cargo test"})));
        assert!(!tool_rule.allows("exec_command", &json!({"cmd": "cargo test; git status"})));
        assert!(!tool_rule.allows("exec_command", &json!({"cmd": "powershell -NoProfile"})));
        let status = Rules { global: vec![rule(Deny, Command, "git status")], project: vec![] };
        assert_eq!(status.deny("exec_command", &json!({"cmd": "git --no-pager status"})), Some("git status"));
    }

    #[test]
    fn a_deny_rule_sees_past_the_options_before_the_verb() {
        let denied = |pattern: &str, cmd: &str| Rules { global: vec![rule(Deny, Command, pattern)], project: vec![] }
            .deny("exec_command", &json!({"cmd": cmd})).is_some();
        for (pattern, cmd) in [
            ("git push", "git -c push.default=current push"), ("git push", "git --no-optional-locks push"), ("git push", "git -C ui -c a=b push x"),
            ("git commit", "git -c user.name=Bot -c user.email=b@x commit -m x"), ("npm install", "npm --prefix ui install left-pad"),
            ("npm publish", "npm --access public publish"), ("cargo publish", "cargo +nightly publish"), ("cargo publish", "cargo --locked publish"),
            ("kubectl delete", "kubectl -n prod delete pod x"), ("gh pr merge", "gh -R me/app pr merge 3"), ("gh pr merge", "gh pr -R me/app merge 3"),
            ("git push --force", "git push -q --force"), ("git push", "powershell -Command 'git -c a=b push'"), ("git push", "git -C ui push > log.txt"),
        ] {
            assert!(denied(pattern, cmd), "{pattern}: {cmd}");
        }
        for (pattern, cmd) in [
            ("git push", "git log --grep push"), ("git push", "git --no-pager log --grep push"), ("git push", "git -C push status"),
            ("git push", "git log push"), ("npm publish", "npm run publish-docs"), ("npm publish", "npm test publish"),
            ("cargo publish", "cargo test publish"), ("gh pr merge", "gh pr view merge"), ("git", "gh pr view"),
        ] {
            assert!(!denied(pattern, cmd), "{pattern}: {cmd}");
        }
    }

    #[test]
    fn an_allow_rule_leaves_out_what_would_ask_unless_it_says_so() {
        let allowed = |pattern: &str, args: Value| Rules { global: vec![], project: vec![rule(Allow, Command, pattern)] }.allows("exec_command", &args);
        for (approved, then) in [
            ("Get-Content README.md", "Get-Content .env"), ("Get-Content README.md", "Get-Content C:/Users/me/.ssh/id_ed25519"),
            ("git branch --list", "git branch -D main"), ("git stash list", "git stash clear"), ("git config user.name", "git config core.hooksPath ./h"),
            ("node ./check.mjs", "node -e 'x'"), ("python tool.py", "python -c 'x'"), ("gh pr list", "gh pr merge 3"), ("terraform plan", "terraform destroy"),
        ] {
            let pattern = suggest_rule(Permission::Ask, "exec_command", &json!({"cmd": approved})).unwrap().pattern;
            assert!(allowed(&pattern, json!({"cmd": approved})), "{pattern}: {approved}");
            assert!(!allowed(&pattern, json!({"cmd": then})), "{pattern}: {then}");
        }
        // A rule the owner wrote for the risky command itself keeps working.
        for (pattern, cmd) in [("git push", "git push origin main"), ("npm install", "npm install left-pad"), ("rm", "rm scratch"),
            ("gh pr merge", "gh pr merge 3"), ("terraform apply", "terraform apply -auto-approve"), ("python -c", "python -c 'x'"),
            ("set-content", "Set-Content a.txt x"), ("get-content .env", "Get-Content .env"), ("ssh", "ssh host uptime")]
        {
            assert!(allowed(pattern, json!({"cmd": cmd})), "{pattern}: {cmd}");
        }
        assert!(!allowed("set-content", json!({"cmd": "Set-Content .env x"})));
        assert!(!allowed("get-content", json!({"cmd": "Get-Content ignore", "workdir": ".agents"})));
        // One that ends at a command like nohup says nothing about what that starts, so none is offered.
        for (pattern, cmd) in [("nohup", "nohup rm scratch"), ("nohup", "nohup npm run dev"), ("time", "time cargo test"), ("xargs", "xargs wc")] {
            assert!(!allowed(pattern, json!({"cmd": cmd})), "{pattern}: {cmd}");
            assert!(suggest_rule(Permission::Ask, "exec_command", &json!({"cmd": cmd})).is_none(), "{cmd}");
        }
        assert!(allowed("nohup npm run", json!({"cmd": "nohup npm run dev"})) && !allowed("nohup npm", json!({"cmd": "nohup npm ci"})));
    }

    #[test]
    fn validates_domain_boundaries_and_suggests_only_scoped_rules() {
        let blocked = Rules { global: vec![rule(Deny, Mcp, "build")], project: vec![] };
        assert_eq!(blocked.deny("mcp_list_tools", &json!({"server": "Build"})), Some("build"));
        let rules = Rules { global: vec![rule(Allow, WebFetch, "*.Example.COM")], project: vec![] };
        for (host, matched) in [("example.com", false), ("evilexample.com", false),
            ("a.example.com", true), ("a.b.example.com.", true), ("a.example.com.evil.net", false)]
        {
            assert_eq!(rules.allows("web_fetch", &json!({"url": format!("https://{host}/")})), matched);
        }
        assert!(normalize(Allow, WebFetch, "*").is_err());
        assert!(normalize(Allow, WebFetch, "https://example.com").is_err());
        let suggest = |tool, args| suggest_rule(Permission::Ask, tool, &args).map(|rule| (rule.kind, rule.pattern));
        assert_eq!(suggest("exec_command", json!({"cmd": "npm run build -- --watch"})), Some((Command, "npm run build".into())));
        assert_eq!(suggest("exec_command", json!({"cmd": "pytest"})), Some((Command, "pytest".into())));
        for cmd in ["git reset", "git push", "git clean", "git checkout -- src", "pip install x", "del a", "cargo test; git status"] {
            assert_eq!(suggest("exec_command", json!({"cmd": cmd})), None, "{cmd}");
        }
        assert_eq!(suggest("web_fetch", json!({"url": "https://Example.com/read"})), Some((WebFetch, "example.com".into())));
        assert_eq!(suggest("edit_file", json!({})), Some((Tool, "edit_file".into())));
        assert!(suggest_rule(Permission::Auto, "edit_file", &json!({})).is_none());
        assert_eq!(suggest("mcp_call", json!({"server": "Build", "tool": "ListJobs"})), Some((Mcp, "build/ListJobs".into())));
        for tool in ["screenshot", "write_stdin", "run_action"] { assert_eq!(suggest(tool, json!({})), None); }
        let project: store::Project = serde_json::from_value(json!({"id": "p", "name": "P", "path": "."})).unwrap();
        let settings: api::Settings = serde_json::from_value(json!({"closeToTray": true})).unwrap();
        assert!(project.permission_rules.is_empty() && settings.permission_rules.is_empty());
    }
}
