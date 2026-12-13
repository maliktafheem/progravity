use html5ever::{
    tokenizer::{
        states::RawKind, BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
    },
    LocalName,
};
use std::cell::RefCell;
use url::Url;

const MAX_RENDERED: usize = 4 * 1024 * 1024;
const MAX_LINK: usize = 4096;
const MAX_DEPTH: usize = 1024;
/// Source bytes one token may span. html5ever's duplicate-attribute check is quadratic in a
/// tag's attribute count; this still lets an inline `data:` image of a few hundred KB through.
const MAX_TOKEN: usize = 256 * 1024;

pub(super) struct PageText {
    pub title: Option<String>,
    pub text: String,
}

fn line(out: &mut String) {
    out.truncate(out.trim_end_matches(' ').len());
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn paragraph(out: &mut String) {
    line(out);
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
}

fn inline(out: &mut String, text: &str) {
    for c in text.chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with([' ', '\n']) {
            out.push(' ');
        }
    }
}

fn link(base: &Url, href: &str) -> Option<Url> {
    if href.len() > MAX_LINK {
        return None;
    }
    base.join(href).ok().filter(|url| {
        url.as_str().len() <= MAX_LINK
            && matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
    })
}

// Keep only open elements. A small source can otherwise expand into hundreds of thousands
// of DOM nodes before the rendered-size check gets its first chance to run.
struct Frame {
    name: LocalName,
    hidden: bool,
    literal: bool,
    foreign: bool,
    link: Option<Url>,
}

struct Reader {
    base: Url,
    base_seen: bool,
    stack: Vec<Frame>,
    text: String,
    title: Option<String>,
    in_title: bool,
    pre: bool,
    pre_line: bool,
    list: Vec<bool>,
    cells: usize,
    error: Option<&'static str>,
    progress: bool,
}

impl Reader {
    fn characters(&mut self, s: &str) {
        if self.stack.last().is_some_and(|e| e.hidden) {
            return;
        }
        if self.in_title {
            let title = self.title.as_mut().unwrap();
            if title.len() < 2048 {
                inline(title, &s.chars().take(512).collect::<String>());
            }
        } else if self.pre {
            for c in s.chars() {
                if self.pre_line {
                    self.text.push_str("    ");
                }
                self.text.push(c);
                self.pre_line = c == '\n';
                if self.text.len() > MAX_RENDERED {
                    break;
                }
            }
        } else {
            inline(&mut self.text, s);
        }
    }

    fn block(&mut self) {
        if self.cells > 0 {
            inline(&mut self.text, " ");
        } else if !self.text.ends_with("- ") && !self.text.ends_with("1. ") {
            paragraph(&mut self.text);
        }
    }

