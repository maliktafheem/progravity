//! Safe Markdown-to-blocks converter and Gemini citation-marker stripper for hollow-origin replies.
//!
//! Produces the exact plain-data block schema rendered by the UI (`t`: `p`, `h`, `code`, `ul`,
//! `ol`, `quote`, `hr`, `table`; inline spans `{ s, b?, i?, code?, href? }`) with `textContent`
//! only — never raw HTML. Only `http://` and `https://` links are permitted in `href`.
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{json, Value};
use std::collections::HashSet;

/// A citation mark in the text handed to [`markdown_to_blocks_with_images`]: the source numbers
/// between two private-use characters, so it can never collide with what Gemini wrote. The parser
/// turns it into an inline span `{ s: "", cite: [n, ..] }`, which adds no text, so the work
/// fold's text anchors (chat/reply_trace.rs) stay where they were.
const CITE_OPEN: char = '\u{E000}';
const CITE_CLOSE: char = '\u{E001}';

/// `text` with a citation mark after each claim Gemini's web pages back (protocol.rs
/// `web_findings`), as Claude shows its search citations. A claim is found by its own words,
/// from where the previous one ended; one Gemini quotes differently, or that ends inside a code
/// fence, gets no mark, and one ending inside an inline code span gets it after the span.
pub fn cite(text: &str, citations: &[super::protocol::Citation]) -> String {
    let mut marks: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut from = 0;
    for c in citations {
        let claim = c.text.trim_end();
        if claim.is_empty() { continue; }
        let Some(start) = text[from..].find(claim).map(|i| i + from).or_else(|| text.find(claim)) else { continue };
        let mut end = start + claim.len();
        from = end;
        if text[..end].lines().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1 { continue; }
        let line = text[..end].rfind('\n').map_or(0, |i| i + 1);
        if text[line..end].matches('`').count() % 2 == 1 {
            match text[end..].find('`') { Some(i) => end += i + 1, None => continue }
        }
        match marks.iter_mut().find(|(at, _)| *at == end) {
            Some((_, numbers)) => numbers.extend(c.sources.iter().filter(|n| !numbers.contains(n)).collect::<Vec<_>>()),
            None => marks.push((end, c.sources.clone())),
        }
    }
    marks.sort_by_key(|(at, _)| *at);
    let mut out = String::with_capacity(text.len() + marks.len() * 8);
    let mut last = 0;
    for (at, numbers) in marks {
        out.push_str(&text[last..at]);
        out.push(CITE_OPEN);
        out.push_str(&numbers.iter().map(u8::to_string).collect::<Vec<_>>().join(","));
        out.push(CITE_CLOSE);
        last = at;
    }
    out.push_str(&text[last..]);
    out
}

/// Text where a citation mark cannot show (code, a formula, a link label, a table cell) loses it.
fn uncited(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains(CITE_OPEN) { return s.into(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find(CITE_OPEN) {
        out.push_str(&rest[..open]);
        let after = &rest[open + CITE_OPEN.len_utf8()..];
        rest = after.find(CITE_CLOSE).map_or("", |close| &after[close + CITE_CLOSE.len_utf8()..]);
    }
    out.push_str(rest);
    out.into()
}

/// Strip Gemini's inline citation markers (`[cite: 1]`, `[cite: 1, 2]`, `[cite: 1-3]`) from
/// prose while preserving fenced code blocks (`` ``` ``) and inline code spans (`` `...` ``).
pub fn strip_citation_markers(input: &str) -> String {
    if !input.contains("[cite:") {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut in_fence = false;
    let lines: Vec<&str> = input.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }
        out.push_str(&strip_line_citations(line));
    }
    out
}

fn strip_line_citations(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut in_code = false;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            out.push('`');
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'[' {
            if let Some(end) = match_cite_tag(&line[i..]) {
                // Trim a single space right before `[cite: ...]` if followed by punctuation or EOL.
                let after = &line[i + end..];
                let next_is_punct_or_end = after.is_empty()
                    || matches!(
                        after.as_bytes()[0],
                        b'.' | b',' | b';' | b':' | b'!' | b'?' | b')' | b']'
                    );
                if next_is_punct_or_end && out.ends_with(' ') {
                    out.pop();
                }
                i += end;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Match `[cite: ...]` where the payload contains only digits, spaces, commas, hyphens, or colons.
fn match_cite_tag(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("[cite:")?;
    let close = rest.find([']', '['])?;
    if !rest[close..].starts_with(']') { return None; }
    let inner = &rest[..close];
    if inner.trim().is_empty() {
        return None;
    }
    if !inner
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b' ' | b',' | b'-' | b':'))
    {
        return None;
    }
    Some("[cite:".len() + close + 1)
}

/// Convert Gemini Markdown reply text into Progravity's UI `blocks` array.
pub fn markdown_to_blocks(md: &str) -> Value {
    markdown_to_blocks_with_images(md, &[])
}

/// Next messages that Gemini suggests: `<FollowUp label="..." query="..."/>` (live 2026-12-14), and a group of them,
/// `<ElicitationsGroup message="..."> <Elicitation label="..." query="..."/> ... </ElicitationsGroup>` (live 2026-12-24).
/// Gemini's page shows buttons. The tags are taken out of the text here, and what they say becomes one `next` block.
fn suggests(name: &str) -> bool { ["ElicitationsGroup", "ElicitationGroup", "Elicitations", "Elicitation", "FollowUps", "FollowUp"].contains(&name) }

/// So many suggestions of a reply are kept. Gemini writes two to four.
const MOST_NEXT: usize = 6;

/// Where a tag that suggests a message starts in a line, unless it stands in a code span or is escaped.
fn suggestion_at(line: &str) -> Option<usize> {
    line.match_indices('<').map(|(at, _)| at).find(|&at| {
        let (before, name) = (&line[..at], &line[at + 1..]);
        suggests(tag_name(name.strip_prefix('/').unwrap_or(name))) && before.matches('`').count() % 2 == 0 && !before.ends_with('\\')
    })
}

/// A value of a tag, whichever quotes are around it, with its entities as the characters they stand for.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let at = tag.match_indices(name).map(|(at, _)| at)
        .find(|&at| tag[..at].ends_with(|c: char| c.is_whitespace()) && tag[at + name.len()..].trim_start().starts_with('='))?;
    let value = tag[at + name.len()..].trim_start()[1..].trim_start_matches(|c: char| c.is_whitespace() || c == '{');
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let value = &value[1..];
    let text = [("&quot;", "\""), ("&#34;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")]
        .iter().fold(value[..value.find(quote)?].to_owned(), |text, (entity, c)| text.replace(entity, c));
    Some(text.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|text| !text.is_empty())
}

/// Whether what stands after a tag's name so far can be its values, and not a sentence about it.
fn written(tag: &str) -> bool {
    let rest = tag[1..].trim_start_matches('/').trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    let word = rest.trim_start().trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_start();
    word.is_empty() || word.starts_with(['=', '/', '>'])
}

/// The suggestions of a reply as they are read, and the text without their tags.
#[derive(Default)]
struct Next { message: Option<String>, items: Vec<(String, String)> }

impl Next {
    fn take(md: &str) -> (String, Self) {
        let mut next = Self::default();
        if !md.contains("<Elic") && !md.contains("<Foll") { return (md.to_owned(), next); }
        let (mut out, mut rest, mut fence) = (String::with_capacity(md.len()), md, None);
        while !rest.is_empty() {
            let end = rest.find('\n').map_or(rest.len(), |at| at + 1);
            let trimmed = rest[..end].trim();
            let marker = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m));
            match (fence, marker) {
                (None, Some(m)) => fence = Some(m),
                (Some(open), Some(m)) if open == m => fence = None,
                _ => {}
            }
            let Some(at) = suggestion_at(&rest[..end]).filter(|_| fence.is_none() && marker.is_none()) else {
                out.push_str(&rest[..end]);
                rest = &rest[end..];
                continue;
            };
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            // A tag can go on in the next line, though not past an empty one. One that Gemini still writes has no end yet,
            // and is no text either.
            let near = &rest[..rest.find("\n\n").unwrap_or(rest.len())];
            let len = Tagged::read(near).map(|tag| tag.len)
                .or_else(|| written(near).then(|| near.find("/>").map(|end| end + 2)).flatten())
                .or_else(|| (written(near) && rest[near.len()..].trim().is_empty()).then_some(near.len()));
            let Some(len) = len else {
                out.push('<');
                rest = &rest[1..];
                continue;
            };
            next.read(&rest[..len]);
            rest = &rest[len..];
        }
        // The beginning of such a tag, at the end of what has arrived so far.
        let begun = |name: &str| (name.len() > 2 || next.message.is_some() || !next.items.is_empty()) && ["ElicitationsGroup", "FollowUp"].iter().any(|n| n.starts_with(name));
        if let Some(at) = out.rfind('<').filter(|&at| fence.is_none() && begun(out[at + 1..].trim_start_matches('/'))) {
            out.truncate(at);
        }
        (out, next)
    }

    fn read(&mut self, tag: &str) {
        if self.message.is_none() { self.message = attribute(tag, "message"); }
        let (label, query) = (attribute(tag, "label"), attribute(tag, "query"));
        let Some(query) = query.or_else(|| label.clone()) else { return };
        // It goes into the message box, where these start a command of the user's.
        if query.starts_with(['!', '/']) || self.items.len() == MOST_NEXT || self.items.iter().any(|(_, q)| *q == query) { return; }
        self.items.push((label.unwrap_or_else(|| query.clone()), query));
    }

    fn block(self) -> Option<Value> {
        if self.items.is_empty() { return self.message.map(|m| json!({ "t": "p", "c": [{ "s": m }] })); }
        let items: Vec<_> = self.items.into_iter().map(|(label, query)| json!({ "label": label, "query": query })).collect();
        Some(json!({ "t": "next", "message": self.message.unwrap_or_default(), "items": items }))
    }
}

