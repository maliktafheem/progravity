//! Parse the structured parts of editor, selector and reflector replies.
//!
//! Gemini's reply text can arrive with the tags HTML-escaped or wrapped in a code fence, so the
//! parsers accept both. Anything they cannot read is an error: no step guesses a choice.

use serde::{Deserialize, Serialize};

const MAX_BLOCK: usize = 16 * 1024;

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The content of the last `<tag>…</tag>` block, trimmed and capped.
fn block(text: &str, tag: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = lower.rfind(&open)? + open.len();
    let end = start + lower[start..].find(&close)?;
    let body = text[start..end].trim();
    let mut cut = body.len().min(MAX_BLOCK);
    while !body.is_char_boundary(cut) {
        cut -= 1;
    }
    Some(body[..cut].to_owned())
}

/// An editor's `<notes>`. A reply without them still counts: the harness on disk is the
/// proposal. The text is shown to the owner and the composer, never applied.
pub(crate) fn notes(text: &str) -> String {
    let text = unescape(text);
    block(&text, "notes")
        .unwrap_or_else(|| format!("(No <notes> block. Reply start:)\n{}", start(&text, 4 * 1024)))
}

/// The first `max` bytes of a reply, trimmed, so an unreadable reply can still be looked at.
fn start(text: &str, max: usize) -> &str {
    let trimmed = text.trim();
    let mut cut = trimmed.len().min(max);
    while !trimmed.is_char_boundary(cut) {
        cut -= 1;
    }
    &trimmed[..cut]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Choice {
    pub id: char,
    pub why: String,
}

/// The selector's pick: the last ```choice fence (or a final `choice: X` line) naming exactly
/// one of the offered ids.
pub(crate) fn choice(text: &str, ids: &[char]) -> Result<Choice, String> {
    let text = unescape(text);
    let why = block(&text, "why").unwrap_or_default();
    let mut found = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let fence = line.trim();
        if fence.strip_prefix("```").map(str::trim) == Some("choice") {
            let mut body = Vec::new();
            for line in lines.by_ref() {
                if line.trim().starts_with("```") {
                    break;
                }
                if !line.trim().is_empty() {
                    body.push(line.trim().to_owned());
                }
            }
            found = Some(body);
        }
    }
    let answer = match found {
        Some(body) => body,
        None => text
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .and_then(|l| {
                let lower = l.to_ascii_lowercase();
                lower
                    .strip_prefix("choice")
                    .map(|_| l[6..].trim_start_matches([' ', ':', '=']).trim().to_owned())
            })
            .into_iter()
            .collect(),
    };
    let [answer] = answer.as_slice() else {
        return Err("The selector did not name exactly one candidate.".into());
    };
    let answer =
        answer.trim_matches(|c: char| c == '`' || c == '*' || c == '"' || c.is_whitespace());
    let mut chars = answer.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if ids.contains(&c.to_ascii_uppercase()) => Ok(Choice {
            id: c.to_ascii_uppercase(),
            why,
        }),
        _ => Err("The selector named a candidate that was not offered.".into()),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Experience {
    pub cue: String,
    pub lesson: String,
    pub evidence: String,
    pub confidence: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reflection {
    pub edits: String,
    pub experience: Option<Experience>,
}

fn field(body: &str, key: &str) -> Option<String> {
    let mut value: Option<String> = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once(':') {
            if ["cue", "lesson", "evidence", "confidence"]
                .contains(&k.trim().to_ascii_lowercase().as_str())
            {
                if value.is_some() {
                    break;
                }
                if k.trim().eq_ignore_ascii_case(key) {
                    value = Some(v.trim().to_owned());
                }
                continue;
            }
        }
        if let Some(value) = &mut value {
            if !trimmed.is_empty() {
                value.push(' ');
                value.push_str(trimmed);
            }
        }
    }
    value.filter(|v| !v.is_empty())
}

/// The reflector's `<edits>` records and at most one `<experience>` (or `NO_ENTRY`).
pub(crate) fn reflection(text: &str) -> Result<Reflection, String> {
    let text = unescape(text);
    // The reflector's chat is deleted with the run, so the error keeps the reply's start.
    let edits = block(&text, "edits").ok_or_else(|| {
        format!("The reflection has no <edits> block. Reply start:\n{}", start(&text, 2 * 1024))
    })?;
    let experience = match block(&text, "experience") {
        Some(body) => {
            let get = |key| field(&body, key).ok_or(format!("The lesson is missing its {key}."));
            Some(Experience {
                cue: get("cue")?,
                lesson: get("lesson")?,
                evidence: get("evidence")?,
                confidence: get("confidence")?,
            })
        }
        None if text.contains("NO_ENTRY") => None,
        None => {
            return Err("The reflection has neither an <experience> block nor NO_ENTRY.".into())
        }
    };
    Ok(Reflection { edits, experience })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_take_the_last_block_and_fall_back_to_the_reply() {
        assert_eq!(notes("x <notes>a</notes> <NOTES>\n b \n</NOTES>"), "b");
        assert_eq!(notes("&lt;notes&gt;KEEP_BASE&lt;/notes&gt;"), "KEEP_BASE");
        assert!(notes("no block").starts_with("(No <notes> block"));
    }

    #[test]
    fn choice_needs_one_offered_id() {
        let ids = ['A', 'B', 'C'];
        let ok = "<why>\nB is complete.\n</why>\n\n```choice\nB\n```";
        assert_eq!(
            choice(ok, &ids),
            Ok(Choice {
                id: 'B',
                why: "B is complete.".into()
            })
        );
        assert_eq!(choice("```choice\n`c`\n```", &ids).unwrap().id, 'C');
        assert_eq!(choice("reasons\nchoice: a", &ids).unwrap().id, 'A');
        assert!(choice("```choice\nD\n```", &ids).is_err());
        assert!(choice("```choice\nA\nB\n```", &ids).is_err());
        assert!(choice("```choice\nAB\n```", &ids).is_err());
        assert!(choice("I like B", &ids).is_err());
        // The last fence wins, so a quoted example earlier cannot decide.
        assert_eq!(
            choice("```choice\nA\n```\nthen\n```choice\nC\n```", &ids)
                .unwrap()
                .id,
            'C'
        );
    }

    #[test]
    fn reflection_needs_edits_and_a_lesson_or_no_entry() {
        let full = "<edits>\ncomponent: AGENTS.md\nverdict: helped\n</edits>\n<experience>\ncue: renames\nlesson: add a rule\n  in AGENTS.md\nevidence: row 1\nconfidence: low, one run\n</experience>";
        let r = reflection(full).unwrap();
        assert!(r.edits.contains("AGENTS.md"));
        let e = r.experience.unwrap();
        assert_eq!(e.lesson, "add a rule in AGENTS.md");
        assert_eq!(e.confidence, "low, one run");
        let none = reflection("<edits>\nnone\n</edits>\nNO_ENTRY").unwrap();
        assert!(none.experience.is_none());
        assert!(reflection("<edits>none</edits>").is_err());
        let missing = reflection("Here is my analysis.\nNO_ENTRY").unwrap_err();
        assert!(missing.contains("no <edits> block") && missing.contains("Here is my analysis."), "{missing}");
        assert!(reflection("<edits>x</edits><experience>cue: a</experience>").is_err());
    }
}
