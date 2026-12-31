//! An upper estimate of how many tokens a chat's Gemini conversation holds, for the context ring
//! and compaction. Gemini 4's tokenizer is not public. Gemma 4's is, and a one-time measurement
//! against Gemini 4's own counts (2026-12-04) set the per-script safety factors and the fixed costs
//! below. The count is always the upper estimate,
//! so compaction comes early rather than late.
//!
//! Gemma 4's vocabulary and merges ship packed in assets/gemma4.tok (scripts/pack-tokenizer.py).
//! They are unpacked only while counting and dropped a minute after the last use.
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    path::Path,
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    time::{Duration, Instant},
};

static PACK: &[u8] = include_bytes!("../assets/gemma4.tok");

/// Gemini 4 shares one 1,048,576-token window across input, thinking and output; Google AI Pro
/// gives 1M tokens per chat.
pub const WINDOW: u64 = 1_048_576;
/// What Gemini holds that the app cannot see: Google's own instructions, saved info, and how the
/// page wraps the tool list. Not measurable; an allowance on the safe side.
pub const UNSEEN: u64 = 10_000;
/// Measured: each further message adds about 6 tokens, a tool call with its result 36 (beyond
/// their text). Rounded up.
const PER_MESSAGE: u64 = 10;
const PER_TOOL_CALL: u64 = 40;
/// A file's name and the page's framing around it (not measurable separately).
const PER_FILE: u64 = 20;
/// Measured at Gemini's default media resolution: every image is 1,120 tokens whatever its size,
/// a PDF page 560. Google's table lists PDFs at the other levels as "+ Native Text"; the app does
/// not extract a PDF's text, so each page also reserves a dense page of it.
const PER_IMAGE: u64 = 1_120;
const PER_PDF_PAGE: u64 = 560 + 2_000;
const AUDIO_PER_SECOND: u64 = 26;
/// 75 without sound, 105 with; whether a video has sound is not checked.
const VIDEO_PER_SECOND: u64 = 105;
const AUDIO: &[&str] = &["mp3", "wav", "m4a", "aac", "ogg", "oga", "flac", "opus", "aif", "aiff", "wma"];
const VIDEO: &[&str] = &["mp4", "m4v", "mov", "avi", "mkv", "webm", "wmv", "mpg", "mpeg", "3gp", "flv"];
/// Keep the BPE symbol and merge buffers bounded: longer text is counted in pieces of this size, cut at line ends.
const MAX_BPE_BYTES: usize = 256 << 10;
const IDLE: Duration = Duration::from_secs(60);

/// Factors by script, from the highest piece measured in each group, rounded up.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Script {
    /// ×1.05: code, Markdown, JSON, Latin, Greek, Cyrillic, Armenian, Hebrew, Thai, Chinese,
    /// Japanese, Korean, symbols and emoji (highest 1.045).
    Base,
    /// ×1.25: Arabic script and the Devanagari group: Devanagari, Gujarati, Gurmukhi, Telugu,
    /// Kannada, Malayalam, Georgian (highest 1.195).
    Mid,
    /// ×1.45: Bengali, Tamil, Sinhala, Khmer, Myanmar, Lao, Ethiopic (highest 1.405), and every
    /// script that was not measured.
    High,
}

fn script(c: char) -> Script {
    match c as u32 {
        0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF
        | 0x0900..=0x097F | 0xA8E0..=0xA8FF | 0x0A00..=0x0AFF | 0x0C00..=0x0D7F
        | 0x10A0..=0x10FF | 0x1C90..=0x1CBF | 0x2D00..=0x2D2F => Script::Mid,
        0x0000..=0x05FF | 0x0E00..=0x0E7F | 0x1100..=0x11FF | 0x1AB0..=0x1AFF | 0x1C80..=0x1C8F
        | 0x1D00..=0x1FFF | 0x2000..=0x2BFF | 0x2C60..=0x2C7F | 0x2DE0..=0x2DFF | 0x2E00..=0x2FDF
        | 0x2FF0..=0x9FFF | 0xA640..=0xA69F | 0xA700..=0xA7FF | 0xAB30..=0xAB6F | 0xAC00..=0xD7FF
        | 0xE000..=0xFB4F | 0xFE00..=0xFE6F | 0xFF00..=0xFFFF | 0x1D400..=0x1D7FF | 0x1F000..=0x1FBFF
        | 0x20000..=0x3FFFF | 0xE0000..=0xE01EF => Script::Base,
        _ => Script::High,
    }
}

