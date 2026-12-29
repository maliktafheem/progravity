//! What an Excel sheet or a Word document says, for the file view: the cells as they read in Excel, the
//! text with its headings, lists and tables. Both are XML in a zip. Every part has a size limit, so a
//! file that unpacks without end cannot fill the memory. Nothing is ever run, fetched or followed.
use flate2::read::DeflateDecoder;
use quick_xml::{escape::resolve_predefined_entity, events::{BytesStart, Event}, Reader, XmlVersion};
use serde::Serialize;
use serde_json::{json, Value};
use std::{cell::Cell, collections::HashMap, io::Read};

pub(super) const ROWS: usize = 1000;
const COLUMNS: usize = 60;
const SHEETS: usize = 30;
/// One part of the file, unpacked.
const PART: u64 = 48 * 1024 * 1024;
/// Cumulative unpacked bytes across all parts of one archive (zip-bomb protection).
const TOTAL_UNPACKED: u64 = 64 * 1024 * 1024;
const BLOCKS: usize = 3000;
/// The text of all sheets shown: many cells can share one long text.
const SHOWN: usize = 8 * 1024 * 1024;
/// The elements of a document kept in memory.
const NODES: usize = 1_000_000;
const LARGE: &str = "The file is too large to show here.";
const DAMAGED: &str = "The file is damaged or not finished.";

#[derive(Serialize, Default, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    /// Rows or columns past the part read here.
    pub more: bool,
    /// Some cells have a formula and no saved result, so they show the formula.
    pub formulas: bool,
    /// The sheet also has charts or pictures.
    pub drawings: bool,
}

struct Zip { bytes: Vec<u8>, parts: HashMap<String, (usize, u16, usize)>, unpacked: Cell<u64> }

impl Zip {
    fn open(bytes: Vec<u8>) -> Option<Self> {
        let short = |at: usize| Some(usize::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
        let long = |at: usize| usize::try_from(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?)).ok();
        // The end record stands last, before a comment of at most 64 KB.
        let tail = bytes.len().saturating_sub(65_557);
        let end = tail + bytes[tail..].windows(4).rposition(|w| w == b"PK\x05\x06")?;
        let (count, mut at) = (short(end + 10)?, long(end + 16)?);
        let mut parts = HashMap::new();
        for _ in 0..count {
            if bytes.get(at..at + 4)? != b"PK\x01\x02" { return None; }
            let (method, size, name) = (short(at + 10)? as u16, long(at + 20)?, short(at + 28)?);
            let path = String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name)?).replace('\\', "/");
            parts.insert(path, (long(at + 42)?, method, size));
            at += 46 + name + short(at + 30)? + short(at + 32)?;
        }
        Some(Self { bytes, parts, unpacked: Cell::new(0) })
    }

    /// A part's text. None when the file has no such part.
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        let Some(&(at, method, size)) = self.parts.get(name) else { return Ok(None) };
        let data = || {
            let head = self.bytes.get(at..at + 30).filter(|h| h.starts_with(b"PK\x03\x04"))?;
            let start = at + 30 + usize::from(u16::from_le_bytes([head[26], head[27]])) + usize::from(u16::from_le_bytes([head[28], head[29]]));
            self.bytes.get(start..start.checked_add(size)?)
        };
        let data = data().ok_or(DAMAGED)?;
        let remaining = TOTAL_UNPACKED.saturating_sub(self.unpacked.get());
        let cap = PART.min(remaining);
        let mut text = Vec::new();
        match method {
            0 => {
                if data.len() as u64 > cap { return Err(LARGE.into()); }
                text.extend_from_slice(data);
            }
            8 => { DeflateDecoder::new(data).take(cap + 1).read_to_end(&mut text).map_err(|_| DAMAGED)?; }
            _ => return Err("The file is packed in a way that Progravity cannot read.".into()),
        }
        if text.len() as u64 > cap { return Err(LARGE.into()); }
        self.unpacked.set(self.unpacked.get().saturating_add(text.len() as u64));
        String::from_utf8(text).map(Some).map_err(|_| DAMAGED.into())
    }
}

enum Xml<'a> { Open(&'a str, &'a BytesStart<'a>), Close(&'a str), Text(&'a str) }

