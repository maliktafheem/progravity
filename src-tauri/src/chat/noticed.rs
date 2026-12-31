//! What changed behind Gemini's back. A conversation keeps what it was given: a file as it was when Gemini read it, the
//! project's instructions as they were in the first message. When the user edits such a file, takes edits back with
//! Undo or changes an instruction, the next message says so, once, with the new instruction text and the names of the
//! files. Gemini reads those again when it needs them.
//!
//! Each reply keeps the versions of the files it touched (`store::Message::knows`), so going back to an earlier message
//! forgets what came after it. The instructions of the conversation are kept with the chat (`store::Chat::context_told`).
use super::RUN;
use crate::{agent_files::{self, Part}, store, tools::{self, Beside}};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

/// Files named in one message. The rest are counted.
const NAMED: usize = 20;
/// Files compared before a message: the ones Gemini touched last.
const COMPARED: usize = 500;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Changed,
    /// Undo took Gemini's edits back.
    Undone,
    Gone,
    /// Instructions, rules or notes, whose new text went along.
    Context,
}

/// One line of what a message told Gemini, for the thread.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Noticed {
    pub name: String,
    pub how: How,
}

pub(super) type Known = BTreeMap<String, String>;

#[derive(Default)]
pub(super) struct Look {
    /// Goes along with the message.
    pub note: Option<String>,
    pub noticed: Vec<Noticed>,
    /// The versions Gemini knows of once it has the message.
    pub knows: Known,
}

/// The files that changed since Gemini last read or wrote them, or was told about them. `quiet`: the chat has another
/// folder now, which its message says, so every file counts as told.
pub(super) fn files(chat: &str, root: &Path, quiet: bool) -> Look {
    // Each file's last known version, how recent it is, and whether Undo took back what that reply left.
    let known = store::read_chat(chat, |c| {
        let mut known = BTreeMap::new();
        for (at, m) in c.messages.iter().enumerate() {
            for (path, stamp) in &m.knows { known.insert(path.clone(), (at, stamp.clone(), m.undone.contains_key(path))); }
        }
        known
    }).unwrap_or_default();
    let mut known: Vec<_> = known.into_iter().collect();
    known.sort_by_key(|(_, (at, ..))| std::cmp::Reverse(*at));
    let mut look = Look::default();
    for (path, (_, stamp, undone)) in known.into_iter().take(COMPARED) {
        let (now, how) = match tools::beside(root, &path, &stamp) {
            Beside::Same => continue,
            Beside::Changed(now) => (now, How::Changed),
            Beside::Gone => (String::new(), How::Gone),
        };
        look.knows.insert(path.clone(), now);
        look.noticed.push(Noticed { name: path, how: if undone { How::Undone } else { how } });
    }
    if quiet { look.noticed.clear(); }
    look.noticed.sort_by(|a, b| a.name.cmp(&b.name));
    look.note = files_note(&look.noticed);
    look
}

fn files_note(noticed: &[Noticed]) -> Option<String> {
    let named = &noticed[..noticed.len().min(NAMED)];
    let list = |how, before: &str| {
        let names: Vec<_> = named.iter().filter(|n| n.how == how).map(|n| n.name.as_str()).collect();
        (!names.is_empty()).then(|| format!("{before}: {}", json!(names)))
    };
    let mut said: Vec<_> = [
        list(How::Changed, "Changed by the user, another program or a command"),
        list(How::Undone, "Your edits were taken back by the user with Undo"),
        list(How::Gone, "No longer there"),
    ].into_iter().flatten().collect();
    if said.is_empty() { return None; }
    if noticed.len() > NAMED { said.push(format!("And {} more files changed", noticed.len() - NAMED)); }
    Some(format!("(Progravity: project files are not as you last read or wrote them. {}. Read one again before you use or edit it, and do not bring back an edit the user took back unless they ask. No need to mention this.)", said.join(". ")))
}