/// Token counts by script, as [base, mid, high], turned into the upper estimate.
fn upper(counts: [u64; 3]) -> u64 {
    (counts[0] * 105 + counts[1] * 125 + counts[2] * 145).div_ceil(100)
}

struct Bpe {
    vocab: HashMap<&'static str, u32>,
    /// (left << 32 | right) → (rank, merged token).
    merges: HashMap<u64, (u32, u32)>,
    /// Gemma's byte fallback: the token for each byte of a character the vocabulary lacks.
    bytes: [u32; 256],
    /// Matched whole in the text as written, before anything else (`<bos>`, `<|tool>`, …).
    special: Vec<&'static str>,
    /// True when no BPE merge joins a newline with a non-newline character, so lines can be
    /// tokenized independently with a per-call line cache while staying 100% exact.
    line_independent: bool,
}

fn pair(a: u32, b: u32) -> u64 { (u64::from(a) << 32) | u64::from(b) }

impl Bpe {
    fn load(d: &'static [u8]) -> Result<Bpe, String> {
        let broken = || "The built-in tokenizer is damaged.".to_string();
        let u32_at = |i: usize| d.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(broken);
        if d.get(..4) != Some(b"GTK1".as_slice()) { return Err(broken()); }
        let (n, m, s) = (u32_at(4)? as usize, u32_at(8)? as usize, u32_at(12)? as usize);
        let mut at = 16;
        let special_ids = (0..s).map(|k| u32_at(at + 4 * k).map(|i| i as usize)).collect::<Result<Vec<_>, _>>()?;
        at += 4 * s;
        let mut by_id: Vec<&'static str> = Vec::with_capacity(n);
        for _ in 0..n {
            let mut len = *d.get(at).ok_or_else(broken)? as usize;
            at += 1;
            if len == 255 {
                len = u16::from_le_bytes(d.get(at..at + 2).ok_or_else(broken)?.try_into().unwrap()) as usize;
                at += 2;
            }
            by_id.push(std::str::from_utf8(d.get(at..at + len).ok_or_else(broken)?).map_err(|_| broken())?);
            at += len;
        }
        let vocab: HashMap<&'static str, u32> = by_id.iter().enumerate().map(|(i, s)| (*s, i as u32)).collect();
        let mut merges = HashMap::with_capacity(m);
        let mut line_independent = true;
        let (mut acc, mut bits, mut ids, mut half) = (0u64, 0u32, [0u32; 2], 0);
        let mut joined = String::new();
        while merges.len() < m {
            while bits < 18 {
                acc |= u64::from(*d.get(at).ok_or_else(broken)?) << bits;
                at += 1;
                bits += 8;
            }
            ids[half] = (acc & 0x3FFFF) as u32;
            acc >>= 18;
            bits -= 18;
            half ^= 1;
            if half == 0 {
                let [a, b] = ids.map(|i| by_id.get(i as usize).copied());
                let (Some(a), Some(b)) = (a, b) else { return Err(broken()) };
                if (a.contains('\n') || b.contains('\n'))
                    && !(a.bytes().all(|c| c == b'\n') && b.bytes().all(|c| c == b'\n'))
                {
                    line_independent = false;
                }
                joined.clear();
                joined.push_str(a);
                joined.push_str(b);
                let id = *vocab.get(joined.as_str()).ok_or_else(broken)?;
                merges.insert(pair(ids[0], ids[1]), (merges.len() as u32, id));
            }
        }
        let mut bytes = [0; 256];
        for (b, slot) in bytes.iter_mut().enumerate() {
            *slot = *vocab.get(format!("<0x{b:02X}>").as_str()).ok_or_else(broken)?;
        }
        let special = special_ids.into_iter().map(|i| by_id.get(i).copied().ok_or_else(broken)).collect::<Result<_, _>>()?;
        Ok(Bpe { vocab, merges, bytes, special, line_independent })
    }

    /// Gemma 4's token count of `text` by script, exactly as Hugging Face's tokenizer counts it
    /// (no special tokens added): special tokens whole, then each piece between them normalised
    /// (space → ▁) and merged as one word.
    fn count(&self, text: &str) -> [u64; 3] {
        let mut counts = [0; 3];
        let mut rest = text;
        while let Some((at, len)) = self.next_special(rest) {
            self.count_piece(&rest[..at], &mut counts);
            counts[0] += 1;
            rest = &rest[at + len..];
        }
        self.count_piece(rest, &mut counts);
        counts
    }

