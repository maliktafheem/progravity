//! Safe Markdown-to-blocks converter and Gemini citation-marker stripper for hollow-origin replies.
//!
//! Produces the exact plain-data block schema rendered by the UI (`t`: `p`, `h`, `code`, `ul`,
//! `ol`, `quote`, `hr`, `table`; inline spans `{ s, b?, i?, code?, href? }`) with `textContent`
//! only — never raw HTML. Only `http://` and `https://` links are permitted in `href`.
use serde_json::{json, Value};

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
    let close = rest.find(']')?;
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

/// Gemini's suggested next question, written as `<FollowUp label="..." query="..."/>` on a line of
/// its own. Gemini's page shows it as a button; here it showed as raw text (live 2026-12-14), and the
/// owner wants no follow-up suggestions, so the line is dropped.
fn is_follow_up(trimmed: &str) -> bool {
    trimmed.starts_with("<FollowUp") && trimmed.ends_with("/>")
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

/// Convert Gemini Markdown reply text into UI `blocks`, replacing any
/// `http://googleusercontent.com/image_generation_content/<idx>` or
/// `<Image ... src="image_generation_content/..."/>` placeholders with saved
/// generated-image blocks (`{ "t": "img", "id": "<chat>/<id>", "alt": "..." }`).
pub fn markdown_to_blocks_with_images(md: &str, images: &[String]) -> Value {
    let clean = strip_citation_markers(md);
    let lines: Vec<&str> = clean.lines().collect();
    let mut blocks: Vec<Value> = Vec::new();
    let mut placed = vec![false; images.len()];
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        // Gemini's own confirmation card stands in the text as a bare placeholder URL until the
        // app answers the card; the card is the app's to show, the URL is never the reply.
        if trimmed.is_empty() || trimmed.starts_with(crate::gemini::protocol::ACTION_CARD_PREFIX) {
            i += 1;
            continue;
        }
        if is_follow_up(trimmed) {
            i += 1;
            continue;
        }
        if let Some((idx, alt)) = parse_image_placeholder(trimmed) {
            let slot = idx
                .filter(|&n| n < images.len() && !placed[n])
                .or_else(|| {
                    // XML tags carry opaque numeric IDs (e.g. 13296758612252514794), not 0-based indices.
                    trimmed
                        .starts_with("<Image ")
                        .then(|| placed.iter().position(|&used| !used))
                        .flatten()
                });
            if let Some(n) = slot {
                let alt_text = alt.unwrap_or_else(|| "Generated image".to_string());
                blocks.push(json!({ "t": "img", "id": images[n], "alt": alt_text }));
                placed[n] = true;
            }
            i += 1;
            continue;
        }

        // Display math block ($$...$$) -> rendered as LaTeX code block matching chat.js fallback
        if let Some(rest) = trimmed.strip_prefix("$$") {
            let after = rest.trim();
            if let Some(single) = after.strip_suffix("$$") {
                if !single.trim().is_empty() {
                    blocks.push(json!({ "t": "code", "lang": "LaTeX", "s": single.trim() }));
                    i += 1;
                    continue;
                }
            }
            i += 1;
            let mut math_lines = Vec::new();
            if !after.is_empty() {
                math_lines.push(after);
            }
            while i < lines.len() && !lines[i].trim().ends_with("$$") {
                math_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                let closing = lines[i].trim().strip_suffix("$$").unwrap_or("").trim();
                if !closing.is_empty() {
                    math_lines.push(closing);
                }
                i += 1;
            }
            blocks.push(json!({ "t": "code", "lang": "LaTeX", "s": math_lines.join("\n") }));
            continue;
        }

        // Fenced code block
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1; // consume closing ```
            }
            blocks.push(json!({
                "t": "code",
                "lang": lang,
                "s": code_lines.join("\n"),
            }));
            continue;
        }

        // Horizontal rule
        if is_hr(trimmed) {
            blocks.push(json!({ "t": "hr" }));
            i += 1;
            continue;
        }

        // Heading (# .. ######)
        if let Some((level, heading)) = parse_heading(trimmed) {
            blocks.push(json!({
                "t": "h",
                "l": level,
                "c": parse_inline(heading),
            }));
            i += 1;
            continue;
        }

        // Blockquote
        if trimmed.starts_with('>') {
            let mut q_lines = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let q = lines[i]
                    .trim_start()
                    .strip_prefix('>')
                    .unwrap_or("")
                    .trim_start();
                q_lines.push(q);
                i += 1;
            }
            blocks.push(json!({
                "t": "quote",
                "c": parse_inline(&q_lines.join("\n")),
            }));
            continue;
        }

        // Markdown table (header row + separator row)
        if trimmed.contains('|')
            && i + 1 < lines.len()
            && is_table_separator(lines[i + 1].trim())
        {
            let mut rows = Vec::new();
            rows.push(parse_table_row(trimmed));
            i += 2; // skip header + separator
            while i < lines.len() {
                let row_t = lines[i].trim();
                if row_t.is_empty() || !row_t.contains('|') {
                    break;
                }
                rows.push(parse_table_row(row_t));
                i += 1;
            }
            blocks.push(json!({ "t": "table", "rows": rows }));
            continue;
        }

        // Unordered or ordered list (with nested sublists in `subs`, matching ui/src/dock.test.ts)
        if parse_ul_item(trimmed).is_some() || parse_ol_item(trimmed).is_some() {
            let base_indent = leading_indent(line);
            let (list_block, next_i) = parse_list_block(&lines, i, base_indent);
            blocks.push(list_block);
            i = next_i;
            continue;
        }

        // Paragraph: collect contiguous plain lines until blank or block starter
        let mut p_lines = vec![trimmed];
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with("```")
                || next.starts_with("$$")
                || parse_image_placeholder(next).is_some()
                || is_hr(next)
                || parse_heading(next).is_some()
                || next.starts_with('>')
                || parse_ul_item(next).is_some()
                || parse_ol_item(next).is_some()
                || (next.contains('|')
                    && i + 1 < lines.len()
                    && is_table_separator(lines[i + 1].trim()))
            {
                break;
            }
            p_lines.push(next);
            i += 1;
        }
        blocks.push(json!({
            "t": "p",
            "c": parse_inline(&p_lines.join("\n")),
        }));
    }

    for (idx, id) in images.iter().enumerate() {
        if !placed[idx] {
            blocks.push(json!({ "t": "img", "id": id, "alt": "Generated image" }));
        }
    }

    Value::Array(blocks)
}

