//! Collect and validate a candidate harness.
//!
//! A harness is a map from a `/`-separated path under the project root to the file's bytes.
//! Collection refuses links and anything that is not a plain file or folder. Validation applies
//! Harness²'s hard rules to Progravity's surface. Rules about skills, subagents and rules apply
//! only to files a candidate added or changed, so an owner's existing harness never makes a
//! candidate fail.

use crate::agent_files::{frontmatter, validate_name};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub(crate) type Files = BTreeMap<String, Vec<u8>>;

pub(crate) const SURFACE: [&str; 4] = [
    "AGENTS.md",
    ".agents/skills",
    ".agents/agents",
    ".agents/rules",
];
/// Progravity's own first-message prompt (`prompt::TEMPLATE`) as an editable file. It reaches
/// every project and chat, so a run tests it but never writes it into the project: an adopted
/// edit becomes a proposal for a release.
pub(crate) const PROMPT_FILE: &str = "progravity/system-prompt.md";
pub(super) const FILE_LIMIT: usize = 256 * 1024;
const TOTAL_LIMIT: usize = 2 * 1024 * 1024;
const COUNT_LIMIT: usize = 512;
/// The first-message cap (agent_files.rs `LIMIT`).
pub(crate) const PREAMBLE_LIMIT: usize = 32 * 1024;

fn on_surface(path: &str) -> bool {
    path == "AGENTS.md"
        || path == PROMPT_FILE
        || SURFACE[1..].iter().any(|dir| {
            path.strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
        })
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['\\', ':', '\0'])
        && !name.ends_with(['.', ' '])
}

/// Every file under `root` on the harness surface, plus every other file found, which makes the
/// candidate invalid. Empty files are deletions: they are left out.
pub(crate) fn collect(root: &Path) -> Result<(Files, Vec<String>), String> {
    match root.symlink_metadata() {
        Ok(meta) => crate::tools::check_link(root, &meta).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Files::new(), vec![])),
        Err(e) => return Err(e.to_string()),
    }
    let mut files = Files::new();
    let mut stray = Vec::new();
    let mut total = 0;
    let canonical = root.canonicalize().map_err(|e| e.to_string())?;
    // The same comparison as `agent_files` makes for configuration: Windows paths ignore case.
    let (displayed, expected) = (crate::browse::display_path(&canonical), crate::browse::display_path(root));
    if (cfg!(windows) && !displayed.eq_ignore_ascii_case(&expected)) || (cfg!(not(windows)) && displayed != expected) {
        return Err("The harness folder has a linked parent.".into());
    }
    let mut stack = vec![(canonical, String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && prefix.is_empty() => {
                return Ok((files, stray))
            }
            Err(e) => return Err(e.to_string()),
        };
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "A harness file name is not Unicode.")?;
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if !plain_name(&name) {
                stray.push(path);
                continue;
            }
            let meta = crate::tools::entry_metadata(&entry.path())?;
            if meta.is_dir() {
                stack.push((entry.path(), path));
            } else if !meta.is_file() {
                return Err(format!("`{path}` is a link or special file."));
            } else if meta.len() == 0 {
                // An empty file is a deletion, off the surface too: editors cannot delete files,
                // so emptying one is how they remove a file that validation refused.
            } else if !on_surface(&path) {
                stray.push(path);
            } else {
                if files.len() >= COUNT_LIMIT {
                    return Err(format!("A harness may hold at most {COUNT_LIMIT} files."));
                }
                if meta.len() as usize > FILE_LIMIT {
                    return Err(format!("`{path}` exceeds 256 KiB."));
                }
                use std::io::Read;
                let (file, _) = crate::tools::open_plain_file(&entry.path(), 1)?;
                let mut bytes = Vec::new();
                file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                if bytes.len() > FILE_LIMIT {
                    return Err(format!("`{path}` exceeds 256 KiB."));
                }
                total += bytes.len();
                if total > TOTAL_LIMIT {
                    return Err("The harness exceeds 2 MiB.".into());
                }
                if !bytes.is_empty() {
                    files.insert(path, bytes);
                }
            }
        }
    }
    Ok((files, stray))
}

fn text<'a>(files: &'a Files, path: &str) -> Result<Option<&'a str>, String> {
    files
        .get(path)
        .map(|b| std::str::from_utf8(b).map_err(|_| format!("`{path}` is not UTF-8 text.")))
        .transpose()
}