/// Parse a standalone Gemini generated-image placeholder line, either the URL form
/// (`http://googleusercontent.com/image_generation_content/<idx>`) or the XML form
/// (`<Image alt="..." src="image_generation_content/<id>"/>`).
fn parse_image_placeholder(trimmed: &str) -> Option<(Option<usize>, Option<String>)> {
    if let Some(rest) = trimmed.strip_prefix("http://googleusercontent.com/image_generation_content/") {
        return Some((rest.trim().parse::<usize>().ok(), None));
    }
    if trimmed.starts_with("<Image ")
        && trimmed.ends_with("/>")
        && (trimmed.contains("src=\"image_generation_content/")
            || trimmed.contains("src=\"http://googleusercontent.com/image_generation_content/"))
    {
        let alt = extract_attr(trimmed, "alt").filter(|s| !s.is_empty());
        let src = extract_attr(trimmed, "src");
        let idx = src
            .as_deref()
            .and_then(|s| s.rsplit('/').next())
            .and_then(|tail| tail.parse::<usize>().ok());
        return Some((idx, alt));
    }
    None
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].trim().to_string())
}

/// A generated-image placeholder line, swapped for `IMAGE_OPEN n IMAGE_CLOSE` on a paragraph of
/// its own before parsing, so the parser keeps its place among the blocks.
const IMAGE_OPEN: char = '\u{E002}';
const IMAGE_CLOSE: char = '\u{E003}';

/// Convert Gemini Markdown reply text into UI `blocks`, replacing any
/// `http://googleusercontent.com/image_generation_content/<idx>` or
/// `<Image ... src="image_generation_content/..."/>` placeholders with saved
/// generated-image blocks (`{ "t": "img", "id": "<chat>/<id>", "alt": "..." }`).
///
/// CommonMark with GitHub's tables, strikethrough and task lists, and `$`/`$$` maths, read by
/// pulldown-cmark (the parser Codex's own Markdown view uses): a list Gemini interrupts with a
/// formula keeps its numbering, a table cell keeps its bold, italics, code and maths, and `\*`
/// escapes and `&amp;` entities come out as the characters they stand for.
pub fn markdown_to_blocks_with_images(md: &str, images: &[String]) -> Value {
    let (clean, next) = Next::take(&strip_citation_markers(md));
    let (text, slots) = set_aside(&clean);
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_MATH;
    let mut b = Builder { images, placed: vec![false; images.len()], slots, tags: tag_names(&text), ..Builder::default() };
    // Leave room for the chat, trace and MathML under serde_json's 128-level read limit.
    for (n, event) in Parser::new_ext(&text, options).enumerate() {
        if b.frames.len() > 24 || n >= 100_000 {
            let mut plain = Builder { images, placed: vec![false; images.len()], ..Builder::default() };
            plain.block(json!({ "t": "code", "lang": "", "s": clean }));
            return plain.finish();
        }
        b.event(event);
    }
    let mut blocks = b.finish();
    if let (Some(block), Some(blocks)) = (next.block(), blocks.as_array_mut()) { blocks.push(block); }
    blocks
}

/// Lines Gemini's page turns into widgets: confirmation cards are dropped, generated images become numbered placeholders. Code fences are left as written.
fn set_aside(md: &str) -> (String, Vec<Slot>) {
    let mut out = String::with_capacity(md.len());
    let mut slots = Vec::new();
    let mut fence: Option<&str> = None;
    for line in md.lines() {
        let trimmed = line.trim();
        let marker = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m));
        match (fence, marker) {
            (None, Some(m)) => fence = Some(m),
            (Some(open), Some(m)) if open == m => fence = None,
            _ => {}
        }
        if fence.is_none() && marker.is_none() {
            if trimmed.starts_with(crate::gemini::protocol::ACTION_CARD_PREFIX) {
                out.push('\n');
                continue;
            }
            if let Some((idx, alt)) = parse_image_placeholder(trimmed) {
                out.push_str(&format!("\n{IMAGE_OPEN}{}{IMAGE_CLOSE}\n\n", slots.len()));
                slots.push(Slot { idx, alt, xml: trimmed.starts_with("<Image ") });
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    (out, slots)
}

/// A generated-image placeholder: its index (URL form) or opaque id, its alt text, and whether it
/// was the XML form.
#[derive(Clone)]
struct Slot {
    idx: Option<usize>,
    alt: Option<String>,
    xml: bool,
}

enum Frame {
    List { start: Option<u64>, items: Vec<Value>, subs: Vec<Vec<Value>> },
    /// `text`: the item's own line (its first paragraph); `blocks`: what follows it.
    Item { text: Option<Vec<Value>>, blocks: Vec<Value> },
    Quote { blocks: Vec<Value> },
    Table { align: Vec<Alignment>, rows: Vec<Value>, cells: Vec<Value>, row: (Vec<Value>, Vec<Value>) },
}

/// Where the text being read goes.
#[derive(Clone, Copy, PartialEq)]
enum Run {
    Paragraph,
    Heading(u8),
    Cell,
    /// A tight list item's text, which comes without a paragraph around it.
    Item,
    /// Raw HTML Gemini wrote as a block: kept as plain text.
    Html,
}

#[derive(Default)]
struct Builder<'a> {
    images: &'a [String],
    placed: Vec<bool>,
    slots: Vec<Slot>,
    root: Vec<Value>,
    frames: Vec<Frame>,
    run: Option<(Run, Vec<Value>)>,
    code: Option<(String, String)>,
    /// The HTML block being read, whole, since one tag can span lines.
    html: String,
    /// The tags this reply opens (`div`) and closes (`/div`): see [`Builder::markup`].
    tags: HashSet<String>,
    strong: usize,
    emphasis: usize,
    strike: usize,
    /// One entry per open link: its address when it is http(s), else None (the label stays text).
    links: Vec<Option<String>>,
}