    fn close(&mut self) {
        let frame = self.stack.pop().unwrap();
        if frame.hidden || frame.literal {
            return;
        }
        match &*frame.name {
            "title" => self.in_title = false,
            "pre" => {
                self.pre = false;
                paragraph(&mut self.text);
            }
            _ if self.pre || self.in_title => {}
            "td" | "th" => {
                self.cells -= 1;
                self.text.truncate(self.text.trim_end_matches(' ').len());
                self.text.push_str(" | ");
            }
            "tr" | "li" | "div" | "header" | "footer" | "nav" => line(&mut self.text),
            "ol" | "ul" => {
                self.list.pop();
                if self.list.is_empty() {
                    paragraph(&mut self.text);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "blockquote" | "section"
            | "article" | "table" => self.block(),
            "a" => {
                if let Some(url) = frame.link {
                    self.text.push_str(" <");
                    self.text.push_str(url.as_str());
                    self.text.push('>');
                }
            }
            _ => {}
        }
    }

    fn tag(&mut self, tag: Tag) -> Option<RawKind> {
        let name = &*tag.name;
        if tag.kind == TagKind::EndTag {
            if let Some(i) = self.stack.iter().rposition(|e| e.name == tag.name) {
                while self.stack.len() > i {
                    self.close();
                }
            }
            return None;
        }
        // Common optional end tags: lists, tables, definition lists, and the `<p>` that old
        // pages never close (a block start ends it), so such pages do not pile up open elements.
        const BLOCKS: &[&str] = &["div", "li", "td", "th", "table", "blockquote", "section", "article", "dd", "dt",
            "header", "footer", "nav", "main", "aside", "form", "body", "html"];
        let (previous, boundary): (&[&str], &[&str]) = match name {
            "li" => (&["li"], &["ol", "ul"]),
            "td" | "th" => (&["td", "th"], &["tr", "table"]),
            "tr" => (&["tr"], &["table"]),
            "dd" | "dt" => (&["dd", "dt"], &["dl"]),
            "p" | "div" | "ul" | "ol" | "dl" | "table" | "pre" | "blockquote" | "section" | "article" | "header"
            | "footer" | "nav" | "main" | "aside" | "form" | "figure" | "details" | "hr"
            | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => (&["p"], BLOCKS),
            _ => (&[], &[]),
        };
        if !previous.is_empty() {
            if let Some(i) = self
                .stack
                .iter()
                .rposition(|e| previous.contains(&&*e.name) || boundary.contains(&&*e.name))
            {
                if previous.contains(&&*self.stack[i].name) {
                    while self.stack.len() > i {
                        self.close();
                    }
                }
            }
        }
        let attr = |key: &str| {
            tag.attrs
                .iter()
                .find(|a| &*a.name.local == key)
                .map(|a| &*a.value)
        };
        let hidden = self.stack.last().is_some_and(|f| f.hidden)
            || attr("hidden").is_some()
            || attr("aria-hidden").is_some_and(|v| v.eq_ignore_ascii_case("true"))
            || matches!(
                name,
                "script"
                    | "style"
                    | "template"
                    | "iframe"
                    | "noscript"
                    | "object"
                    | "embed"
                    | "svg"
                    | "math"
                    | "textarea"
                    | "select"
            )
            || name == "title" && self.title.is_some();
        let foreign =
            matches!(name, "svg" | "math") || self.stack.last().is_some_and(|f| f.foreign);
        let literal = self.pre || self.in_title;
        let mut href = None;
        if !hidden {
            match name {
                "br" if self.pre => self.characters("\n"),
                _ if self.pre || self.in_title => {}
                "pre" => {
                    paragraph(&mut self.text);
                    self.pre = true;
                    self.pre_line = true;
                }
                "title" => {
                    self.title = Some(String::new());
                    self.in_title = true;
                }
                "base" if !self.base_seen => {
                    if let Some(base) = attr("href").and_then(|v| link(&self.base, v)) {
                        self.base = base;
                        self.base_seen = true;
                    }
                }
                "a" => href = attr("href").and_then(|v| link(&self.base, v)),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    paragraph(&mut self.text);
                    self.text
                        .push_str(&"######"[..(name.as_bytes()[1] - b'0') as usize]);
                    self.text.push(' ');
                }
                "tr" => {
                    line(&mut self.text);
                    self.text.push_str("| ");
                }
                "td" | "th" => self.cells += 1,
                "br" | "div" | "header" | "footer" | "nav" => line(&mut self.text),
                "ul" | "ol" => {
                    line(&mut self.text);
                    self.list.push(name == "ol");
                }
                "li" => {
                    line(&mut self.text);
                    self.text.push_str(
                        &"                "[..self.list.len().saturating_sub(1).min(8) * 2],
                    );
                    self.text.push_str(if self.list.last() == Some(&true) {
                        "1. "
                    } else {
                        "- "
                    });
                }
                "p" | "section" | "article" | "table" | "blockquote" => self.block(),
                _ => {}
            }
        }
        let raw = match name {
            "script" => Some(RawKind::ScriptData),
            "style" | "iframe" | "noscript" | "xmp" | "noembed" | "noframes" => {
                Some(RawKind::Rawtext)
            }
            "title" | "textarea" => Some(RawKind::Rcdata),
            _ => None,
        };
        if !matches!(
            name,
            "area"
                | "base"
                | "br"
                | "col"
                | "embed"
                | "hr"
                | "img"
                | "input"
                | "link"
                | "meta"
                | "param"
                | "source"
                | "track"
                | "wbr"
        ) && !(tag.self_closing && foreign)
            // ponytail: past this depth elements are read as text without nesting; a later end
            // tag may close an outer element of the same name early. Real pages stay far below.
            && self.stack.len() < MAX_DEPTH
        {
            self.stack.push(Frame {
                name: tag.name,
                literal,
                foreign,
                hidden,
                link: href,
            });
        }
        raw
    }
}

struct Sink(RefCell<Reader>);

impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut reader = self.0.borrow_mut();
        if reader.error.is_some() {
            return TokenSinkResult::Continue;
        }
        let mut raw = None;
        if !matches!(token, Token::ParseError(_)) {
            reader.progress = true;
        }
        match token {
            Token::CharacterTokens(s) => reader.characters(&s),
            Token::TagToken(tag) => raw = reader.tag(tag),
            _ => {}
        }
        if reader.text.len() > MAX_RENDERED {
            reader.error = Some("The rendered page exceeds the 4 MiB text limit.");
        }
        raw.map_or(TokenSinkResult::Continue, TokenSinkResult::RawData)
    }
}

pub(super) fn render(
    source: &str,
    base: &Url,
    mut cancelled: impl FnMut() -> bool,
) -> Result<PageText, String> {
    let reader = Reader {
        base: base.clone(),
        base_seen: false,
        stack: Vec::new(),
        text: String::new(),
        title: None,
        in_title: false,
        pre: false,
        pre_line: false,
        list: Vec::new(),
        cells: 0,
        error: None,
        progress: false,
    };
    let tok = Tokenizer::new(Sink(RefCell::new(reader)), Default::default());
    let input = BufferQueue::default();
    let mut remaining = source;
    let mut pending = 0;
    while !remaining.is_empty() {
        if cancelled() {
            return Err("The web fetch was stopped.".into());
        }
        let n = remaining.floor_char_boundary(4096.min(remaining.len()));
        input.push_back(remaining[..n].into());
        remaining = &remaining[n..];
        let _ = tok.feed(&input);
        let mut reader = tok.sink.0.borrow_mut();
        if let Some(e) = reader.error {
            return Err(e.into());
        }
        // Attribute duplicate checking in html5ever scans earlier attributes in the tag.
        pending = if reader.progress { 0 } else { pending + n };
        reader.progress = false;
        if pending > MAX_TOKEN {
            return Err("HTML token exceeds the complexity limit.".into());
        }
    }
    tok.end();
    let mut reader = tok.sink.0.into_inner();
    while !reader.stack.is_empty() && reader.text.len() <= MAX_RENDERED {
        reader.close();
    }
    if let Some(e) = reader.error {
        return Err(e.into());
    }
    if reader.text.len() > MAX_RENDERED {
        return Err("The rendered page exceeds the 4 MiB text limit.".into());
    }
    reader.text.truncate(reader.text.trim_end().len());
    Ok(PageText {
        title: reader.title.map(|s| s.trim().chars().take(512).collect()),
        text: reader.text,
    })
}