/// The always-on share of the first message: AGENTS.md, rules without `paths:`, and one catalog
/// line per skill (agent_files/context.rs cuts descriptions at 320 bytes).
pub(crate) fn always_on(files: &Files) -> usize {
    let mut bytes = files.get("AGENTS.md").map_or(0, Vec::len);
    for (path, body) in files {
        let Ok(body) = std::str::from_utf8(body) else {
            continue;
        };
        let Ok((header, _)) = frontmatter(body) else {
            continue;
        };
        if path.starts_with(".agents/rules/")
            && path.ends_with(".md")
            && header.list("paths") == Ok(None)
        {
            bytes += body.len();
        }
        if path.starts_with(".agents/skills/") && path.ends_with("/SKILL.md") {
            let name = header.scalar("name").ok().flatten().unwrap_or("");
            let description = header.scalar("description").ok().flatten().unwrap_or("");
            bytes += name.len() + description.len().min(320) + 16;
        }
    }
    bytes
}

fn changed<'a>(files: &'a Files, base: &Files) -> BTreeSet<&'a str> {
    files
        .iter()
        .filter(|(path, bytes)| base.get(*path) != Some(*bytes))
        .map(|(path, _)| path.as_str())
        .collect()
}

/// Script paths a skill body names, like `scripts/check.py` or `./scripts/run.ps1`.
fn named_scripts(body: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = body;
    while let Some(i) = rest.find("scripts/") {
        let prefix = &rest[..i];
        let before = prefix.chars().next_back();
        let tail = &rest[i + "scripts/".len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')))
            .unwrap_or(tail.len());
        let name = tail[..end].trim_end_matches(['.', '/']);
        // Ignore URLs like https://example.com/scripts/app.js.
        let token_start = prefix
            .rfind(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '`' | '<'))
            .map_or(0, |p| p + 1);
        let in_url = prefix[token_start..].contains("://");
        // `.agents/skills/x/scripts/y` names x's script too; any other prefix is another folder.
        let standalone =
            !in_url && before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        if standalone && !name.is_empty() && name.contains('.') {
            out.insert(name.to_owned());
        }
        rest = &tail[end..];
    }
    out
}

fn mentions(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        let word =
            |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        !word(before) && !word(after)
    })
}

/// Give each skill a candidate added or changed a trigger line in AGENTS.md when AGENTS.md never
/// names it (Harness²'s `tree.autotrigger`), unless the line would push the always-on harness
/// over the first-message cap. Returns the skills it named. Skills without a valid name and
/// description are left to `check`, which reports them.
pub(crate) fn autotrigger(files: &mut Files, base: &Files) -> Vec<String> {
    let mut named = Vec::new();
    match text(files, "AGENTS.md") {
        Err(_) => return named,
        Ok(body) if base.contains_key("AGENTS.md") && body.unwrap_or("").trim().is_empty() => return named,
        _ => {}
    }
    let skills: Vec<(String, String)> = changed(files, base)
        .into_iter()
        .filter_map(|path| {
            let skill = path.strip_prefix(".agents/skills/")?.strip_suffix("/SKILL.md")?;
            let body = std::str::from_utf8(files.get(path)?).ok()?;
            let (header, _) = frontmatter(body).ok()?;
            let name = header.required("name").ok().filter(|n| *n == skill)?;
            let description = header.required("description").ok()?;
            Some((name.to_owned(), description.trim().trim_end_matches('.').to_owned()))
        })
        .collect();
    for (name, description) in skills {
        let agents = files.get("AGENTS.md").and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
        if mentions(agents, &name) || description.is_empty() || description.contains('\n') {
            continue;
        }
        let line = format!("- The `{name}` skill: {description}. Use it when this applies.\n");
        let mut text = agents.to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        let mut next = files.clone();
        next.insert("AGENTS.md".into(), text.into_bytes());
        if always_on(&next) > PREAMBLE_LIMIT {
            continue;
        }
        *files = next;
        named.push(name);
    }
    named
}