    /// The leftmost special token, the longest one where several start there.
    fn next_special(&self, s: &str) -> Option<(usize, usize)> {
        let mut from = 0;
        while let Some(i) = s[from..].find('<') {
            let at = from + i;
            if let Some(len) = self.special.iter().filter(|t| s[at..].starts_with(*t)).map(|t| t.len()).max() {
                return Some((at, len));
            }
            from = at + 1;
        }
        None
    }

    fn count_piece(&self, piece: &str, counts: &mut [u64; 3]) {
        if piece.is_empty() { return; }
        if self.line_independent && piece.contains('\n') {
            let mut cache: HashMap<&str, [u64; 3]> = HashMap::new();
            let mut i = 0;
            let bytes = piece.as_bytes();
            while i < bytes.len() {
                let is_nl = bytes[i] == b'\n';
                let start = i;
                while i < bytes.len() && (bytes[i] == b'\n') == is_nl {
                    i += 1;
                }
                let seg = &piece[start..i];
                let seg_counts = if let Some(&cached) = cache.get(seg) {
                    cached
                } else {
                    let mut c = [0u64; 3];
                    self.count_segment(seg, &mut c);
                    if seg.len() <= 256 && cache.len() < 4096 {
                        cache.insert(seg, c);
                    }
                    c
                };
                counts[0] += seg_counts[0];
                counts[1] += seg_counts[1];
                counts[2] += seg_counts[2];
            }
            return;
        }
        self.count_segment(piece, counts);
    }

    fn count_segment(&self, piece: &str, counts: &mut [u64; 3]) {
        if piece.is_empty() { return; }
        let norm = if piece.contains(' ') {
            std::borrow::Cow::Owned(piece.replace(' ', "\u{2581}"))
        } else {
            std::borrow::Cow::Borrowed(piece)
        };
        // Compact 24-byte Sym (u32 indices fit MAX_BPE_BYTES = 256 KiB easily) cuts working set >2x.
        struct Sym { id: u32, prev: u32, next: u32, start: u32, end: u32, alive: bool }
        const NONE: u32 = u32::MAX;
        let mut syms: Vec<Sym> = Vec::with_capacity(norm.chars().count());
        for (i, c) in norm.char_indices() {
            let end = i + c.len_utf8();
            let mut push = |id: u32| {
                let n = syms.len() as u32;
                syms.push(Sym { id, prev: n.checked_sub(1).unwrap_or(NONE), next: n + 1, start: i as u32, end: end as u32, alive: true });
            };
            match self.vocab.get(&norm[i..end]) {
                Some(&id) => push(id),
                None => norm[i..end].bytes().for_each(|b| push(self.bytes[b as usize])),
            }
        }
        if let Some(last) = syms.last_mut() { last.next = NONE; }
        // Hugging Face's `Word::merge_all`: always the lowest-ranked pair, the leftmost on a tie.
        let mut queue: BinaryHeap<Reverse<(u32, u32, u32)>> = BinaryHeap::with_capacity(syms.len());
        for i in 0..syms.len().saturating_sub(1) {
            if let Some(&(rank, id)) = self.merges.get(&pair(syms[i].id, syms[i + 1].id)) {
                queue.push(Reverse((rank, i as u32, id)));
            }
        }
        while let Some(Reverse((_, pos_u32, id))) = queue.pop() {
            let pos = pos_u32 as usize;
            if !syms[pos].alive || syms[pos].next == NONE { continue; }
            let right = syms[pos].next as usize;
            if self.merges.get(&pair(syms[pos].id, syms[right].id)).is_none_or(|&(_, new)| new != id) { continue; }
            syms[pos].id = id;
            syms[pos].end = syms[right].end;
            syms[pos].next = syms[right].next;
            syms[right].alive = false;
            let next = syms[pos].next;
            if next != NONE { syms[next as usize].prev = pos_u32; }
            let prev = syms[pos].prev;
            if prev != NONE {
                if let Some(&(rank, new)) = self.merges.get(&pair(syms[prev as usize].id, id)) { queue.push(Reverse((rank, prev, new))); }
            }
            if next != NONE {
                if let Some(&(rank, new)) = self.merges.get(&pair(id, syms[next as usize].id)) { queue.push(Reverse((rank, pos_u32, new))); }
            }
        }
        for s in syms.iter().filter(|s| s.alive) {
            let class = norm[s.start as usize..s.end as usize].chars().map(script).max().unwrap_or(Script::Base);
            counts[class as usize] += 1;
        }
    }
}

