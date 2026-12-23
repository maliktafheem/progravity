// Pure VT/ANSI output parser and interactive key encoder for the integrated Windows ConPTY terminal.

export type TermTone = 'bad' | 'ok' | 'auto' | 'accent' | 'plan' | 'muted' | 'text';

export interface TermSpan {
  text: string;
  tone?: TermTone;
  bold?: boolean;
  dim?: boolean;
  underline?: boolean;
}

interface Style {
  tone?: TermTone;
  bold?: boolean;
  dim?: boolean;
  underline?: boolean;
}

const SGR_TONE: Record<number, TermTone> = {
  31: 'bad', 91: 'bad',
  32: 'ok', 92: 'ok',
  33: 'auto', 93: 'auto',
  34: 'accent', 94: 'accent',
  35: 'accent', 95: 'accent',
  36: 'plan', 96: 'plan',
  90: 'muted',
  37: 'text', 97: 'text',
};

function applySgr(style: Style, params: string): Style {
  const next: Style = { ...style };
  const codes = params === '' ? [0] : params.split(';').map(n => Number.parseInt(n, 10));
  for (let i = 0; i < codes.length; i++) {
    const c = codes[i];
    if (Number.isNaN(c) || c === 0) {
      delete next.tone; delete next.bold; delete next.dim; delete next.underline;
    } else if (c === 1) next.bold = true;
    else if (c === 2) next.dim = true;
    else if (c === 4) next.underline = true;
    else if (c === 22) { delete next.bold; delete next.dim; }
    else if (c === 24) delete next.underline;
    else if (c === 39) delete next.tone;
    else if (c === 38 || c === 48) {
      // Skip extended 256-color (38;5;n) or truecolor (38;2;r;g;b) arguments cleanly.
      if (codes[i + 1] === 5) i += 2;
      else if (codes[i + 1] === 2) i += 4;
    } else if (SGR_TONE[c]) {
      next.tone = SGR_TONE[c];
    }
  }
  return next;
}

const sameStyle = (a: Style, b: Style) =>
  a.tone === b.tone && !!a.bold === !!b.bold && !!a.dim === !!b.dim && !!a.underline === !!b.underline;

type Cell = { ch: string; style: Style; pad?: true };
/** A screen line; `spans` is what it draws, until it is written to again. */
type Row = { cells: Cell[]; spans?: TermSpan[] };

/** Parses raw ConPTY output into styled lines, with a cursor: PowerShell redraws the typed line on every
 *  key by moving the cursor back (CUB, CHA or CUP) and writing it again, so moves, erases (K, J, X),
 *  deletes (P) and inserts (@) must land where the cursor is (2026-12-14: "whoami" showed as
 *  "whwhowhoawhoamwhoami"). `rows` is the terminal's height, for absolute rows (CUP, VPA). */
export const parseTerminalOutput = (raw: string, rows = 24): TermSpan[][] => terminalScreen(rows)(raw);

/** The same for a buffer that grows: only what is new is parsed, and a line that did not change keeps its
 *  identity, so it is not drawn again. */
export function terminalReader() {
  let seen = '', height = 0, write = terminalScreen(0);
  return (raw: string, rows: number): TermSpan[][] => {
    if (rows !== height || !raw.startsWith(seen)) { write = terminalScreen(rows); seen = ''; height = rows; }
    const lines = write(raw.slice(seen.length));
    seen = raw;
    return lines;
  };
}

/** An escape sequence that the output ends in the middle of: it waits for the rest. */
const UNFINISHED = /\x1b(?:\[[^@-~]{0,64}|\][^\x07\x1b]{0,4096}\x1b?|[()])?$/;