/// Every element by its name without the prefix, and every text. `on` returns false to stop.
fn xml(text: &str, mut on: impl FnMut(Xml) -> bool) -> Result<(), String> {
    let mut reader = Reader::from_str(text);
    loop {
        let go_on = match reader.read_event().map_err(|_| DAMAGED)? {
            Event::Start(e) => on(Xml::Open(e.local_name().as_ref(), &e)),
            Event::Empty(e) => { let name = e.local_name(); on(Xml::Open(name.as_ref(), &e)) && on(Xml::Close(name.as_ref())) }
            Event::End(e) => on(Xml::Close(e.local_name().as_ref())),
            Event::Text(t) => on(Xml::Text(&t.xml_content(XmlVersion::Implicit1_0))),
            Event::CData(t) => on(Xml::Text(&t.xml_content(XmlVersion::Implicit1_0))),
            Event::GeneralRef(r) => match r.resolve_char_ref() {
                Ok(Some(c)) => on(Xml::Text(c.encode_utf8(&mut [0; 4]))),
                _ => on(Xml::Text(resolve_predefined_entity(&r).unwrap_or(""))),
            },
            Event::Eof => return Ok(()),
            _ => true,
        };
        if !go_on { return Ok(()); }
    }
}

/// An attribute by its name without the prefix.
fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name)
        .and_then(|a| Some(a.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned()))
}

/// How a cell's number reads.
#[derive(Clone, Debug, PartialEq)]
enum Shape { General, Date, Number { decimals: usize, thousands: bool, percent: bool, before: String, after: String } }

fn shape(id: usize, code: Option<&String>) -> Shape {
    let code = match (code, id) {
        (Some(code), _) => code.as_str(),
        (None, 1) => "0", (None, 2) => "0.00", (None, 3 | 37 | 38) => "#,##0", (None, 4 | 39 | 40) => "#,##0.00",
        (None, 9) => "0%", (None, 10) => "0.00%", (None, 14..=22 | 45..=47) => return Shape::Date,
        _ => return Shape::General,
    };
    if code.eq_ignore_ascii_case("general") { return Shape::General; }
    let (mut decimals, mut thousands, mut percent, mut digits, mut point) = (0, false, false, false, false);
    let (mut before, mut after) = (String::new(), String::new());
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        let mut literal = String::new();
        match c {
            ';' => break, // the first section is for positive numbers
            '"' => literal.extend(chars.by_ref().take_while(|&c| c != '"')),
            '\\' => literal.extend(chars.next()),
            '_' | '*' => { chars.next(); }
            '[' => {
                let inner: String = chars.by_ref().take_while(|&c| c != ']').collect();
                if let Some(money) = inner.strip_prefix('$') { literal.push_str(money.split('-').next().unwrap_or("")); }
                else if inner.chars().all(|c| "hmsHMS".contains(c)) { return Shape::Date; }
            }
            '0' | '#' | '?' => { digits = true; if point && c == '0' { decimals = (decimals + 1).min(30); } }
            '.' => point = true,
            ',' => thousands |= chars.peek().is_some_and(|c| "0#?".contains(*c)),
            '%' => { percent = true; literal.push('%'); }
            'E' | '@' => return Shape::General,
            c if "ymdhsYMDHS".contains(c) => return Shape::Date,
            c => literal.push(c),
        }
        if digits { after.push_str(&literal) } else { before.push_str(&literal) }
    }
    if !digits { return Shape::General; }
    Shape::Number { decimals, thousands, percent, before, after: after.trim_end().into() }
}

/// An Excel day number as a date, with the time when it has one, or as a time alone.
fn date(serial: f64, from_1904: bool) -> Option<String> {
    if !(0.0..3_000_000.0).contains(&serial) { return None; }
    let minutes = (serial.fract() * 1440.0).round() as i64;
    let mut days = serial.trunc() as i64 + minutes / 1440 + if from_1904 { 1462 } else { 0 };
    let time = format!("{:02}:{:02}", minutes % 1440 / 60, minutes % 60);
    if days == 0 { return Some(time); }
    if days < 60 { days += 1; } // Excel counts a February 29, 1900 that never was.
    let (y, m, d) = civil(days - 25_569);
    Some(if minutes % 1440 == 0 { format!("{y:04}-{m:02}-{d:02}") } else { format!("{y:04}-{m:02}-{d:02} {time}") })
}

/// The date of a day counted from 1970-01-01.
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let (m, d) = (if month < 10 { month + 3 } else { month - 9 }, of_year - (153 * month + 2) / 5 + 1);
    (year + era * 400 + i64::from(m <= 2), m, d)
}

/// A number as its cell shows it.
fn number(text: &str, shape: &Shape, from_1904: bool) -> String {
    let Ok(n) = text.parse::<f64>() else { return text.into() };
    match shape {
        Shape::Date => date(n, from_1904).unwrap_or_else(|| text.into()),
        // Excel shows 15 digits: 0.1 + 0.2 reads as 0.3.
        Shape::General => format!("{n:.14e}").parse::<f64>().map_or_else(|_| text.into(), |n| n.to_string()),
        Shape::Number { decimals, thousands, percent, before, after } => {
            let value = if *percent { n * 100.0 } else { n };
            let plain = format!("{:.*}", *decimals, value.abs());
            let (whole, rest) = plain.split_at(plain.find('.').unwrap_or(plain.len()));
            let mut out = String::new();
            if n < 0.0 && plain.bytes().any(|b| (b'1'..=b'9').contains(&b)) { out.push('-'); }
            out.push_str(before);
            for (i, c) in whole.chars().enumerate() {
                if *thousands && i > 0 && (whole.len() - i) % 3 == 0 { out.push(','); }
                out.push(c);
            }
            out + rest + after
        }
    }
}

