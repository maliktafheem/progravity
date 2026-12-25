//! The pull requests a subagent worked on, for its card. A step links the ones that the output of its own command
//! names, when that command does something with a pull request; one that only looks links nothing. How each stands
//! comes from GitHub, and only once the user lets the app look there (`pr_states`).
use super::{checks_of, get, known, one_line, text, CheckState, Trouble, HOST, TITLE};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

/// A step names one, in truth. More than these are a list that somebody printed.
const MOST: usize = 3;
/// So many are asked for at once.
const AT_ONCE: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link { pub repo: String, pub number: u64 }

impl Link {
    pub(crate) fn url(&self) -> String { format!("https://{HOST}/{}/pull/{}", self.repo, self.number) }
}

static CHANGES: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r#"(?i)\bgh(?:\.exe)?["']?\s+(?:pr\s+(?:create|edit|comment|close|reopen|ready|merge|review|update-branch)\b|api\b[^\n;|&]*/pulls\b)"#).unwrap());
/// `gh api` that only reads.
static WRITES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s(?:-X|--method)[\s=]*(?:POST|PATCH|PUT)\b|\s(?:-f|-F|--field|--raw-field|--input)\b").unwrap());
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/pull/(\d{1,10})\b").unwrap());

/// Whether a command does something with a pull request.
fn changes(command: &str) -> bool {
    CHANGES.find_iter(command).any(|m| !m.as_str().to_lowercase().contains("api") || WRITES.is_match(command))
}

/// `command`: what runs in the session that a `write_stdin` step reads.
pub(crate) fn named(ev: &Value, result: &Value, command: Option<&str>) -> Vec<Link> {
    let args = &ev["args"];
    let said = match ev["name"].as_str() {
        Some("exec_command" | "write_stdin") if args["cmd"].as_str().or(command).is_some_and(changes) => text(&result["output"]),
        // GitHub's own MCP server and others like it.
        Some("mcp_call") if ev["ok"] == true && args["tool"].as_str().is_some_and(|t| t.contains("pull_request") && !["get", "list", "search", "read"].iter().any(|r| t.starts_with(r))) => result.to_string(),
        _ => return vec![],
    };
    let mut found: Vec<Link> = vec![];
    for m in ADDRESS.captures_iter(&said) {
        let link = Link { repo: m[1].to_owned(), number: m[2].parse().unwrap_or(0) };
        if link.number > 0 && known(&link.repo).is_ok() && !found.contains(&link) { found.push(link); }
        if found.len() == MOST { break; }
    }
    found
}

/// How one stands. `checks`: as a whole.
#[derive(Debug, PartialEq, Serialize)]
pub struct Standing {
    #[serde(flatten)]
    link: Link,
    title: String,
    state: &'static str,
    checks: Option<CheckState>,
    conflicts: bool,
}

async fn standing(link: Link) -> Result<Standing, Trouble> {
    let whole = get(&format!("repos/{}/pulls/{}", link.repo, link.number)).await?;
    let state = super::state(&whole);
    let live = matches!(state, "open" | "draft");
    let checks = if live { checks_of(&link.repo, &text(&whole["head"]["sha"])).await? } else { vec![] };
    let any = |wanted: CheckState| checks.iter().any(|c| c.state == wanted);
    let checks = [CheckState::Failed, CheckState::Cancelled, CheckState::Running, CheckState::Passed].into_iter().find(|s| any(s.clone()));
    Ok(Standing { title: one_line(&text(&whole["title"]), TITLE), state, checks, conflicts: live && whole["mergeable"] == false, link })
}

/// Those that GitHub says something about. Without `gh`, a sign-in or access the cards still have the number and the link.
#[tauri::command]
pub async fn pr_states(webview: tauri::Webview, links: Vec<Link>) -> Result<Vec<Standing>, String> {
    crate::attach::main_only(&webview)?;
    states(links).await
}

pub(super) async fn states(links: Vec<Link>) -> Result<Vec<Standing>, String> {
    let mut found = vec![];
    for link in links.into_iter().take(AT_ONCE) {
        known(&link.repo)?;
        match standing(link).await {
            Ok(s) => found.push(s),
            Err(Trouble::NotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_step_links_what_its_own_command_did_and_no_more() {
        let step = |cmd: &str, output: &str| named(&json!({ "name": "exec_command", "ok": true, "args": { "cmd": cmd } }), &json!({ "exit_code": 0, "output": output }), None)
            .into_iter().map(|l| format!("{}#{}", l.repo, l.number)).collect::<Vec<_>>();
        let url = "\nhttps://github.com/acme/shop/pull/18\n";
        for cmd in ["gh pr create --title 'Fix' --body 'as in https://github.com/acme/shop/pull/7'", "cd web; gh.exe pr ready 18", "git push; & \"gh\" pr edit 18 --add-label bug",
            "gh api repos/acme/shop/pulls -X POST --input body.json", "gh api repos/acme/shop/pulls -f title=Fix -f head=fix"] {
            assert_eq!(step(cmd, url), ["acme/shop#18"], "{cmd}");
        }
        assert_eq!(step("gh pr comment 18 --body ok", "https://github.com/acme/shop/pull/18#issuecomment-5\nhttps://github.com/acme/shop/pull/18"), ["acme/shop#18"]);
        // The pull request that is there already is the one it is about.
        assert_eq!(step("gh pr create --fill", "a pull request for branch \"fix\" into branch \"main\" already exists:\nhttps://github.com/acme/shop/pull/18"), ["acme/shop#18"]);
        for cmd in ["gh pr view 18", "gh pr list", "gh pr checks 18", "gh api repos/acme/shop/pulls", "cat notes.md", "echo gh prcreate", "git log"] {
            assert_eq!(step(cmd, url), Vec::<String>::new(), "{cmd}");
        }
        for output in ["https://github.com/acme/shop/pulls", "https://github.com.evil.example/acme/shop/pull/18", "https://github.com/../shop/pull/18", "https://github.com/acme/shop/pull/0", ""] {
            assert!(step("gh pr create", output).is_empty(), "{output}");
        }
        let many = (1..9).map(|n| format!("https://github.com/acme/shop/pull/{n}")).collect::<Vec<_>>().join("\n");
        assert_eq!(step("gh pr close 1 2 3", &many).len(), MOST);
        // It printed the address only when the command was read again, and other servers name it in their answer.
        let read = json!({ "name": "write_stdin", "ok": true, "args": { "session_id": 4 } });
        assert_eq!(named(&read, &json!({ "output": url }), Some("gh pr create")).len(), 1);
        assert!(named(&read, &json!({ "output": url }), Some("npm test")).is_empty() && named(&read, &json!({ "output": url }), None).is_empty());
        let call = |tool: &str, ok: bool| named(&json!({ "name": "mcp_call", "ok": ok, "args": { "server": "github", "tool": tool } }), &json!({ "content": [{ "text": "{\"html_url\":\"https://github.com/acme/shop/pull/18\"}" }] }), None).len();
        assert_eq!((call("create_pull_request", true), call("get_pull_request", true), call("create_pull_request", false), call("create_issue", true)), (1, 0, 0, 0));
    }
}