/** A screen that takes output piece by piece and answers with all its lines. */
function terminalScreen(rows: number): (output: string) => TermSpan[][] {
  let grid: Row[] = [{ cells: [] }];
  let style: Style = {};
  let r = 0, c = 0, top = 0;
  let rest = '';
  const blank = (): Cell => ({ ch: ' ', style: {}, pad: true });
  const reach = () => { while (grid.length <= r) grid.push({ cells: [] }); };
  const row = () => {
    reach();
    grid[r].spans = undefined;
    return grid[r].cells;
  };
  const pad = (line: Cell[], to: number) => { while (line.length < to) line.push(blank()); };
  const down = (n: number) => {
    r += n;
    if (r - top >= rows) top = r - rows + 1;
  };

  return output => {
    const raw = rest + output;
    rest = UNFINISHED.exec(raw)?.[0] ?? '';
    // Strip OSC sequences (\x1b]...\x07 or \x1b]...\x1b\\) and character-set selections.
    const cleaned = raw.slice(0, raw.length - rest.length)
      .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '')
      .replace(/\x1b[()][0-9A-Za-z]/g, '');

    let i = 0;
    while (i < cleaned.length) {
      const ch = cleaned[i];
      if (ch === '\x1b' && cleaned[i + 1] === '[') {
        let j = i + 2;
        while (j < cleaned.length && !/[@-~]/.test(cleaned[j])) j++;
        if (j >= cleaned.length) break;
        const params = cleaned.slice(i + 2, j);
        const cmd = cleaned[j];
        i = j + 1;
        if (cmd === 'm') { style = applySgr(style, params); continue; }
        if (/^[?>=]/.test(params)) continue; // private modes: cursor shown or hidden, and the like
        const nums = params.split(';').map(n => Number.parseInt(n, 10));
        const n = Number.isNaN(nums[0]) || nums[0] === 0 ? 1 : nums[0];
        const at = nums[0] || 0; // erase modes default to 0
        const line = row();
        switch (cmd) {
          case 'A': r = Math.max(top, r - n); break;
          case 'B': down(n); break;
          case 'C': c += n; break;
          case 'D': c = Math.max(0, c - n); break;
          case 'E': down(n); c = 0; break;
          case 'F': r = Math.max(top, r - n); c = 0; break;
          case 'G': c = n - 1; break;
          case 'd': r = top + n - 1; break;
          case 'H': case 'f': r = top + n - 1; c = (Number.isNaN(nums[1]) || !nums[1] ? 1 : nums[1]) - 1; break;
          case 'K':
            if (at === 0) line.length = Math.min(line.length, c);
            else if (at === 1) { pad(line, c + 1); for (let k = 0; k <= c; k++) line[k] = blank(); }
            else line.length = 0;
            break;
          case 'J':
            if (at === 2 || at === 3) { grid = [{ cells: [] }]; r = c = top = 0; }
            else if (at === 0) { line.length = Math.min(line.length, c); grid.length = Math.min(grid.length, r + 1); }
            break;
          case 'X': for (let k = c; k < Math.min(line.length, c + n); k++) line[k] = blank(); break;
          case 'P': line.splice(c, n); break;
          case '@': if (c < line.length) line.splice(c, 0, ...Array.from({ length: n }, blank)); break;
        }
        continue;
      }
      i += 1;
      if (ch === '\r') { c = 0; continue; }
      if (ch === '\n') { down(1); continue; }
      if (ch === '\x08') { c = Math.max(0, c - 1); continue; }
      if (ch === '\x07' || ch === '\x1b') continue;
      if (ch === '\t') { c = (Math.floor(c / 8) + 1) * 8; continue; }
      const line = row();
      pad(line, c);
      line[c] = { ch, style };
      c += 1;
    }
    reach(); // the cursor's line exists, even when empty
    return grid.map(line => (line.spans ??= spansOf(line.cells)));
  };
}

function spansOf(line: Cell[]): TermSpan[] {
  // Blanks the parser padded in or erased to are not output at the end of a line.
  let end = line.length;
  while (end > 0 && line[end - 1].pad) end--;
  const spans: TermSpan[] = [];
  for (const cell of line.slice(0, end)) {
    const last = spans[spans.length - 1];
    if (last && sameStyle(last, cell.style)) last.text += cell.ch;
    else spans.push({ text: cell.ch, ...cell.style });
  }
  return spans;
}

/** How much output the pane keeps, in characters. */
const KEEP = 128 * 1024;
/** `buffer` with new output. When it is full a quarter goes at once, so that most output only adds to what
 *  is on screen, and from the start of a line, so that no cut escape sequence shows. */
