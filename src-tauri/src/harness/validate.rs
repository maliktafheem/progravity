//! Collect and validate a candidate harness (design: research/harness2-2026-12-10.md, 5.3 step 5).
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
pub(super) const FILE_LIMIT: usize = 256 * 1024;
const TOTAL_LIMIT: usize = 2 * 1024 * 1024;
const COUNT_LIMIT: usize = 512;
/// The first-message cap (agent_files.rs `LIMIT`).
pub(crate) const PREAMBLE_LIMIT: usize = 32 * 1024;

fn on_surface(path: &str) -> bool {
    path == "AGENTS.md"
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
    let mut files = Files::new();
    let mut stray = Vec::new();
    let mut total = 0;
    let mut stack = vec![(root.to_owned(), String::new())];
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
            let meta = entry.path().symlink_metadata().map_err(|e| e.to_string())?;
            if meta.is_dir() {
                stack.push((entry.path(), path));
            } else if !meta.is_file() {
                return Err(format!("`{path}` is a link or special file."));
            } else if !on_surface(&path) {
                stray.push(path);
            } else {
                if files.len() >= COUNT_LIMIT {
                    return Err(format!("A harness may hold at most {COUNT_LIMIT} files."));
                }
                if meta.len() as usize > FILE_LIMIT {
                    return Err(format!("`{path}` exceeds 256 KiB."));
                }
                let bytes = fs::read(entry.path()).map_err(|e| e.to_string())?;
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
            && header.list("paths").is_none()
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
        let before = rest[..i].chars().next_back();
        let tail = &rest[i + "scripts/".len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')))
            .unwrap_or(tail.len());
        let name = tail[..end].trim_end_matches(['.', '/']);
        // `.agents/skills/x/scripts/y` names x's script too; any other prefix is another folder.
        let standalone =
            before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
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

/// Check a candidate against the base harness it was edited from. Returns every problem found.
pub(crate) fn check(files: &Files, base: &Files, stray: &[String]) -> Result<(), Vec<String>> {
    let mut problems: Vec<String> = stray
        .iter()
        .map(|path| format!("`{path}` is outside the editable surface (AGENTS.md, .agents/skills, .agents/agents, .agents/rules)."))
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
        assert!(collect(&root.join("missing")).unwrap().0.is_empty());
        assert_eq!(
            named_scripts("run scripts/a.py and ./scripts/b.sh, not myscripts/c.py or scripts/"),
            ["a.py", "b.sh"].map(String::from).into_iter().collect()
        );
    }
}