impl Builder<'_> {
    fn event(&mut self, event: Event) {
        if let Some((_, code)) = self.code.as_mut() {
            match event {
                Event::Text(t) => return code.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {}
                _ => return,
            }
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text(&t),
            Event::Code(t) => self.span(json!({ "s": uncited(&t), "code": true })),
            Event::InlineMath(t) => self.inline_math(&t),
            Event::DisplayMath(t) => self.display_math(&t),
            Event::SoftBreak => self.text("\n"),
            Event::HardBreak => self.span(json!({ "s": "\n", "br": true })),
            Event::Html(t) => {
                if !matches!(self.run, Some((Run::Html, _))) { self.close_item_text(); self.run = Some((Run::Html, Vec::new())); }
                self.html.push_str(&t);
            }
            Event::InlineHtml(t) => self.inline_html(&t),
            Event::Rule => { self.close_item_text(); self.block(json!({ "t": "hr" })) }
            Event::TaskListMarker(done) => self.text(if done { "☑ " } else { "☐ " }),
            Event::FootnoteReference(t) => self.text(&format!("[^{t}]")),
        }
    }

    fn start(&mut self, tag: Tag) {
        if !matches!(tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }) {
            self.close_item_text();
        }
        match tag {
            Tag::Paragraph => self.run = Some((Run::Paragraph, Vec::new())),
            Tag::Heading { level, .. } => self.run = Some((Run::Heading(level as u8), Vec::new())),
            Tag::TableCell => self.run = Some((Run::Cell, Vec::new())),
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    // Code Gemini ran is tagged "python?code_reference&code_event_index=1": the language is before "?".
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").split('?').next().unwrap_or("").to_owned(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => self.frames.push(Frame::List { start, items: Vec::new(), subs: Vec::new() }),
            Tag::Item => self.frames.push(Frame::Item { text: None, blocks: Vec::new() }),
            Tag::BlockQuote(_) => self.frames.push(Frame::Quote { blocks: Vec::new() }),
            Tag::Table(align) => self.frames.push(Frame::Table { align, rows: Vec::new(), cells: Vec::new(), row: Default::default() }),
            Tag::Emphasis => self.emphasis += 1,
            Tag::Strong => self.strong += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                let url = dest_url.trim();
                self.links.push((url.starts_with("https://") || url.starts_with("http://")).then(|| url.to_owned()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.close_text(),
            TagEnd::Heading(_) => self.close_text(),
            TagEnd::HtmlBlock => {
                let html = std::mem::take(&mut self.html);
                let text = self.html_text(&html);
                self.text(&text);
                self.close_text();
            }
            TagEnd::TableCell => {
                self.end_formatting();
                let spans = self.run.take().map(|(_, s)| linked(tidy(s))).unwrap_or_default();
                if let Some(Frame::Table { row, .. }) = self.frames.last_mut() {
                    row.0.push(json!(plain(&spans)));
                    row.1.push(Value::Array(spans));
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(Frame::Table { rows, cells, row, .. }) = self.frames.last_mut() {
                    let (text, spans) = std::mem::take(row);
                    rows.push(Value::Array(text));
                    cells.push(Value::Array(spans));
                }
            }
            TagEnd::Table => {
                if let Some(Frame::Table { align, rows, cells, .. }) = self.frames.pop() {
                    let mut table = json!({ "t": "table", "rows": rows });
                    // Formatting kept only where a cell has any: a plain table stays as it was.
                    let formatted = cells.iter().flat_map(|r| r.as_array().into_iter().flatten())
                        .any(|c| c.as_array().is_some_and(|s| s.len() > 1 || s.iter().any(|x| x.as_object().is_some_and(|o| o.len() > 1))));
                    if formatted {
                        table["cells"] = Value::Array(cells);
                    }
                    if align.iter().any(|a| *a != Alignment::None) {
                        table["align"] = align.iter().map(|a| match a {
                            Alignment::Left => json!("left"),
                            Alignment::Center => json!("center"),
                            Alignment::Right => json!("right"),
                            Alignment::None => Value::Null,
                        }).collect();
                    }
                    self.block(table);
                }
            }
            TagEnd::CodeBlock => {
                if let Some((lang, code)) = self.code.take() {
                    let code = code.strip_suffix('\n').unwrap_or(&code).to_owned();
                    self.block(json!({ "t": "code", "lang": lang, "s": code }));
                }
            }
            TagEnd::Item => {
                self.close_item_text();
                if let Some(Frame::Item { text, blocks }) = self.frames.pop() {
                    if let Some(Frame::List { items, subs, .. }) = self.frames.last_mut() {
                        items.push(Value::Array(text.unwrap_or_default()));
                        subs.push(blocks);
                    }
                }
            }
            TagEnd::List(ordered) => {
                if let Some(Frame::List { start, items, subs }) = self.frames.pop() {
                    let mut list = json!({ "t": if ordered { "ol" } else { "ul" }, "items": items });
                    if subs.iter().any(|s| !s.is_empty()) {
                        list["subs"] = subs.into_iter().map(|s| if s.is_empty() { Value::Null } else { Value::Array(s) }).collect();
                    }
                    // Gemini numbers on after a formula or a note between two items: "3." stays 3.
                    if let Some(n) = start.filter(|n| ordered && *n != 1) {
                        list["start"] = json!(n);
                    }
                    self.block(list);
                }
            }
            TagEnd::BlockQuote(_) => {
                if let Some(Frame::Quote { blocks }) = self.frames.pop() {
                    match blocks.as_slice() {
                        [one] if one["t"] == "p" => self.block(json!({ "t": "quote", "c": one["c"] })),
                        _ => self.block(json!({ "t": "quote", "c": [], "blocks": blocks })),
                    }
                }
            }
            TagEnd::Emphasis => self.emphasis = self.emphasis.saturating_sub(1),
            TagEnd::Strong => self.strong = self.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link | TagEnd::Image => { self.links.pop(); }
            _ => {}
        }
    }

    /// Text in the current run, split at citation marks; a tight list item starts its run here.
    fn text(&mut self, t: &str) {
        let mut rest = t;
        while let Some(open) = rest.find(CITE_OPEN) {
            let body = &rest[open + CITE_OPEN.len_utf8()..];
            let Some(close) = body.find(CITE_CLOSE) else { break };
            if open > 0 { self.styled(&rest[..open]); }
            let numbers: Vec<u8> = body[..close].split(',').filter_map(|n| n.parse().ok()).filter(|n| *n > 0).collect();
            if !numbers.is_empty() && self.links.last().is_none_or(Option::is_none) {
                self.span(json!({ "s": "", "cite": numbers }));
            }
            rest = &body[close + CITE_CLOSE.len_utf8()..];
        }
        if !rest.is_empty() { self.styled(rest); }
    }

    fn styled(&mut self, t: &str) {
        self.span(json!({ "s": t }));
    }

    /// One inline span with the open formatting and link; plain text joins the span before it when both
    /// carry the same formatting, so "a", "&", "b" from the parser read as one "a&b".
    fn span(&mut self, mut span: Value) {
        if self.strong > 0 { span["b"] = json!(true); }
        if self.emphasis > 0 { span["i"] = json!(true); }
        if self.strike > 0 { span["del"] = json!(true); }
        if let Some(Some(href)) = self.links.last().filter(|_| span["br"].is_null() && span["cite"].is_null()) { span["href"] = json!(href); }
        if self.run.is_none() {
            self.run = Some((if matches!(self.frames.last(), Some(Frame::Item { .. })) { Run::Item } else { Run::Paragraph }, Vec::new()));
        }
        let Some((_, spans)) = self.run.as_mut() else { return };
        let joinable = |v: &Value| v.as_object().is_some_and(|o| !["code", "cite", "br", "m"].iter().any(|k| o.contains_key(*k)));
        if let Some(last) = spans.last_mut() {
            if joinable(last) && joinable(&span) {
                let same = |a: &Value, b: &Value| ["b", "i", "del", "href"].iter().all(|k| a.get(*k) == b.get(*k));
                if same(last, &span) {
                    let add = span["s"].as_str().unwrap_or("").to_owned();
                    if let Some(Value::String(s)) = last.get_mut("s") { s.push_str(&add); }
                    return;
                }
            }
        }
        spans.push(span);
    }

    fn inline_math(&mut self, latex: &str) {
        let latex = uncited(latex);
        match super::math::tex(&latex, false) {
            Some(m) => self.span(json!({ "s": latex, "m": m })),
            None => self.span(json!({ "s": latex, "code": true })),
        }
    }

    /// `$$…$$` is a block of its own; in a heading or a table cell, where no block fits, it is
    /// shown inline.
    fn display_math(&mut self, latex: &str) {
        if matches!(self.run, Some((Run::Heading(_) | Run::Cell, _))) {
            return self.inline_math(latex);
        }
        let kind = self.run.as_ref().map(|(k, _)| *k);
        self.close_run();
        let latex = uncited(latex).trim().to_owned();
        self.block(match super::math::tex(&latex, true) {
            Some(m) => json!({ "t": "math", "s": latex, "m": m }),
            None => json!({ "t": "code", "lang": "LaTeX", "s": latex }),
        });
        if let Some(kind) = kind.filter(|k| *k != Run::Item) {
            self.run = Some((kind, Vec::new()));
        }
    }

    /// `<br>` is a line break (Gemini writes it in table cells); `<b>`, `<i>`, `<s>` and their
    /// longer names format as Markdown would; other markup is dropped and its text kept. Anything
    /// else in angle brackets is what Gemini wrote: `Vec<String>`, `<your-key>`, `<edits>`.
    fn inline_html(&mut self, html: &str) {
        if html.starts_with("<!--") { return; }
        let Some(tag) = Tagged::read(html).filter(|t| self.markup(t)) else { return self.text(html) };
        let counter = match tag.name.to_ascii_lowercase().as_str() {
            "br" => return self.span(json!({ "s": "\n", "br": true })),
            "b" | "strong" => &mut self.strong,
            "i" | "em" => &mut self.emphasis,
            "s" | "del" | "strike" => &mut self.strike,
            _ => return,
        };
        *counter = if tag.close { counter.saturating_sub(1) } else { *counter + 1 };
    }

    /// Whether a tag is markup and not words. It names an element replies are laid out with, in
    /// one case (`<S>` and `<Button>` are code), and the reply holds its other half: `<table>`
    /// alone, or `<table name>`, stands for something the reader fills in.
    fn markup(&self, tag: &Tagged) -> bool {
        if suggests(tag.name) || (tag.name == "Image" && tag.attributes.contains("image_generation_content/")) { return true; }
        let one_case = !tag.name.bytes().any(|b| b.is_ascii_uppercase()) || (tag.name.len() > 1 && !tag.name.bytes().any(|b| b.is_ascii_lowercase()));
        let name = tag.name.to_ascii_lowercase();
        let attributes = tag.attributes.trim();
        if !one_case || !(attributes.is_empty() || attributes == "open" || attributes.contains('=')) { return false; }
        // `details` stays open for most of a reply while it streams.
        VOID.contains(&name.as_str()) || (LAYOUT.contains(&name.as_str())
            && (name == "details" || self.tags.contains(&if tag.close { name } else { format!("/{name}") })))
    }

    /// The text of an HTML block: comments and markup out, everything else as written.
    fn html_text(&self, html: &str) -> String {
        let mut out = String::with_capacity(html.len());
        let mut rest = html;
        while let Some(at) = rest.find('<') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            if let Some(end) = rest.strip_prefix("<!--").and_then(|c| c.find("-->")) {
                rest = &rest[4 + end + 3..];
                continue;
            }
            let Some(tag) = Tagged::read(rest) else {
                out.push('<');
                rest = &rest[1..];
                continue;
            };
            if !self.markup(&tag) { out.push_str(&rest[..tag.len]); } else if tag.name.eq_ignore_ascii_case("br") { out.push('\n'); }
            rest = &rest[tag.len..];
        }
        out.push_str(rest);
        out
    }

    /// A `<b>` left open ends with its block, as `**` does.
    fn end_formatting(&mut self) {
        (self.strong, self.emphasis, self.strike) = (0, 0, 0);
    }

    fn close_text(&mut self) {
        self.close_run();
        self.end_formatting();
    }

    /// A tight list item's own text ends where its first nested block starts.
    fn close_item_text(&mut self) {
        if matches!(self.run, Some((Run::Item, _))) {
            self.close_text();
        }
    }

    fn close_run(&mut self) {
        let Some((kind, spans)) = self.run.take() else { return };
        let spans = tidy(spans);
        if spans.is_empty() { return; }
        if let Some(block) = self.image(&spans) {
            return self.block(block);
        }
        if let [only] = spans.as_slice() {
            if only.as_object().is_some_and(|o| o.len() == 1) && only["s"].as_str().is_some_and(|s| s.starts_with(IMAGE_OPEN)) {
                return; // a placeholder for an image that was not saved
            }
        }
        let spans = linked(spans);
        match kind {
            Run::Heading(level) => self.block(json!({ "t": "h", "l": level, "c": spans })),
            _ => self.block(json!({ "t": "p", "c": spans })),
        }
    }

    /// The saved image a placeholder paragraph stands for, as the old line parser placed them.
    fn image(&mut self, spans: &[Value]) -> Option<Value> {
        let [only] = spans else { return None };
        let n: usize = only["s"].as_str()?.strip_prefix(IMAGE_OPEN)?.strip_suffix(IMAGE_CLOSE)?.parse().ok()?;
        let Slot { idx, alt, xml } = self.slots.get(n)?.clone();
        let slot = idx
            .filter(|&i| i < self.images.len() && !self.placed[i])
            // XML tags carry opaque numeric IDs (e.g. 13296758612252514794), not 0-based indices.
            .or_else(|| xml.then(|| self.placed.iter().position(|&used| !used)).flatten())?;
        self.placed[slot] = true;
        Some(picture(&self.images[slot], alt.as_deref().unwrap_or("Generated image")))
    }

    /// A finished block goes to the innermost open container.
    fn block(&mut self, block: Value) {
        match self.frames.last_mut() {
            Some(Frame::Item { text, blocks }) => {
                if text.is_none() && blocks.is_empty() && block["t"] == "p" {
                    *text = block.get("c").cloned().and_then(|c| match c { Value::Array(a) => Some(a), _ => None });
                } else {
                    blocks.push(block);
                }
            }
            Some(Frame::Quote { blocks }) => blocks.push(block),
            _ => self.root.push(block),
        }
    }

    fn finish(mut self) -> Value {
        self.close_run();
        while let Some(frame) = self.frames.last() {
            let end = match frame {
                Frame::List { start, .. } => TagEnd::List(start.is_some()),
                Frame::Item { .. } => TagEnd::Item,
                Frame::Quote { .. } => TagEnd::BlockQuote(None),
                Frame::Table { .. } => TagEnd::Table,
            };
            self.end(end);
        }
        for (idx, id) in self.images.iter().enumerate() {
            if !self.placed[idx] {
                self.root.push(picture(id, "Generated image"));
            }
        }
        Value::Array(self.root)
    }
}