fn is_hr(s: &str) -> bool {
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3
        && matches!(chars[0], '-' | '*' | '_')
        && chars.iter().all(|&c| c == chars[0])
}

fn parse_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
        Some((hashes as u8, s[hashes + 1..].trim()))
    } else {
        None
    }
}

fn parse_ul_item(s: &str) -> Option<&str> {
    s.strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
        .map(str::trim)
}

fn parse_ol_item(s: &str) -> Option<&str> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && s[digits..].starts_with(". ") {
        Some(s[digits + 2..].trim())
    } else {
        None
    }
}

fn leading_indent(s: &str) -> usize {
    s.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .map(|b| if b == b'\t' { 2 } else { 1 })
        .sum()
}

fn parse_list_block(lines: &[&str], mut i: usize, base_indent: usize) -> (Value, usize) {
    let ordered = parse_ol_item(lines[i].trim()).is_some();
    let tag = if ordered { "ol" } else { "ul" };
    let mut items: Vec<Value> = Vec::new();
    let mut subs: Vec<Value> = Vec::new();
    let mut any_sub = false;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            break;
        }
        let indent = leading_indent(raw);
        if indent < base_indent {
            break;
        }
        if indent > base_indent && (parse_ul_item(trimmed).is_some() || parse_ol_item(trimmed).is_some()) {
            if let Some(last_sub) = subs.last_mut() {
                let (sub_block, next_i) = parse_list_block(lines, i, indent);
                any_sub = true;
                match last_sub {
                    Value::Array(arr) => arr.push(sub_block),
                    _ => *last_sub = Value::Array(vec![sub_block]),
                }
                i = next_i;
                continue;
            }
            break;
        }
        let item_text = if ordered {
            parse_ol_item(trimmed)
        } else {
            parse_ul_item(trimmed)
        };
        let Some(text) = item_text else {
            break;
        };
        items.push(json!(parse_inline(text)));
        subs.push(Value::Null);
        i += 1;
    }

    let mut obj = serde_json::Map::new();
    obj.insert("t".into(), json!(tag));
    obj.insert("items".into(), Value::Array(items));
    if any_sub {
        obj.insert("subs".into(), Value::Array(subs));
    }
    (Value::Object(obj), i)
}