/// "BC12" as its column (0-based) and row (1-based).
fn place(cell: &str) -> Option<(usize, usize)> {
    let letters = cell.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&letters) { return None; }
    let column = cell[..letters].bytes().fold(0, |n, b| n * 26 + usize::from(b.to_ascii_uppercase() - b'A') + 1);
    Some((column - 1, cell[letters..].parse().ok()?))
}

pub(super) fn excel(bytes: Vec<u8>) -> Result<Vec<Sheet>, String> {
    let zip = Zip::open(bytes).ok_or(DAMAGED)?;
    let book = zip.read("xl/workbook.xml")?.ok_or(DAMAGED)?;
    let (mut sheets, mut from_1904) = (vec![], false);
    xml(&book, |x| {
        if let Xml::Open(name, e) = x {
            if name == "workbookPr" { from_1904 = matches!(attr(e, "date1904").as_deref(), Some("1" | "true")); }
            if name == "sheet" && attr(e, "state").is_none_or(|s| s == "visible") {
                sheets.extend(attr(e, "name").zip(attr(e, "id")));
            }
        }
        true
    })?;
    let mut targets = HashMap::new();
    xml(&zip.read("xl/_rels/workbook.xml.rels")?.unwrap_or_default(), |x| {
        if let Xml::Open("Relationship", e) = x {
            if let Some((id, target)) = attr(e, "Id").zip(attr(e, "Target")) {
                targets.insert(id, target.strip_prefix('/').map_or_else(|| format!("xl/{target}"), Into::into));
            }
        }
        true
    })?;
    let shapes = shapes(&zip.read("xl/styles.xml")?.unwrap_or_default())?;
    let words = words(&zip.read("xl/sharedStrings.xml")?.unwrap_or_default())?;
    let (mut out, mut left) = (vec![], SHOWN);
    for (name, id) in sheets.into_iter().take(SHEETS) {
        // A chart on a sheet of its own has no cells.
        let Some(target) = targets.get(&id).filter(|t| t.contains("worksheets/")) else { continue };
        let Some(text) = zip.read(target)? else { continue };
        out.push(Sheet { name, ..cells(&text, &shapes, &words, from_1904, &mut left)? });
    }
    if out.is_empty() { return Err("The file has no sheet with cells.".into()); }
    Ok(out)
}

/// The number format of every cell style.
fn shapes(styles: &str) -> Result<Vec<Shape>, String> {
    let (mut codes, mut out, mut in_cells) = (HashMap::new(), vec![], false);
    xml(styles, |x| {
        match x {
            Xml::Open("numFmt", e) => codes.extend(attr(e, "numFmtId").and_then(|id| id.parse::<usize>().ok()).zip(attr(e, "formatCode"))),
            Xml::Open("cellXfs", _) => in_cells = true,
            Xml::Close("cellXfs") => return false,
            Xml::Open("xf", e) if in_cells => {
                let id = attr(e, "numFmtId").and_then(|id| id.parse().ok()).unwrap_or(0);
                out.push(shape(id, codes.get(&id)));
            }
            _ => {}
        }
        true
    })?;
    Ok(out)
}

/// The texts that cells share, without the reading aids of Japanese text.
fn words(shared: &str) -> Result<Vec<String>, String> {
    let (mut out, mut take, mut aid) = (vec![], false, false);
    xml(shared, |x| {
        match x {
            Xml::Open("si", _) => out.push(String::new()),
            Xml::Open("rPh", _) => aid = true,
            Xml::Close("rPh") => aid = false,
            Xml::Open("t", _) => take = !aid,
            Xml::Close("t") => take = false,
            Xml::Text(text) if take => if let Some(last) = out.last_mut() { last.push_str(text); },
            _ => {}
        }
        true
    })?;
    Ok(out)
}

