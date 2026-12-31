use super::terminal_safe;
use std::collections::VecDeque;

const MAX_PROMPT: usize = 32 * 1024;
const MAX_HISTORY: usize = 80;
const MAX_ENTRIES: usize = 200;
const MAX_TRANSCRIPT: usize = 512 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Key {
    Char(char), Left, Right, Up, Down, Home, End, PageUp, PageDown,
    Backspace, Delete, Enter, Cancel, Escape, Paste(bool), Resize(u16, u16),
}

impl Key {
    pub(super) fn character(ch: char) -> Option<Self> {
        match ch {
            '\u{3}' => Some(Self::Cancel),
            '\u{8}' | '\u{7f}' => Some(Self::Backspace),
            '\r' | '\n' => Some(Self::Enter),
            '\u{1b}' => Some(Self::Escape),
            ch if !ch.is_control() => Some(Self::Char(ch)),
            _ => None,
        }
    }

    // Windows sends native key records. Virtual-terminal escape sequences are
    // also accepted when the console delivers their characters individually.
    fn csi(input: &str) -> Option<Self> {
        match input {
            "[A" | "OA" => Some(Self::Up),
            "[B" | "OB" => Some(Self::Down),
            "[C" | "OC" => Some(Self::Right),
            "[D" | "OD" => Some(Self::Left),
            "[H" | "[1~" | "OH" => Some(Self::Home),
            "[F" | "[4~" | "OF" => Some(Self::End),
            "[3~" => Some(Self::Delete),
            "[5~" => Some(Self::PageUp),
            "[6~" => Some(Self::PageDown),
            "[200~" => Some(Self::Paste(true)),
            "[201~" => Some(Self::Paste(false)),
            _ => {
                let (rows, cols) = input.strip_prefix("[8;")?.strip_suffix('t')?.split_once(';')?;
                Some(Self::Resize(cols.parse().ok()?, rows.parse().ok()?))
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Decoder(Option<String>);

impl Decoder {
    pub(super) fn push(&mut self, unit: char) -> Option<Key> {
        match self.0.as_mut() {
            None if unit == '\u{1b}' => { self.0 = Some(String::new()); None }
            None => Key::character(unit),
            Some(seq) if seq.is_empty() && !matches!(unit, '[' | 'O') => {
                self.0 = None;
                Key::character(unit)
            }
            Some(seq) => {
                seq.push(unit);
                if seq.len() == 1 || (seq.len() < 24 && !unit.is_ascii_alphabetic() && unit != '~') { return None; }
                let key = Key::csi(seq);
                self.0 = None;
                key
            }
        }
    }

    pub(super) fn flush_escape(&mut self) -> Option<Key> {
        self.0.take().filter(String::is_empty).map(|_| Key::Escape)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Send(String), Projects(Option<String>), Chats(Option<String>), New,
    Approve(u64, bool), Stop, Quit, Notice(&'static str),
}

fn submit(text: String) -> Option<Action> {
    let text = text.trim();
    if text.is_empty() { return None; }
    if text.starts_with('/') {
        let (command, value) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let value = value.trim();
        let selection = || (!value.is_empty()).then(|| value.to_owned());
        match command {
            "/projects" => return Some(Action::Projects(selection())),
            "/chats" => return Some(Action::Chats(selection())),
            "/new" => return Some(Action::New),
            "/stop" => return Some(Action::Stop),
            "/quit" => return Some(Action::Quit),
            "/mode" => return Some(Action::Notice("Choose /mode plan, ask, accept_edits, or auto.")),
            _ => {}
        }
    }
    Some(Action::Send(text.into()))
}

pub(super) struct State {
    pub connection: String,
    pub project: String,
    pub title: String,
    pub mode: String,
    pub model: String,
    pub active: bool,
    pub approval: Option<(u64, String)>,
    pub reply: String,
    pub viewport: (u16, u16),
    entries: VecDeque<String>,
    entry_bytes: usize,
    input: Vec<char>,
    input_bytes: usize,
    cursor: usize,
    history: VecDeque<String>,
    history_index: Option<usize>,
    draft: String,
    scroll: usize,
    /// The terminal pastes: a line end is part of the text, and no letter answers a question.
    pasting: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            connection: "Connecting".into(), project: "Choose /projects".into(), title: "New chat".into(),
            mode: "plan".into(), model: "Default".into(), active: false, approval: None, reply: String::new(),
            viewport: (80, 24), entries: VecDeque::new(), entry_bytes: 0, input: Vec::new(), input_bytes: 0, cursor: 0,
            history: VecDeque::new(), history_index: None, draft: String::new(), scroll: 0, pasting: false,
        }
    }
}

impl State {
    pub(super) fn push(&mut self, text: String) {
        let text = terminal_safe(&text[..text.floor_char_boundary(text.len().min(MAX_TRANSCRIPT))]);
        while self.entries.len() >= MAX_ENTRIES || self.entry_bytes + text.len() > MAX_TRANSCRIPT {
            let Some(removed) = self.entries.pop_front() else { break };
            self.entry_bytes -= removed.len();
        }
        self.entry_bytes += text.len();
        self.entries.push_back(text);
    }

    pub(super) fn clear_chat(&mut self) {
        self.entries.clear();
        self.entry_bytes = 0;
        self.reply.clear();
        self.approval = None;
        self.scroll = 0;
    }

    pub(super) fn finish_turn(&mut self) {
        let reply = std::mem::take(&mut self.reply);
        if !reply.is_empty() { self.push(format!("Gemini  {reply}")); }
        self.approval = None;
        self.active = false;
    }

    fn history(&mut self, older: bool) {
        let len = self.history.len();
        if len == 0 { return; }
        let index = match (older, self.history_index) {
            (true, None) => {
                self.draft = self.input.iter().collect();
                Some(len - 1)
            }
            (true, Some(index)) => Some(index.saturating_sub(1)),
            (false, Some(index)) if index + 1 < len => Some(index + 1),
            _ => None,
        };
        if self.history_index.is_none() && index.is_none() { return; }
        self.history_index = index;
        let entry = index.map_or(&self.draft, |index| &self.history[index]);
        self.input = entry.chars().collect();
        self.input_bytes = entry.len();
        self.cursor = self.input.len();
    }

    pub(super) fn key(&mut self, key: Key) -> Option<Action> {
        match if self.pasting && key == Key::Enter { Key::Char('\n') } else { key } {
            Key::Paste(on) => self.pasting = on,
            Key::Char(ch @ ('a' | 'd')) if !self.pasting && self.input.is_empty() && self.approval.is_some() => {
                return self.approval.as_ref().map(|(id, _)| Action::Approve(*id, ch == 'a'));
            }
            Key::Char(ch) => {
                if self.input_bytes + ch.len_utf8() <= MAX_PROMPT {
                    self.input.insert(self.cursor, ch);
                    self.input_bytes += ch.len_utf8();
                    self.cursor += 1;
                }
            }
            Key::Left => self.cursor = self.cursor.saturating_sub(1),
            Key::Right => self.cursor = (self.cursor + 1).min(self.input.len()),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.input.len(),
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.input_bytes -= self.input.remove(self.cursor).len_utf8();
            }
            Key::Delete if self.cursor < self.input.len() => {
                self.input_bytes -= self.input.remove(self.cursor).len_utf8();
            }
            Key::Up => self.history(true),
            Key::Down => self.history(false),
            Key::PageUp => {
                let (width, rows) = self.layout();
                let max = self.lines(width).len().saturating_sub(rows);
                self.scroll = (self.scroll + rows.max(1)).min(max);
            }
            Key::PageDown => self.scroll = self.scroll.saturating_sub(self.layout().1.max(1)),
            Key::Resize(cols, rows) => self.viewport = (cols.max(1), rows.max(1)),
            Key::Cancel => return Some(if self.active { Action::Stop } else { Action::Quit }),
            Key::Escape if !self.input.is_empty() => {
                self.input.clear();
                self.input_bytes = 0;
                self.cursor = 0;
                self.history_index = None;
            }
            Key::Escape => return Some(if self.active { Action::Stop } else { Action::Quit }),
            Key::Enter => {
                let text: String = self.input.drain(..).collect();
                self.input_bytes = 0;
                self.cursor = 0;
                self.history_index = None;
                self.draft.clear();
                if !text.trim().is_empty() && self.history.back() != Some(&text) {
                    if self.history.len() == MAX_HISTORY { self.history.pop_front(); }
                    self.history.push_back(text.clone());
                }
                if let Some(mode) = text.trim().strip_prefix("/mode ").map(str::trim)
                    .filter(|mode| matches!(*mode, "plan" | "ask" | "accept_edits" | "auto"))
                {
                    self.mode = mode.into();
                    return None;
                }
                return submit(text);
            }
            _ => {}
        }
        None
    }

    fn layout(&self) -> (usize, usize) {
        let (cols, rows) = self.viewport;
        (usize::from(cols).saturating_sub(1).max(1), usize::from(rows).saturating_sub(4))
    }

    fn lines(&self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for entry in &self.entries { lines.extend(wrap(entry, width)); }
        if !self.reply.is_empty() { lines.extend(wrap(&format!("Gemini  {}", terminal_safe(&self.reply)), width)); }
        lines
    }

    pub(super) fn render(&self) -> String {
        let (width, body_rows) = self.layout();
        let (cols, rows) = self.viewport;
        let topline = terminal_safe(&format!("Progravity  {}  /  {}  /  {}  /  {}  /  {}",
            self.connection, self.project, self.title, self.mode, self.model));
        let lines = self.lines(width);
        let end = lines.len().saturating_sub(self.scroll.min(lines.len().saturating_sub(body_rows)));
        let body = &lines[end.saturating_sub(body_rows)..end];
        let banner = if let Some((_, ask)) = &self.approval {
            format!("[a] Allow  [d] Deny   {}", terminal_safe(ask))
        } else if self.active {
            "Waiting for Gemini   /stop or Ctrl+C to cancel".into()
        } else {
            "/projects  /chats  /new  /mode  /quit  ·  PgUp/PgDn".into()
        };
        let mut screen = String::from("\x1b[?25l\x1b[2J\x1b[H");
        screen.push_str("\x1b[1;36m");
        screen.push_str(&take_cells(&topline, width));
        screen.push_str("\x1b[0m");
        if rows > 1 { screen.push_str("\r\n"); }
        for line in body { screen.push_str(line); screen.push_str("\r\n"); }
        for _ in body.len()..body_rows { screen.push_str("\r\n"); }
        if rows >= 3 {
            screen.push_str("\x1b[33m");
            screen.push_str(&take_cells(&banner.replace('\n', " "), width));
            screen.push_str("\x1b[0m\r\n");
        }
        let prefix = if cols >= 4 { "> " } else { "" };
        let room = width.saturating_sub(prefix.len()).max(1);
        let mut start = self.cursor;
        let mut left = 0;
        while start > 0 {
            let next = left + cells(self.input[start - 1]);
            if next >= room { break; }
            start -= 1;
            left = next;
        }
        let input: String = self.input[start..].iter().map(|c| if *c == '\n' { '↵' } else { *c }).collect();
        if rows > 1 { screen.push_str(prefix); screen.push_str(&take_cells(&input, room)); }
        let row = (body_rows + 3).min(usize::from(rows)).max(1);
        let col = (prefix.len() + left + 1).min(usize::from(cols));
        screen.push_str(&format!("\x1b[{row};{col}H\x1b[?25h"));
        screen
    }
}

fn cells(ch: char) -> usize {
    match ch as u32 {
        0x0300..=0x036f | 0xfe00..=0xfe0f | 0x200d => 0,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff
        | 0xff01..=0xff60 | 0x1f300..=0x1faff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

fn take_cells(text: &str, width: usize) -> String {
    let mut used = 0;
    text.chars().take_while(|&ch| {
        if matches!(ch, '\n' | '\r') { return false; }
        used += cells(ch);
        used <= width
    }).collect()
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        let mut used = 0;
        for mut ch in line.chars() {
            if ch == '\t' { ch = ' '; }
            let mut size = cells(ch);
            if size > width { ch = '�'; size = 1; }
            if used + size > width {
                lines.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(ch);
            used += size;
        }
        lines.push(row);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_vt_keys_and_resize() {
        let mut decoder = Decoder::default();
        let input: Vec<_> = "\x1b[A\x1b[B\x1b[C\x1b[D\x08\x03\r\x1b[8;40;120t".chars()
            .filter_map(|c| decoder.push(c)).collect();
        assert_eq!(input, [Key::Up, Key::Down, Key::Right, Key::Left, Key::Backspace, Key::Cancel, Key::Enter, Key::Resize(120, 40)]);
        assert_eq!(decoder.push('\x1b'), None);
        assert_eq!(decoder.flush_escape(), Some(Key::Escape));
    }

    #[test]
    fn handles_composer_history_commands_and_approvals() {
        let mut state = State::default();
        for c in "/mode ask".chars() { assert_eq!(state.key(Key::Char(c)), None); }
        assert_eq!(state.key(Key::Enter), None);
        assert_eq!(state.mode, "ask");
        for c in "acd".chars() { state.key(Key::Char(c)); }
        state.key(Key::Left);
        state.key(Key::Backspace);
        state.key(Key::Char('b'));
        assert_eq!(state.key(Key::Enter), Some(Action::Send("abd".into())));
        state.key(Key::Up);
        assert_eq!(state.key(Key::Enter), Some(Action::Send("abd".into())));
        assert_eq!(submit("/chats id".into()), Some(Action::Chats(Some("id".into()))));
        state.active = true;
        state.approval = Some((9, "write_file".into()));
        assert!(state.render().contains("[a] Allow  [d] Deny"));
        assert_eq!(state.key(Key::Char('d')), Some(Action::Approve(9, false)));
        assert_eq!(state.key(Key::Cancel), Some(Action::Stop));
        state.finish_turn();
        assert_eq!(state.key(Key::Cancel), Some(Action::Quit));
    }

    #[test]
    fn a_paste_of_several_lines_is_one_message() {
        let (mut decoder, mut state) = (Decoder::default(), State::default());
        state.approval = Some((9, "write_file".into()));
        let sent: Vec<_> = "\x1b[200~a one\rtwo\x1b[201~\r".chars().filter_map(|c| decoder.push(c)).filter_map(|key| state.key(key)).collect();
        assert_eq!(sent, [Action::Send("a one\ntwo".into())]);
    }

    #[test]
    fn wraps_and_scrolls_the_viewport_without_replaying_control_codes() {
        assert_eq!(wrap("abc界z\nlast", 4), ["abc", "界z", "last"]);
        let mut state = State { viewport: (24, 7), ..State::default() };
        for i in 0..8 { state.push(format!("ENTRY{i}\x1b")); }
        assert!(state.render().contains("ENTRY7"));
        state.key(Key::PageUp);
        let older = state.render();
        assert!(older.contains("ENTRY3"));
        assert!(!older.contains("ENTRY7"));
        state.key(Key::PageDown);
        assert!(state.render().contains("ENTRY7"));
    }
}