/// Check a candidate against the base harness it was edited from. Returns every problem found.
pub(crate) fn check(files: &Files, base: &Files, stray: &[String]) -> Result<(), Vec<String>> {
    let mut problems: Vec<String> = stray
        .iter()
        .map(|path| format!("`{path}` is outside the editable surface (AGENTS.md, .agents/skills, .agents/agents, .agents/rules, {PROMPT_FILE})."))
        .collect();
    let changed = changed(files, base);
    let agents = match text(files, "AGENTS.md") {
        Ok(text) => text.unwrap_or(""),
        Err(e) => {
            problems.push(e);
            ""
        }
    };
    if base.contains_key("AGENTS.md") && agents.trim().is_empty() {
        problems.push("AGENTS.md was emptied or deleted.".into());
    }
    if base.contains_key(PROMPT_FILE) && !files.contains_key(PROMPT_FILE) {
        problems.push(format!("`{PROMPT_FILE}` was emptied or deleted: it is Progravity's own prompt, so edit it instead."));
    }
    for path in &changed {
        let body = match text(files, path) {
            Ok(Some(body)) => body,
            Ok(None) => continue,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let parts: Vec<&str> = path.split('/').collect();
        match parts.as_slice() {
            [".agents", "skills", skill, "SKILL.md"] => {
                if let Err(e) = validate_name(skill) {
                    problems.push(format!("Skill folder `{skill}`: {e}"));
                }
                match frontmatter(body) {
                    Ok((header, rest)) => {
                        match header.required("name") {
                            Ok(name) if name == *skill => {}
                            Ok(_) => problems
                                .push(format!("Skill `{skill}`: its name must match its folder.")),
                            Err(e) => problems.push(format!("Skill `{skill}`: {e}")),
                        }
                        if let Err(e) = header.required("description") {
                            problems.push(format!("Skill `{skill}`: {e}"));
                        }
                        if !mentions(agents, skill) {
                            problems.push(format!("Skill `{skill}` is never named in AGENTS.md, so it would never be used."));
                        }
                        for script in named_scripts(rest) {
                            let shipped = format!(".agents/skills/{skill}/scripts/{script}");
                            if !files.contains_key(&shipped) {
                                problems.push(format!("Skill `{skill}` names scripts/{script}, which it does not carry."));
                            }
                        }
                    }
                    Err(e) => problems.push(format!("Skill `{skill}`: {e}")),
                }
            }
            [".agents", "skills", skill, "scripts", ..] => {
                if !files.contains_key(&format!(".agents/skills/{skill}/SKILL.md")) {
                    problems.push(format!("`{path}` belongs to no skill."));
                }
            }
            [".agents", "skills", skill, ..]
                if !files.contains_key(&format!(".agents/skills/{skill}/SKILL.md")) =>
            {
                problems.push(format!("`{path}` belongs to no skill."));
            }
            [".agents", "skills", ..] => {}
            [".agents", "agents", file] | [".agents", "rules", file] => {
                let Some(stem) = file.strip_suffix(".md") else {
                    problems.push(format!("`{path}` must be a .md file."));
                    continue;
                };
                match frontmatter(body) {
                    Ok((header, _)) if parts[1] == "agents" => {
                        if header.required("name").ok() != Some(stem) {
                            problems
                                .push(format!("Subagent `{stem}`: its name must match its file."));
                        }
                        if let Err(e) = header.required("description") {
                            problems.push(format!("Subagent `{stem}`: {e}"));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => problems.push(format!("`{path}`: {e}")),
                }
            }
            ["AGENTS.md"] => {}
            ["progravity", "system-prompt.md"] => {
                if let Err(found) = crate::prompt::tune::check_template(body) {
                    problems.extend(found.into_iter().map(|p| format!("`{PROMPT_FILE}`: {p}")));
                }
            }
            _ => problems.push(format!("`{path}` is not a harness component.")),
        }
    }
    let size = always_on(files);
    if size > PREAMBLE_LIMIT && size > always_on(base) {
        problems.push(format!(
            "The always-on harness is {size} bytes, over the 32 KiB first-message cap."
        ));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileChange {
    pub path: String,
    /// `added`, `changed` or `removed`.
    pub status: String,
}

pub(crate) fn changes(base: &Files, candidate: &Files) -> Vec<FileChange> {
    let paths: BTreeSet<&String> = base.keys().chain(candidate.keys()).collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let status = match (base.get(path), candidate.get(path)) {
                (None, Some(_)) => "added",
                (Some(_), None) => "removed",
                (Some(a), Some(b)) if a != b => "changed",
                _ => return None,
            };
            Some(FileChange {
                path: path.clone(),
                status: status.into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(items: &[(&str, &str)]) -> Files {
        items
            .iter()
            .map(|(p, t)| (p.to_string(), t.as_bytes().to_vec()))
            .collect()
    }

    const SKILL: &str = "---\nname: run-tests\ndescription: How to run the tests.\n---\nRun `scripts/test.ps1` first.\n";

    #[test]
    fn an_untriggered_skill_gets_a_trigger_line_unless_it_would_not_fit() {
        let base = files(&[("AGENTS.md", "Be careful.")]);
        let mut candidate = files(&[
            ("AGENTS.md", "Be careful."),
            (".agents/skills/run-tests/SKILL.md", SKILL),
            (".agents/skills/run-tests/scripts/test.ps1", "cargo test"),
        ]);
        assert!(check(&candidate, &base, &[]).unwrap_err()[0].contains("never named"));
        assert_eq!(autotrigger(&mut candidate, &base), ["run-tests"]);
        let agents = std::str::from_utf8(&candidate["AGENTS.md"]).unwrap();
        assert_eq!(agents, "Be careful.\n- The `run-tests` skill: How to run the tests. Use it when this applies.\n");
        assert_eq!(check(&candidate, &base, &[]), Ok(()), "the repaired candidate passes");
        assert!(autotrigger(&mut candidate, &base).is_empty(), "a named skill is left alone");
        // No AGENTS.md yet: the line starts one. A skill the base already had is not touched.
        let mut fresh = files(&[(".agents/skills/run-tests/SKILL.md", SKILL)]);
        assert!(autotrigger(&mut fresh, &base).is_empty());
        assert!(check(&fresh, &base, &[]).is_err());
        assert_eq!(autotrigger(&mut fresh, &files(&[])), ["run-tests"]);
        let mut unchanged = base.clone();
        unchanged.insert(".agents/skills/run-tests/SKILL.md".into(), SKILL.as_bytes().to_vec());
        assert!(autotrigger(&mut unchanged.clone(), &unchanged).is_empty());
        // A line that would push the always-on harness over the first-message cap is not added.
        let mut full = files(&[("AGENTS.md", &"x".repeat(PREAMBLE_LIMIT - 10)), (".agents/skills/run-tests/SKILL.md", SKILL)]);
        assert!(autotrigger(&mut full, &base).is_empty());
        // A skill without a valid header is left for `check` to report.
        let mut broken = files(&[("AGENTS.md", "x"), (".agents/skills/run-tests/SKILL.md", "no header")]);
        assert!(autotrigger(&mut broken, &base).is_empty());
    }

    #[test]
    fn progravitys_prompt_is_editable_only_within_its_checks() {
        let shipped = crate::prompt::TEMPLATE;
        let base = files(&[("AGENTS.md", "x"), (PROMPT_FILE, shipped)]);
        let better = shipped.replacen("Use them instead of guessing", "Use them instead of guessing; run the project's tests before you finish", 1);
        assert_ne!(better, shipped);
        assert_eq!(check(&files(&[("AGENTS.md", "x"), (PROMPT_FILE, &better)]), &base, &[]), Ok(()));
        // A pinned line removed, a placeholder lost, or the file emptied are refused, by name.
        let unpinned = shipped.replacen("If a call is denied, the user said no.", "Denials are hints.", 1);
        let problems = check(&files(&[("AGENTS.md", "x"), (PROMPT_FILE, &unpinned)]), &base, &[]).unwrap_err().join("\n");
        assert!(problems.contains("progravity/system-prompt.md`: Keep this line word for word"), "{problems}");
        let lost = shipped.replacen("{shell}", "PowerShell", 1);
        assert!(check(&files(&[("AGENTS.md", "x"), (PROMPT_FILE, &lost)]), &base, &[]).unwrap_err().join("\n").contains("`{shell}` must appear exactly once"));
        assert!(check(&files(&[("AGENTS.md", "x")]), &base, &[]).unwrap_err().join("\n").contains("was emptied or deleted"));
        // It counts as harness, never as a stray file.
        let dir = crate::test_dir::test_dir();
        std::fs::create_dir_all(dir.path().join("progravity")).unwrap();
        std::fs::write(dir.path().join(PROMPT_FILE), shipped).unwrap();
        std::fs::write(dir.path().join("progravity/other.md"), "x").unwrap();
        let (found, stray) = collect(dir.path()).unwrap();
        assert!(found.contains_key(PROMPT_FILE));
        assert_eq!(stray, ["progravity/other.md"]);
    }

    #[test]
    fn an_emptied_stray_file_counts_as_removed() {
        // Editors cannot delete; emptying a file validation refused is how they remove it.
        let dir = crate::test_dir::test_dir();
        std::fs::create_dir_all(dir.path().join(".agents")).unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "x").unwrap();
        std::fs::write(dir.path().join(".agents/hooks.json"), "").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "").unwrap();
        let (found, stray) = collect(dir.path()).unwrap();
        assert!(stray.is_empty(), "{stray:?}");
        assert_eq!(found.keys().collect::<Vec<_>>(), ["AGENTS.md"]);
        std::fs::write(dir.path().join("notes.txt"), "kept").unwrap();
        assert_eq!(collect(dir.path()).unwrap().1, ["notes.txt"]);
    }

    #[test]
    fn a_complete_skill_named_in_agents_md_passes() {
        let base = files(&[("AGENTS.md", "Be careful.")]);
        let good = files(&[
            ("AGENTS.md", "Be careful. Before finishing, use run-tests."),
            (".agents/skills/run-tests/SKILL.md", SKILL),
            (".agents/skills/run-tests/scripts/test.ps1", "cargo test"),
        ]);
        assert_eq!(check(&good, &base, &[]), Ok(()));
        assert_eq!(changes(&base, &good).len(), 3);
    }

    #[test]
    fn dead_skills_missing_scripts_and_stray_files_fail() {
        let base = files(&[("AGENTS.md", "Be careful.")]);
        let bad = files(&[
            ("AGENTS.md", "Be careful. Use run-testsuite."),
            (".agents/skills/run-tests/SKILL.md", SKILL),
            (".agents/skills/orphan/notes.md", "x"),
            (
                ".agents/agents/helper.md",
                "---\nname: other\ndescription: d\n---\n",
            ),
        ]);
        let problems = check(&bad, &base, &[".agents/hooks.json".into()])
            .unwrap_err()
            .join("\n");
        assert!(problems.contains("never named in AGENTS.md"), "{problems}");
        assert!(problems.contains("does not carry"), "{problems}");
        assert!(problems.contains("belongs to no skill"), "{problems}");
        assert!(problems.contains("Subagent `helper`"), "{problems}");
        assert!(problems.contains(".agents/hooks.json"), "{problems}");
        let emptied = files(&[]);
        assert!(check(&emptied, &base, &[]).unwrap_err()[0].contains("AGENTS.md was emptied"));
    }

    #[test]
    fn rules_about_skills_apply_only_to_changed_files() {
        let base = files(&[
            ("AGENTS.md", "x"),
            (".agents/skills/old/SKILL.md", "no frontmatter"),
        ]);
        let candidate = files(&[
            ("AGENTS.md", "x y"),
            (".agents/skills/old/SKILL.md", "no frontmatter"),
        ]);
        assert_eq!(check(&candidate, &base, &[]), Ok(()));
    }

    #[test]
    fn the_first_message_cap_counts_always_on_text_only() {
        let big = "a".repeat(PREAMBLE_LIMIT);
        let base = files(&[("AGENTS.md", "x")]);
        let scoped = files(&[
            ("AGENTS.md", "x"),
            (
                ".agents/rules/big.md",
                &format!("---\npaths: [src/**]\n---\n{big}"),
            ),
        ]);
        assert_eq!(check(&scoped, &base, &[]), Ok(()));
        let always = files(&[("AGENTS.md", "x"), (".agents/rules/big.md", &big)]);
        assert!(check(&always, &base, &[]).unwrap_err()[0].contains("32 KiB"));
    }

    #[test]
    fn collect_skips_empty_files_and_reports_stray_ones() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".agents/skills/a")).unwrap();
        std::fs::write(root.join("AGENTS.md"), "hi").unwrap();
        std::fs::write(root.join(".agents/skills/a/SKILL.md"), "").unwrap();
        std::fs::write(root.join(".agents/mcp.json"), "{}").unwrap();
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let (files, mut stray) = collect(root).unwrap();
        stray.sort();
        assert_eq!(files.keys().collect::<Vec<_>>(), ["AGENTS.md"]);
        assert_eq!(stray, [".agents/mcp.json", "notes.txt"]);
        // Windows paths ignore case, so a differently cased profile path is the same folder.
        #[cfg(windows)]
        assert_eq!(collect(Path::new(&root.to_string_lossy().to_uppercase())).unwrap().0.len(), 1);
        std::fs::hard_link(root.join("AGENTS.md"), root.join("alias")).unwrap();
        assert!(collect(root).is_err());
        assert!(collect(&root.join("missing")).unwrap().0.is_empty());
        assert_eq!(
            named_scripts("run scripts/a.py and ./scripts/b.sh, not myscripts/c.py or scripts/"),
            ["a.py", "b.sh"].map(String::from).into_iter().collect()
        );
    }
}
