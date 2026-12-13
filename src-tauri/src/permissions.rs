use crate::{api, attach, chat::Permission, shell::approval, store};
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

#[derive(Serialize)]
pub struct PermissionRulesSnapshot {
    global: Vec<PermissionRule>,
    project: Vec<PermissionRule>,
}

#[derive(Serialize)]
pub struct SuggestedRule {
    pub kind: RuleKind,
    pub pattern: String,
    pub label: String,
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
        RuleKind::Tool if words.next().is_none() && matches!(head, "exec_command" | "write_stdin"
            | "write_file" | "edit_file" | "web_fetch" | "run_action" | "screenshot" | "mcp_call" | "mcp_list_tools")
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

fn denied_segment(pattern: &str, words: &[String]) -> bool {
    let Some((head, args)) = words.split_first() else { return false };
    command_matches(pattern, words.iter().map(String::as_str))
        || (approval::executable_name(head) == "git"
            && command_matches(pattern, std::iter::once(head.as_str())
                .chain(approval::git_command_args(args).iter().map(String::as_str))))
}

fn allow_executable(head: &str) -> bool {
    !head.contains(['/', '\\', ':']) && !approval::shell_wrapper(&approval::executable_name(head))
}

fn visible_denied_command(pattern: &str, command: &str) -> bool {
    // In opaque input a visible command can start inside a wrapper's argument or script block.
    let joined = command.replace("`\r\n", "").replace("`\n", "").replace('`', "");
    let unquoted = joined.replace(['"', '\'', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}'], "");
    [joined, unquoted].into_iter().any(|text| {
        let words: Vec<_> = text.split(|c: char| c.is_whitespace()
        || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}' | '"' | '\''
            | '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' | '$' | '#' | ',' | '='))
            .filter(|word| !word.is_empty() && *word != "--%").collect();
        let count = pattern.split(' ').count();
        words.windows(count).any(|prefix| command_matches(pattern, prefix.iter().copied()))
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
        RuleKind::Tool => rule.pattern == tool,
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

    fn iter(&self, effect: RuleEffect) -> impl Iterator<Item = &PermissionRule> {
        self.global.iter().chain(&self.project).filter(move |rule| rule.effect == effect)
    }

    pub(crate) fn deny(&self, tool: &str, args: &Value) -> Option<&str> {
        let command = (tool == "exec_command").then(|| args["cmd"].as_str()).flatten();
        let parsed = command.and_then(approval::command_segments);
        self.iter(RuleEffect::Deny).find(|rule| {
            if rule.kind != RuleKind::Command { return matches_noncommand(rule, tool, args); }
            command.is_some_and(|cmd| {
                let Some(segments) = &parsed else { return visible_denied_command(&rule.pattern, cmd) };
                segments.iter().any(|seg| denied_segment(&rule.pattern, seg))
                    || (segments.iter().any(|seg| approval::shell_wrapper(&approval::executable_name(&seg[0])))
                        && visible_denied_command(&rule.pattern, cmd))
            })
        }).map(|rule| rule.pattern.as_str())
    }

    pub(crate) fn allows(&self, tool: &str, args: &Value) -> bool {
        let tool_allowed = self.iter(RuleEffect::Allow).any(|rule| matches_noncommand(rule, tool, args));
        if tool != "exec_command" { return tool_allowed; }
        args["cmd"].as_str().and_then(approval::command_segments).is_some_and(|segments| {
            !segments.is_empty() && segments.iter().all(|seg| {
                allow_executable(&seg[0])
                    && ((tool_allowed && segments.len() == 1)
                        || self.iter(RuleEffect::Allow).filter(|r| r.kind == RuleKind::Command)
                            .any(|rule| command_matches(&rule.pattern, seg.iter().map(String::as_str))))
            })
        })
    }
}

pub(crate) fn suggest_rule(mode: Permission, tool: &str, args: &Value) -> Option<SuggestedRule> {
    let (kind, pattern) = match tool {
        "exec_command" => {
            let segments = approval::command_segments(args["cmd"].as_str()?)?;
            let [segment] = segments.as_slice() else { return None };
            if !allow_executable(&segment[0]) { return None; }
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
        "write_file" | "edit_file" if mode == Permission::Ask => (RuleKind::Tool, tool.into()),
        "mcp_call" => {
            let server = args["server"].as_str()?;
            let tool = args["tool"].as_str()?;
            if !identifier(server) || !identifier(tool) { return None; }
            (RuleKind::Mcp, format!("{server}/{tool}"))
        }
        _ => return None,
    };
    let pattern = normalize(RuleEffect::Allow, kind, &pattern).ok()?;
    let label = if kind == RuleKind::Tool { format!("Always allow {pattern} in this project") }
        else { format!("Always allow '{pattern}' in this project") };
    Some(SuggestedRule { kind, pattern, label })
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
    Ok(PermissionRulesSnapshot { global: api::global_permission_rules(), project: local })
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

#[cfg(test)]
mod tests {
    use super::*;
    use RuleEffect::{Allow, Deny};
    use RuleKind::{Command, Mcp, Tool, WebFetch};

    fn rule(effect: RuleEffect, kind: RuleKind, pattern: &str) -> PermissionRule {
        PermissionRule { id: "test".into(), effect, kind, pattern: normalize(effect, kind, pattern).unwrap() }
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
        let tool_rule = Rules { global: vec![rule(Allow, Tool, "exec_command")], project: vec![] };
        assert!(tool_rule.allows("exec_command", &json!({"cmd": "cargo test"})));
        assert!(!tool_rule.allows("exec_command", &json!({"cmd": "cargo test; git status"})));
        assert!(!tool_rule.allows("exec_command", &json!({"cmd": "powershell -NoProfile"})));
        let status = Rules { global: vec![rule(Deny, Command, "git status")], project: vec![] };
        assert_eq!(status.deny("exec_command", &json!({"cmd": "git --no-pager status"})), Some("git status"));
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
