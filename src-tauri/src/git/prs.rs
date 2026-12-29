//! The pull request of the open branch on GitHub, for the Git panel: opened, looked at and answered from there.
//!
//! Everything goes through GitHub's own `gh`, signed in as the user on this computer. The app never asks for,
//! reads or keeps that sign-in, and it talks to github.com only. What comes back (titles, comments, logs) is
//! text of other people: shown as plain text, and given to Gemini as data.
pub(crate) mod links;
mod logs;
pub(crate) mod watch;

use super::{execute, execute_program, git_command, mutation, project_repo, push_locked, run, Failed, Output, METADATA_LIMIT};
use crate::store;
use serde::Serialize;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::process::Command;

const HOST: &str = "github.com";
/// The answers the app reads: lists of at most 100 entries, and the comments' own words.
const ANSWER: usize = 8 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(30);
const NO_TOOL: &str = "GitHub's own tool, gh, is not installed on this computer.";
const SIGNED_OUT: &str = "gh is not signed in to GitHub on this computer.";
/// What one comment shows, and what of it goes to Gemini.
const COMMENT: usize = 4 * 1024;
const MOST_COMMENTS: usize = 60;
const TITLE: usize = 256;
const BODY: usize = 60_000;

/// Why GitHub gave no answer.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Trouble {
    NoTool,
    SignedOut,
    /// Not there, or not for this account: GitHub says 404 to both.
    NotFound,
    Other(String),
}

impl From<Trouble> for String {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::NoTool => NO_TOOL.into(),
            Trouble::SignedOut => SIGNED_OUT.into(),
            Trouble::NotFound => "GitHub did not find it, or the account that gh is signed in with may not see it.".into(),
            Trouble::Other(text) => text,
        }
    }
}

pub(super) struct Reply { pub code: Option<i32>, pub stdout: Vec<u8>, pub stderr: String }

#[cfg(test)]
type Fake = Box<dyn FnMut(&[&str], Option<&Value>) -> Reply + Send>;
#[cfg(test)]
static FAKE: std::sync::Mutex<Option<Fake>> = std::sync::Mutex::new(None);

