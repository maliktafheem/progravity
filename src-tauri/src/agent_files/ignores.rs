use super::*;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::{collections::HashMap, sync::{Arc, Mutex}};

const CONTEXT_IGNORE_FILES: &[&str] = &[".gitignore", ".progravityignore"];
type DirectoryIgnores = HashMap<PathBuf, Result<Option<Gitignore>, String>>;

#[derive(Default, Clone)]
pub(crate) struct ProjectIgnores {
    root: PathBuf,
    global: Option<Gitignore>,
    local: Option<Gitignore>,
    /// An ignore file that exists but could not be read or compiled. Every path is refused until it
    /// is fixed: a path protected only by that file must not become readable (repo review 2026-12-12).
    broken: Option<&'static str>,
    context_rules: Option<Arc<Mutex<DirectoryIgnores>>>,
}

impl ProjectIgnores {
    pub(crate) fn new(root: &Path) -> Self {
        let global_source = Source::global().ok();
        Self::new_with_home(root, global_source.as_ref())
    }

    pub(crate) fn new_with_home(root: &Path, global_source: Option<&Source>) -> Self {
        // A replacement can preserve both timestamp and size. Recheck access rules for each operation.
        load(root, global_source, true, |_, _, _, _| ())
    }

    pub(crate) fn for_context(root: &Path) -> Result<Self, String> {
        let mut ignores = Self::new(root);
        let root_rules = context_rules(root)?;
        ignores.context_rules = Some(Arc::new(Mutex::new(HashMap::from([(root.to_owned(), Ok(root_rules))]))));
        Ok(ignores)
    }

    pub(crate) fn is_context(&self) -> bool {
        self.context_rules.is_some()
    }

    pub(crate) fn check(&self, path: &Path, directory: bool) -> Result<(), String> {
        let path = path
            .strip_prefix(&self.root)
            .map_err(|_| "Path leaves the workspace.")?;
        if let Some(label) = self.broken {
            return Err(format!("{label} cannot be read. Fix or remove it before using project files."));
        }
        for (matcher, label) in [
            (&self.global, "the global ignore file"),
            (&self.local, ".agents/ignore"),
        ] {
            if matcher.as_ref().is_some_and(|matcher| {
                matcher.matched(path, directory).is_ignore()
                    || path
                        .ancestors()
                        .skip(1)
                        .any(|dir| matcher.matched(dir, true).is_ignore())
            }) {
                return Err(format!("Path is ignored by {label}."));
            }
        }
        if let Some(rules) = &self.context_rules {
            if path.components().any(|part| tools::blocked_context_name(&part.as_os_str().to_string_lossy())) {
                return Err("Path contains a blocked name.".into());
            }
            let mut rules = rules.lock().unwrap();
            let full = self.root.join(path);
            for (depth, candidate) in full.ancestors().take_while(|p| *p != self.root).enumerate() {
                let is_dir = directory || depth > 0;
                for dir in candidate.ancestors().skip(1).take_while(|p| p.starts_with(&self.root)) {
                    let matcher = rules.entry(dir.to_owned()).or_insert_with(|| context_rules(dir));
                    if let Some(matcher) = matcher.as_ref().map_err(Clone::clone)? {
                        let matched = matcher.matched(candidate, is_dir);
                        if matched.is_ignore() {
                            return Err("Path is ignored by the context folder's .gitignore or .progravityignore.".into());
                        }
                        if matched.is_whitelist() { break; }
                    }
                }
            }
        }
        Ok(())
    }
}

fn context_rules(dir: &Path) -> Result<Option<Gitignore>, String> {
    tools::search::ignore_rules(dir, CONTEXT_IGNORE_FILES)
        .map_err(|_| "A context folder ignore file is unsafe or unreadable.".into())
}