fn is_table_separator(s: &str) -> bool {
    if !s.contains('-') || !s.contains('|') {
        return false;
    }
    s.chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn parse_table_row(s: &str) -> Vec<String> {
    let inner = s.trim().trim_start_matches('|').trim_end_matches('|');
    inner.split('|').map(|cell| uncited(cell.trim()).into_owned()).collect()
}

fn parse_inline(s: &str) -> Vec<Value> {
    let mut spans: Vec<Value> = Vec::new();
    let mut buf = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;

    let flush = |buf: &mut String, spans: &mut Vec<Value>| {
        if !buf.is_empty() {
            spans.push(json!({ "s": std::mem::take(buf) }));
        }
    };

    while i < bytes.len() {
        // A citation mark (`cite`): its source numbers, no text.
        if s[i..].starts_with(CITE_OPEN) {
            let body = &s[i + CITE_OPEN.len_utf8()..];
            if let Some(close) = body.find(CITE_CLOSE) {
                let numbers: Vec<u8> = body[..close].split(',').filter_map(|n| n.parse().ok()).filter(|n| *n > 0).collect();
                flush(&mut buf, &mut spans);
                if !numbers.is_empty() { spans.push(json!({ "s": "", "cite": numbers })); }
                i += CITE_OPEN.len_utf8() + close + CITE_CLOSE.len_utf8();
                continue;
            }
        }
        // Inline math: $...$ (non-space inner boundaries so currency like `$5` stays plain text)
        if bytes[i] == b'$' && !s[i..].starts_with("$$") {
            if let Some(end) = s[i + 1..].find('$') {
                let inner = &s[i + 1..i + 1 + end];
                let looks_currency = inner.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','));
                if !inner.is_empty()
                    && !looks_currency
                    && !inner.starts_with(' ')
                    && !inner.ends_with(' ')
                {
                    flush(&mut buf, &mut spans);
                    spans.push(json!({ "s": uncited(inner), "code": true }));
                    i += end + 2;
                    continue;
                }
            }
        }
        // Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(end) = s[i + 1..].find('`') {
                flush(&mut buf, &mut spans);
                let code = &s[i + 1..i + 1 + end];
                spans.push(json!({ "s": uncited(code), "code": true }));
                i += end + 2;
                continue;
            }
        }
        // Bold: **...**
        if s[i..].starts_with("**") {
            if let Some(end) = s[i + 2..].find("**") {
                if end > 0 {
                    flush(&mut buf, &mut spans);
                    // Parse inside: Gemini often bolds a heading with code in it ("**Guard (`a.js:5`):**").
                    spans.extend(parse_inline(&s[i + 2..i + 2 + end]).into_iter().map(|mut sp| { sp["b"] = json!(true); sp }));
                    i += end + 4;
                    continue;
                }
            }
        }
        // Italic: *...* (single asterisk, not followed by space)
        if bytes[i] == b'*' && !s[i..].starts_with("**") {
            if let Some(end) = s[i + 1..].find('*') {
                let inner = &s[i + 1..i + 1 + end];
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    flush(&mut buf, &mut spans);
                    spans.extend(parse_inline(inner).into_iter().map(|mut sp| { sp["i"] = json!(true); sp }));
                    i += end + 2;
                    continue;
                }
            }
        }
        // Link: [label](https://...)
        if bytes[i] == b'[' {
            if let Some(close_br) = s[i + 1..].find(']') {
                let after_br = i + 1 + close_br + 1;
                if s.as_bytes().get(after_br) == Some(&b'(') {
                    if let Some(close_par) = s[after_br + 1..].find(')') {
                        let label = &s[i + 1..i + 1 + close_br];
                        let href = s[after_br + 1..after_br + 1 + close_par].trim();
                        if !label.is_empty()
                            && (href.starts_with("https://") || href.starts_with("http://"))
                        {
                            flush(&mut buf, &mut spans);
                            spans.push(json!({ "s": uncited(label), "href": href }));
                            i = after_br + 1 + close_par + 1;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut buf, &mut spans);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_follow_up_tag_is_dropped() {
        let md = "Done.\n\n<FollowUp label=\"Want a 3-number example?\" query=\"Give me one.\"/>\n<FollowUp nothing/>";
        assert_eq!(markdown_to_blocks(md), json!([{ "t": "p", "c": [{ "s": "Done." }] }]));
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
                    { "s": "x^2 + 1", "code": true },
                    { "s": "." }
                ]
            })
        );
        assert_eq!(
            arr[2],
            json!({ "t": "code", "lang": "LaTeX", "s": "E = mc^2" })
        );
    }

    #[test]
    fn rejects_non_http_links_in_inline_markdown() {
        let blocks = markdown_to_blocks("Click [bad](javascript:alert(1)).");
        assert_eq!(
            blocks,
            json!([{ "t": "p", "c": [{ "s": "Click [bad](javascript:alert(1))." }] }])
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
}