/// A saved image, or what the reader sees in the place of one that could not be saved (an empty ID).
fn picture(id: &str, alt: &str) -> Value {
    if id.is_empty() {
        return json!({ "t": "p", "c": [{ "s": "An image Gemini made here could not be downloaded. It is still in this chat on Gemini's site.", "i": true }] });
    }
    json!({ "t": "img", "id": id, "alt": alt })
}

/// Spans without the line breaks and spaces at the edges of a paragraph (a formula block
/// leaves them behind), and without empty text.
fn tidy(mut spans: Vec<Value>) -> Vec<Value> {
    // Text spans only (a line break counts as text); a citation, a formula or code is kept.
    let text = |v: &Value| v.as_object().is_some_and(|o| !["cite", "m", "code"].iter().any(|k| o.contains_key(*k)));
    while let Some(first) = spans.first_mut().filter(|v| text(v)) {
        let s = first["s"].as_str().unwrap_or("").trim_start().to_owned();
        if s.is_empty() { spans.remove(0); } else { first["s"] = json!(s); break; }
    }
    while let Some(last) = spans.last_mut().filter(|v| text(v)) {
        let s = last["s"].as_str().unwrap_or("").trim_end().to_owned();
        if s.is_empty() { spans.pop(); } else { last["s"] = json!(s); break; }
    }
    spans
}

/// A cell's text without its formatting, for copying and for anything that reads tables as text.
fn plain(spans: &[Value]) -> String {
    spans.iter().filter_map(|s| s["s"].as_str()).collect()
}

/// Elements with no closing tag, and those a reply is laid out with.
const VOID: [&str; 5] = ["br", "hr", "img", "wbr", "col"];
const LAYOUT: [&str; 53] = [
    "p", "div", "span", "a", "b", "strong", "i", "em", "u", "ins", "s", "del", "strike", "sub", "sup", "small", "big", "mark", "kbd",
    "code", "samp", "tt", "pre", "q", "cite", "abbr", "font", "center", "details", "summary", "blockquote", "figure", "figcaption",
    "ul", "ol", "li", "dl", "dt", "dd", "table", "caption", "thead", "tbody", "tfoot", "tr", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6",
];

/// One tag at the start of a text, `len` bytes long.
struct Tagged<'a> {
    close: bool,
    name: &'a str,
    attributes: &'a str,
    len: usize,
}

impl<'a> Tagged<'a> {
    fn read(html: &'a str) -> Option<Self> {
        let body = html.strip_prefix('<')?;
        let (close, body) = match body.strip_prefix('/') { Some(b) => (true, b), None => (false, body) };
        let name = tag_name(body);
        let rest = &body[name.len()..];
        if name.is_empty() || !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>') { return None; }
        let mut quote = None;
        for (i, c) in rest.char_indices() {
            match (quote, c) {
                (Some(q), _) => if c == q { quote = None },
                (None, '"' | '\'') => quote = Some(c),
                (None, '<') => return None,
                (None, '>') => {
                    return Some(Self { close, name, attributes: rest[..i].trim_end_matches('/'), len: html.len() - rest.len() + i + 1 });
                }
                _ => {}
            }
        }
        None
    }
}

/// The tag name a text starts with, or "".
fn tag_name(s: &str) -> &str {
    if !s.starts_with(|c: char| c.is_ascii_alphabetic()) { return ""; }
    &s[..s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(s.len())]
}

/// Every tag name a reply opens (`b`) or closes (`/b`), in lower case.
fn tag_names(md: &str) -> HashSet<String> {
    md.split('<').skip(1).filter_map(|t| {
        let (slash, t) = match t.strip_prefix('/') { Some(t) => ("/", t), None => ("", t) };
        let name = tag_name(t);
        LAYOUT.contains(&name.to_ascii_lowercase().as_str()).then(|| format!("{slash}{}", name.to_ascii_lowercase()))
    }).collect()
}

/// Web addresses Gemini wrote as plain text ("open http://localhost:5173") as links. Code,
/// formulas and text already linked stay as they are.
fn linked(spans: Vec<Value>) -> Vec<Value> {
    spans.into_iter().flat_map(|span| {
        let plain = span.as_object().is_some_and(|o| !["code", "cite", "br", "m", "href"].iter().any(|k| o.contains_key(*k)));
        let text = if plain { span["s"].as_str().unwrap_or("").to_owned() } else { String::new() };
        let part = |s: &str, href: bool| {
            let mut v = span.clone();
            v["s"] = json!(s);
            if href { v["href"] = json!(s); }
            v
        };
        let (mut out, mut done, mut from) = (Vec::new(), 0, 0);
        while let Some(at) = text[from..].find("http").map(|i| i + from) {
            // Not inside a longer word.
            let end = at + if text[..at].ends_with(char::is_alphanumeric) { 0 } else { address(&text[at..]) };
            if end == at { from = at + 4; continue; }
            if at > done { out.push(part(&text[done..at], false)); }
            out.push(part(&text[at..end], true));
            (done, from) = (end, end);
        }
        if out.is_empty() { return vec![span]; }
        if done < text.len() { out.push(part(&text[done..], false)); }
        out
    }).collect()
}