static LOADED: Mutex<Option<(Arc<Bpe>, Instant)>> = Mutex::new(None);
static REAPER: AtomicBool = AtomicBool::new(false);

fn idle(entry: &(Arc<Bpe>, Instant), now: Instant) -> bool {
    Arc::strong_count(&entry.0) == 1 && now.duration_since(entry.1) >= IDLE
}

/// The tokenizer, unpacked on first use and kept while it is used. None only if the built-in
/// pack is damaged (a broken build; the unit tests load it).
fn bpe() -> Option<Arc<Bpe>> {
    let mut g = LOADED.lock().unwrap();
    if g.is_none() {
        let started = Instant::now();
        match Bpe::load(PACK) {
            Ok(b) => {
                crate::log::add(format!("tokens: tokenizer ready in {} ms", started.elapsed().as_millis()));
                *g = Some((Arc::new(b), started));
            }
            Err(e) => { crate::log::add(format!("tokens: {e}")); return None; }
        }
        if !REAPER.swap(true, Ordering::SeqCst) {
            std::thread::spawn(|| {
                let mut wait = IDLE;
                loop {
                    std::thread::sleep(wait);
                    let mut g = LOADED.lock().unwrap();
                    if g.as_ref().is_none_or(|entry| idle(entry, Instant::now())) {
                        let expired = g.take();
                        REAPER.store(false, Ordering::SeqCst);
                        drop(g);
                        drop(expired);
                        return;
                    }
                    wait = IDLE.checked_sub(g.as_ref().unwrap().1.elapsed())
                        .filter(|d| !d.is_zero()).unwrap_or(Duration::from_secs(1));
                }
            });
        }
    }
    let (b, used) = g.as_mut()?;
    *used = Instant::now();
    Some(b.clone())
}

/// Unpack the tokenizer ahead of a turn, so counting never waits for it.
pub fn warm() { let _ = bpe(); }

/// The upper estimate for text, preserving whitespace outside the typed composer prompt.
pub fn text(s: &str) -> u64 {
    if s.len() > MAX_BPE_BYTES {
        let end = piece(s.as_bytes());
        return text(&s[..end]).saturating_add(text(&s[end..]));
    }
    if s.is_empty() { return 0; }
    match bpe() {
        Some(b) => {
            let n = upper(b.count(s));
            if let Some((_, last)) = LOADED.lock().unwrap().as_mut() { *last = Instant::now(); }
            n
        }
        None => byte_estimate(s.len() as u64),
    }
}

/// Where a piece of long UTF-8 text ends: after its last line, or between two characters.
fn piece(bytes: &[u8]) -> usize {
    let most = &bytes[..MAX_BPE_BYTES];
    most.iter().rposition(|b| *b == b'\n').map_or_else(|| match std::str::from_utf8(most) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => most.len(),
    }, |at| at + 1)
}

/// A text file of any length, read a piece at a time. One that fills the window is not read further.
fn text_file(mut file: impl std::io::Read) -> std::io::Result<u64> {
    use std::io::Read;
    let (mut held, mut total) = (Vec::new(), 0u64);
    loop {
        file.by_ref().take((MAX_BPE_BYTES - held.len()) as u64).read_to_end(&mut held)?;
        if held.is_empty() || total >= WINDOW { return Ok(total); }
        let rest = if held.len() == MAX_BPE_BYTES { held.split_off(piece(&held)) } else { vec![] };
        total += match std::str::from_utf8(&held) {
            Ok(s) => text(s),
            Err(_) => byte_estimate(held.len() as u64),
        };
        held = rest;
    }
}

pub fn byte_estimate(bytes: u64) -> u64 { bytes.saturating_mul(145).div_ceil(100) }

/// A prompt typed into Gemini's page (it drops carriage returns and leading newlines).
pub fn prompt(s: &str) -> u64 {
    let s = s.trim_start_matches(['\n', '\r']);
    let cleaned;
    let s = if s.contains('\r') { cleaned = s.replace('\r', ""); cleaned.as_str() } else { s };
    text(s) + PER_MESSAGE
}

/// A tool call and the result Gemini gets (the result's JSON is the text of the MCP reply).
pub fn tool_call(args: &Value, result: &Value) -> u64 {
    text(&args.to_string()) + text(&crate::server::model_text(result)) + PER_TOOL_CALL
}

/// Gemini's reply as the app saved it: its text and math source (`s`), with a little for the
/// Markdown around each block. MathML (`m`) is the app's rendering, not Gemini's text.
pub fn reply(blocks: &Value) -> u64 {
    text(&reply_text(blocks)) + PER_MESSAGE
}