export function appendOutput(buffer: string, output: string): string {
  const all = buffer + output;
  if (all.length <= KEEP) return all;
  const from = all.length - KEEP * 0.75;
  const line = all.indexOf('\n', from);
  return all.slice(line < 0 || line - from > 2000 ? from : line + 1);
}

/** A session's first state with the output that reached the window before it: what the state already ends with
 *  is not added twice. */
export function withEarly(buffer: string, early: string): string {
  let k = Math.min(buffer.length, early.length);
  while (k && !buffer.endsWith(early.slice(0, k))) k--;
  return appendOutput(buffer, early.slice(k));
}

export interface KeyEventLike {
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey?: boolean;
}

/** Encodes a DOM keyboard event into a ConPTY input byte string, or null if handled by the browser/app. */
export function encodeTerminalKey(e: KeyEventLike, hasSelection = false): string | null {
  if (e.metaKey) return null;
  if (e.ctrlKey && !e.altKey) {
    const k = e.key.toLowerCase();
    if (k === 'c') return hasSelection ? null : '\x03';
    if (k === 'd') return '\x04';
    if (k === 'l') return '\x0c';
    if (k === 'z') return '\x1a';
    return null;
  }
  if (e.altKey) return null;
  switch (e.key) {
    case 'Enter': return '\r';
    case 'Backspace': return '\x7f';
    case 'Tab': return '\t';
    case 'Escape': return '\x1b';
    case 'ArrowUp': return '\x1b[A';
    case 'ArrowDown': return '\x1b[B';
    case 'ArrowRight': return '\x1b[C';
    case 'ArrowLeft': return '\x1b[D';
    case 'Home': return '\x1b[H';
    case 'End': return '\x1b[F';
    case 'Delete': return '\x1b[3~';
    default:
      return e.key.length === 1 ? e.key : null;
  }
}

/** The shell's output as plain lines (no colours), without blank lines at the end. */
export function terminalText(raw: string): string[] {
  const lines = parseTerminalOutput(raw).map(row => row.map(s => s.text).join('').replace(/\s+$/, ''));
  while (lines.length && !lines[lines.length - 1]) lines.pop();
  return lines;
}

/** A bare shell prompt as its last line ("PS C:\app>", "C:\app>", "~/app $"): the shell waits for a
 *  command. A guess from the output, used only when the core cannot say whether a command runs. */
const PROMPT = /^(PS [^\n]*>|[A-Za-z]:\\[^\n]*>|[\w.@~:/\\-]+ ?[$#])$/;
export function atPrompt(lines: string[]): boolean {
  const last = lines[lines.length - 1]?.trim();
  return !!last && PROMPT.test(last);
}

/** Whether closing the terminal should ask first. The core's answer from the shell's job (`true` when the
 *  shell started a program that still runs) wins; only when the core cannot tell (`null`: not Windows, or
 *  the query failed) does the guess from the output decide. */
export function commandRunning(core: boolean | null, raw: string): boolean {
  return core ?? !atPrompt(terminalText(raw));
}

/** "Mention output": the pane's recent output as a part of the next message, newest lines kept, the bare
 *  prompt at the end left out. Null when there is nothing to mention. */
export function mentionOutput(raw: string, max = { lines: 80, chars: 6000 }): string | null {
  let lines = terminalText(raw);
  if (atPrompt(lines)) lines = lines.slice(0, -1);
  while (lines.length && !lines[0].trim()) lines.shift();
  while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
  if (!lines.length) return null;
  let cut = lines.length > max.lines;
  let kept = lines.slice(-max.lines);
  while (kept.length > 1 && kept.join('\n').length > max.chars) { kept = kept.slice(1); cut = true; }
  let body = kept.join('\n');
  if (body.length > max.chars) { body = body.slice(-max.chars); cut = true; }
  const ticks = Math.max(3, ...[...body.matchAll(/`+/g)].map(m => m[0].length + 1));
  const fence = '`'.repeat(ticks);
  const head = cut ? `Output from the project terminal (last ${kept.length} lines):` : 'Output from the project terminal:';
  return `${head}\n${fence}text\n${body}\n${fence}`;
}