fn cells(text: &str, shapes: &[Shape], words: &[String], from_1904: bool, left: &mut usize) -> Result<Sheet, String> {
    let mut sheet = Sheet::default();
    let (mut row, mut column) = (0, 0);
    let (mut kind, mut style) = (String::new(), 0);
    let (mut value, mut formula, mut has_formula, mut into) = (String::new(), String::new(), false, "");
    let mut skip_row = false;
    xml(text, |x| {
        match x {
            Xml::Open("row", e) => {
                row = attr(e, "r").and_then(|r| r.parse().ok()).unwrap_or(row + 1);
                column = 0;
                skip_row = row > ROWS || *left == 0;
                if skip_row { sheet.more = true; }
            }
            Xml::Open("c", e) if !skip_row => {
                if let Some((c, r)) = attr(e, "r").as_deref().and_then(place) { (column, row) = (c, r); }
                if row > ROWS { skip_row = true; sheet.more = true; return true; }
                kind = attr(e, "t").unwrap_or_default();
                style = attr(e, "s").and_then(|s| s.parse().ok()).unwrap_or(0);
                (has_formula, into) = (false, "");
                value.clear();
                formula.clear();
            }
            Xml::Open("v" | "t", _) if !skip_row => into = "value",
            Xml::Open("f", _) if !skip_row => { has_formula = true; into = "formula"; }
            Xml::Close("v" | "t" | "f") if !skip_row => into = "",
            Xml::Text(text) if !skip_row => match into { "value" => value.push_str(text), "formula" => formula.push_str(text), _ => {} },
            Xml::Close("c") if !skip_row => {
                let (r, c) = (row.max(1) - 1, column);
                column += 1;
                if value.is_empty() && !has_formula { return true; }
                if c >= COLUMNS || r >= ROWS || *left == 0 { sheet.more = true; return true; }
                let shown = match kind.as_str() {
                    "s" => value.trim().parse().ok().and_then(|i: usize| words.get(i)).cloned().unwrap_or_default(),
                    "b" => if value.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                    _ if value.is_empty() && has_formula => { sheet.formulas = true; format!("={formula}") }
                    "" | "n" if !value.is_empty() => number(value.trim(), shapes.get(style).unwrap_or(&Shape::General), from_1904),
                    _ => std::mem::take(&mut value),
                };
                if shown.is_empty() { return true; }
                *left = left.saturating_sub(shown.len());
                if sheet.rows.len() <= r { sheet.rows.resize(r + 1, vec![]); }
                let cells = &mut sheet.rows[r];
                if cells.len() <= c { cells.resize(c + 1, String::new()); }
                cells[c] = shown;
            }
            // Past the cells: what the sheet has besides them.
            Xml::Open("drawing" | "legacyDrawing", _) => sheet.drawings = true,
            _ => {}
        }
        true
    })?;
    Ok(sheet)
}

/// A comma-separated file: its separator is the one of comma, semicolon and tab that its first line has most of.
pub(super) fn separated(text: &str, tabs: bool) -> Sheet {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let separator = if tabs { '\t' } else {
        // The last of equals wins, and a comma is the usual one.
        ['\t', ';', ','].into_iter().max_by_key(|&s| first.matches(s).count()).unwrap_or(',')
    };
    let mut sheet = Sheet::default();
    let (mut row, mut cell, mut quoted) = (vec![], String::new(), false);
    let mut chars = text.chars().peekable();
    let end = |row: &mut Vec<String>, cell: &mut String, sheet: &mut Sheet| {
        if row.len() < COLUMNS { row.push(std::mem::take(cell)); } else { sheet.more = true; cell.clear(); }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => { chars.next(); cell.push('"'); }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            _ if quoted => cell.push(c),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                end(&mut row, &mut cell, &mut sheet);
                sheet.rows.push(std::mem::take(&mut row));
                if sheet.rows.len() == ROWS { sheet.more |= chars.peek().is_some(); return sheet; }
            }
            c if c == separator => end(&mut row, &mut cell, &mut sheet),
            c => cell.push(c),
        }
    }
    if !row.is_empty() || !cell.is_empty() { end(&mut row, &mut cell, &mut sheet); sheet.rows.push(row); }
    sheet
}

#[derive(Default)]
struct Node { name: String, val: Option<String>, text: String, kids: Vec<Node> }

impl Node {
    fn kid(&self, name: &str) -> Option<&Node> { self.kids.iter().find(|k| k.name == name) }
    fn val_of(&self, name: &str) -> Option<&str> { self.kid(name)?.val.as_deref() }
    /// A switch such as `<w:b/>`: on, unless its value says otherwise.
    fn on(&self, name: &str) -> bool { self.kid(name).is_some_and(|k| !matches!(k.val.as_deref(), Some("0" | "false" | "none"))) }
}

/// The document as a tree. `val` is the one attribute the reader needs of most elements.
fn tree(text: &str, budget: &mut usize) -> Result<Node, String> {
    let mut open = vec![Node::default()];
    let mut deep = false;
    xml(text, |x| {
        match x {
            Xml::Open(name, e) => {
                let key = match name { "abstractNum" => "abstractNumId", "num" => "numId", "lvl" => "ilvl", "style" => "styleId", _ => "val" };
                open.push(Node { name: name.into(), val: attr(e, key), ..Node::default() });
                deep = open.len() > 200;
                *budget += 1;
            }
            Xml::Close(_) => if let Some(node) = open.pop_if(|_| true) {
                if let Some(parent) = open.last_mut() { parent.kids.push(node); } else { open.push(node); return false; }
            },
            Xml::Text(text) => if let Some(last) = open.last_mut().filter(|n| n.name == "t") { last.text.push_str(text); },
        }
        !deep && *budget <= NODES
    })?;
    if *budget > NODES { return Err(LARGE.into()); }
    if deep || open.len() != 1 { return Err(DAMAGED.into()); }
    Ok(open.remove(0))
}

