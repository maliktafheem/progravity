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

/** Parses raw ConPTY output (with ANSI/VT escapes, CR overwrites, BS erases, and 2J clears) into styled lines. */
export function parseTerminalOutput(raw: string): TermSpan[][] {
  // Strip OSC sequences (\x1b]...\x07 or \x1b]...\x1b\\) and single-char ESC sequences cleanly.
  const cleaned = raw
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '')
    .replace(/\x1b[()][0-9A-Za-z]/g, '');

  let lines: TermSpan[][] = [[]];
  let style: Style = {};

  const pushChar = (ch: string) => {
    const row = lines[lines.length - 1];
    const last = row[row.length - 1];
    if (last && sameStyle(last, style)) last.text += ch;
    else row.push({ text: ch, ...style });
  };

  const backspace = () => {
    const row = lines[lines.length - 1];
    const last = row[row.length - 1];
    if (!last) return;
    if (last.text.length > 1) last.text = last.text.slice(0, -1);
    else row.pop();
  };

  let i = 0;
  while (i < cleaned.length) {
    const ch = cleaned[i];
    if (ch === '\x1b' && cleaned[i + 1] === '[') {
      let j = i + 2;
      while (j < cleaned.length && !/[@-~]/.test(cleaned[j])) j++;
      if (j < cleaned.length) {
        const params = cleaned.slice(i + 2, j);
        const cmd = cleaned[j];
        if (cmd === 'm') {
          style = applySgr(style, params);
        } else if (cmd === 'J' && (params === '2' || params === '3')) {
          lines = [[]];
        } else if (cmd === 'K') {
          // Erase to end of line: keep current prefix as-is.
        }
        i = j + 1;
        continue;
      }
      break;
    }
    if (ch === '\r') {
      if (cleaned[i + 1] === '\n') {
        lines.push([]);
        i += 2;
      } else {
        // Carriage return rewrites the current line (progress bars, prompts).
        lines[lines.length - 1] = [];
        i += 1;
      }
      continue;
    }
    if (ch === '\n') {
      lines.push([]);
      i += 1;
      continue;
    }
    if (ch === '\x08') {
      backspace();
      i += 1;
      continue;
    }
    if (ch === '\x07') {
      i += 1;
      continue;
    }
    pushChar(ch);
    i += 1;
  }

  return lines;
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