/// One request with `gh api`. It runs outside the project, so nothing a repository brings can change it.
async fn gh(args: &[&str], body: Option<&Value>, limit: usize, time: Duration) -> Result<Reply, Trouble> {
    #[cfg(test)]
    if let Some(fake) = FAKE.lock().unwrap().as_mut() { return Ok(fake(args, body)); }
    let mut command = Command::new("gh");
    command.current_dir(std::env::temp_dir()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    {
        // A gh installed while the app sat in the tray is found too.
        let mut vars: Vec<_> = std::env::vars_os().filter(|(name, _)| name.eq_ignore_ascii_case("PATH")).collect();
        crate::shell::user_path::refresh(&mut vars);
        command.envs(vars);
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    for (name, value) in [("GH_PROMPT_DISABLED", "1"), ("GH_NO_UPDATE_NOTIFIER", "1"), ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
        ("GH_SPINNER_DISABLED", "1"), ("NO_COLOR", "1"), ("GH_PAGER", "cat")] { command.env(name, value); }
    // GH_DEBUG prints requests, and the others would send them elsewhere.
    for name in ["GH_DEBUG", "DEBUG", "GH_HOST", "GH_REPO", "GH_FORCE_TTY", "CLICOLOR_FORCE"] { command.env_remove(name); }
    let input = body.map(|body| body.to_string());
    let out = execute_program(time, command, args, limit, input.as_deref().map(str::as_bytes)).await.map_err(|failed| match failed {
        Failed::Start(e) if e.kind() == std::io::ErrorKind::NotFound => Trouble::NoTool,
        Failed::Start(e) => Trouble::Other(format!("Could not start gh: {e}")),
        Failed::Time => Trouble::Other(format!("GitHub did not answer within {} seconds.", time.as_secs())),
        Failed::Read(e) => Trouble::Other(format!("Could not read what gh said: {e}")),
    })?;
    Ok(Reply { code: out.status.code(), stdout: out.stdout, stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
}

/// Bytes of an answer of api.github.com.
pub(super) async fn fetch(method: &str, path: &str, body: Option<&Value>, limit: usize, time: Duration) -> Result<Vec<u8>, Trouble> {
    let mut args = vec!["api", "--hostname", HOST, "--method", method, "-H", "Accept: application/vnd.github+json", path];
    if body.is_some() { args.extend(["--input", "-"]); }
    let reply = gh(&args, body, limit, time).await?;
    match reply.code {
        Some(0) => Ok(reply.stdout),
        // 4: gh has no sign-in for this host. 401: it has one that no longer works.
        Some(4) => Err(Trouble::SignedOut),
        _ if reply.stderr.contains("HTTP 401") || reply.stderr.contains("gh auth login") => Err(Trouble::SignedOut),
        _ if reply.stderr.contains("HTTP 404") => Err(Trouble::NotFound),
        _ if reply.stderr.contains("error connecting to") => Err(Trouble::Other("GitHub could not be reached. Check the internet connection.".into())),
        _ => Err(Trouble::Other(said(&reply))),
    }
}

/// GitHub's own words for what it refused, in one line.
fn said(reply: &Reply) -> String {
    let answer: Value = serde_json::from_slice(&reply.stdout).unwrap_or_default();
    let mut words: Vec<_> = answer["errors"].as_array().into_iter().flatten()
        .filter_map(|e| e["message"].as_str().or(e.as_str())).map(str::to_owned).collect();
    if words.is_empty() { words.extend(answer["message"].as_str().map(str::to_owned)); }
    if words.is_empty() { words.extend(reply.stderr.lines().map(|l| l.trim_start_matches("gh: ").trim()).find(|l| !l.is_empty()).map(str::to_owned)); }
    if words.is_empty() { return "GitHub gave no answer. Check the internet connection and try again.".into(); }
    let text = one_line(&words.join(". "), 300);
    format!("GitHub: {}{}", text, if text.ends_with('.') { "" } else { "." })
}

async fn get(path: &str) -> Result<Value, Trouble> {
    let bytes = fetch("GET", path, None, ANSWER, TIME).await?;
    serde_json::from_slice(&bytes).map_err(|_| Trouble::Other("GitHub's answer could not be read.".into()))
}

async fn send(path: &str, body: &Value) -> Result<Value, Trouble> {
    let bytes = fetch("POST", path, Some(body), ANSWER, TIME).await?;
    serde_json::from_slice(&bytes).map_err(|_| Trouble::Other("GitHub's answer could not be read.".into()))
}

/// Text of other people without what a screen does not show: control characters, and marks that turn or hide text.
pub(super) fn visible(text: &str) -> String {
    text.chars().filter(|c| match c {
        '\n' | '\t' => true,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}' => false,
        c => !c.is_control(),
    }).collect()
}

fn one_line(text: &str, most: usize) -> String {
    let text = visible(&text.replace(['\n', '\r', '\t'], " "));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= most { text } else { text.chars().take(most).chain(['…']).collect() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Repo { owner: String, name: String }

impl Repo {
    pub(super) fn full(&self) -> String { format!("{}/{}", self.owner, self.name) }

    /// The repository on github.com that a remote's address names. The address may hold a password: only the
    /// two names leave this function.
    fn of(address: &str) -> Option<Self> {
        let address = address.trim();
        let (host, path) = match address.split_once("://") {
            Some((scheme, rest)) => {
                if !matches!(scheme, "https" | "http" | "ssh" | "git" | "git+ssh") { return None; }
                let (place, path) = rest.split_once('/')?;
                let host = place.rsplit_once('@').map_or(place, |(_, host)| host);
                (host.split(':').next()?, path)
            }
            // git@github.com:owner/name
            None => {
                let (place, path) = address.split_once(':')?;
                (place.rsplit_once('@').map_or(place, |(_, host)| host), path)
            }
        };
        if !["github.com", "www.github.com", "ssh.github.com"].iter().any(|ours| host.eq_ignore_ascii_case(ours)) { return None; }
        let mut parts = path.trim_matches('/').split('/');
        let (owner, name) = (parts.next()?, parts.next()?);
        let name = name.strip_suffix(".git").unwrap_or(name);
        let fits = |part: &str| !part.is_empty() && part.len() <= 100 && part != "." && part != ".."
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        (parts.next().is_none() && fits(owner) && fits(name)).then(|| Self { owner: owner.into(), name: name.into() })
    }
}

/// A branch or a file name as part of an address.
fn encoded(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The open branch as Git knows it here.
pub(super) struct Local {
    branch: Option<String>,
    head: Option<String>,
    repo: Repo,
    remote: String,
    /// The branch's name there, which may differ.
    theirs: Option<String>,
}

impl Local {
    pub(super) fn matches_push(&self, branch: &str, remote: &str, destination: &str) -> bool {
        self.remote == remote && self.branch.as_deref() == branch.strip_prefix("refs/heads/")
            && self.theirs.as_deref() == destination.strip_prefix("refs/heads/")
    }

    pub(super) fn commit(&self) -> Option<&str> { self.head.as_deref() }
}

/// A read that the panel makes by itself. It runs nothing that the repository's own settings name: no program that
/// checks signatures, and no fetch of what a partial clone left out.
async fn look(root: &Path, args: &[&str]) -> Result<Output, String> {
    let mut command = git_command(root, true);
    command.args(["-c", "log.showSignature=false"]).env("GIT_NO_LAZY_FETCH", "1");
    execute(command, args, METADATA_LIMIT, None).await
}

/// None: this branch goes to no repository on github.com.
async fn local(root: &Path) -> Result<Option<Local>, String> {
    let line = |out: Output| -> Result<Option<String>, String> {
        Ok(if out.status.success() { Some(out.metadata()?.trim_end().to_owned()).filter(|s| !s.is_empty()) } else { None })
    };
    let branch = line(look(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await?)?;
    let head = line(look(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?)?;
    let mut remote = "origin".to_owned();
    let mut theirs = branch.clone();
    if let Some(branch) = &branch {
        let set = |key: &str| format!("branch.{branch}.{key}");
        let (name, target) = (look(root, &["config", "--get", &set("remote")]).await?, look(root, &["config", "--get", &set("merge")]).await?);
        if let Some(name) = line(name)?.filter(|name| name != ".") {
            remote = name;
            if let Some(target) = line(target)?.as_deref().and_then(|target| target.strip_prefix("refs/heads/")) { theirs = Some(target.to_owned()); }
        }
    }
    // `gh pr checkout` of somebody's fork writes the address itself where a remote's name stands.
    let address = if remote.contains(':') { remote.clone() } else {
        match line(look(root, &["remote", "get-url", "--", &remote]).await?)? { Some(address) => address, None => return Ok(None) }
    };
    Ok(Repo::of(&address).map(|repo| Local { branch, head, repo, remote, theirs }))
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CheckState { Running, Passed, Failed, Cancelled, Skipped }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub(super) name: String,
    pub(super) state: CheckState,
    pub(super) url: Option<String>,
    /// The check run's id, and the job of GitHub Actions behind it, whose log can be read.
    #[serde(skip)]
    pub(super) id: Option<u64>,
    #[serde(skip)]
    pub(super) job: Option<u64>,
    /// A check run, which can say more on its own page. The older kind, a status, has only a name and a link.
    #[serde(skip)]
    pub(super) run: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Comment {
    id: u64,
    /// `line`: on a line of a file. `review`: what a review says as a whole. `talk`: under the pull request.
    kind: &'static str,
    author: String,
    /// The author works on the repository. Anyone can write under a public one.
    member: bool,
    mine: bool,
    text: String,
    cut: bool,
    path: Option<String>,
    line: Option<u64>,
    at: String,
    /// The comment this one answers.
    answers: Option<u64>,
    /// Somebody marked the conversation as settled. None: GitHub did not say.
    resolved: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct Pr {
    number: u64,
    title: String,
    url: String,
    state: &'static str,
    base: String,
    conflicts: Option<bool>,
    /// This computer's branch against the pull request's: `same`, `ahead` (not pushed yet) or `other`.
    here: &'static str,
    checks: Vec<Check>,
    comments: Vec<Comment>,
    more_comments: bool,
    approved: Vec<String>,
    changes_asked: Vec<String>,
    /// A chat gets the checks that fail.
    watch: Option<watch::View>,
}

#[derive(Serialize)]
pub struct Offer {
    title: String,
    body: String,
    /// None: this computer does not have the branch it goes into, so nothing could be counted.
    commits: Option<u64>,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Pulls {
    /// Not on GitHub: the panel shows nothing.
    None,
    /// GitHub was not asked: the user has not said that the app may look there.
    Off { repo: String },
    NoTool,
    SignedOut,
    NoAccess { repo: String },
    Ready {
        repo: String,
        public: bool,
        /// Where a pull request goes: the repository this one was copied from, if it was.
        into: String,
        base: String,
        branch: Option<String>,
        head: Option<String>,
        pr: Option<Box<Pr>>,
        offer: Option<Offer>,
    },
}

fn text(value: &Value) -> String { value.as_str().unwrap_or_default().to_owned() }

/// Links the app shows open in the browser: only GitHub's own page for the pull request, and a check's page.
fn web(value: &Value) -> Option<String> {
    let url = url::Url::parse(value.as_str()?).ok()?;
    (url.scheme() == "https" && url.username().is_empty() && url.password().is_none()).then(|| url.to_string())
}

/// The checks of one commit. GitHub lists a check again for each event that ran it, so of one name the newest
/// counts, and one that was skipped never hides one that ran. Jobs of two workflows can have one name, and both
/// count (`name_workflows`).
fn checks(runs: &Value, statuses: &Value) -> Vec<Check> {
    let mut all: Vec<(String, Check)> = Vec::new();
    let mut add = |from: String, check: Check| {
        match all.iter_mut().find(|(other, c)| *other == from && c.name == check.name) {
            Some((_, old)) => {
                let better = match (&old.state, &check.state) {
                    (CheckState::Skipped, CheckState::Skipped) => check.id > old.id,
                    (_, CheckState::Skipped) => false,
                    (CheckState::Skipped, _) => true,
                    _ => check.id > old.id,
                };
                if better { *old = check; }
            }
            None => all.push((from, check)),
        }
    };
    for run in runs["check_runs"].as_array().into_iter().flatten() {
        let state = match (run["status"].as_str(), run["conclusion"].as_str()) {
            (Some("completed"), Some("success" | "neutral")) => CheckState::Passed,
            (Some("completed"), Some("skipped" | "stale")) => CheckState::Skipped,
            (Some("completed"), Some("cancelled")) => CheckState::Cancelled,
            (Some("completed"), _) => CheckState::Failed,
            _ => CheckState::Running,
        };
        let url = web(&run["details_url"]).or_else(|| web(&run["html_url"]));
        let job = run["app"]["slug"].as_str().filter(|slug| *slug == "github-actions")
            .and(url.as_deref()).and_then(|url| url.rsplit_once("/job/")).and_then(|(_, id)| id.split(['?', '#', '/']).next()?.parse().ok());
        add(format!("{} {}", text(&run["app"]["slug"]), run["workflow"]), Check { name: one_line(&text(&run["name"]), 120), state, url, id: run["id"].as_u64(), job, run: true });
    }
    // The older way for a service to report. GitHub lists the newest of each name first.
    for status in statuses["statuses"].as_array().into_iter().flatten() {
        let state = match status["state"].as_str() { Some("success") => CheckState::Passed, Some("pending") => CheckState::Running, _ => CheckState::Failed };
        add("status".into(), Check { name: one_line(&text(&status["context"]), 120), state, url: web(&status["target_url"]), id: status["id"].as_u64(), job: None, run: false });
    }
    let rank = |state: &CheckState| match state { CheckState::Failed => 0, CheckState::Cancelled => 1, CheckState::Running => 2, CheckState::Passed => 3, CheckState::Skipped => 4 };
    let mut all: Vec<_> = all.into_iter().map(|(_, check)| check).collect();
    all.sort_by(|a, b| rank(&a.state).cmp(&rank(&b.state)).then_with(|| a.name.cmp(&b.name)));
    all
}

/// GitHub gives 100 entries at a time. A project with more checks than this has none that a person reads one by one.
const PAGES: u64 = 5;

pub(super) async fn checks_of(repo: &str, sha: &str) -> Result<Vec<Check>, Trouble> {
    let (first, statuses) = (format!("repos/{repo}/commits/{sha}/check-runs?per_page=100"), format!("repos/{repo}/commits/{sha}/status?per_page=100"));
    async fn pages(path: &str, field: &str) -> Result<Value, Trouble> {
        let mut result = get(path).await?;
        let count = result["total_count"].as_u64().unwrap_or(0);
        let incomplete = || Trouble::Other("GitHub did not return a complete list of checks. Check the pull request on GitHub.".into());
        if count > PAGES * 100 { return Err(incomplete()); }
        for page in 2..=count.div_ceil(100) {
            let mut more = get(&format!("{path}&page={page}")).await?;
            result[field].as_array_mut().ok_or_else(incomplete)?.append(more[field].as_array_mut().ok_or_else(incomplete)?);
        }
        if result[field].as_array().is_none_or(|rows| rows.len() < count as usize) { return Err(incomplete()); }
        Ok(result)
    }
    let (mut runs, statuses) = tokio::try_join!(pages(&first, "check_runs"), pages(&statuses, "statuses"))?;
    name_workflows(repo, sha, &mut runs).await?;
    Ok(checks(&runs, &statuses))
}

/// Says of each check which workflow ran it, when two of one name came from different runs: the same workflow
/// again, or another one. GitHub is asked only then.
async fn name_workflows(repo: &str, sha: &str, runs: &mut Value) -> Result<(), Trouble> {
    let Some(list) = runs["check_runs"].as_array_mut() else { return Ok(()) };
    let suite = |run: &Value| run["check_suite"]["id"].as_u64();
    let mut seen = std::collections::HashMap::new();
    if list.iter().all(|run| *seen.entry(text(&run["name"])).or_insert(suite(run)) == suite(run)) { return Ok(()); }
    let all = get(&format!("repos/{repo}/actions/runs?head_sha={sha}&per_page=100")).await?;
    for run in list {
        let from = all["workflow_runs"].as_array().into_iter().flatten().find(|w| w["check_suite_id"].as_u64().is_some_and(|id| Some(id) == suite(run)));
        run["workflow"] = from.map_or(Value::Null, |w| w["workflow_id"].clone());
    }
    Ok(())
}

/// A Markdown comment without the parts its page does not show either.
fn words(raw: &str) -> (String, bool) {
    static HIDDEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?s)<!--.*?(?:-->|\z)").unwrap());
    let all = visible(&HIDDEN.replace_all(&raw.replace("\r\n", "\n"), "")).trim().to_owned();
    let end = all.floor_char_boundary(all.len().min(COMMENT));
    (all[..end].to_owned(), end < all.len())
}

fn comment(raw: &Value, kind: &'static str, me: &str) -> Option<Comment> {
    let (text, cut) = words(raw["body"].as_str()?);
    if text.is_empty() { return None; }
    let author = raw["user"]["login"].as_str().unwrap_or("ghost");
    Some(Comment {
        id: raw["id"].as_u64()?, kind, author: one_line(author, 60),
        member: matches!(raw["author_association"].as_str(), Some("OWNER" | "MEMBER" | "COLLABORATOR")),
        mine: author.eq_ignore_ascii_case(me), text, cut,
        path: raw["path"].as_str().map(|p| one_line(p, 260)),
        line: raw["line"].as_u64().or_else(|| raw["original_line"].as_u64()),
        at: self::text(if kind == "review" { &raw["submitted_at"] } else { &raw["created_at"] }),
        answers: raw["in_reply_to_id"].as_u64(), resolved: None,
    })
}

/// Who approved and who asked for changes: each reviewer's newest word that says either.
fn verdicts(reviews: &Value) -> (Vec<String>, Vec<String>) {
    let mut last: Vec<(String, &str)> = Vec::new();
    for review in reviews.as_array().into_iter().flatten() {
        let (Some(who), Some(state)) = (review["user"]["login"].as_str(), review["state"].as_str()) else { continue };
        if !matches!(state, "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED") { continue; }
        last.retain(|(name, _)| name != who);
        last.push((who.to_owned(), state));
    }
    let of = |wanted| last.iter().filter(|(_, state)| *state == wanted).map(|(name, _)| one_line(name, 60)).collect();
    (of("APPROVED"), of("CHANGES_REQUESTED"))
}

/// Which conversations on lines are settled. Only GitHub's other interface says that; without its answer the
/// comments show all the same.
async fn resolved(repo: &Repo, number: u64) -> Vec<(u64, bool)> {
    const ASK: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){\
        reviewThreads(first:100){nodes{isResolved comments(first:1){nodes{databaseId}}}}}}}";
    let body = json!({ "query": ASK, "variables": { "owner": repo.owner, "name": repo.name, "number": number } });
    let Ok(answer) = send("graphql", &body).await else { return vec![] };
    answer["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"].as_array().into_iter().flatten()
        .filter_map(|t| Some((t["comments"]["nodes"][0]["databaseId"].as_u64()?, t["isResolved"].as_bool()?))).collect()
}

/// The account `gh` works as. It changes only when the user signs in again, so it is asked for once an hour.
async fn me() -> String {
    static ME: std::sync::Mutex<Option<(std::time::Instant, String)>> = std::sync::Mutex::new(None);
    if let Some((at, name)) = ME.lock().unwrap().clone().filter(|_| !cfg!(test)) { if at.elapsed() < Duration::from_secs(3600) { return name; } }
    let name = get("user").await.map(|user| text(&user["login"])).unwrap_or_default();
    if !name.is_empty() { *ME.lock().unwrap() = Some((std::time::Instant::now(), name.clone())); }
    name
}

/// `pr`: the pull request itself, which counts its comments. The newest are what matters, and those under it are
/// listed oldest first.
async fn comments_of(repo: &Repo, number: u64, pr: &Value) -> Result<(Vec<Comment>, bool, Vec<String>, Vec<String>), Trouble> {
    let at = format!("repos/{}", repo.full());
    let under = pr["comments"].as_u64().unwrap_or(0);
    let last = under.div_ceil(100).max(1);
    let (lines, talk, reviews) = (format!("{at}/pulls/{number}/comments?per_page=100&sort=created&direction=desc"),
        format!("{at}/issues/{number}/comments?per_page=100&page={last}"), format!("{at}/pulls/{number}/reviews?per_page=100"));
    // Oldest first, and only the newest of each reviewer says how they stand.
    let reviews = async {
        let mut all = vec![];
        for page in 1..=PAGES {
            let next = get(&format!("{reviews}&page={page}")).await?;
            let rows = next.as_array().map_or(&[][..], Vec::as_slice);
            all.extend_from_slice(rows);
            if rows.len() < 100 { break; }
        }
        Ok::<_, Trouble>(Value::from(all))
    };
    let (me, settled, lines, talk, reviews) = tokio::join!(me(), resolved(repo, number), get(&lines), get(&talk), reviews);
    let (lines, talk, reviews) = (lines?, talk?, reviews?);
    let mut all: Vec<Comment> = Vec::new();
    for (list, kind) in [(&lines, "line"), (&talk, "talk"), (&reviews, "review")] {
        all.extend(list.as_array().into_iter().flatten().filter_map(|raw| comment(raw, kind, &me)));
    }
    for c in all.iter_mut().filter(|c| c.kind == "line") {
        let first = c.answers.unwrap_or(c.id);
        c.resolved = settled.iter().find(|(id, _)| *id == first).map(|(_, done)| *done);
    }
    // ISO times sort as text. An answer stays with what it answers in the window.
    all.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
    let more = all.len() > MOST_COMMENTS || last > 1 || pr["review_comments"].as_u64().unwrap_or(0) > 100;
    all.truncate(MOST_COMMENTS);
    all.reverse();
    let (approved, asked) = verdicts(&reviews);
    Ok((all, more, approved, asked))
}

/// The branch's pull request among the newest ones from it: an open one, or the last one when nothing was
/// added since it was merged or closed.
fn pick<'a>(list: &'a Value, head: Option<&str>) -> Option<&'a Value> {
    let list = list.as_array()?;
    list.iter().find(|pr| pr["state"] == "open").or_else(|| list.iter().find(|pr| head.is_some() && pr["head"]["sha"].as_str() == head))
}

async fn find(local: &Local, into: &str) -> Result<Option<Value>, Trouble> {
    let Some(branch) = &local.theirs else { return Ok(None) };
    let list = get(&format!("repos/{into}/pulls?state=all&sort=updated&direction=desc&per_page=20&head={}:{}", local.repo.owner, encoded(branch))).await?;
    Ok(pick(&list, local.head.as_deref()).cloned())
}

/// What the user has against the pull request's newest commit.
async fn compare(root: &Path, head: Option<&str>, theirs: &str) -> &'static str {
    let Some(head) = head else { return "other" };
    if head == theirs { return "same"; }
    let known = theirs.len() >= 40 && theirs.bytes().all(|b| b.is_ascii_hexdigit());
    let ahead = known && look(root, &["merge-base", "--is-ancestor", theirs, "HEAD"]).await.is_ok_and(|out| out.status.success());
    if ahead { "ahead" } else { "other" }
}

/// The branch it goes into as this computer has it. A fork often has it from the remote `upstream`.
async fn base_ref(root: &Path, remote: &str, base: &str, fork: bool) -> Option<String> {
    let upstream = fork.then(|| format!("refs/remotes/upstream/{base}"));
    for name in upstream.into_iter().chain([format!("refs/remotes/{remote}/{base}"), format!("refs/heads/{base}")]) {
        if look(root, &["rev-parse", "--verify", "--quiet", &name]).await.is_ok_and(|out| out.status.success()) { return Some(name); }
    }
    None
}

/// A title and a text to start from, made of the branch's own commits and the project's template. None when the
/// branch has nothing that `base` lacks.
async fn offer(root: &Path, local: &Local, base: &str, fork: bool) -> Result<Option<Offer>, String> {
    let Some(branch) = &local.branch else { return Ok(None) };
    let Some(from) = base_ref(root, &local.remote, base, fork).await else {
        return Ok(Some(Offer { title: one_line(&spoken(branch), TITLE), body: template(root).unwrap_or_default(), commits: None }));
    };
    let range = format!("{from}..HEAD");
    let commits: u64 = look(root, &["rev-list", "--count", &range, "--"]).await?.check("log")?.metadata()?.trim().parse().unwrap_or(0);
    if commits == 0 { return Ok(None); }
    let log = look(root, &["log", "--no-merges", "--reverse", "--max-count=100", "-z", "--format=%s%n%b", &range, "--"]).await?.check("log")?;
    let log = String::from_utf8_lossy(&log.stdout).into_owned();
    let messages: Vec<(String, String)> = log.split('\0').filter(|m| !m.trim().is_empty()).map(|m| {
        let (subject, body) = m.split_once('\n').unwrap_or((m, ""));
        // Who wrote a commit with whom is the commit's own matter.
        let body = body.lines().filter(|l| { let l = l.to_lowercase(); !l.starts_with("co-authored-by:") && !l.starts_with("signed-off-by:") });
        (subject.trim().to_owned(), body.collect::<Vec<_>>().join("\n").trim().to_owned())
    }).collect();
    let title = match messages.as_slice() { [(subject, _)] => subject.clone(), _ => spoken(branch) };
    let mut body = match messages.as_slice() {
        [(_, body)] => body.clone(),
        many => many.iter().take(30).map(|(subject, _)| format!("- {subject}")).collect::<Vec<_>>().join("\n"),
    };
    if let Some(template) = template(root) {
        if !body.is_empty() { body.push_str("\n\n"); }
        body.push_str(&template);
    }
    Ok(Some(Offer { title: one_line(&title, TITLE), body, commits: Some(commits) }))
}

/// `feat/json-export` as words: "Json export".
fn spoken(branch: &str) -> String {
    let words = branch.rsplit('/').next().unwrap_or(branch).replace(['-', '_'], " ");
    let mut chars = words.trim().chars();
    chars.next().map_or_else(|| branch.to_owned(), |first| first.to_uppercase().chain(chars).collect())
}

fn template(root: &Path) -> Option<String> {
    let mut found = None;
    for folder in ["", ".github", "docs"] {
        if !folder.is_empty() && crate::tools::resolve_at(root, Path::new(folder), false).is_err() { continue; }
        let Ok(entries) = std::fs::read_dir(root.join(folder)) else { continue };
        found = entries.flatten().find(|e| e.file_name().eq_ignore_ascii_case("pull_request_template.md") && e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).or(found);
    }
    let path = crate::tools::resolve_at(root, found?.strip_prefix(root).ok()?, false).ok()?;
    let (file, _) = crate::tools::open_plain_file(&path, crate::tools::SHARE_ALL).ok()?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(file, 16 * 1024), &mut text).ok()?;
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

async fn pulls(root: &Path, look: bool) -> Result<Pulls, String> {
    let Some(local) = local(root).await? else { return Ok(Pulls::None) };
    if !look { return Ok(Pulls::Off { repo: local.repo.full() }); }
    let repo = match get(&format!("repos/{}", local.repo.full())).await {
        Ok(repo) => repo,
        Err(Trouble::NoTool) => return Ok(Pulls::NoTool),
        Err(Trouble::SignedOut) => return Ok(Pulls::SignedOut),
        Err(Trouble::NotFound) => return Ok(Pulls::NoAccess { repo: local.repo.full() }),
        Err(e) => return Err(e.into()),
    };
    let own = local.repo.full();
    // A fork's pull requests go to the repository it was copied from, or stay in the fork.
    let parent = repo["fork"].as_bool().unwrap_or(false).then(|| repo["parent"]["full_name"].as_str()).flatten()
        .filter(|name| Repo::of(&format!("https://{HOST}/{name}")).is_some());
    let mut into = parent.unwrap_or(&own).to_owned();
    let mut found = find(&local, &into).await?;
    if found.is_none() && parent.is_some() {
        found = find(&local, &own).await?.filter(|pr| pr["state"] == "open");
        if found.is_some() { into = own.clone(); }
    }
    let target = if into == own { &repo } else { &repo["parent"] };
    let base = text(&target["default_branch"]);
    let public = target["private"] == false;
    let pr = match found {
        Some(pr) => Some(Box::new(describe(root, &local, &into, &pr).await?)),
        None => None,
    };
    let offer = match &pr {
        Some(pr) if matches!(pr.state, "open" | "draft") => None,
        _ if own == into && local.theirs.as_deref() == Some(base.as_str()) => None,
        _ => offer(root, &local, &base, into != own).await?,
    };
    Ok(Pulls::Ready { repo: own, public, into, base, branch: local.branch, head: local.head, pr, offer })
}

/// Of a pull request that was read by its number.
fn state(whole: &Value) -> &'static str {
    match (whole["state"].as_str(), whole["merged"].as_bool(), whole["draft"].as_bool()) {
        (_, Some(true), _) => "merged",
        (Some("open"), _, Some(true)) => "draft",
        (Some("open"), ..) => "open",
        _ => "closed",
    }
}

async fn describe(root: &Path, local: &Local, into: &str, found: &Value) -> Result<Pr, String> {
    let number = found["number"].as_u64().ok_or("GitHub's answer could not be read.")?;
    let sha = super::object_id(&text(&found["head"]["sha"]))?.to_owned();
    let repo = Repo::of(&format!("https://{HOST}/{into}")).ok_or("GitHub's answer could not be read.")?;
    // The list does not say whether it can be merged, nor that it was.
    let whole = get(&format!("repos/{into}/pulls/{number}")).await?;
    let (checks, talk) = tokio::try_join!(checks_of(into, &sha), comments_of(&repo, number, &whole))?;
    let state = state(&whole);
    let (comments, more_comments, approved, changes_asked) = talk;
    Ok(Pr {
        number, state, checks, comments, more_comments, approved, changes_asked,
        title: one_line(&text(&whole["title"]), TITLE), base: text(&whole["base"]["ref"]),
        url: web(&whole["html_url"]).unwrap_or_else(|| format!("https://{HOST}/{into}/pull/{number}")),
        // GitHub works this out after each push, and says null until it knows.
        conflicts: whole["mergeable"].as_bool().map(|fine| !fine).filter(|_| matches!(state, "open" | "draft")),
        here: compare(root, local.head.as_deref(), &sha).await,
        watch: watch::view(into, number),
    })
}

/// `chat`: the chat whose folder is open (a worktree's), as for every Git call. Without `look`, GitHub is not asked.
#[tauri::command]
pub async fn pr_status(webview: tauri::Webview, project: String, chat: Option<String>, look: bool) -> Result<Pulls, String> {
    crate::attach::main_only(&webview)?;
    let root = super::owner_workspace_root(&project, chat.as_deref())?;
    let Some(root) = super::work_tree(&root).await? else { return Ok(Pulls::None) };
    pulls(&root, look).await
}

/// A branch of its own for what is changed here, so that a pull request can come from it. Nothing is lost or moved.
#[tauri::command]
pub async fn git_branch_create(webview: tauri::Webview, project: String, chat: Option<String>, name: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    branch_create(&project_repo(&project, chat.as_deref()).await?, &name).await
}

async fn branch_create(root: &Path, name: &str) -> Result<(), String> {
    let _lock = mutation()?;
    let name = name.trim();
    if name.starts_with('-') || !look(root, &["check-ref-format", "--branch", name]).await?.status.success() {
        return Err("Git does not take that as a branch name. Use letters, digits, - and /, without spaces.".into());
    }
    if look(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).await?.status.success() {
        return Err(format!("The branch {name} exists already."));
    }
    run(root, &["checkout", "--no-track", "-b", name], false, METADATA_LIMIT).await?.check("checkout").map(drop)
}

#[derive(Serialize)]
pub struct Opened { number: u64, url: String }

#[derive(serde::Deserialize)]
pub struct Approval {
    repo: String,
    into: String,
    public: bool,
    branch: String,
    head: String,
}

async fn verify_push(root: &Path, local: &Local, approved: &Approval) -> Result<(), String> {
    let changed = "The branch, commit or push destination changed. Refresh the pull request before pushing.";
    if local.branch.as_ref() != Some(&approved.branch) || local.theirs != local.branch ||
        local.head.as_ref() != Some(&approved.head) || local.repo.full() != approved.repo || local.remote.contains(':') {
        return Err(changed.into());
    }
    let output = look(root, &["remote", "get-url", "--push", "--all", "--", &local.remote]).await?;
    let urls = output.metadata()?;
    let mut lines = urls.lines();
    if !output.status.success() || lines.next().and_then(Repo::of).as_ref() != Some(&local.repo) || lines.next().is_some() {
        return Err(changed.into());
    }
    Ok(())
}

/// Pushes the branch and opens the pull request, in words the user has read and pressed the button for.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn pr_open(webview: tauri::Webview, project: String, chat: Option<String>, title: String, body: String, base: String, draft: bool, approved: Approval) -> Result<Opened, String> {
    crate::attach::main_only(&webview)?;
    let root = project_repo(&project, chat.as_deref()).await?;
    let repo = get(&format!("repos/{}", known(&approved.repo)?.full())).await?;
    let target = if repo["fork"] == true { &repo["parent"] } else { &repo };
    if target["full_name"] != approved.into || target["private"] != !approved.public {
        return Err("The destination or its visibility changed. Refresh the pull request.".into());
    }
    let _lock = mutation()?;
    let local = local(&root).await?.ok_or("Switch to a branch first.")?;
    verify_push(&root, &local, &approved).await?;
    open(&root, &title, &body, &base, draft, &local, &approved.into).await
}

async fn open(root: &Path, title: &str, body: &str, base: &str, draft: bool, before: &Local, into: &str) -> Result<Opened, String> {
    let (title, body, base) = (title.trim(), body.trim(), base.trim());
    if title.is_empty() || title.chars().count() > TITLE || title.contains(['\n', '\r']) { return Err(format!("Write a title of one line, up to {TITLE} characters.")); }
    if body.len() > BODY { return Err("The description is too long for GitHub.".into()); }
    if base.is_empty() { return Err("Choose the branch it goes into.".into()); }
    let branch = before.theirs.as_deref().ok_or("Switch to a branch first.")?;
    if branch == base && before.repo.full() == into { return Err(format!("You are on {base}. Make a branch of its own first.")); }
    push_locked(root, Some(before)).await?;
    let made = send(&format!("repos/{into}/pulls"), &json!({ "title": title, "body": body, "base": base, "head": format!("{}:{branch}", before.repo.owner), "draft": draft })).await
        .map_err(|e| format!("The branch is pushed, but the pull request was not opened. {}", String::from(e)))?;
    let number = made["number"].as_u64().ok_or("GitHub's answer could not be read. Look at the pull requests on GitHub before you try again.")?;
    Ok(Opened { number, url: web(&made["html_url"]).unwrap_or_else(|| format!("https://{HOST}/{into}/pull/{number}")) })
}

fn known(into: &str) -> Result<Repo, String> { Repo::of(&format!("https://{HOST}/{into}")).ok_or_else(|| "That is not a repository on GitHub.".into()) }

/// The pull request the panel shows has to be one of this project's.
async fn own_pr(root: &Path, into: &str) -> Result<Repo, String> {
    let (local, repo) = (local(root).await?.ok_or("This branch goes to no repository on GitHub.")?, known(into)?);
    if local.repo != repo {
        let own = get(&format!("repos/{}", local.repo.full())).await?;
        if own["parent"]["full_name"].as_str() != Some(into) { return Err("That pull request belongs to another project.".into()); }
    }
    Ok(repo)
}

/// Posts what the user wrote, as the user: under the pull request, or as an answer to a comment on a line.
#[tauri::command]
pub async fn pr_comment(webview: tauri::Webview, project: String, chat: Option<String>, repo: String, number: u64, text: String, answers: Option<u64>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    post(&project_repo(&project, chat.as_deref()).await?, &repo, number, &text, answers).await
}

async fn post(root: &Path, into: &str, number: u64, text: &str, answers: Option<u64>) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() || text.len() > BODY { return Err("Write a comment of up to 60,000 characters.".into()); }
    let repo = own_pr(root, into).await?.full();
    let path = match answers {
        Some(id) => format!("repos/{repo}/pulls/{number}/comments/{id}/replies"),
        None => format!("repos/{repo}/issues/{number}/comments"),
    };
    send(&path, &json!({ "body": text })).await.map(drop).map_err(Into::into)
}

/// `seen_in`: the open chat. What Gemini gets to work on: the checks that failed with their logs, or some of the comments.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn pr_collect(app: tauri::AppHandle, webview: tauri::Webview, project: String, chat: Option<String>, seen_in: Option<String>, repo: String, number: u64, comments: Vec<u64>) -> Result<crate::chat::BangRunResult, String> {
    crate::attach::main_only(&webview)?;
    let root = project_repo(&project, chat.as_deref()).await?;
    let started = std::time::Instant::now();
    let repo = own_pr(&root, &repo).await?;
    let (what, text) = if comments.is_empty() { (format!("Failed checks of pull request #{number}"), failures(&repo, number).await?) }
        else { (format!("{} from pull request #{number}", if comments.len() == 1 { "Comment" } else { "Comments" }), chosen(&repo, number, &comments).await?) };
    let entry = store::BangEntry {
        id: store::new_id(), command: what, exit_code: None, output: crate::shell::private_output(&root)(&text), truncated: false,
        duration_ms: started.elapsed().as_millis() as u64, time: store::now(), included: true, page: Some(format!("https://{HOST}/{}/pull/{number}", repo.full())), later: false, told: false,
    };
    crate::chat::add_output(&app, seen_in.as_deref(), &project, &format!("Pull request #{number}"), entry)
}