/// Reconstruct the saved reply's text without copying display-only metadata.
pub fn reply_text(blocks: &Value) -> String {
    fn walk(v: &Value, out: &mut String) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::String(s) => out.push_str(s),
            Value::Object(o) => {
                let block = o.get("t").and_then(Value::as_str);
                match block {
                    Some("code") => {
                        out.push_str("```");
                        out.push_str(v["lang"].as_str().unwrap_or_default());
                        out.push('\n');
                        walk(&v["s"], out);
                        out.push_str("\n```");
                    }
                    Some("table") => {
                        let rows = o.get("cells").unwrap_or(&v["rows"]);
                        for row in rows.as_array().into_iter().flatten() {
                            out.push('|');
                            for cell in row.as_array().into_iter().flatten() {
                                walk(cell, out);
                                out.push('|');
                            }
                            out.push('\n');
                        }
                    }
                    Some("ul" | "ol") => {
                        for (i, item) in v["items"].as_array().into_iter().flatten().enumerate() {
                            out.push_str(if block == Some("ol") { "1. " } else { "- " });
                            walk(item, out);
                            out.push('\n');
                            walk(&v["subs"][i], out);
                        }
                    }
                    Some("h" | "quote" | "hr" | "math") => {
                        out.push_str(match block {
                            Some("h") => "###### ",
                            Some("quote") => "> ",
                            Some("hr") => "---",
                            _ => "$$",
                        });
                        walk(&v["c"], out);
                        walk(&v["s"], out);
                        walk(&v["blocks"], out);
                        if block == Some("math") { out.push_str("$$"); }
                    }
                    Some(_) => walk(&v["c"], out),
                    None => {
                        let marks = [("b", "**"), ("i", "*"), ("code", "`")];
                        let href = v["href"].as_str();
                        if href.is_some() { out.push('['); }
                        for (key, mark) in marks { if o.contains_key(key) { out.push_str(mark); } }
                        walk(&v["s"], out);
                        for (key, mark) in marks.into_iter().rev() { if o.contains_key(key) { out.push_str(mark); } }
                        if let Some(href) = href { out.push_str("]("); out.push_str(href); out.push(')'); }
                    }
                }
                if block.is_some() { out.push('\n'); }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    walk(blocks, &mut out);
    out
}

/// A file uploaded with a prompt. Reads the file; call off the async runtime.
pub fn file(path: &Path, image: bool, size: u64) -> u64 {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    PER_FILE + if image {
        PER_IMAGE
    } else if ext == "pdf" {
        pdf_pages(path).map_or(WINDOW, |pages| pages.max(1) * PER_PDF_PAGE)
    } else if AUDIO.contains(&ext.as_str()) {
        // Of unknown length, as if recorded at 64 kbit/s; a video below at 512. Most hold more bytes per second.
        seconds(path, false).unwrap_or(size / 8_000 + 1).saturating_mul(AUDIO_PER_SECOND).min(WINDOW)
    } else if VIDEO.contains(&ext.as_str()) {
        seconds(path, true).unwrap_or(size / 64_000 + 1).saturating_mul(VIDEO_PER_SECOND).min(WINDOW)
    } else {
        std::fs::File::open(path).and_then(text_file).unwrap_or(WINDOW)
    }
}

/// A path Windows' file APIs accept: `\\?\C:\x` → `C:\x`, `\\?\UNC\server\x` → `\\server\x`.
#[cfg(windows)]
fn plain(path: &Path) -> windows::core::HSTRING {
    let s = path.to_string_lossy();
    let s = match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    };
    windows::core::HSTRING::from(s)
}

#[cfg(windows)]
fn pdf_pages(path: &Path) -> Option<u64> {
    use windows::{Data::Pdf::PdfDocument, Storage::StorageFile};
    let file = StorageFile::GetFileFromPathAsync(&plain(path)).ok()?.join().ok()?;
    let doc = PdfDocument::LoadFromFileAsync(&file).ok()?.join().ok()?;
    doc.PageCount().ok().map(u64::from)
}

#[cfg(windows)]
fn seconds(path: &Path, video: bool) -> Option<u64> {
    use windows::Storage::StorageFile;
    let props = StorageFile::GetFileFromPathAsync(&plain(path)).ok()?.join().ok()?.Properties().ok()?;
    let ticks = if video {
        props.GetVideoPropertiesAsync().ok()?.join().ok()?.Duration().ok()?.Duration
    } else {
        props.GetMusicPropertiesAsync().ok()?.join().ok()?.Duration().ok()?.Duration
    };
    // 100-nanosecond units.
    (ticks > 0).then(|| (ticks as u64).div_ceil(10_000_000))
}