/// A Word document's text as the blocks of a reply (`gemini/blocks.rs`), and whether there is more.
/// Pictures, colours and the layout stay out.
pub(super) fn word(bytes: Vec<u8>) -> Result<(Value, bool), String> {
    let zip = Zip::open(bytes).ok_or(DAMAGED)?;
    let mut budget = 0usize;
    let document = tree(&zip.read("word/document.xml")?.ok_or(DAMAGED)?, &mut budget)?;
    let body = document.kid("document").and_then(|d| d.kid("body")).ok_or(DAMAGED)?;
    let mut read = |part: &str| zip.read(part).map(|t| t.map(|t| tree(&t, &mut budget)).transpose()).and_then(|t| t).map(Option::unwrap_or_default);
    let styles_node = read("word/styles.xml")?;
    let numbering_node = read("word/numbering.xml")?;
    let doc = Word::new(&styles_node, &numbering_node);
    let mut out = doc.blocks(body);
    let more = out.len() > BLOCKS;
    out.truncate(BLOCKS);
    Ok((Value::from(out), more))
}

struct Word<'a> {
    styles: HashMap<&'a str, &'a Node>,
    num_to_abstract: HashMap<&'a str, &'a str>,
    abstract_nums: HashMap<&'a str, &'a Node>,
}

impl<'a> Word<'a> {
    fn new(styles_root: &'a Node, numbering_root: &'a Node) -> Self {
        let mut styles = HashMap::new();
        if let Some(list) = styles_root.kid("styles") {
            for s in &list.kids {
                if s.name == "style" {
                    if let Some(id) = s.val.as_deref() { styles.entry(id).or_insert(s); }
                }
            }
        }
        let mut num_to_abstract = HashMap::new();
        let mut abstract_nums = HashMap::new();
        if let Some(list) = numbering_root.kid("numbering") {
            for n in &list.kids {
                match (n.name.as_str(), n.val.as_deref()) {
                    ("num", Some(id)) => {
                        if let Some(aid) = n.val_of("abstractNumId") { num_to_abstract.entry(id).or_insert(aid); }
                    }
                    ("abstractNum", Some(id)) => { abstract_nums.entry(id).or_insert(n); }
                    _ => {}
                }
            }
        }
        Self { styles, num_to_abstract, abstract_nums }
    }
}

struct Item { level: usize, ordered: bool, text: Vec<Value> }

impl Word<'_> {
    fn blocks(&self, parent: &Node) -> Vec<Value> {
        let mut out = vec![];
        let mut items: Vec<Item> = vec![];
        for node in &parent.kids {
            match node.name.as_str() {
                "p" => {
                    let format = node.kid("pPr");
                    let style = format.and_then(|f| f.val_of("pStyle")).unwrap_or("");
                    let text = inlines(node);
                    if text.is_empty() { continue; }
                    if let Some((level, ordered)) = self.list(format, style) { items.push(Item { level, ordered, text }); continue; }
                    flush(&mut items, &mut out);
                    match self.heading(format, style) {
                        Some(level) => out.push(json!({ "t": "h", "l": level, "c": text })),
                        None => out.push(json!({ "t": "p", "c": text })),
                    }
                }
                "tbl" => {
                    flush(&mut items, &mut out);
                    let rows: Vec<Vec<String>> = node.kids.iter().filter(|r| r.name == "tr").map(|r| r.kids.iter().filter(|c| c.name == "tc")
                        .map(|c| c.kids.iter().filter(|p| p.name == "p").map(plain).collect::<Vec<_>>().join("\n").trim().to_owned()).collect()).collect();
                    if rows.iter().any(|r| !r.is_empty()) { out.push(json!({ "t": "table", "rows": rows })); }
                }
                "sdt" => if let Some(content) = node.kid("sdtContent") { flush(&mut items, &mut out); out.extend(self.blocks(content)); },
                _ => {}
            }
        }
        flush(&mut items, &mut out);
        out
    }

    fn style(&self, id: &str) -> Option<&Node> {
        self.styles.get(id).copied()
    }

    fn heading(&self, format: Option<&Node>, style: &str) -> Option<usize> {
        if style.eq_ignore_ascii_case("title") { return Some(1); }
        let outline = |f: Option<&Node>| f.and_then(|f| f.val_of("outlineLvl")).and_then(|l| l.parse::<usize>().ok()).filter(|l| *l < 9);
        let level = outline(format).or_else(|| outline(self.style(style)?.kid("pPr")))
            .or_else(|| style.strip_prefix("Heading")?.parse::<usize>().ok()?.checked_sub(1))?;
        Some((level + 1).min(6))
    }

    /// A list item's depth, and whether its list counts.
    fn list(&self, format: Option<&Node>, style: &str) -> Option<(usize, bool)> {
        let number = format.and_then(|f| f.kid("numPr"));
        // Word's own list styles: "ListBullet", "ListNumber2".
        let named = [("ListBullet", false), ("ListNumber", true)].into_iter()
            .find_map(|(name, ordered)| Some((style.strip_prefix(name)?.parse::<usize>().unwrap_or(1).clamp(1, 9) - 1, ordered)));
        if let (None, Some(list)) = (number, named) { return Some(list); }
        let number = number.or_else(|| self.style(style)?.kid("pPr")?.kid("numPr"))?;
        let id = number.val_of("numId").filter(|id| *id != "0")?;
        let level = number.val_of("ilvl").and_then(|l| l.parse::<usize>().ok()).unwrap_or(0).min(8);
        let level_s = level.to_string();
        let kind = self.num_to_abstract.get(id)
            .and_then(|aid| self.abstract_nums.get(aid))
            .and_then(|n| n.kids.iter().find(|l| l.name == "lvl" && l.val.as_deref() == Some(level_s.as_str())))
            .and_then(|l| l.val_of("numFmt"));
        Some((level, !matches!(kind, None | Some("bullet" | "none"))))
    }
}

