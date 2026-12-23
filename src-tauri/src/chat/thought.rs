//! What Gemini is thinking now, as the one line under a running reply. It is read from the thoughts
//! that Gemini streams with its reply, shown while they come, and never saved.
use serde_json::Value;

/// The thoughts grow for minutes; their newest part says enough.
const TAIL: usize = 6_000;
const MAX_CHARS: usize = 140;

/// Follows a turn's thoughts. One that a newer thought, text or a step has passed is not shown again: Gemini
/// goes on sending it with every later one, and repeats all of them in its reply after a card.
#[derive(Default)]
pub(super) struct Thinking {
    now: Option<String>,
    past: Vec<String>,
    steps: usize,
}

impl Thinking {
    /// What to show for Gemini's thoughts so far, after `steps` finished steps.
    pub fn read(&mut self, thoughts: &str, steps: usize) -> Option<String> {
        if steps != self.steps {
            self.steps = steps;
            self.over();
        }
        if let Some(line) = line(thoughts).filter(|line| self.now.as_ref() != Some(line) && !self.past.contains(line)) {
            self.over();
            self.now = Some(line);
        }
        self.now.clone()
    }

    /// Text, a step or a new reply came: what Gemini thought until then is past.
    pub fn over(&mut self) { self.past.extend(self.now.take()); }
}

/// The newest thought's heading, or its first sentence when Gemini writes no headings: plain text, with no
/// Markdown and no address. Only finished ones count, so the line never grows word by word.
fn line(thoughts: &str) -> Option<String> {
    let mut from = thoughts.len().saturating_sub(TAIL);
    while !thoughts.is_char_boundary(from) { from += 1; }
    let tail = &thoughts[from..];
    // A cut-off beginning is no thought.
    let tail = if from == 0 { tail } else { tail.split_once("\n\n").map_or("", |(_, rest)| rest) };
    let blocks = crate::gemini::blocks::markdown_to_blocks(tail);
    let blocks = blocks.as_array()?;
    let (mut heading, mut sentence) = (None, None);
    for (i, block) in blocks.iter().enumerate() {
        let written = i + 1 < blocks.len() || tail.ends_with('\n');
        let spans = block["c"].as_array().map_or(&[][..], Vec::as_slice);
        // Gemini writes a thought's heading as a line of its own in bold.
        let bold = spans.iter().all(|s| s["b"] == true || s["s"].as_str().is_some_and(|t| t.trim().is_empty()));
        match block["t"].as_str() {
            Some("h" | "p") if spans.is_empty() => {}
            Some("h") if written => heading = Some(plain(spans)),
            Some("p") if bold && written => heading = Some(plain(spans)),
            Some("p") if !bold => sentence = first_sentence(&plain(spans), written).or(sentence),
            _ => {}
        }
    }
    let text = heading.or(sentence)?;
    let text = text.trim_matches(|c: char| c.is_whitespace() || "*#_`".contains(c));
    if text.is_empty() { return None; }
    let mut chars = text.chars();
    let mut line: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() { line.push('…'); }
    Some(line)
}

/// The spans' text on one line. A link keeps its words, a bare address only its site.
fn plain(spans: &[Value]) -> String {
    let text: String = spans.iter().filter(|s| s.get("m").is_none() && s.get("cite").is_none())
        .filter_map(|s| s["s"].as_str()).collect();
    text.split_whitespace().map(|word| match word.split_once("://") {
        Some((scheme, rest)) if scheme.ends_with("http") || scheme.ends_with("https") => rest.split(['/', '?', '#']).next().unwrap_or_default(),
        _ => word,
    }).collect::<Vec<_>>().join(" ")
}

/// `written`: nothing more comes for this paragraph, so all of it counts when it has no full stop.
fn first_sentence(text: &str, written: bool) -> Option<String> {
    let end = text.char_indices().find(|&(i, c)| {
        let next = text[i + c.len_utf8()..].chars().next();
        "。！？".contains(c) || (".!?".contains(c) && next.is_none_or(char::is_whitespace))
    });
    match end {
        Some((i, c)) => Some(text[..i + c.len_utf8()].to_owned()),
        None => (written && !text.is_empty()).then(|| text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::{line, Thinking};

    #[test]
    fn a_thought_goes_with_the_text_or_step_after_it() {
        let mut t = Thinking::default();
        let (one, two) = ("**One**\n\nText.\n\n", "**One**\n\nText.\n\n**Two**\n\nMore.\n\n");
        assert_eq!(t.read("**On", 0), None);
        assert_eq!(t.read(one, 0).as_deref(), Some("One"));
        assert_eq!(t.read("", 0).as_deref(), Some("One"), "it stays until something comes");
        assert_eq!(t.read(one, 1), None, "a step came, and Gemini repeats the thought");
        assert_eq!(t.read(two, 1).as_deref(), Some("Two"));
        t.over(); // text, or the next reply after a card
        assert_eq!([t.read(one, 1), t.read(two, 1)], [None, None]);
        assert_eq!(t.read(&format!("{two}**Three**\n\n"), 1).as_deref(), Some("Three"));
    }

    #[test]
    fn the_newest_heading_is_the_line() {
        let one = "**Reading the export command**\n\nI'm looking at `export.ts` first. Then its tests.\n\n\n";
        assert_eq!(line(one).as_deref(), Some("Reading the export command"));
        // The next heading takes its place once it is written, not letter by letter.
        assert_eq!(line(&format!("{one}**Checking the te")).as_deref(), Some("Reading the export command"));
        assert_eq!(line(&format!("{one}**Checking the tests**")).as_deref(), Some("Reading the export command"));
        assert_eq!(line(&format!("{one}**Checking the tests**\n\nThey are in one")).as_deref(), Some("Checking the tests"));
        assert_eq!(line("### Planning *the* `--json` flag\n\nText").as_deref(), Some("Planning the --json flag"));
    }

    #[test]
    fn without_headings_the_newest_first_sentence_is_the_line() {
        assert_eq!(line("I should read export.ts first. Then its tests.\n\nThe tests are in one fi").as_deref(), Some("I should read export.ts first."));
        assert_eq!(line("I should read it.\n\nThe tests are in one file. Good.").as_deref(), Some("The tests are in one file."));
        assert_eq!(line("テストを読みます。次に進みます").as_deref(), Some("テストを読みます。"));
        for nothing in ["", "   \n\n", "**", "**Read", "Let me", "```\ncode\n```\n", "****\n\n"] { assert_eq!(line(nothing), None, "{nothing:?}"); }
    }

    #[test]
    fn it_is_short_plain_text_without_addresses() {
        assert_eq!(line("I'll read [the *docs*](https://example.com/a?b=c) and https://example.org/x/y?token=1 now.\n").as_deref(), Some("I'll read the docs and example.org now."));
        assert_eq!(line("<b onclick=\"x()\">Do it</b> **now**.\n").map(|l| l.contains("**")), Some(false));
        let long = line(&format!("**{}**\n", "word ".repeat(80))).unwrap();
        assert!(long.chars().count() == super::MAX_CHARS + 1 && long.ends_with('…'), "{long}");
        // Only the newest part of a long text is read, and never from the middle of a thought.
        let thoughts = format!("**Old heading**\n\n{}\n\n**The newest one**\n\nText.", "ü sentence. ".repeat(5_000));
        assert_eq!(line(&thoughts).as_deref(), Some("The newest one"));
        assert_eq!(line(&"no end here ".repeat(2_000)), None);
    }
}