async fn failures(repo: &Repo, number: u64) -> Result<String, String> {
    let full = repo.full();
    let pr = get(&format!("repos/{full}/pulls/{number}")).await?;
    let sha = super::object_id(&text(&pr["head"]["sha"]))?.to_owned();
    let checks = checks_of(&full, &sha).await?;
    logs::report(&full, &sha, &checks).await.ok_or_else(|| "No check fails now. Read the pull request again.".into())
}

async fn chosen(repo: &Repo, number: u64, ids: &[u64]) -> Result<String, String> {
    let pr = get(&format!("repos/{}/pulls/{number}", repo.full())).await?;
    let (all, ..) = comments_of(repo, number, &pr).await?;
    // The whole conversation goes along: an answer alone says little.
    let first = |c: &Comment| c.answers.unwrap_or(c.id);
    let roots: Vec<u64> = all.iter().filter(|c| ids.contains(&c.id)).map(first).collect();
    let list: Vec<String> = all.iter().filter(|c| roots.contains(&first(c))).map(|c| {
        let place = c.path.as_ref().map(|p| c.line.map_or_else(|| format!(" on {p}"), |line| format!(" on {p}, line {line}"))).unwrap_or_default();
        format!("--- {}{}{place} ---\n{}{}", c.author, if c.member { "" } else { " (not a member of the repository)" }, c.text, if c.cut { "\n[Cut here.]" } else { "" })
    }).collect();
    if list.is_empty() { return Err("Those comments are gone. Read the pull request again.".into()); }
    let mut text = list.join("\n\n");
    if text.len() > logs::REPORT { text.truncate(text.floor_char_boundary(logs::REPORT)); text.push_str("\n[Cut here.]"); }
    Ok(text)
}

#[cfg(test)]
pub(crate) mod tests;