#[cfg(not(windows))]
fn pdf_pages(_: &Path) -> Option<u64> { None }
#[cfg(not(windows))]
fn seconds(_: &Path, _: bool) -> Option<u64> { None }

/// Estimate older turns once, before installing the loaded store. Full tool results and preambles
/// cannot be recovered. Use saved bytes and reserve a window for attachments of unknown length.
pub fn estimate_legacy(c: &mut crate::store::Chat) {
    let mut user = None;
    for m in &mut c.messages {
        match m.role.as_str() {
            "user" => user = Some(&*m),
            "gemini" => {
                let user = user.take();
                if m.tokens.is_some() { continue; }
                let saved = |m: &crate::store::Message| byte_estimate(serde_json::to_string(m).map_or(0, |s| s.len() as u64));
                let files = user.map_or(0, |u| u.files.iter().map(|f| PER_FILE + if f["image"] == true { PER_IMAGE } else { WINDOW }).sum());
                m.tokens = Some(saved(m) + user.map_or(0, saved) + files);
                m.tokens_estimated = true;
            }
            _ => {}
        }
    }
}

/// Precomputed token count of the Windows `tools::advertised()` so opening a chat never unpacks the
/// 31 MB BPE table just to read a constant. Verified by `tool_list_constant_matches_exact_bpe`.
#[cfg(windows)]
const TOOL_LIST_TOKENS: u64 = 8612;

/// The tool list Gemini gets once per conversation.
fn tool_list() -> u64 {
    #[cfg(windows)]
    return TOOL_LIST_TOKENS;
    // ponytail: other systems offer another list (no screenshot tool, another shell): counted once per
    // start until a port ships and pins its own number.
    #[cfg(not(windows))]
    {
        static COUNT: std::sync::LazyLock<u64> =
            std::sync::LazyLock::new(|| text(&serde_json::json!({ "tools": crate::tools::advertised() }).to_string()));
        *COUNT
    }
}

/// The upper estimate of a chat's Gemini conversation. Reads the tokenizer; call off the async
/// runtime and off the main thread.
pub fn chat(tokens: u64, estimated: bool) -> Value {
    serde_json::json!({ "tokens": conversation(tokens), "window": WINDOW, "unseen": UNSEEN, "estimated": estimated })
}

