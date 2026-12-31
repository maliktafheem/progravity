//! How `edit_file` finds the text it replaces, and how both write tools keep a file's line endings.
//! Gemini reads `\r\n` as `\n` (server.rs `model_text`), so a match ignores that difference and
//! nothing else: a text that is only similar is shown in the error, never replaced.
use super::{Replacement, MAX_EDIT_BYTES};

/// The new content of an existing file, with that file's byte order mark and, when all its lines end
/// in `\r\n`, its line endings.
pub(super) fn like_the_old(old: &str, content: &str) -> String {
    let all_crlf = old.contains('\n') && old.split_inclusive('\n').all(|line| !line.ends_with('\n') || line.ends_with("\r\n"));
    let content = if all_crlf { crlf(content) } else { content.to_owned() };
    if old.starts_with('\u{feff}') && !content.is_empty() && !content.starts_with('\u{feff}') { format!("\u{feff}{content}") } else { content }
}

fn crlf(text: &str) -> String { text.replace("\r\n", "\n").replace('\n', "\r\n") }

/// A file's text as Gemini saw it, with the way back to the bytes on disk.
struct Seen<'a> {
    text: &'a str,
    /// The text with `\n` for every `\r\n`; None when the file has no `\r\n`.
    flat: Option<String>,
    /// Where each `\r\n` of the file stands in `flat`, in order.
    breaks: Vec<usize>,
}

impl<'a> Seen<'a> {
    fn new(text: &'a str) -> Self {
        if !text.contains("\r\n") { return Self { text, flat: None, breaks: Vec::new() }; }
        let breaks = text.match_indices("\r\n").enumerate().map(|(before, (at, _))| at - before).collect();
        Self { text, flat: Some(text.replace("\r\n", "\n")), breaks }
    }

    fn flat(&self) -> &str { self.flat.as_deref().unwrap_or(self.text) }

    /// The place in the file of a place in `flat`; a `\n` that stands for `\r\n` starts at its `\r`.
    fn place(&self, at: usize) -> usize { at + self.breaks.partition_point(|&b| b < at) }

    /// `new` with the line ending of the text it replaces, or of the line it stands in.
    fn endings(&self, new: &str, from: usize) -> String {
        if self.flat.is_none() { return new.to_owned(); }
        let flat = self.flat();
        let ending = flat[from..].find('\n').map(|i| from + i).or_else(|| flat[..from].rfind('\n'));
        match ending {
            Some(at) if self.breaks.binary_search(&at).is_err() => new.replace("\r\n", "\n"),
            _ => crlf(new),
        }
    }
}