/// How a conversation knows a text: its length and what is in it. The length shows when text was only added at its end.
fn print(text: &str) -> String {
    format!("{}:{}", text.len(), Sha256::digest(text.as_bytes())[..12].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

pub(super) fn known(parts: &[Part]) -> Known {
    let mut known = Known::new();
    // One there was no room for is not known, and goes along as soon as there is.
    for (name, all, _) in by_name(parts).into_iter().filter(|(.., shown)| !shown.is_empty()) { known.insert(name.into(), print(&all)); }
    known
}

/// Two rules of one name (the user's and the project's) count as one.
fn by_name(parts: &[Part]) -> Vec<(&str, String, String)> {
    let mut out: Vec<(&str, String, String)> = vec![];
    for part in parts {
        match out.iter_mut().find(|(name, ..)| *name == part.name) {
            Some((_, all, shown)) => { all.push_str(&part.all); shown.push_str(&part.shown); }
            None => out.push((&part.name, part.all.clone(), part.shown.clone())),
        }
    }
    out
}

/// What the instructions and notes say now that the conversation does not know, for its next message. `read`: whether
/// Gemini itself read or wrote this version of a project file.
pub(super) fn context(before: &Known, parts: &[Part], read: impl Fn(&str) -> bool) -> (Option<String>, Vec<Noticed>) {
    let (mut text, mut noticed) = (String::new(), vec![]);
    let mut say = |name: &str, shown: &str| {
        text.push_str(shown.trim_end());
        text.push_str("\n\n");
        noticed.push(Noticed { name: name.into(), how: How::Context });
    };
    let now = by_name(parts);
    for (name, all, shown) in now.iter().filter(|(.., shown)| !shown.is_empty()) {
        match before.get(*name) {
            Some(known) if *known == print(all) => {}
            _ if file_of(name).is_some_and(&read) => {}
            Some(known) => {
                let added = known.split_once(':').and_then(|(len, _)| all.split_at_checked(len.parse().ok()?))
                    .filter(|(old, new)| print(old) == *known && !new.trim().is_empty());
                match added {
                    Some((_, new)) => say(name, &format!("Added to {name}:\n{}", new.trim_start_matches('\n'))),
                    None => say(name, shown),
                }
            }
            None => say(name, shown),
        }
    }
    for name in before.keys().filter(|name| !now.iter().any(|(n, ..)| n == name)) {
        say(name, &format!("{name}: no longer applies."));
    }
    let note = (!text.is_empty()).then(|| format!("(Progravity: the user's instructions or notes changed since this conversation got them. What follows replaces the earlier text of the same name.)\n{text}"));
    (note, noticed)
}

/// The project file behind "Project instructions (AGENTS.md)".
fn file_of(name: &str) -> Option<&str> {
    let (kind, file) = name.strip_suffix(')')?.split_once(" (")?;
    ["Project instructions", "Personal project instructions"].contains(&kind).then_some(file)
}

/// Everything the next message of `chat` has to say about changes. `before`: the instructions its conversation has, or
/// None when the message brings them all or the chat is from before they were kept.
pub(super) fn look(chat: &str, root: &Path, project: &str, (agents, style): (bool, Option<&str>), quiet: bool, before: Option<&Known>) -> (Look, Option<Known>) {
    let mut look = files(chat, root, quiet);
    let Some(project) = before.and_then(|_| store::project(project)) else { return (look, None) };
    let parts = agent_files::parts(root, &project, agents, style);
    let seen = store::read_chat(chat, |c| c.messages.iter().flat_map(|m| &m.knows).map(|(path, stamp)| (path.clone(), stamp.clone())).collect::<Known>()).unwrap_or_default();
    let read = |file: &str| seen.get(file).is_some_and(|stamp| !look.knows.contains_key(file) && !stamp.is_empty());
    let (note, told) = context(before.unwrap(), &parts, read);
    // Its new text is in the message already.
    look.noticed.retain(|n| !told.iter().any(|t| file_of(&t.name) == Some(&n.name)));
    look.note = [note, files_note(&look.noticed)].into_iter().flatten().reduce(|a, b| format!("{a}{b}"));
    look.noticed.extend(told);
    (look, Some(known(&parts)))
}

/// Gemini saved a note in `chat` itself: its conversation knows it.
pub(crate) fn wrote(chat: &str, name: &str, before: &str, after: &str) {
    let mut runs = RUN.lock().unwrap();
    let Some(told) = runs.iter_mut().flatten().find(|r| r.chat == chat).and_then(|r| r.context_told.as_mut()) else { return };
    let current = match told.get(name) { Some(known) => *known == print(before), None => before.is_empty() };
    if current { told.insert(name.into(), print(after)); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str, text: &str) -> Part {
        Part { name: name.into(), shown: format!("{name}:\n{text}\n\n"), all: text.into() }
    }

    #[test]
    fn a_changed_instruction_goes_along_once_and_added_notes_alone() {
        let first = [part("Project instructions (AGENTS.md)", "Use tabs."), part("Project memory", "- one\n"), part("Rule (a.md)", "x")];
        let before = known(&first);
        let nothing = |_: &str| false;
        assert_eq!(context(&before, &first, nothing), (None, vec![]));

        // One without room is not gone, and goes along once there is room.
        let full = [part("Project instructions (AGENTS.md)", "Use tabs."), Part { shown: String::new(), ..part("Project memory", "- one\n") }, part("Rule (a.md)", "x")];
        assert_eq!(context(&before, &full, nothing), (None, vec![]));
        assert!(context(&known(&full), &first, nothing).0.unwrap().contains("- one"));

        let now = [part("Project instructions (AGENTS.md)", "Use spaces."), part("Project memory", "- one\n- two\n")];
        let (note, noticed) = context(&before, &now, nothing);
        let note = note.unwrap();
        assert!(note.contains("Project instructions (AGENTS.md):\nUse spaces."), "{note}");
        assert!(note.contains("Added to Project memory:\n- two") && !note.contains("- one"), "{note}");
        assert!(note.contains("Rule (a.md): no longer applies."), "{note}");
        assert_eq!(noticed.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Project instructions (AGENTS.md)", "Project memory", "Rule (a.md)"]);
        assert_eq!(context(&known(&now), &now, nothing).0, None);
        // The file is one Gemini read or wrote in this version.
        let (note, _) = context(&before, &now, |file| file == "AGENTS.md");
        assert!(!note.unwrap().contains("Use spaces."));
        // Notes that were shortened come whole.
        let (note, _) = context(&known(&now), &[now.into_iter().next().unwrap(), part("Project memory", "- two\n")], nothing);
        assert!(note.unwrap().contains("Project memory:\n- two"));
    }

    #[test]
    fn rules_of_one_name_count_as_one() {
        let both = [part("Rule (a.md)", "mine"), part("Rule (a.md)", "the project's")];
        let (note, noticed) = context(&known(&both[..1]), &both, |_| false);
        assert!(note.unwrap().contains("the project's"));
        assert_eq!(noticed.len(), 1);
    }

    #[test]
    fn many_files_are_named_up_to_a_limit() {
        let noticed: Vec<_> = (0..25).map(|n| Noticed { name: format!("f{n:02}.rs"), how: if n == 0 { How::Undone } else if n == 1 { How::Gone } else { How::Changed } }).collect();
        let note = files_note(&noticed).unwrap();
        assert!(note.contains(r#"Your edits were taken back by the user with Undo: ["f00.rs"]"#) && note.contains(r#"No longer there: ["f01.rs"]"#), "{note}");
        assert!(note.contains("f19.rs") && !note.contains("f20.rs") && note.contains("And 5 more files changed"), "{note}");
        assert_eq!(files_note(&[]), None);
    }
}