/// The length of the http(s) address `s` starts with, without the punctuation of the sentence
/// around it; 0 when it is none, or still has a blank to fill in (`http://<host>`, `{id}`).
fn address(s: &str) -> usize {
    let Some(host) = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) else { return 0 };
    if !host.starts_with(|c: char| c.is_alphanumeric() || c == '[') || host.starts_with("googleusercontent.com/") { return 0; }
    let stop = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '{' | '}' | '"' | '`' | '|' | '\\' | '\u{E000}'..='\u{E003}' | '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FF20}');
    let end = s.char_indices().take(4096).find(|(_, c)| stop(*c)).map_or(s.len(), |(i, _)| i);
    if s[end..].starts_with(['<', '{']) || end > 4096 { return 0; }
    let mut url = &s[..end];
    let mut extra = [('(', ')'), ('[', ']')].map(|(open, close)| url.matches(close).count() as i32 - url.matches(open).count() as i32);
    while let Some(last) = url.chars().next_back() {
        let cut = match last {
            ')' => { extra[0] -= 1; extra[0] >= 0 }
            ']' => { extra[1] -= 1; extra[1] >= 0 }
            _ => matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' | '(' | '[' | '\u{2019}' | '\u{201D}' | '\u{2026}'),
        };
        if !cut { break; }
        url = &url[..url.len() - last.len_utf8()];
    }
    if url.len() > s.len() - host.len() { url.len() } else { 0 }
}

/// The `format` a reply saved with this parser carries (store.rs `Message::format`).
pub const FORMAT: u8 = 3;

/// A saved reply as today's parser would show it, by the `format` it was saved with. Display only.
pub fn refresh(v: &mut Value, format: u8) {
    if format < 2 { upgrade(v); }
    if format < 3 { take_saved_suggestions(v); }
}

/// Before [`FORMAT`] 3 the tags of Gemini's suggestions stood in the text of the last paragraphs.
fn take_saved_suggestions(v: &mut Value) {
    match v {
        Value::Array(blocks) => {
            let holds = |b: &Value| b["t"] == "p" && b["c"].as_array().is_some_and(|c| c.iter().any(|s| s["code"] != true && s["s"].as_str().is_some_and(|s| suggestion_at(s).is_some())));
            if let Some(at) = blocks.iter().position(holds) {
                // The words before the first tag stay as they are formatted.
                let end = blocks[at..].iter().position(|b| !holds(b)).map_or(blocks.len(), |n| at + n);
                let mut spans: Vec<Value> = blocks.drain(at..end).filter_map(|mut b| b["c"].as_array_mut().map(std::mem::take)).flatten().collect();
                let first = spans.iter().position(|s| s["code"] != true && s["s"].as_str().is_some_and(|s| suggestion_at(s).is_some())).unwrap_or(0);
                let tags: String = spans.split_off(first).iter().filter_map(|s| s["s"].as_str()).collect::<Vec<_>>().join("\n");
                let (left, next) = Next::take(&tags);
                if !left.trim().is_empty() { spans.push(json!({ "s": left.trim_end() })); }
                let rest = (!spans.is_empty()).then(|| json!({ "t": "p", "c": spans }));
                blocks.splice(at..at, rest.into_iter().chain(next.block()));
            }
            blocks.iter_mut().for_each(take_saved_suggestions);
        }
        Value::Object(o) => o.values_mut().for_each(take_saved_suggestions),
        _ => {}
    }
}

/// A reply saved before [`FORMAT`] 2, shown as this parser would show it, from what its blocks
/// kept: a table's cells still hold Gemini's Markdown, `$…$` became a code span with its LaTeX,
/// `$$…$$` a LaTeX code block, and a lone number like `$4$` stayed text with its dollar signs.
/// Display only: the saved chat is not changed.
fn upgrade(v: &mut Value) {
    match v {
        Value::Array(items) => {
            if items.iter().any(|x| x.get("s").is_some() && x.get("t").is_none()) {
                *items = items.drain(..).flat_map(upgrade_span).collect();
            }
            rejoin_lists(items);
            items.iter_mut().for_each(upgrade);
        }
        Value::Object(o) => {
            match o.get("t").and_then(Value::as_str) {
                Some("table") if !o.contains_key("cells") => {
                    if let Some(rows) = o.get("rows").and_then(Value::as_array) {
                        let parsed: Vec<Vec<(Value, Value)>> = rows.iter().map(|r| {
                            r.as_array().into_iter().flatten().map(|c| table_cell(c.as_str().unwrap_or(""))).collect()
                        }).collect();
                        let text = parsed.iter().map(|r| r.iter().map(|(t, _)| t.clone()).collect::<Value>()).collect();
                        let cells = parsed.iter().map(|r| r.iter().map(|(_, c)| c.clone()).collect::<Value>()).collect();
                        o.insert("rows".into(), text);
                        o.insert("cells".into(), cells);
                    }
                }
                Some("code") if o.get("lang").and_then(Value::as_str) == Some("LaTeX") => {
                    let latex = o.get("s").and_then(Value::as_str).unwrap_or("").to_owned();
                    if let Some(m) = super::math::tex(&latex, true) {
                        *o = json!({ "t": "math", "s": latex, "m": m }).as_object().cloned().unwrap_or_default();
                    }
                }
                _ => {}
            }
            o.values_mut().for_each(upgrade);
        }
        _ => {}
    }
}

/// The old parser ended a list at a formula between its items, so the items after it began again
/// at 1 (and a bullet list holding that list split there too): `[list] [formula] [ol from 1]`.
/// Put the formula back into the item before it and the items after it back into that list.
fn rejoin_lists(blocks: &mut Vec<Value>) {
    let mut i = 1;
    while i + 1 < blocks.len() {
        let formula = blocks[i]["t"] == "math" || (blocks[i]["t"] == "code" && blocks[i]["lang"] == "LaTeX");
        let restarts = blocks[i + 1]["t"] == "ol" && blocks[i + 1].get("start").is_none();
        let path = if formula && restarts { last_ol_path(&blocks[i - 1]) } else { None };
        let Some(path) = path else { i += 1; continue };
        let formula = blocks.remove(i);
        let rest = blocks.remove(i);
        let mut target = &mut blocks[i - 1];
        for &(item, block) in &path { target = &mut target["subs"][item][block]; }
        let last = target["items"].as_array().map_or(0, Vec::len) - 1;
        let mut subs = list_subs(target);
        match &mut subs[last] {
            Value::Array(blocks) => blocks.push(formula),
            slot => *slot = json!([formula]),
        }
        target["subs"] = Value::Array(subs);
        append_items(target, rest);
        // The bullet list around it split at the same place.
        if !path.is_empty() && blocks.get(i).is_some_and(|b| b["t"] == blocks[i - 1]["t"] && b.get("start").is_none()) {
            let next = blocks.remove(i);
            append_items(&mut blocks[i - 1], next);
        }
    }
}

/// Where the innermost numbered list along a list's last items is: (item, block) steps into `subs`.
fn last_ol_path(list: &Value) -> Option<Vec<(usize, usize)>> {
    let n = list["items"].as_array().map_or(0, Vec::len);
    if n == 0 { return None; }
    if let Some(sub) = list["subs"].get(n - 1).and_then(Value::as_array) {
        if let Some(inner) = sub.last().filter(|b| b["t"] == "ul" || b["t"] == "ol") {
            if let Some(mut path) = last_ol_path(inner) {
                path.insert(0, (n - 1, sub.len() - 1));
                return Some(path);
            }
        }
    }
    (list["t"] == "ol").then(Vec::new)
}

/// A list's `subs`, one per item (null where an item has none).
fn list_subs(list: &Value) -> Vec<Value> {
    let n = list["items"].as_array().map_or(0, Vec::len);
    let mut subs = list["subs"].as_array().cloned().unwrap_or_default();
    subs.resize(n, Value::Null);
    subs
}

fn append_items(list: &mut Value, more: Value) {
    let mut subs = list_subs(list);
    subs.extend(list_subs(&more));
    if let (Some(items), Some(extra)) = (list["items"].as_array_mut(), more["items"].as_array()) {
        items.extend(extra.iter().cloned());
    }
    if subs.iter().any(|s| !s.is_null()) { list["subs"] = Value::Array(subs); }
}

/// One old inline span: LaTeX in a code span becomes a formula; `$4$` in text becomes one.
fn upgrade_span(span: Value) -> Vec<Value> {
    let Some(o) = span.as_object() else { return vec![span] };
    let s = o.get("s").and_then(Value::as_str).unwrap_or("");
    let only = |keys: &[&str]| o.keys().all(|k| keys.contains(&k.as_str()));
    // A backslash command, a superscript or a braced subscript marks LaTeX (`P^3`, `D^{-1}`); a
    // file path or `\n` is not LaTeX math-core can read, and a lone `Q` stays code: old replies
    // cannot tell `$Q$` from `Q` in backticks.
    let latexy = s.contains('\\') || s.contains('^') || s.contains("_{");
    if o.get("code") == Some(&json!(true)) && only(&["s", "code", "b", "i"]) && latexy {
        if let Some(m) = super::math::tex(s, false) {
            return vec![json!({ "s": s, "m": m })];
        }
    }
    if only(&["s", "b", "i"]) && s.contains('$') {
        let mut out = Vec::new();
        let mut rest = s;
        let mut scan = s;
        // Copy only emitted text. A price list can contain thousands of unmatched dollars.
        let text = |s: &str| {
            let mut v = json!({ "s": s });
            for k in ["b", "i"] { if let Some(flag) = o.get(k) { v[k] = flag.clone(); } }
            v
        };
        while let Some(open) = scan.find('$') {
            let after = &scan[open + 1..];
            let digits = after.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(after.len());
            let number = &after[..digits];
            if after[digits..].starts_with('$') && number.starts_with(|c: char| c.is_ascii_digit()) {
                if let Some(m) = super::math::tex(number, false) {
                    let before = rest.len() - scan.len() + open;
                    if before > 0 { out.push(text(&rest[..before])); }
                    out.push(json!({ "s": number, "m": m }));
                    rest = &after[digits + 1..];
                    scan = rest;
                    continue;
                }
            }
            scan = after;
        }
        if !out.is_empty() {
            if !rest.is_empty() { out.push(text(rest)); }
            return out;
        }
    }
    vec![span]
}

/// A table cell's Markdown read as a one-cell table: its text and its formatted spans.
fn table_cell(md: &str) -> (Value, Value) {
    let blocks = markdown_to_blocks(&format!("| x |\n|---|\n| {} |", md.replace('|', "\\|")));
    let table = &blocks[0];
    let text = table["rows"][1][0].clone();
    let spans = match &table["cells"][1][0] {
        Value::Null if text.as_str().is_some_and(|t| !t.is_empty()) => json!([{ "s": text }]),
        Value::Null => json!([]),
        cell => cell.clone(),
    };
    (if text.is_null() { json!(md) } else { text }, spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spans of the first paragraph `s` makes.
    fn parse_inline(s: &str) -> Vec<Value> {
        markdown_to_blocks(s)[0]["c"].as_array().cloned().unwrap_or_default()
    }

    #[test]
    fn extreme_nesting_stays_readable_after_saving() {
        let quoted = format!("{}hello", "> ".repeat(500));
        let blocks = markdown_to_blocks_with_images(&quoted, &["chat/image".into()]);
        assert_eq!(blocks[0]["s"], quoted);
        assert_eq!(blocks[1]["id"], "chat/image");
        assert_eq!(serde_json::from_slice::<Value>(&serde_json::to_vec(&blocks).unwrap()).unwrap(), blocks);
        let number = ["$", &"1".repeat(17_000), "$"].concat();
        let old = json!({ "s": number });
        assert_eq!(upgrade_span(old.clone()), [old]);
    }

    #[test]
    fn marks_each_cited_claim_where_it_ends_and_never_in_code() {
        use super::super::protocol::Citation;
        let c = |text: &str, sources: Vec<u8>| Citation { text: text.into(), sources };
        let md = "The latest is **Python 3.15.3**, from December 8.\n\nIt adds `lazy` imports and UTF-8 by default.\n\n```\ncode claim\n```";
        let cited = cite(md, &[
            c("The latest is **Python 3.15.3**, from December 8.", vec![1]),
            c("It adds `lazy", vec![2]),
            c("UTF-8 by default.", vec![2, 3]),
            c("code claim", vec![4]),
            c("words Gemini never wrote", vec![5]),
        ]);
        assert_eq!(markdown_to_blocks(&cited), json!([
            { "t": "p", "c": [{ "s": "The latest is " }, { "s": "Python 3.15.3", "b": true }, { "s": ", from December 8." }, { "s": "", "cite": [1] }] },
            { "t": "p", "c": [{ "s": "It adds " }, { "s": "lazy", "code": true }, { "s": "", "cite": [2] }, { "s": " imports and UTF-8 by default." }, { "s": "", "cite": [2, 3] }] },
            { "t": "code", "lang": "", "s": "code claim" },
        ]), "{cited:?}");
        assert_eq!(cite(md, &[]), md, "no claims, no change");
        let same = cite("One. Two.", &[c("One.", vec![1]), c("One.", vec![2])]);
        assert_eq!(markdown_to_blocks(&same)[0]["c"][1], json!({ "s": "", "cite": [1, 2] }), "a claim not found after the last falls back to its first place");
        let merged = cite("A fact.", &[c("A fact.", vec![1]), c("fact.", vec![2])]);
        assert_eq!(markdown_to_blocks(&merged)[0]["c"][1], json!({ "s": "", "cite": [1, 2] }), "claims ending together share one mark");
        assert_eq!(uncited("a\u{E000}1\u{E001}b\u{E000}2"), "ab", "a stray mark never shows");
    }

    #[test]
    fn code_inside_bold_or_italic_stays_code() {
        assert_eq!(parse_inline("**Guard (`a.js:5`):** text"), vec![
            json!({ "s": "Guard (", "b": true }),
            json!({ "s": "a.js:5", "code": true, "b": true }),
            json!({ "s": "):", "b": true }),
            json!({ "s": " text" }),
        ]);
        assert_eq!(parse_inline("*see `x`*"), vec![json!({ "s": "see ", "i": true }), json!({ "s": "x", "code": true, "i": true })]);
        assert_eq!(parse_inline("**plain**"), vec![json!({ "s": "plain", "b": true })]);
    }

    #[test]
    fn strips_citation_markers_outside_code_only() {
        assert_eq!(strip_citation_markers("PG7[cite: 1]"), "PG7");
        assert_eq!(
            strip_citation_markers("Hello [cite: 1, 2]. Next [cite: 3-5]!"),
            "Hello. Next!"
        );
        assert_eq!(
            strip_citation_markers("Keep `[cite: 1]` inline and:\n```\n[cite: 2]\n```"),
            "Keep `[cite: 1]` inline and:\n```\n[cite: 2]\n```"
        );
        assert_eq!(
            strip_citation_markers("See [docs](https://example.com)[cite: 1]."),
            "See [docs](https://example.com)."
        );
    }

    #[test]
    fn converts_markdown_to_safe_ui_blocks() {
        let md = "## Summary\n\nRun `cargo test` **now** and check [docs](https://example.com)[cite: 1].\n\n- first\n- second\n\n```rust\nlet x = 1;\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> note\n\n---";
        let blocks = markdown_to_blocks(md);
        let arr = blocks.as_array().unwrap();
        assert_eq!(arr[0], json!({ "t": "h", "l": 2, "c": [{ "s": "Summary" }] }));
        assert_eq!(
            arr[1],
            json!({
                "t": "p",
                "c": [
                    { "s": "Run " },
                    { "s": "cargo test", "code": true },
                    { "s": " " },
                    { "s": "now", "b": true },
                    { "s": " and check " },
                    { "s": "docs", "href": "https://example.com" },
                    { "s": "." }
                ]
            })
        );
        assert_eq!(
            arr[2],
            json!({ "t": "ul", "items": [[{ "s": "first" }], [{ "s": "second" }]] })
        );
        assert_eq!(
            arr[3],
            json!({ "t": "code", "lang": "rust", "s": "let x = 1;" })
        );
        assert_eq!(
            arr[4],
            json!({ "t": "table", "rows": [["A", "B"], ["1", "2"]] })
        );
        assert_eq!(arr[5], json!({ "t": "quote", "c": [{ "s": "note" }] }));
        assert_eq!(arr[6], json!({ "t": "hr" }));
    }

    #[test]
    fn suggestions_become_one_block_at_the_end() {
        let next = |message: &str, items: &[(&str, &str)]| json!({ "t": "next", "message": message, "items": items.iter().map(|(label, query)| json!({ "label": label, "query": query })).collect::<Vec<_>>() });
        let done = json!({ "t": "p", "c": [{ "s": "Done." }] });
        assert_eq!(markdown_to_blocks("Done.\n\n<FollowUp label=\"Want a 3-number example?\" query=\"Give me one.\"/>\n<FollowUp nothing/>"),
            json!([done, next("", &[("Want a 3-number example?", "Give me one.")])]));
        // As a reply had them (2026-12-24), on one line and over several, with every way to write a value.
        let two = next("The plan is up to date, what now?", &[("Review \"both\" files", "Review a & b."), ("Start", "Start with step 1.")]);
        for md in [
            "Done.\n\n<ElicitationsGroup message=\"The plan is up to date, what now?\"> <Elicitation label=\"Review &quot;both&quot; files\" query=\"Review a &amp; b.\"/> <Elicitation label=\"Start\" query=\"Start with step 1.\"/> </ElicitationsGroup>",
            "Done.\n\n<ElicitationsGroup\n  message=\"The plan is up to date,\n  what now?\"\n>\n    <Elicitation label='Review \"both\" files'\n query={\"Review a & b.\"} />\n\n    <Elicitation label=\"Start\" query=\"Start with step 1.\"></Elicitation>\n</ElicitationsGroup>\n",
            "Done. <Elicitations message=\"The plan is up to date, what now?\"><Elicitation label=\"Review &#34;both&#34; files\" query=\"Review a & b.\"/><FollowUp query=\"Start with step 1.\" label=\"Start\"/></Elicitations>",
        ] { assert_eq!(markdown_to_blocks(md), json!([done, two]), "{md}"); }
        // What a click would run as a command of the user's is left out, as is the same one twice.
        assert_eq!(markdown_to_blocks("Done.\n<FollowUp label=\"Clean\" query=\"!del /s *\"/><FollowUp query=\"/imagine a cat\"/><FollowUp query=\"Go\"/><FollowUp label=\"Yes\" query=\"Go\"/>"),
            json!([done, next("", &[("Go", "Go")])]));
        assert_eq!(markdown_to_blocks("Done<FollowUp label=\"Go\" query=\"Go\"/>."), json!([done, next("", &[("Go", "Go")])]));
        // Without a suggestion the message is what Gemini said.
        assert_eq!(markdown_to_blocks("Done.\n\n<ElicitationsGroup message=\"All set.\"></ElicitationsGroup>"), json!([done, { "t": "p", "c": [{ "s": "All set." }] }]));
    }

    #[test]
    fn a_suggestion_never_shows_half_written_and_takes_no_words_with_it() {
        let whole = "Done.\n\n<ElicitationsGroup message=\"What now?\">\n<Elicitation label=\"Start\" query=\"Start.\"/>\n</ElicitationsGroup>";
        for end in (0..=whole.len()).filter(|&end| end > 6) {
            let text = markdown_to_blocks(&whole[..end]).to_string();
            assert!(!text.contains("Elic") && !text.contains("label=") && !text.contains("</"), "{end}: {text}");
        }
        // Code and prose about such a tag stay what they are, and so does everything after one that never ends.
        for md in ["Use `<FollowUp label=\"a\"/>` here.", "```tsx\n<Elicitation label=\"x\" query=\"y\"/>\n```", "The <FollowUpForm> renders <FollowUpList items=\"x\"/> now.", "    <not closed\n\nWords."] {
            let text = markdown_to_blocks(md).to_string();
            assert!(!text.contains("\"next\"") && (text.contains("FollowUp") || text.contains("Elicitation") || text.contains("Words")), "{text}");
        }
        for md in ["The <FollowUp component is new.", "The <FollowUp component is new.\n\nMore words."] {
            assert_eq!(crate::agents::blocks_text(&markdown_to_blocks(md)), md);
        }
    }

    #[test]
    fn a_reply_saved_with_the_tags_in_its_text_shows_them_as_suggestions() {
        let bold = json!({ "s": "Both files are new. ", "b": true });
        let tags = "<ElicitationsGroup message=\"What now?\">\n<Elicitation label=\"Start\" query=\"Start with 1.\"/>\n</ElicitationsGroup>";
        let saved = json!([{ "t": "p", "c": [{ "s": "See `<FollowUp` below.", "code": true }] }, { "t": "p", "c": [bold, { "s": tags }] }, { "t": "p", "c": [{ "s": "<FollowUp query=\"Stop\"/>" }] }]);
        let next = json!({ "t": "next", "message": "What now?", "items": [{ "label": "Start", "query": "Start with 1." }, { "label": "Stop", "query": "Stop" }] });
        let now = json!([saved[0], { "t": "p", "c": [bold] }, next]);
        let mut blocks = saved.clone();
        refresh(&mut blocks, 2);
        assert_eq!(blocks, now);
        let mut segments = json!({ "work": [{ "tool": 0 }], "answer": saved });
        refresh(&mut segments, 1);
        assert_eq!(segments, json!({ "work": [{ "tool": 0 }], "answer": now }));
        // One saved with today's parser is left alone.
        let mut kept = saved.clone();
        refresh(&mut kept, FORMAT);
        assert_eq!(kept, saved);
    }

    #[test]
    fn supports_nested_lists_and_latex_math_without_breaking_currency() {
        let md = "- outer 1
  1. inner a
  2. inner b
- outer 2

Price is $5 or $x^2 + 1$.

$$
E = mc^2
$$";
        let blocks = markdown_to_blocks(md);
        let arr = blocks.as_array().unwrap();
        assert_eq!(
            arr[0],
            json!({
                "t": "ul",
                "items": [[{ "s": "outer 1" }], [{ "s": "outer 2" }]],
                "subs": [[{ "t": "ol", "items": [[{ "s": "inner a" }], [{ "s": "inner b" }]] }], null]
            })
        );
        assert_eq!(
            arr[1],
            json!({
                "t": "p",
                "c": [
                    { "s": "Price is $5 or " },
                    { "s": "x^2 + 1", "m": super::super::math::tex("x^2 + 1", false).unwrap() },
                    { "s": "." }
                ]
            })
        );
        assert_eq!(
            arr[2],
            json!({ "t": "math", "s": "E = mc^2", "m": super::super::math::tex("E = mc^2", true).unwrap() })
        );
    }

    #[test]
    fn rejects_non_http_links_in_inline_markdown() {
        let blocks = markdown_to_blocks("Click [bad](javascript:alert(1)).");
        assert_eq!(
            blocks,
            json!([{ "t": "p", "c": [{ "s": "Click bad." }] }]),
            "the label stays, the address does not"
        );
    }

    #[test]
    fn gemini_confirmation_card_placeholders_never_show_as_text() {
        let card = "http://googleusercontent.com/action_card_content/51ebbfe1-04e1-484a-baee-5aca7a495822";
        assert_eq!(markdown_to_blocks(card), json!([]), "a reply stopped at the card is empty, not a link");
        assert_eq!(
            markdown_to_blocks(&format!("Checking the file.\n\n{card}\n\nDone.")),
            json!([{ "t": "p", "c": [{ "s": "Checking the file." }] }, { "t": "p", "c": [{ "s": "Done." }] }])
        );
    }

    #[test]
    fn places_generated_images_inline_and_appends_unreferenced_images() {
        let md = "Here is your image:\nhttp://googleusercontent.com/image_generation_content/0\nDone.";
        let blocks = markdown_to_blocks_with_images(md, &["chat1/img0".into(), "chat1/img1".into()]);
        assert_eq!(
            blocks,
            json!([
                { "t": "p", "c": [{ "s": "Here is your image:" }] },
                { "t": "img", "id": "chat1/img0", "alt": "Generated image" },
                { "t": "p", "c": [{ "s": "Done." }] },
                { "t": "img", "id": "chat1/img1", "alt": "Generated image" }
            ])
        );
        // An image that could not be saved keeps its place, and says so there.
        let lost = markdown_to_blocks_with_images("One:\nhttp://googleusercontent.com/image_generation_content/0\n\nTwo:\nhttp://googleusercontent.com/image_generation_content/1",
            &[String::new(), "chat1/img1".into()]);
        assert!(lost[1]["c"][0]["s"].as_str().unwrap().contains("could not be downloaded"), "{lost}");
        assert_eq!(lost[3], json!({ "t": "img", "id": "chat1/img1", "alt": "Generated image" }));

        // Out-of-range placeholder is stripped cleanly without panicking.
        let missing = markdown_to_blocks_with_images("http://googleusercontent.com/image_generation_content/5", &[]);
        assert_eq!(missing, json!([]));

        // XML <Image ... src="image_generation_content/..."/> placeholder places the saved image with its alt text.
        let xml = "Preview:\n<Image alt=\"A white cube\" src=\"image_generation_content/13296758612252514794\"/>\nDone.";
        let xml_blocks = markdown_to_blocks_with_images(xml, &["chat1/imgA".into()]);
        assert_eq!(
            xml_blocks,
            json!([
                { "t": "p", "c": [{ "s": "Preview:" }] },
                { "t": "img", "id": "chat1/imgA", "alt": "A white cube" },
                { "t": "p", "c": [{ "s": "Done." }] }
            ])
        );
        let xml_empty = markdown_to_blocks_with_images(
            "<Image alt=\"Missing\" src=\"image_generation_content/999\"/>",
            &[],
        );
        assert_eq!(xml_empty, json!([]));
    }

    fn tex(s: &str) -> Value { super::super::math::tex(s, false).unwrap() }

    /// A reply seen on 2026-12-20: maths in `$…$` showed as raw LaTeX in
    /// grey code boxes, `$4$` kept its dollar signs, and a table showed `**`, `*` and `<br>`.
    #[test]
    fn maths_and_table_cells_render_instead_of_showing_their_source() {
        let p = parse_inline(r"converges if and only if $\mu < \frac{2}{\lambda_{\max}(P)}$; dropping $\sigma^2$ from $4$ to $3.85$ raises it.");
        assert_eq!(p[0], json!({ "s": "converges if and only if " }));
        assert_eq!(p[1]["s"], r"\mu < \frac{2}{\lambda_{\max}(P)}");
        assert_eq!(p[1]["m"][0], "math", "a formula, not a code box: {p:?}");
        assert_eq!(p[5], json!({ "s": "4", "m": tex("4") }), "a number between dollar signs is maths, not money");
        assert_eq!(p[7], json!({ "s": "3.85", "m": tex("3.85") }));
        assert_eq!(parse_inline("It costs $5 and $10 a month."), vec![json!({ "s": "It costs $5 and $10 a month." })], "money stays text");

        let md = "| Axis | Milestones |\n|---|---|\n| **1. Proven limits** | • **Method A** (Smith et al., *Journal A* 2021)<br>• $D_\\sigma(x)$ |";
        let table = &markdown_to_blocks(md)[0];
        assert_eq!(table["rows"], json!([["Axis", "Milestones"], ["1. Proven limits", "• Method A (Smith et al., Journal A 2021)\n• D_\\sigma(x)"]]));
        let cell = &table["cells"][1][1];
        assert_eq!(cell[0], json!({ "s": "• " }));
        assert_eq!(cell[1], json!({ "s": "Method A", "b": true }));
        assert_eq!(cell[3], json!({ "s": "Journal A", "i": true }));
        assert_eq!(cell[5], json!({ "s": "\n", "br": true }), "<br> is a line break, not text");
        assert_eq!(cell[7]["m"][0], "math");
        assert_eq!(table["cells"][1][0], json!([{ "s": "1. Proven limits", "b": true }]));
    }

    #[test]
    fn a_numbered_list_keeps_its_numbers_across_a_formula() {
        let md = "1. Formulate the objective:\n\n$$\n\\min_x f(x)\n$$\n\n2. Decompose updates.\n3. Evaluate.";
        let blocks = markdown_to_blocks(md);
        assert_eq!(blocks[0], json!({ "t": "ol", "items": [[{ "s": "Formulate the objective:" }]] }));
        assert_eq!(blocks[1]["t"], "math");
        assert_eq!(blocks[2], json!({ "t": "ol", "start": 2, "items": [[{ "s": "Decompose updates." }], [{ "s": "Evaluate." }]] }));
        // Indented under its item, the formula stays inside the item.
        let inside = markdown_to_blocks("1. Formulate:\n\n   $$\n   x^2\n   $$\n\n2. Next.");
        assert_eq!(inside.as_array().unwrap().len(), 1, "{inside}");
        assert_eq!(inside[0]["subs"][0][0]["t"], "math");
        assert_eq!(inside[0]["items"][1], json!([{ "s": "Next." }]));
    }

    #[test]
    fn an_old_reply_gets_its_list_back_around_a_formula() {
        // The shape the old parser saved for a real reply (2026-12-20): a bullet list whose last
        // item held "1. Formulate", the formula, "1. Decompose 2. Evaluate", then "Target venues".
        let mut old = json!([
            { "t": "ul", "items": [[{ "s": "Open" }], [{ "s": "Design:" }]], "subs": [null, [{ "t": "ol", "items": [[{ "s": "Formulate:" }]] }]] },
            { "t": "code", "lang": "LaTeX", "s": "\\min_x f(x)" },
            { "t": "ol", "items": [[{ "s": "Decompose." }], [{ "s": "Evaluate." }]] },
            { "t": "ul", "items": [[{ "s": "Venues." }]] },
            { "t": "p", "c": [{ "s": "After." }] }
        ]);
        upgrade(&mut old);
        assert_eq!(old.as_array().unwrap().len(), 2, "{old}");
        let outer = &old[0];
        assert_eq!(outer["items"], json!([[{ "s": "Open" }], [{ "s": "Design:" }], [{ "s": "Venues." }]]));
        let inner = &outer["subs"][1][0];
        assert_eq!(inner["items"], json!([[{ "s": "Formulate:" }], [{ "s": "Decompose." }], [{ "s": "Evaluate." }]]));
        assert_eq!(inner["subs"][0][0]["t"], "math", "the formula sits under the item it belongs to");
        assert_eq!(inner["subs"][1], Value::Null);
        assert_eq!(old[1]["t"], "p");
        // A flat list too; a formula after a bullet list with no numbered list in it stays where it is.
        let mut flat = json!([
            { "t": "ol", "items": [[{ "s": "a" }]] }, { "t": "code", "lang": "LaTeX", "s": "x^2" }, { "t": "ol", "items": [[{ "s": "b" }]] },
            { "t": "ul", "items": [[{ "s": "c" }]] }, { "t": "code", "lang": "LaTeX", "s": "y" }, { "t": "ol", "items": [[{ "s": "d" }]] }
        ]);
        upgrade(&mut flat);
        assert_eq!(flat[0]["items"], json!([[{ "s": "a" }], [{ "s": "b" }]]));
        assert_eq!(flat[0]["subs"][0][0]["t"], "math");
        assert_eq!(flat.as_array().unwrap().iter().map(|b| b["t"].as_str().unwrap()).collect::<Vec<_>>(), ["ol", "ul", "math", "ol"]);
    }

    #[test]
    fn everything_else_gemini_writes() {
        let md = "Text with ~~old~~ and \\*not italic\\* &amp; more.\n\n- [x] done\n- [ ] open\n\n> first\n>\n> second\n\n\
                  1. Run:\n\n   ```sh\n   npm test\n   ```\n\n2. Check.\n\n| n | name |\n|--:|:--|\n| 1 | a |\n\nLine one  \nline two\n\n\
                  #### Small heading\n\n<details>raw html</details>\n\nInline $$E=mc^2$$ in a paragraph.";
        let b = markdown_to_blocks(md);
        assert_eq!(b[0]["c"], json!([{ "s": "Text with " }, { "s": "old", "del": true }, { "s": " and *not italic* & more." }]));
        assert_eq!(b[1], json!({ "t": "ul", "items": [[{ "s": "☑ done" }], [{ "s": "☐ open" }]] }));
        assert_eq!(b[2], json!({ "t": "quote", "c": [], "blocks": [{ "t": "p", "c": [{ "s": "first" }] }, { "t": "p", "c": [{ "s": "second" }] }] }));
        assert_eq!(b[3], json!({ "t": "ol", "items": [[{ "s": "Run:" }], [{ "s": "Check." }]], "subs": [[{ "t": "code", "lang": "sh", "s": "npm test" }], null] }));
        assert_eq!(b[4], json!({ "t": "table", "rows": [["n", "name"], ["1", "a"]], "align": ["right", "left"] }));
        assert_eq!(b[5]["c"], json!([{ "s": "Line one" }, { "s": "\n", "br": true }, { "s": "line two" }]));
        assert_eq!(b[6], json!({ "t": "h", "l": 4, "c": [{ "s": "Small heading" }] }));
        assert_eq!(b[7], json!({ "t": "p", "c": [{ "s": "raw html" }] }), "raw HTML keeps its text, never its tags");
        assert_eq!(b[8], json!({ "t": "p", "c": [{ "s": "Inline" }] }));
        assert_eq!(b[9]["t"], "math");
        assert_eq!(b[10], json!({ "t": "p", "c": [{ "s": "in a paragraph." }] }));
        assert_eq!(b.as_array().unwrap().len(), 11, "{b}");
    }

    #[test]
    fn words_in_angle_brackets_stay_and_formatting_ends_with_its_block() {
        let text = |md: &str| markdown_to_blocks(md).as_array().unwrap().iter().map(|b| plain(b["c"].as_array().unwrap())).collect::<Vec<_>>().join("\n");
        for kept in ["A Vec<String> holds it.", "Run npm run <script-name> now.", "impl Layer<S> for X", "Vec<i32> and Option<B>", "Use the <Button> component.",
            "SELECT * FROM <table>", "cp <input file> <output>", "Wrap it in a <div>.", "open http://<host>:3000", "<your-key>", "<title> comes first", "a <b and c> d"] {
            assert_eq!(text(kept), kept);
        }
        assert_eq!(markdown_to_blocks("impl Layer<S> for X\n\nNext.")[1]["c"], json!([{ "s": "Next." }]), "<S> is a type, not strikethrough");
        let tags = markdown_to_blocks("<b>bold</b>, <i>it, <s>old\n\nplain\n\n- x <em>y\n- z</em></i></s>");
        assert_eq!(tags[0]["c"], json!([{ "s": "bold", "b": true }, { "s": ", " }, { "s": "it, ", "i": true }, { "s": "old", "i": true, "del": true }]));
        assert_eq!(tags[1]["c"], json!([{ "s": "plain" }]), "a tag left open ends with its block");
        assert_eq!(tags[2]["items"][1], json!([{ "s": "z" }]));
        assert_eq!(text("<div align=\"center\">\n1 < 2 for <T><br>next<!-- a > b -->\n<img\n src=\"x.png\">\n</div>"), "1 < 2 for <T>\nnext", "an HTML block loses only its markup");
        assert_eq!(text("See <span style=\"color:red\">red</span> <!-- end list -->now."), "See red now.");
        assert_eq!(parse_inline("**a <b>b</b> c**, d"), vec![json!({ "s": "a b c", "b": true }), json!({ "s": ", d" })]);
    }

    #[test]
    fn code_links_keep_their_address_and_bare_addresses_become_links() {
        assert_eq!(parse_inline("[`fetch()`](https://x.test/a) and [see `y`](javascript:z) and [$x^2$](https://x.test/b)"), vec![
            json!({ "s": "fetch()", "code": true, "href": "https://x.test/a" }), json!({ "s": " and see " }), json!({ "s": "y", "code": true }), json!({ "s": " and " }),
            json!({ "s": "x^2", "m": tex("x^2"), "href": "https://x.test/b" }),
        ]);
        let links = |md: &str| parse_inline(md).iter().filter_map(|s| s["href"].as_str().map(|h| { assert_eq!(s["s"], h); h.to_owned() })).collect::<Vec<_>>();
        assert_eq!(parse_inline("Open **http://localhost:5173**."), vec![json!({ "s": "Open " }), json!({ "s": "http://localhost:5173", "b": true, "href": "http://localhost:5173" }), json!({ "s": "." })]);
        for (md, want) in [
            ("(see https://x.test/a_(b), or http://[::1]:80/?q=1&r=a_b_c!)", vec!["https://x.test/a_(b)", "http://[::1]:80/?q=1&r=a_b_c"]),
            ("https://a.test\nhttps://b.test/x.", vec!["https://a.test", "https://b.test/x"]),
            ("打开 https://a.test/路径。然后", vec!["https://a.test/路径"]),
            ("`http://a.test` http:// https://. xhttp://a.test http://localhost:{port} https://a.test/<id> ftp://a.test http://...", vec![]),
        ] { assert_eq!(links(md), want, "{md}"); }
        assert_eq!(markdown_to_blocks("| a |\n|---|\n| http://a.test |")[0]["cells"][1][0], json!([{ "s": "http://a.test", "href": "http://a.test" }]));
        let long = format!("http://a{}", ")".repeat(200_000));
        assert_eq!(plain(&parse_inline(&format!("{long} {}", "http://a.{".repeat(20_000)))).len(), long.len() + 1 + 200_000, "odd text stays quick and whole");
    }

    /// Made-up Markdown in every shape Gemini writes: each word outside markup is in the blocks
    /// and in the text a subagent hands back, and each link keeps its address.
    #[test]
    fn no_visible_word_is_lost() {
        struct Gen { seed: u64, words: Vec<String>, urls: Vec<String> }
        impl Gen {
            fn pick(&mut self, n: u64) -> u64 {
                self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (self.seed >> 33) % n
            }
            fn word(&mut self) -> String {
                self.words.push(format!("w{}q", self.words.len()));
                self.words.last().unwrap().clone()
            }
            fn url(&mut self) -> String {
                self.urls.push(format!("https://x.test/u{}q", self.urls.len()));
                self.urls.last().unwrap().clone()
            }
            fn inline(&mut self, depth: u8) -> String {
                (0..1 + self.pick(5)).map(|_| {
                    let w = self.word();
                    match self.pick(if depth == 0 { 14 } else { 20 }) {
                        0 => format!("`{w}`"),
                        1 => format!("<{w}>"),
                        2 => format!("Vec<{}>", w.to_uppercase().replace('Q', "q").replace('W', "w")),
                        3 => format!("<{w}-name other>"),
                        4 => format!("{w} < 3 > {}", self.word()),
                        5 => format!("[{w}]({})", self.url()),
                        6 => format!("[`{w}`]({})", self.url()),
                        7 => format!("{w} {}", self.url()),
                        8 => format!("${w}$"),
                        9 => format!("{w}[cite: 1, 2]"),
                        10 => format!("[{w}](javascript:x)"),
                        11 => format!("{w}\\* &amp;"),
                        12 | 13 => w,
                        14 => format!("{w} **{}**", self.inline(depth - 1)),
                        15 => format!("{w} *{}*", self.inline(depth - 1)),
                        16 => format!("{w} ~~{}~~", self.inline(depth - 1)),
                        17 => format!("<b>{w}</b><br>"),
                        18 => format!("<S>{w} <i>{}", self.word()),
                        _ => format!("<span class=\"x\">{w}</span>"),
                    }
                }).collect::<Vec<_>>().join(" ")
            }
            fn block(&mut self, depth: u8) -> String {
                match self.pick(if depth == 0 { 7 } else { 10 }) {
                    0 => format!("## {}", self.inline(1)),
                    1 => format!("```rust\n{}<{}>\n```", self.word(), self.word()),
                    2 => format!("| {} | {} |\n|---|:-:|\n| {} | {} |", self.inline(1), self.inline(0), self.inline(1), self.inline(0)),
                    3 => format!("<{}>\n{} {}\n</x>", self.word(), self.word(), self.word()),
                    4 => format!("<details>\n<summary>{}</summary>\n{} < <{}>\n</details>", self.word(), self.word(), self.word()),
                    5 | 6 => format!("{}\n{}", self.inline(2), self.inline(1)),
                    7 => self.block(depth - 1).lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n"),
                    n => (0..1 + self.pick(3)).map(|i| {
                        let mark = if n == 8 { "- ".to_owned() } else { format!("{}. ", i + 1) };
                        let mut item = format!("{mark}{}", self.inline(1));
                        if self.pick(2) == 0 { item += &self.block(depth - 1).lines().map(|l| format!("\n{}{l}", " ".repeat(mark.len()))).collect::<String>(); }
                        item
                    }).collect::<Vec<_>>().join("\n"),
                }
            }
        }
        for seed in 0..400 {
            let mut g = Gen { seed, words: vec![], urls: vec![] };
            let md = (0..1 + g.pick(6)).map(|_| g.block(2)).collect::<Vec<_>>().join("\n\n");
            let blocks = markdown_to_blocks(&md);
            let shown = blocks.to_string();
            let text = crate::agents::blocks_text(&blocks);
            for w in &g.words {
                assert!(shown.contains(w.as_str()), "seed {seed}: {w} is not shown\n{md}\n{shown}");
                assert!(text.contains(w.as_str()), "seed {seed}: {w} is not in the text\n{md}\n{text}");
            }
            for u in &g.urls { assert!(shown.contains(&format!("\"href\":\"{u}\"")), "seed {seed}: {u} is no link\n{md}\n{shown}"); }
        }
    }

    #[test]
    fn unreadable_maths_and_code_fences_stay_as_written() {
        assert_eq!(parse_inline(r"bad $\notacommand x$ here")[1], json!({ "s": r"\notacommand x", "code": true }));
        let fence = markdown_to_blocks("```powershell\n$a = 1; $b = 2\n```");
        assert_eq!(fence, json!([{ "t": "code", "lang": "powershell", "s": "$a = 1; $b = 2" }]), "dollar signs in code are code");
        let ran = markdown_to_blocks("```python?code_reference&code_event_index=1\nprint(1)\n```");
        assert_eq!(ran[0]["lang"], "python", "code Gemini ran keeps only its language");
        let follow = markdown_to_blocks("```\n<FollowUp label=\"x\" query=\"y\"/>\nhttp://googleusercontent.com/image_generation_content/0\n```");
        assert_eq!(follow[0]["s"], "<FollowUp label=\"x\" query=\"y\"/>\nhttp://googleusercontent.com/image_generation_content/0", "placeholders inside code are code");
    }

    /// That reply was saved by the old parser; it opens as the new one
    /// shows it.
    #[test]
    fn an_old_reply_opens_with_its_maths_and_table_formatted() {
        let mut old = json!([
            { "t": "p", "c": [{ "s": "converges if " }, { "s": r"\mu < \frac{2}{0.27}", "code": true }, { "s": " and " }, { "s": "Pz = q", "code": true },
                { "s": "; from $4$ to $3.85$ costs $5" }, { "s": r"C:\Users\x", "code": true }] },
            { "t": "code", "lang": "LaTeX", "s": r"\min_x f(x)" },
            { "t": "table", "rows": [["Axis", "Work"], ["**1. Limits**", "• **Method A** (*Journal* 2021)<br>• $D_\\sigma$"]] },
        ]);
        upgrade(&mut old);
        let p = old[0]["c"].as_array().unwrap();
        assert_eq!(p[1]["m"][0], "math", "{p:?}");
        assert_eq!(p[3], json!({ "s": "Pz = q", "code": true }), "no LaTeX sign: may be code, stays code");
        assert_eq!(p[4], json!({ "s": "; from " }));
        assert_eq!(p[5]["s"], "4");
        assert!(p[5]["m"].is_array());
        assert_eq!(p[6], json!({ "s": " to " }));
        assert_eq!(p[7]["s"], "3.85");
        assert_eq!(p[8], json!({ "s": " costs $5" }), "money stays text");
        assert_eq!(p[9], json!({ "s": r"C:\Users\x", "code": true }), "a path is not maths");
        assert_eq!(old[1]["t"], "math");
        assert_eq!(old[2]["rows"], json!([["Axis", "Work"], ["1. Limits", "• Method A (Journal 2021)\n• D_\\sigma"]]));
        assert_eq!(old[2]["cells"][1][0], json!([{ "s": "1. Limits", "b": true }]));
        assert_eq!(old[2]["cells"][1][1][1], json!({ "s": "Method A", "b": true }));
        assert_eq!(old[2]["cells"][0][0], json!([{ "s": "Axis" }]));
        let mut sup = json!([{ "s": "P^3", "code": true }, { "s": "snake_case", "code": true }, { "s": "D^{-1} = D^T", "code": true }]);
        upgrade(&mut sup);
        assert!(sup[0]["m"].is_array() && sup[2]["m"].is_array(), "{sup}");
        assert_eq!(sup[1], json!({ "s": "snake_case", "code": true }));
        let mut again = old.clone();
        upgrade(&mut again);
        assert_eq!(again[1], old[1], "a math block stays as it is");
    }
}