fn flush(items: &mut Vec<Item>, out: &mut Vec<Value>) {
    let mut rest = items.as_slice();
    while !rest.is_empty() {
        let (list, used) = list_block(rest);
        out.push(list);
        rest = &rest[used..];
    }
    items.clear();
}

/// The list that `items` start with, and how many of them are in it.
fn list_block(items: &[Item]) -> (Value, usize) {
    let (level, ordered) = (items[0].level, items[0].ordered);
    let (mut texts, mut subs, mut at) = (vec![], vec![], 0);
    while let Some(item) = items.get(at) {
        if item.level > level {
            let (sub, used) = list_block(&items[at..]);
            if let Some(last) = subs.last_mut() { if let Value::Array(all) = last { all.push(sub); } else { *last = json!([sub]); } }
            at += used;
        } else if item.level == level && item.ordered == ordered {
            texts.push(json!(item.text));
            subs.push(Value::Null);
            at += 1;
        } else { break; }
    }
    (json!({ "t": if ordered { "ol" } else { "ul" }, "items": texts, "subs": subs }), at)
}

fn plain(paragraph: &Node) -> String {
    inlines(paragraph).iter().filter_map(|i| i["s"].as_str()).collect()
}

/// A paragraph's text in runs of one format. Deleted text of tracked changes is left out.
fn inlines(paragraph: &Node) -> Vec<Value> {
    fn walk(node: &Node, format: (bool, bool), out: &mut Vec<(String, (bool, bool))>) {
        let mut push = |text: &str| match out.last_mut() {
            Some((last, f)) if *f == format => last.push_str(text),
            _ => out.push((text.into(), format)),
        };
        match node.name.as_str() {
            "t" => push(&node.text),
            "tab" => push("\t"),
            "br" | "cr" => push("\n"),
            "noBreakHyphen" => push("-"),
            "drawing" | "pict" => push("[Picture]"),
            "pPr" | "rPr" | "del" | "moveFrom" | "instrText" => {}
            _ => {
                let format = node.kid("rPr").map_or(format, |f| (f.on("b"), f.on("i")));
                for kid in &node.kids { walk(kid, format, out); }
            }
        }
    }
    let mut runs = vec![];
    for kid in &paragraph.kids { walk(kid, (false, false), &mut runs); }
    if runs.iter().all(|(text, _)| text.trim().is_empty()) { return vec![]; }
    let mut out = vec![];
    for (text, (b, i)) in runs {
        for (n, line) in text.split('\n').enumerate() {
            if n > 0 { out.push(json!({ "s": "\n", "br": true })); }
            if line.is_empty() { continue; }
            let mut run = json!({ "s": line });
            if b { run["b"] = true.into(); }
            if i { run["i"] = true.into(); }
            out.push(run);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A zip with these parts, packed as Office packs them. The first part is stored as it is.
    pub(crate) fn zip(parts: &[(&str, &str)]) -> Vec<u8> {
        let (mut out, mut list) = (vec![], vec![]);
        for (i, (name, text)) in parts.iter().enumerate() {
            let method: u16 = if i == 0 { 0 } else { 8 };
            let data = if i == 0 { text.as_bytes().to_vec() } else {
                let mut packer = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::fast());
                packer.write_all(text.as_bytes()).unwrap();
                packer.finish().unwrap()
            };
            let at = out.len() as u32;
            let mut common = vec![20, 0, 0, 0];
            common.extend(method.to_le_bytes());
            common.extend([0; 8]); // time, date and checksum
            common.extend((data.len() as u32).to_le_bytes());
            common.extend((text.len() as u32).to_le_bytes());
            common.extend((name.len() as u16).to_le_bytes());
            common.extend([0, 0]);
            out.extend(b"PK\x03\x04"); out.extend(&common); out.extend(name.as_bytes()); out.extend(data);
            list.extend(b"PK\x01\x02\x14\0"); list.extend(&common); list.extend([0; 10]); list.extend(at.to_le_bytes()); list.extend(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend(&list);
        out.extend(b"PK\x05\x06\0\0\0\0");
        for _ in 0..2 { out.extend((parts.len() as u16).to_le_bytes()); }
        out.extend((list.len() as u32).to_le_bytes()); out.extend(at.to_le_bytes()); out.extend([0, 0]);
        out
    }

    pub(crate) fn book(sheet: &str) -> Vec<u8> {
        zip(&[
            ("xl/workbook.xml", r#"<workbook xmlns:r="x"><sheets><sheet name="Q4 &amp; more" sheetId="1" r:id="rId1"/><sheet name="Secret" sheetId="2" state="hidden" r:id="rId2"/><sheet name="Chart" sheetId="3" r:id="rId3"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/><Relationship Id="rId3" Target="chartsheets/sheet1.xml"/></Relationships>"#),
            ("xl/styles.xml", r##"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="&quot;$&quot;#,##0.00"/><numFmt numFmtId="165" formatCode="[$€-407] #,##0"/><numFmt numFmtId="166" formatCode="0.0%"/><numFmt numFmtId="167" formatCode="dd/mm/yyyy;@"/></numFmts><cellStyleXfs><xf numFmtId="9"/></cellStyleXfs><cellXfs><xf numFmtId="0"/><xf numFmtId="164"/><xf numFmtId="165"/><xf numFmtId="166"/><xf numFmtId="167"/><xf numFmtId="22"/><xf numFmtId="20"/></cellXfs></styleSheet>"##),
            ("xl/sharedStrings.xml", "<sst><si><t>Month</t></si><si><r><t>Reve</t></r><r><t>nue</t></r><rPh><t>aid</t></rPh></si></sst>"),
            ("xl/worksheets/sheet1.xml", &format!("<x:worksheet xmlns:x=\"y\"><x:sheetData>{sheet}</x:sheetData><x:drawing/></x:worksheet>").replace("<c", "<x:c").replace("</c", "</x:c")),
            ("xl/worksheets/sheet2.xml", "<worksheet/>"),
        ])
    }

    #[test]
    fn a_sheet_reads_as_it_does_in_excel() {
        let sheets = excel(book(r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
            <row r="3"><c r="A3" t="inlineStr"><is><t>Dec &#38; on</t></is></c><c r="B3" s="1"><v>1234567.891</v></c><c r="D3" s="2"><v>-1200</v></c><c s="3"><v>0.293</v></c></row>
            <row><c s="4"><v>46379</v></c><c s="5"><v>46379.75</v></c><c s="6"><v>0.375</v></c><c t="b"><v>1</v></c><c><v>0.30000000000000004</v></c><c><f>SUM(B2:B3)</f><v></v></c><c t="str"><f>A1</f><v>Month</v></c></row>"#)).unwrap();
        assert_eq!(sheets.len(), 1, "no hidden sheet and no sheet that is a chart");
        let row = |cells: &[&str]| cells.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(sheets[0], Sheet { name: "Q4 & more".into(), more: false, formulas: true, drawings: true, rows: vec![
            row(&["Month", "Revenue"]), vec![], row(&["Dec & on", "$1,234,567.89", "", "-€ 1,200", "29.3%"]),
            row(&["2026-12-23", "2026-12-23 18:00", "09:00", "TRUE", "0.3", "=SUM(B2:B3)", "Month"]),
        ] });
        assert_eq!([date(1.0, false), date(61.0, false), date(0.0, true)].map(Option::unwrap), ["1900-01-01", "1900-03-01", "1904-01-01"]);
    }

    #[test]
    fn a_far_or_damaged_file_costs_no_memory() {
        let sheets = excel(book(r#"<row r="1048576"><c r="XFD1048576"><v>1</v></c></row><row r="1"><c r="A1"><v>2</v></c><c r="XFD1"><v>3</v></c></row>"#)).unwrap();
        assert_eq!((&sheets[0].rows, sheets[0].more), (&vec![vec!["2".to_owned()]], true));
        let mut cut = book("");
        cut.truncate(cut.len() / 2);
        for bad in [vec![], b"PK\x05\x06".to_vec(), cut, zip(&[("a", "b")])] { assert_eq!(excel(bad).unwrap_err(), DAMAGED); }
        assert_eq!(word(zip(&[("word/document.xml", &"<a>".repeat(5000))])).unwrap_err(), DAMAGED);
        // Many cells that share one long text, and a number format with a lot of decimals.
        let mut left = 10;
        let shared = cells(r#"<c t="s"><v>0</v></c><c t="s"><v>0</v></c><c t="s"><v>0</v></c>"#, &[], &["12345678".to_owned()], false, &mut left).unwrap();
        assert_eq!((shared.rows[0].len(), shared.more, left), (2, true, 0));
        // A small file that unpacks to more than a part may hold.
        let huge = zip(&[("a", ""), ("xl/workbook.xml", &" ".repeat(PART as usize + 10))]);
        assert!(huge.len() < 1_000_000 && excel(huge).unwrap_err().contains("too large"));
    }

    #[test]
    fn a_word_document_keeps_its_headings_lists_and_tables() {
        let p = |style: &str, text: &str| format!("<w:p><w:pPr>{style}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>");
        let styled = |name: &str| format!("<w:pStyle w:val=\"{name}\"/>");
        let listed = |id: u8, level: u8| format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{id}\"/></w:numPr>");
        let body = [
            p(&styled("Title"), "Report"), p(&styled("berschrift1"), "Summary"), p("", ""),
            "<w:p><w:r><w:t xml:space=\"preserve\">Up </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>2%</w:t></w:r><w:del><w:r><w:t>old</w:t></w:r></w:del><w:hyperlink><w:r><w:rPr><w:b w:val=\"0\"/><w:i/></w:rPr><w:t> link</w:t><w:br/></w:r></w:hyperlink></w:p>".into(),
            p(&styled("ListBullet"), "a"), p(&styled("ListBullet2"), "b"), p(&listed(7, 0), "one"), p(&listed(7, 0), "two"),
            "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>North</w:t></w:r></w:p><w:p><w:r><w:t>West</w:t></w:r></w:p></w:tc></w:tr></w:tbl>".into(),
        ].concat();
        let file = zip(&[
            ("word/document.xml", &format!("<w:document xmlns:w=\"x\"><w:body>{body}</w:body></w:document>")),
            ("word/styles.xml", "<w:styles xmlns:w=\"x\"><w:style w:styleId=\"berschrift1\"><w:pPr><w:outlineLvl w:val=\"0\"/></w:pPr></w:style></w:styles>"),
            ("word/numbering.xml", "<w:numbering xmlns:w=\"x\"><w:abstractNum w:abstractNumId=\"3\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/></w:lvl></w:abstractNum><w:num w:numId=\"7\"><w:abstractNumId w:val=\"3\"/></w:num></w:numbering>"),
        ]);
        assert_eq!(word(file).unwrap(), (json!([
            { "t": "h", "l": 1, "c": [{ "s": "Report" }] },
            { "t": "h", "l": 1, "c": [{ "s": "Summary" }] },
            { "t": "p", "c": [{ "s": "Up " }, { "s": "12%", "b": true }, { "s": " link", "i": true }, { "s": "\n", "br": true }] },
            { "t": "ul", "items": [[{ "s": "a" }]], "subs": [[{ "t": "ul", "items": [[{ "s": "b" }]], "subs": [null] }]] },
            { "t": "ol", "items": [[{ "s": "one" }], [{ "s": "two" }]], "subs": [null, null] },
            { "t": "table", "rows": [["Region", "North\nWest"]] },
        ]), false));
    }

    #[test]
    fn a_separated_file_finds_its_separator() {
        let rows = |text: &str, tabs| separated(text, tabs).rows;
        let all = |cells: &[&[&str]]| cells.iter().map(|r| r.iter().map(|c| c.to_string()).collect()).collect::<Vec<Vec<String>>>();
        assert_eq!(rows("\u{feff}a,\"b, \"\"c\"\"\nd\"\r\n1,2", false), all(&[&["a", "b, \"c\"\nd"], &["1", "2"]]));
        assert_eq!(rows("Name;Price\nTea;1,50\n", false), all(&[&["Name", "Price"], &["Tea", "1,50"]]));
        assert_eq!(rows("a,b\tc\n", true), all(&[&["a,b", "c"]]));
        assert_eq!(rows("one\n\ntwo", false), all(&[&["one"], &[""], &["two"]]));
        let long = separated(&"x\n".repeat(ROWS + 1), false);
        assert_eq!((long.rows.len(), long.more), (ROWS, true));
    }
}