pub(super) fn replace(text: &str, edit: &Replacement) -> Result<(String, usize), String> {
    let seen = Seen::new(text);
    let flat = seen.flat();
    let old = if seen.flat.is_some() { edit.old.replace("\r\n", "\n") } else { edit.old.clone() };
    let found: Vec<usize> = flat.match_indices(&old).map(|(at, _)| at).collect();
    let Some(&first) = found.first() else { return Err(not_found(flat, &old)) };
    let n = found.len();
    if n > 1 && !edit.all {
        return Err(format!("old_string occurs {n} times, on {}. Include more surrounding lines, or set replace_all.", line_list(flat, &found)));
    }
    if !edit.all && flat[first + old.chars().next().map_or(1, char::len_utf8)..].contains(&old) {
        return Err("old_string has overlapping matches. Include more surrounding lines, or set replace_all.".into());
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for at in found {
        out.push_str(&text[from..seen.place(at)]);
        out.push_str(&seen.endings(&edit.new, at));
        from = seen.place(at + old.len());
        if out.len() + text.len() - from > MAX_EDIT_BYTES {
            return Err("The replacement would exceed the 2 MiB edit limit.".into());
        }
    }
    out.push_str(&text[from..]);
    Ok((out, n))
}

fn line_list(text: &str, found: &[usize]) -> String {
    const SHOWN: usize = 8;
    let (mut line, mut from) = (1, 0);
    let mut lines: Vec<String> = found.iter().take(SHOWN).map(|&at| {
        line += text[from..at].matches('\n').count();
        from = at;
        line.to_string()
    }).collect();
    lines.dedup();
    let rest = if found.len() > SHOWN { " and more" } else { "" };
    format!("line{} {}{rest}", if lines.len() == 1 && rest.is_empty() { "" } else { "s" }, lines.join(", "))
}

/// Why nothing matched, with the closest lines of the file, so the next call can be right.
fn not_found(text: &str, old: &str) -> String {
    const SHOWN: usize = 12;
    let lines: Vec<&str> = text.lines().collect();
    let wanted: Vec<&str> = old.trim_matches('\n').lines().collect();
    let Some((at, why)) = nearest(&lines, &wanted) else {
        return "old_string was not found. Read the file again and copy the text exactly.".into();
    };
    let differing = wanted.iter().enumerate().position(|(i, line)| lines.get(at + i) != Some(line)).unwrap_or(0);
    let row = at + differing;
    let requested = wanted[differing];
    let actual = lines.get(row).copied().unwrap_or_default();
    let common = requested.bytes().zip(actual.bytes()).take_while(|(a,b)| a == b).count();
    let start = requested.floor_char_boundary(common.saturating_sub(80));
    let excerpt = |line: &str, from: usize| {
        let end = line.floor_char_boundary(line.len().min(from + 300));
        format!("{}{}{}", if from > 0 { "…" } else { "" }, &line[from..end], if end < line.len() { "…" } else { "" })
    };
    let asked = excerpt(requested, start);
    let end = lines.len().min(at + wanted.len()).min(at + differing.saturating_sub(2) + SHOWN);
    let at = at + differing.saturating_sub(2).min(end - at);
    let shown: Vec<String> = lines[at..end].iter().enumerate().map(|(i, line)| {
        format!("{}: {}", at + i + 1, excerpt(line, if at + i == row { start } else { 0 }))
    }).collect();
    let place = if end - at == 1 { format!("line {end}") } else { format!("lines {} to {end}", at + 1) };
    format!("old_string was not found. Asked for: {asked}\n{why} {place}:\n{}\nCopy the text exactly, without the line numbers.", shown.join("\n"))
}

/// The first of the file's lines closest to `wanted`, and how they differ.
fn nearest(lines: &[&str], wanted: &[&str]) -> Option<(usize, &'static str)> {
    let plain = |line: &&str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    let file: Vec<String> = lines.iter().map(plain).collect();
    let old: Vec<String> = wanted.iter().take(200).map(plain).collect();
    if old.iter().all(String::is_empty) { return None; }
    // The first and last line of old_string can be parts of a line.
    let same = |file: &[String], old: &[String]| {
        let last = old.len() - 1;
        file.windows(old.len()).position(|window| window.iter().zip(old).enumerate().all(|(i, (line, want))| match i {
            0 if last == 0 => line.contains(want),
            0 => line.ends_with(want),
            i if i == last => line.starts_with(want),
            _ => line == want,
        }))
    };
    if let Some(at) = same(&file, &old) { return Some((at, "Only spaces or tabs differ on")); }
    let lower = |lines: &[String]| lines.iter().map(|line| line.to_lowercase()).collect::<Vec<_>>();
    if let Some(at) = same(&lower(&file), &lower(&old)) { return Some((at, "Only capital letters differ on")); }
    // The place where most lines are the same, if that is at least a third of them.
    let written = old.iter().filter(|line| !line.is_empty()).count();
    let best = (0..file.len()).map(|at| {
        let equal = file[at..].iter().zip(&old).filter(|(line, want)| !want.is_empty() && line == want).count();
        (equal, std::cmp::Reverse(at))
    }).max()?;
    if best.0 * 3 >= written { return Some((best.1.0, "The nearest text is on")); }
    // Else the line that shares most words with the longest one asked for.
    let (row, longest) = old.iter().enumerate().max_by_key(|(_, line)| line.len())?;
    let words = |line: &str| line.split(|c: char| !c.is_alphanumeric()).filter(|word| word.len() > 1).map(str::to_owned).collect::<std::collections::HashSet<_>>();
    let asked = words(longest);
    let (shared, std::cmp::Reverse(at)) = file.iter().enumerate()
        .map(|(at, line)| (words(line).intersection(&asked).count(), std::cmp::Reverse(at))).max()?;
    (shared >= 2 && shared * 2 >= asked.len()).then(|| (at.saturating_sub(row), "The nearest text is on"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(text: &str, old: &str, new: &str, all: bool) -> Result<(String, usize), String> {
        replace(text, &Replacement { old: old.into(), new: new.into(), all })
    }

    #[test]
    fn an_edit_matches_what_gemini_saw_and_keeps_each_line_ending() {
        for (text, old, new, out) in [
            ("a\nb\n", "a\nb", "a\nB", "a\nB\n"),
            ("a\r\nb\r\nc\r\n", "a\nb", "a\nB\nnew", "a\r\nB\r\nnew\r\nc\r\n"),
            // Lines a PowerShell command added to an LF file.
            ("a\nb\nadded\r\nmore\r\n", "b\nadded\nmore", "b\nchanged", "a\nb\nchanged\r\n"),
            ("a\nb\nadded\r\nmore\r\n", "added\nmore", "added\nnew\nmore", "a\nb\nadded\r\nnew\r\nmore\r\n"),
            ("a\nb\r\nc", "\nc", "\nC", "a\nb\r\nC"),
            ("a\nb\r\nc", "c", "c\nd", "a\nb\r\nc\r\nd"),
            ("a\r\nb\n", "b", "b\nc", "a\r\nb\nc\n"),
            // A file without \r\n takes the new text as it is.
            ("a\n", "a", "a\r\nb", "a\r\nb\n"),
        ] {
            assert_eq!(edit(text, old, new, false).unwrap(), (out.into(), 1), "{text:?} {old:?}");
        }
        // The same text with both endings is two matches, as Gemini saw it.
        let both = "x\ny\n--\r\nx\r\ny\r\n";
        assert_eq!(edit(both, "x\ny", "z", false).unwrap_err(),
            "old_string occurs 2 times, on lines 1, 4. Include more surrounding lines, or set replace_all.");
        assert_eq!(edit(both, "x\ny", "p\nq", true).unwrap(), ("p\nq\n--\r\np\r\nq\r\n".into(), 2));
        assert!(edit("aaa", "aa", "b", false).unwrap_err().contains("overlapping"));
        assert!(edit("ab", "a", &"x".repeat(MAX_EDIT_BYTES), false).unwrap_err().contains("2 MiB"));
    }

    #[test]
    fn a_miss_shows_the_nearest_lines_and_changes_nothing() {
        let text = "use a;\n\nfn main() {\n    let total = sum(1, 2);\n    println!(\"{total}\");\n}\n";
        let miss = |old: &str| edit(text, old, "x", false).unwrap_err();
        assert_eq!(miss("fn main() {\n  let total = sum(1, 2);"),
            "old_string was not found. Asked for:   let total = sum(1, 2);\nOnly spaces or tabs differ on lines 3 to 4:\n3: fn main() {\n4:     let total = sum(1, 2);\nCopy the text exactly, without the line numbers.");
        assert!(miss("let Total = sum(1, 2);").contains("Only capital letters differ on line 4:\n4:     let total"));
        assert!(miss("fn main() {\n    let total = sum(1, 3);\n    println!(\"{total}\");").contains("The nearest text is on lines 3 to 5:"));
        assert!(miss("let total = sum(3, 4) * 2;").contains("The nearest text is on line 4:"));
        assert_eq!(miss("struct Nothing;"), "old_string was not found. Read the file again and copy the text exactly.");
        assert_eq!(miss("\n\n\n"), "old_string was not found. Read the file again and copy the text exactly.");
        let prefix = "猫 fish ".repeat(150);
        let miss = edit(&format!("{prefix}orange"), &format!("{prefix}apple"), "x", false).unwrap_err();
        assert!(miss.contains("orange") && miss.contains("apple"));
        assert!(edit("", "a", "b", false).is_err());
    }

    #[test]
    fn a_rewrite_keeps_the_old_line_endings_and_byte_order_mark() {
        for (old, content, out) in [
            ("a\r\nb\r\n", "a\nB\n", "a\r\nB\r\n"), ("a\r\nb", "a\r\nB\n", "a\r\nB\r\n"), ("a\nb\r\n", "a\nB\n", "a\nB\n"),
            ("a\nb\n", "a\r\nB\n", "a\r\nB\n"), ("a", "b\n", "b\n"), ("\u{feff}a\n", "b\n", "\u{feff}b\n"),
            ("\u{feff}a\r\n", "\u{feff}b\n", "\u{feff}b\r\n"), ("\u{feff}a\n", "", ""),
        ] {
            assert_eq!(like_the_old(old, content), out, "{old:?}");
        }
    }
}