pub fn conversation(tokens: u64) -> u64 { tokens.saturating_add(UNSEEN + tool_list()) }

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(s: &str) -> u64 { bpe().unwrap().count(s).iter().sum() }

    #[test]
    fn tool_list_constant_matches_exact_bpe() {
        let computed = text(&serde_json::json!({ "tools": crate::tools::advertised() }).to_string());
        assert_eq!(tool_list(), computed, "update TOOL_LIST_TOKENS to {computed}");
    }

    #[test]
    fn counts_exactly_like_gemma_4_on_measured_texts() {
        let rows: Vec<Value> = serde_json::from_str(include_str!("tokens_fixture.json")).unwrap();
        assert!(rows.len() > 50);
        for r in rows {
            assert_eq!(exact(r["text"].as_str().unwrap()), r["gemma"].as_u64().unwrap(), "{}", r["kind"]);
        }
    }

    /// Every text of the 2026-12-04 measurement (a local copy):
    /// PROGRAVITY_TOKEN_DATA=<path to a JSON list of {text, gemma}> cargo test -- --ignored
    #[test]
    #[ignore]
    fn counts_exactly_like_gemma_4_on_every_measured_text() {
        let path = std::env::var("PROGRAVITY_TOKEN_DATA").expect("PROGRAVITY_TOKEN_DATA");
        let rows: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let wrong: Vec<String> = rows.iter().filter_map(|r| {
            let (got, want) = (exact(r["text"].as_str().unwrap()), r["gemma"].as_u64().unwrap());
            (got != want).then(|| format!("{}: {got} instead of {want}", r["kind"]))
        }).collect();
        assert!(wrong.is_empty(), "{} of {} differ: {:?}", wrong.len(), rows.len(), &wrong[..wrong.len().min(10)]);
    }

    #[test]
    fn special_tokens_count_once_and_split_the_text() {
        assert_eq!(exact("<bos>"), 1);
        assert_eq!(exact("a<|image|>b"), exact("a") + 1 + exact("b"));
        // The longest special token wins where two start at the same place.
        assert_eq!(exact("<|image|>"), 1);
        assert_eq!(exact("x<|image|>"), exact("x") + 1);
        assert!(exact("<notspecial>") > 1);
        assert_eq!(exact(""), 0);
        let b = Bpe { special: vec!["<a", "<ab", "<abc<b", "<b"], vocab: HashMap::new(),
            merges: HashMap::new(), bytes: [0; 256], line_independent: true };
        assert_eq!(b.next_special("x<abc<b"), Some((1, 6)), "prefer the longest token at the first match");
        assert_eq!(b.next_special("<ab <abc<b"), Some((0, 3)), "a later longer token cannot displace the first match");
    }

    #[test]
    fn characters_outside_the_vocabulary_fall_back_to_bytes() {
        // Not in Gemma 4's vocabulary: one token per UTF-8 byte (checked with Hugging Face's
        // tokenizer: 4 and 2 byte tokens).
        assert_eq!(exact("\u{F0000}"), 4);
        assert_eq!(exact("\u{0378}"), 2);
    }

    #[test]
    fn scripts_get_their_measured_factor() {
        assert_eq!(script('a'), Script::Base);
        assert_eq!(script('ж'), Script::Base);
        assert_eq!(script('中'), Script::Base);
        assert_eq!(script('😀'), Script::Base);
        assert_eq!(script('ی'), Script::Mid); // Urdu
        assert_eq!(script('क'), Script::Mid); // Devanagari
        assert_eq!(script('ক'), Script::High); // Bengali
        assert_eq!(script('த'), Script::High); // Tamil
        assert_eq!(script('ܐ'), Script::High); // Syriac: not measured
        assert_eq!(upper([100, 0, 0]), 105);
        assert_eq!(upper([0, 100, 0]), 125);
        assert_eq!(upper([0, 0, 100]), 145);
        assert_eq!(upper([1, 0, 0]), 2);
        let english = text("The quick brown fox jumps over the lazy dog.");
        assert!(english >= exact("The quick brown fox jumps over the lazy dog."));
        let urdu = "یار یہ function کام نہیں کر رہا";
        assert!(text(urdu) as f64 >= exact(urdu) as f64 * 1.05);
    }

    #[test]
    fn gemini_cleanup_is_applied_before_counting() {
        assert_eq!(prompt("\n\nline one\r\nline two"), prompt("line one\nline two"));
        assert_eq!(text("\r\n"), upper(bpe().unwrap().count("\r\n")));
        assert!(text("\r\n") > 0);
    }

    #[test]
    fn a_long_text_counts_as_its_pieces_do() {
        let line = "    let total = items.iter().map(|item| item.price * item.count).sum::<u64>(); // für alle\n";
        let long = line.repeat(1_000_000 / line.len());
        let one = text(line) * (long.len() / line.len()) as u64;
        let whole = text(&long);
        assert!(whole <= one + one / 2 && whole >= one / 2, "{whole} against {one}");
        assert!(whole < byte_estimate(long.len() as u64) / 2, "not the estimate by size");
        assert_eq!(text_file(long.as_bytes()).unwrap(), whole, "a file counts the same");
        // No line end to cut at: between two characters.
        let wide = "é".repeat(MAX_BPE_BYTES);
        assert_eq!(text_file(wide.as_bytes()).unwrap(), text(&wide));
        assert!(text_file(std::io::repeat(b'x')).unwrap() >= WINDOW, "an endless one ends at the window");
    }

    #[test]
    fn replies_count_text_and_math_source_but_not_mathml() {
        let with_math = serde_json::json!([{ "t": "p", "c": [{ "s": "x" }, { "s": "a^2", "m": "<math>very long markup</math>" }] }]);
        let plain = serde_json::json!([{ "t": "p", "c": [{ "s": "x" }, { "s": "a^2" }] }]);
        assert_eq!(reply(&with_math), reply(&plain));
        assert!(reply(&plain) > PER_MESSAGE);
        assert_eq!(reply(&serde_json::json!([])), text("") + PER_MESSAGE);
    }

    #[test]
    fn replies_count_one_copy_of_code_and_tables_and_keep_list_boundaries() {
        let plain = serde_json::json!([
            { "t": "code", "lang": "rust", "s": "fn main() {}" },
            { "t": "table", "rows": [["a", "b"]] },
            { "t": "ul", "items": [[{ "s": "one" }], [{ "s": "two" }]] }
        ]);
        let mut rendered = plain.clone();
        rendered[0]["tok"] = serde_json::json!([{ "s": "fn main() {}" }]);
        rendered[1]["cells"] = serde_json::json!([[[{ "s": "a" }], [{ "s": "b" }]]]);
        let source = "```rust\nfn main() {}\n```\n|a|b|\n\n- one\n- two\n\n";
        assert_eq!(reply(&rendered), reply(&plain));
        assert_eq!(reply(&plain), text(source) + PER_MESSAGE);
    }

    #[test]
    fn files_are_counted_by_kind() {
        let dir = crate::agent_files::tests::Fixture::new();
        let txt = dir.0.join("notes.txt");
        std::fs::write(&txt, "hello world").unwrap();
        assert_eq!(file(&txt, false, 11), PER_FILE + text("hello world"));
        assert_eq!(file(&dir.0.join("shot.png"), true, 10_000_000), PER_FILE + PER_IMAGE);
        let bin = dir.0.join("data.bin");
        std::fs::write(&bin, [0u8, 159, 146, 150]).unwrap();
        assert_eq!(file(&bin, false, 4), PER_FILE + byte_estimate(4));
        // Size does not bound the page count of a compressed PDF.
        let pdf = dir.0.join("broken.pdf");
        std::fs::write(&pdf, "not a pdf").unwrap();
        assert_eq!(file(&pdf, false, 250_000), PER_FILE + WINDOW);
    }

    #[cfg(windows)]
    #[test]
    fn pdf_pages_are_read_by_windows() {
        let dir = crate::agent_files::tests::Fixture::new();
        let pdf = dir.0.join("two.pdf");
        std::fs::write(&pdf, two_page_pdf()).unwrap();
        assert_eq!(pdf_pages(&pdf), Some(2));
        assert_eq!(pdf_pages(&pdf.canonicalize().unwrap()), Some(2), "verbatim paths work too");
        assert_eq!(file(&pdf, false, 1), PER_FILE + 2 * PER_PDF_PAGE);
    }

    /// A minimal valid two-page PDF with a correct cross-reference table.
    fn two_page_pdf() -> Vec<u8> {
        let objs = ["<< /Type /Catalog /Pages 2 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>"];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![];
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for o in offsets { out.extend(format!("{o:010} 00000 n \n").bytes()); }
        out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
        out
    }

    #[test]
    fn a_chat_adds_its_counted_turns_and_estimates_older_ones() {
        let chat = |messages: Value, trimmed: u64| -> crate::store::Chat {
            serde_json::from_value(serde_json::json!({ "id": "c", "project": "p", "title": "t", "updated": 0,
                "messages": messages, "tokens_trimmed": trimmed })).unwrap()
        };
        let base = UNSEEN + tool_list();
        let counted = chat(serde_json::json!([{ "role": "user", "text": "hi" }, { "role": "gemini", "tokens": 500 }]), 7);
        assert_eq!(chat_json(counted.tokens_trimmed + counted.messages[1].tokens.unwrap(), false), (base + 507, false));
        let old = serde_json::json!([{ "role": "user", "text": "hi", "files": [{ "name": "long.pdf" }] },
            { "role": "gemini", "blocks": [{ "t": "p", "c": [{ "s": "hello" }] }] }]);
        let mut c = chat(old, 0);
        estimate_legacy(&mut c);
        let estimate = c.messages[1].tokens.unwrap();
        assert!(estimate > WINDOW && c.messages[1].tokens_estimated);
        estimate_legacy(&mut c);
        assert_eq!(c.messages[1].tokens, Some(estimate), "migration is idempotent");
    }

    fn chat_json(tokens: u64, estimated: bool) -> (u64, bool) {
        let v = chat(tokens, estimated);
        assert_eq!((v["window"].as_u64(), v["unseen"].as_u64()), (Some(WINDOW), Some(UNSEEN)));
        (v["tokens"].as_u64().unwrap(), v["estimated"].as_bool().unwrap())
    }

    #[test]
    fn only_idle_tokenizers_can_be_evicted() {
        let b = bpe().unwrap();
        let used = Instant::now();
        let entry = (Arc::new(Bpe {
            vocab: HashMap::new(), merges: HashMap::new(), bytes: b.bytes, special: vec![], line_independent: true,
        }), used);
        assert!(!idle(&entry, used + IDLE - Duration::from_secs(1)));
        let active = Arc::clone(&entry.0);
        assert!(!idle(&entry, used + IDLE));
        drop(active);
        assert!(idle(&entry, used + IDLE));
    }
}