pub(super) fn load(
    root: &Path,
    home: Option<&Source>,
    with_project: bool,
    mut report: impl FnMut(Scope, &Path, usize, Option<String>),
) -> ProjectIgnores {
    let local = Source::project(root);
    let mut broken = None;
    let mut read = |source: Option<&Source>, label: &'static str| -> Option<Gitignore> {
        let source = source?;
        let path = Path::new("ignore");
        let file = match source.read(path, FILE_LIMIT, false) {
            Ok(file) => file?,
            Err(e) => {
                report(source.scope, path, 0, Some(e));
                broken.get_or_insert(label);
                return None;
            }
        };
        report(source.scope, path, file.text.len(), None);
        let mut builder = GitignoreBuilder::new(root);
        if let Err(e) = builder.case_insensitive(true) {
            report(source.scope, path, file.text.len(), Some(e.to_string()));
            broken.get_or_insert(label);
            return None;
        }
        for (i, line) in file.text.lines().enumerate() {
            if builder.add_line(None, line).is_err() {
                report(
                    source.scope,
                    path,
                    file.text.len(),
                    Some(format!("Invalid ignore pattern on line {}.", i + 1)),
                );
            }
        }
        match builder.build() {
            Ok(matcher) => Some(matcher),
            Err(_) => {
                report(
                    source.scope,
                    path,
                    file.text.len(),
                    Some("Could not compile ignore patterns.".into()),
                );
                broken.get_or_insert(label);
                None
            }
        }
    };
    let global = read(home, "The global ignore file");
    let local = read(with_project.then_some(&local), ".agents/ignore");
    ProjectIgnores { root: root.to_owned(), global, local, broken, context_rules: None }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn all_project_file_tools_respect_agent_ignores() {
        let fixture = Fixture::new();
        fixture.write(".agents/ignore", "secret.txt\nprivate/\n");
        fixture.write("secret.txt", "needle");
        fixture.write("private/hidden.txt", "needle");
        fixture.write("visible.txt", "needle");
        let scope = load(&fixture.0, None, true, |_, _, _, _| ());
        tools::test_file_tools_with_ignores(&fixture.0, scope).await;
    }

    use super::{super::tests::Fixture, *};

    #[test]
    fn an_unreadable_ignore_file_refuses_every_path_and_a_missing_one_none() {
        let fixture = Fixture::new();
        fixture.write("secret.txt", "needle");
        assert!(load(&fixture.0, None, true, |_, _, _, _| ()).check(&fixture.0.join("secret.txt"), false).is_ok());
        // Larger than an ignore file may be: it exists, but cannot be read.
        fixture.write(".agents/ignore", &format!("secret.txt\n{}", "#".repeat(FILE_LIMIT)));
        let mut reported = None;
        let ignores = load(&fixture.0, None, true, |_, _, _, e| reported = reported.take().or(e));
        assert!(reported.is_some(), "the problem is still reported");
        for path in ["secret.txt", "readme.md", "sub/deep.txt"] {
            let e = ignores.check(&fixture.0.join(path), false).unwrap_err();
            assert!(e.contains(".agents/ignore cannot be read"), "{e}");
        }
    }

    #[test]
    fn a_byte_order_mark_does_not_open_the_first_path() {
        let fixture = Fixture::new();
        fixture.write(".agents/ignore", "\u{feff}private/\r\nlocal.txt\r\n");
        let ignores = load(&fixture.0, None, true, |_, _, _, _| ());
        for path in ["private/a.txt", "local.txt"] {
            assert!(ignores.check(&fixture.0.join(path), false).is_err(), "{path}");
        }
        fixture.write(".agents/rules/a.md", "\u{feff}---\nname: a\n---\nbody");
        let text = Source::project(&fixture.0).read(Path::new("rules/a.md"), FILE_LIMIT, false).unwrap().unwrap().text;
        assert_eq!(frontmatter(&text).unwrap().0.required("name"), Ok("a"));
    }

    #[test]
    fn each_scope_protects_paths_with_gitignore_matching() {
        let fixture = Fixture::new();
        let home = fixture.home();
        atomic(
            &home.target(Path::new("ignore")).unwrap(),
            "/private/\n*.cache\n!keep.cache\n",
            FILE_LIMIT,
        )
        .unwrap();
        fixture.write(".agents/ignore", "local.txt\n!private/allowed.txt\n");
        let ignores = load(&fixture.0, Some(&home), true, |_, _, _, _| ());
        for path in ["private/allowed.txt", "sub/LOCAL.TXT", "sub/drop.cache"] {
            assert!(ignores
                .check(&fixture.0.join(path), false)
                .unwrap_err()
                .contains("ignored"));
        }
        for path in ["sub/private/allowed.txt", "sub/keep.cache", "readme.md"] {
            assert!(ignores.check(&fixture.0.join(path), false).is_ok());
        }
    }
}
