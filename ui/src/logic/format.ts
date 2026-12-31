// Pure text, time, markdown, search normalization, and UI formatting helpers.
import type { BinEntry, Block, Inline, StoragePartId, QueueSnapshot, StorageReport, Usage } from '../tauri';

/** A URL as host and path, without the scheme ("example.com/docs/a"). */
export const shortUrl = (u: string) => u.replace(/^https?:\/\//i, '').replace(/\/$/, '');

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
export const fileName = (p: unknown) => (typeof p === 'string' ? p.split(/[\\/]/).pop() || p : '');
export const lowerFirst = (s: string) => (/^(?!Gemini|Progravity|Google|Windows)[A-Z][a-z]/.test(s) ? s[0].toLowerCase() + s.slice(1) : s);

// ---------- composer ----------
/** Whether Enter (with these modifiers) sends: Ctrl+Enter always, plain Enter unless turned off.
 *  Shift+Enter and Alt+Enter never do. */
export function enterSends(k: { ctrl: boolean; shift: boolean; alt: boolean }, enterOn: boolean): boolean {
  return !k.alt && (k.ctrl || (enterOn && !k.shift));
}

/** The combination a key press makes, as the core writes it (ask.rs), or null for a modifier alone. `keyCode` is the one
 *  value that names the key whatever Ctrl and Alt make of it on this keyboard. */
export function comboOf(e: { ctrlKey: boolean; altKey: boolean; shiftKey: boolean; keyCode: number }): string | null {
  const k = e.keyCode;
  if ([16, 17, 18, 91, 92].includes(k)) return null;
  const key = k === 32 ? 'Space' : k >= 112 && k <= 123 ? `F${k - 111}` : (k >= 48 && k <= 57) || (k >= 65 && k <= 90) ? String.fromCharCode(k) : '?';
  return [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', key].filter(Boolean).join('+');
}

/** A file size as Windows shows it (1 KB = 1024 bytes): "820 bytes", "182 KB", "3.4 MB", "1.2 GB". */
/** A token count as the context ring says it: 940, 8.5K, 412K, 1M, 1.2M. */
export function tokenCount(n: number): string {
  const short = (v: number, unit: string) => `${v < 10 ? Number(v.toFixed(1)) : Math.round(v)}${unit}`;
  if (n < 1000) return String(n);
  // Gemini's window (1,048,576) reads as 1M, as Google writes it.
  return n < 999_500 ? short(n / 1000, 'K') : short(n / 1_000_000, 'M');
}

export function fileSize(n: number): string {
  if (n < 1024) return `${n} bytes`;
  const units = ['KB', 'MB', 'GB'];
  let v = n / 1024, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v < 10 && i > 0 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

/** A code span in a reply that names a project file ("src/a.ts", "README.md:12"): the path to open,
 *  or null. Relative paths with an extension only; the panel says so if the file is not there. */
export function filePath(s: string): string | null {
  const m = /^(?:\.[\\/])?((?:[\w@.-]+[\\/])*[\w@-][\w@.-]*\.[a-z][a-z0-9]{0,7})(?::\d+(?:[:–-]\d+)?)?$/i.exec(s.trim());
  if (!m || s.length > 240 || /^\d|\.\./.test(m[1])) return null;
  return m[1].replace(/\\/g, '/');
}

/** The label on a file chip: its extension ("PDF"), or "File" without one. */
export function fileKind(name: string): string {
  const m = /\.([a-z0-9]{1,5})$/i.exec(name);
  return m ? m[1].toUpperCase() : 'File';
}

/** Paste attaches files only when the clipboard holds no text: Office and browsers put a picture of
 *  a copied selection next to its text, and the text is what was meant. */
export function pasteAttaches(types: readonly string[], files: number): boolean {
  return files > 0 && !types.includes('text/plain');
}


/** How long ago a chat changed, short: "now", "5m", "3h", "2d", "6w", then the date. */
export function age(updated: number, now: number): string {
  const m = Math.floor((now - updated) / 60_000);
  if (m < 1) return 'now';
  if (m < 60) return `${m}m`;
  if (m < 24 * 60) return `${Math.floor(m / 60)}h`;
  const d = Math.floor(m / (24 * 60));
  if (d < 7) return `${d}d`;
  if (d < 8 * 7) return `${Math.floor(d / 7)}w`;
  return new Date(updated).toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
}

// ---------- usage ----------
export const hasUsage = (u: Usage | null | undefined): u is Usage & { current: { used: number } } => (u?.current?.used ?? -1) >= 0;
export function resetText(resets: string | null | undefined): string | null {
  if (!resets) return null;
  return `Resets ${/^\d{1,2}:\d{2}/.test(resets) ? 'at' : 'on'} ${resets}`;
}

/** A set length of time, rounded to its largest unit ("90 s", "5 min", "2 h"). */
export function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  return s < 1 ? `${ms} ms` : s < 120 ? `${s} s` : s < 7200 ? `${Math.round(s / 60)} min` : `${Math.round(s / 3600)} h`;
}

export function elapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, '0')}s`;
}

/** Where the thread scrolls on a render while it follows Gemini's reply (the user has not scrolled away).
 *  `answerTop`: where the answer of a reply that just ended starts in the thread's content (null while Gemini
 *  works, or without an answer). It follows the end; an answer whose first line would then sit above the top
 *  (less `margin`) is shown from that line instead (`anchor`), so it is read from its start. `follow`: the end
 *  matters more (a card there waits for the user), which always wins. */
export function followScroll(f: { scrollHeight: number; viewHeight: number; answerTop: number | null; margin: number; follow: boolean }): { top: number; anchor: boolean } {
  const end = Math.max(0, f.scrollHeight - f.viewHeight);
  if (f.follow || f.answerTop == null) return { top: end, anchor: false };
  const start = Math.max(0, f.answerTop - f.margin);
  return end > start ? { top: start, anchor: true } : { top: end, anchor: false };
}

/** Where a key press lands: a text field keeps Ctrl+Z for its own text, so the app's Undo answers only elsewhere. */
export function isTextEntry(el: { tagName?: string; isContentEditable?: boolean; type?: string } | null | undefined): boolean {
  if (!el) return false;
  if (el.isContentEditable) return true;
  const tag = el.tagName?.toUpperCase();
  if (tag === 'TEXTAREA') return true;
  if (tag !== 'INPUT') return false;
  return !['checkbox', 'radio', 'button', 'submit', 'reset', 'range', 'color', 'file', 'image'].includes((el.type || 'text').toLowerCase());
}

/** A bare 1–9 in an open menu picks that row (Claude's pickers do the same); null for any other key. */
export function menuNumber(k: { key: string; ctrlKey: boolean; altKey: boolean; metaKey: boolean; shiftKey: boolean }): number | null {
  if (k.ctrlKey || k.altKey || k.metaKey || k.shiftKey || !/^[1-9]$/.test(k.key)) return null;
  return Number(k.key);
}

/** A key press that types one character (not Space, which ticks a box, and not a shortcut). Typing on a
 *  question or plan card with focus off its text field starts the user's own answer with it. */
export function typesText(k: { key: string; ctrlKey: boolean; altKey: boolean; metaKey: boolean; isComposing?: boolean }): boolean {
  return k.key.length === 1 && k.key !== ' ' && !k.ctrlKey && !k.altKey && !k.metaKey && !k.isComposing;
}

/** `text` added to the end of the composer's draft: after a blank line when the draft has words, so neither is lost. */
export function appendDraft(draft: string, text: string): string {
  const t = text.trim();
  if (!t) return draft;
  return draft.trim() ? `${draft.replace(/\s+$/, '')}\n\n${t}` : t;
}

/** After this long with nothing new from Gemini, the working line says so (Claude: "Nothing new from Claude for 2 minutes"). */
export const QUIET_AFTER = 120_000;

/** How long Gemini has been quiet in a running turn, once that is worth saying; else null. Not while it waits
 *  for the user (a card) or for a command of its own that still runs: those are not silence. */
export function quietFor(live: { started: number; heard: number }, now: number, waits: boolean, commandRuns: boolean): number | null {
  if (waits || commandRuns || !live.started) return null;
  const quiet = now - Math.max(live.started, live.heard);
  return quiet >= QUIET_AFTER ? quiet : null;
}

/** "2 minutes", "3 minutes": the quiet time in whole minutes (seconds would change too often to read). */
export function quietText(ms: number): string {
  const m = Math.floor(ms / 60_000);
  return `Nothing new from Gemini for ${m === 1 ? '1 minute' : `${m} minutes`}`;
}


/** What is being typed at the caret for the picker: `@query` (a file) anywhere after a space or at
 *  the start, or `/query` (a saved command) as the whole message so far. */
export interface PickAt { kind: 'file' | 'cmd'; start: number; query: string }
export function pickerAt(text: string, caret: number): PickAt | null {
  const before = text.slice(0, caret);
  const file = /(^|\s)@([^\s@]*)$/.exec(before);
  if (file) return { kind: 'file', start: caret - file[2].length - 1, query: file[2] };
  const cmd = /^\/([a-z0-9-]*)$/.exec(before);
  return cmd ? { kind: 'cmd', start: 0, query: cmd[1] } : null;
}

/** Replaces the typed `@query` or `/query` with the picked path or command and a space. */
export function applyPick(text: string, at: PickAt, value: string): { text: string; caret: number } {
  const insert = `${at.kind === 'file' ? '@' : '/'}${value} `;
  const end = at.start + 1 + at.query.length;
  const rest = text.slice(end).replace(/^ /, '');
  return { text: text.slice(0, at.start) + insert + rest, caret: at.start + insert.length };
}

/** A plan request's steps. The core numbers them "1. …" one per line; a step may span lines, so
 *  only the next number in order starts a new step. */
export function planSteps(plan: string): string[] {
  const steps: string[] = [];
  for (const line of plan.split('\n')) {
    const next = `${steps.length + 1}. `;
    if (line.startsWith(next)) steps.push(line.slice(next.length));
    else if (steps.length) steps[steps.length - 1] += '\n' + line;
    else steps.push(line);
  }
  return steps;
}


/** "just now", "5m ago", "2h ago": how old a result is. */
export const ago = (at: number, now: number) => { const a = age(at, now); return a === 'now' ? 'just now' : /\d$/.test(a) || a.includes(' ') ? `on ${a}` : `${a} ago`; };

/** A project path as the rest of the app shows it: Undo's records carry Windows' `\`, Gemini's tool calls `/`. */
export const slashes = (path: string) => path.replaceAll('\\', '/');

export interface OutputPart { text: string; path?: string; line?: number }

/** A relative `path:line[:col]` or `path(line,col)` in a line of output, as a project path from the
 *  action's folder. URLs are left as text: the file view opens project files only. */
const LOCATION = /(?<![\w\\/:.@~-])((?:\.\.?[\\/])*\.?[\w@-][\w@.-]*(?:[\\/][\w@.-]+)*\.[A-Za-z]\w*)(?::(\d+)(?::\d+)?|\((\d+)(?:,\d+)?\))(?![\w/])/g;
/** What follows the project folder in an absolute location: `\src\a.ts:3:5` or `/src/a.ts(3,5)`. */
const INSIDE = /^[\\/]((?:[\w@.-]+[\\/])*[\w@.-]+\.[A-Za-z]\w*)(?::(\d+)(?::\d+)?|\((\d+)(?:,\d+)?\))(?![\w/])/;
const fold = (s: string) => s.replace(/\//g, '\\').toLowerCase();

/** Absolute locations inside the project (`root` is its folder): Windows compares paths without case,
 *  and `\` and `/` alike. Another folder's paths stay text. */
function absoluteLocations(line: string, root: string): { at: number; end: number; path: string; line: number }[] {
  const out = [];
  const key = fold(root.replace(/[\\/]+$/, ''));
  const hay = fold(line);
  for (let i = hay.indexOf(key); key && i >= 0; i = hay.indexOf(key, i + 1)) {
    const m = INSIDE.exec(line.slice(i + key.length));
    const n = Number(m?.[2] ?? m?.[3]);
    if (!m || !n || (i > 0 && /[\w\\/:.-]/.test(line[i - 1]))) continue;
    out.push({ at: i, end: i + key.length + m[0].length, path: m[1].replace(/\\/g, '/'), line: n });
  }
  return out;
}

function projectPath(folder: string, rel: string): string | null {
  const parts: string[] = [];
  for (const p of `${folder}/${rel}`.replace(/\\/g, '/').split('/')) {
    if (p === '.' || !p) continue;
    if (p === '..') { if (!parts.length) return null; parts.pop(); } else parts.push(p);
  }
  return parts.join('/');
}

/** A line of output split into text and project file locations. `folder` is the action's folder in the
 *  project ('.' for its root); null (a folder outside the project) links only absolute paths inside
 *  `root`, the project's own folder. */
export function outputParts(line: string, folder: string | null, root = ''): OutputPart[] {
  const found = absoluteLocations(line, root);
  if (folder != null) {
    for (const m of line.matchAll(LOCATION)) {
      const path = projectPath(folder, m[1]);
      const n = Number(m[2] ?? m[3]);
      const end = m.index + m[0].length;
      // The tail of an absolute path with spaces ("C:\My Apps\x.ts:4") is not a relative location.
      const inAbsolute = /[A-Za-z]:[\\/][^:*?"<>|]*$/.test(line.slice(0, m.index));
      if (path && n && !inAbsolute && !found.some(f => m.index < f.end && end > f.at)) found.push({ at: m.index, end, path, line: n });
    }
  }
  found.sort((a, b) => a.at - b.at);
  const parts: OutputPart[] = [];
  let at = 0;
  for (const f of found) {
    if (f.at > at) parts.push({ text: line.slice(at, f.at) });
    parts.push({ text: line.slice(f.at, f.end), path: f.path, line: f.line });
    at = f.end;
  }
  if (at < line.length || !parts.length) parts.push({ text: line.slice(at) });
  return parts;
}

/** Command output as a terminal would leave it: colour codes removed, and a line rewritten with a
 *  carriage return (a progress bar) shows only its last state. */
export function cleanOutput(text: string): string {
  return text.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '').replace(/\r\n/g, '\n')
    .split('\n').map(line => line.slice(line.lastIndexOf('\r', line.length - 2) + 1).replace(/\r$/, '')).join('\n');
}

/** `next`, with each part that equals the same part of `prev` taken from `prev`. The core sends the whole
 *  reply with every piece; what did not change keeps its identity this way, so it is not drawn again. */
export function share<T>(prev: unknown, next: T): T {
  if (prev === next || typeof prev !== 'object' || typeof next !== 'object' || !prev || !next || Array.isArray(prev) !== Array.isArray(next)) return next;
  const a = prev as Record<string, unknown>, b = next as Record<string, unknown>, keys = Object.keys(b);
  let same = keys.length === Object.keys(a).length;
  const out = (Array.isArray(next) ? [] : {}) as Record<string, unknown>;
  for (const k of keys) { out[k] = share(a[k], b[k]); if (out[k] !== a[k] || !(k in a)) same = false; }
  return (same ? prev : out) as T;
}

// Markers hug the text: "** now**" is not bold in Markdown, " **now**" is.
const mark = (t: string, m: string) => {
  const core = t.trim(), at = t.indexOf(core);
  return core ? t.slice(0, at) + m + core + m + t.slice(at + core.length) : t;
};
const pieceMarkdown = (x: Inline) => {
  if (x.cite) return x.cite.map(n => `[${n}]`).join('');
  if (x.m) return `$${x.s}$`;
  if (x.br) return '  \n';
  let t = x.code ? `\`${x.s}\`` : x.s;
  if (x.b) t = mark(t, '**');
  if (x.i) t = mark(t, '*');
  if (x.del) t = mark(t, '~~');
  return t;
};
/** The pieces of a sentence as Markdown (blocks_text in agents.rs writes links the same way). A link runs over
 *  every piece that has its address, code and formulas too; an address that is its own text stands alone. */
function inlineMarkdown(c: Inline[]): string {
  let out = '';
  for (let i = 0, end; i < c.length; i = end) {
    const { href, s } = c[i];
    for (end = i + 1; href && c[end]?.href === href; end++);
    const text = c.slice(i, end).map(pieceMarkdown).join('');
    out += href && !(end === i + 1 && s === href) ? `[${text}](${mdUrl(href)})` : text;
  }
  return out.replaceAll('****', ''); // adjacent bold pieces ("**a (**`b`**)**") read as one bold run
}

/** A link destination that stays one in Markdown: brackets, spaces and angle brackets escaped. */
const mdUrl = (url: string) => url.replace(/[()\s<>]/g, c => `%${c.charCodeAt(0).toString(16).toUpperCase().padStart(2, '0')}`);
/** A Windows path without its verbatim prefix, for display: \\?\C:\x is C:\x, \\?\UNC\host\x is \\host\x. */
export const plainPath = (p: string) => p.startsWith('\\\\?\\UNC\\') ? `\\${p.slice(7)}` : p.startsWith('\\\\?\\') ? p.slice(4) : p;

/** A Markdown link whose text is plain words (a page title), so its brackets and backslashes stay text. */
export const mdLink = (text: string, url: string) => `[${text.replace(/[\\[\]]/g, c => `\\${c}`)}](${mdUrl(url)})`;

/** A reply's blocks as Markdown, for Copy: what Gemini wrote, in the form it would be pasted elsewhere. */
export function blocksMarkdown(blocks: Block[], indent = ''): string {
  return blocks.filter(b => b.t !== 'next').map(b => {
    switch (b.t) {
      case 'p': return indent + inlineMarkdown(b.c);
      case 'quote': return (b.blocks ? blocksMarkdown(b.blocks) : inlineMarkdown(b.c)).split('\n').map(l => indent + (l ? '> ' + l : '>')).join('\n');
      case 'h': return indent + '#'.repeat(b.l) + ' ' + inlineMarkdown(b.c);
      case 'ul': case 'ol': return b.items.map((it, i) => {
        const mark = b.t === 'ul' ? '- ' : `${(b.start ?? 1) + i}. `;
        const sub = b.subs?.[i];
        return indent + mark + inlineMarkdown(it) + (sub?.length ? '\n' + blocksMarkdown(sub, indent + ' '.repeat(mark.length)).replace(/\n\n/g, '\n') : '');
      }).join('\n');
      case 'math': return `${indent}$$\n${indent}${b.s}\n${indent}$$`;
      case 'hr': return indent + '---';
      case 'table': {
        const rule = (k: number) => { const a = b.align?.[k]; return a ? { left: ' :-- |', center: ' :-: |', right: ' --: |' }[a] : ' --- |'; };
        const cell = (r: string[], j: number) => r.map((c, k) => (b.cells?.[j]?.[k] ? inlineMarkdown(b.cells[j][k]) : c).replace(/\n/g, '<br>').replace(/\|/g, '\\|'));
        return b.rows.map((r, j) => indent + '| ' + cell(r, j).join(' | ') + ' |' + (j === 0 ? '\n' + indent + '|' + r.map((_, k) => rule(k)).join('') : '')).join('\n');
      }
      case 'code': return `${indent}\`\`\`${b.lang ?? ''}\n${b.s.replace(/\n$/, '').split('\n').map(l => indent + l).join('\n')}\n${indent}\`\`\``;
      case 'img': return indent + (b.alt ? `[${b.alt}]` : '[Image]');
    }
  }).join('\n\n');
}

/** The words blocks show, without markup: styled pieces join as on the page, blocks stay apart. */
export function blocksText(blocks: Block[]): string {
  const line = (c: Inline[]) => c.map(x => x.s).join('');
  return blocks.map(b => {
    switch (b.t) {
      case 'quote': return b.blocks ? blocksText(b.blocks) : line(b.c);
      case 'p': case 'h': return line(b.c);
      case 'ul': case 'ol': return b.items.map((it, i) => line(it) + '\n' + blocksText(b.subs?.[i] ?? [])).join('\n');
      case 'table': return b.rows.map(r => r.join('\n')).join('\n');
      case 'code': return b.s;
      default: return '';
    }
  }).join('\n');
}

// ---------- search ----------
/** Letters Unicode does not take apart, and the plain one people type for them. */
const STROKES: Record<string, string> = { ø: 'o', ł: 'l', đ: 'd', ħ: 'h', ŧ: 't', ı: 'i', ς: 'σ' };
const plainLetters = new Map<string, string>();
/** One letter without its case and accents; '' for an accent written on its own. The core compares the same way
 *  (chat/letters.txt). */
function plainLetter(letter: string): string {
  let plain = plainLetters.get(letter);
  if (plain === undefined) {
    const [small] = letter.toLowerCase(), [base, ...marks] = small.normalize('NFD');
    plain = /^[\u0300-\u036f]$/.test(small) ? '' : small < '\u2000' && marks.length && /^[\u0300-\u036f]+$/.test(marks.join('')) ? base : STROKES[small] ?? small;
    plainLetters.set(letter, plain);
  }
  return plain;
}
/** `text` as search compares it, without case and accents, and where each of its characters stands in `text`
 *  (null: at the same place). */
export function plainPlaces(text: string): { text: string; at: number[] | null } {
  if (/^[\0-\x7f]*$/.test(text)) return { text: text.toLowerCase(), at: null };
  let plain = '', i = 0;
  const at: number[] = [];
  for (const letter of text) {
    const p = plainLetter(letter);
    for (let k = 0; k < p.length; k++) at.push(i);
    plain += p;
    i += letter.length;
  }
  return { text: plain, at };
}
export const plainText = (text: string) => plainPlaces(text).text;

/** What find in chat looks for ('' while the bar is shut or empty): the text as it was typed. */
export const findQuery = (find: string | null) => plainText((find ?? '').trim());
/** The words of a search in the messages: each counts, wherever it stands in a message. */
export const searchWords = (query: string) => [...new Set(plainText(query).split(/\s+/).filter(Boolean))];
/** Whether a search in the messages is worth it: not for a single letter, but for one Chinese or Japanese sign. */
export const searchable = (query: string) => { const q = query.trim(); return q.length > 1 || q > '\u2e80'; };

/** The day something was said: "Today", "Yesterday", "12 Dec", and the year when it is not this one. */
export function dayText(time: number, now: number): string {
  const day = (t: number) => new Date(t).setHours(0, 0, 0, 0), days = Math.round((day(now) - day(time)) / 86_400_000);
  if (days <= 0) return 'Today';
  if (days === 1) return 'Yesterday';
  const at = new Date(time);
  return at.toLocaleDateString(undefined, { day: 'numeric', month: 'short', ...(at.getFullYear() !== new Date(now).getFullYear() ? { year: 'numeric' } : {}) });
}

/** The draft with a suggestion's `text` in it. What the user typed stays: a command (/imagine) goes before it,
 *  a sentence after it. Another suggestion's text (one of `all`) that was not touched gives way. */
export function withSuggestion(draft: string, text: string, all: string[]): string {
  let typed = all.some(t => t.trim() === draft.trim()) ? '' : draft;
  if (!typed.trim()) return text;
  if (!text.startsWith('/')) return typed.includes(text.trim()) ? typed : `${typed.replace(/\s+$/, '')}\n\n${text}`;
  for (const t of all) if (t.startsWith('/') && typed.startsWith(t)) typed = typed.slice(t.length);
  return text + typed.trimStart();
}

/** F6 and Shift+F6 move focus between the window's main regions in order, wrapping round.
 *  `current` is the region that holds focus, or -1 when focus is in none of them. */
export function nextRegion(count: number, current: number, back: boolean): number {
  if (count <= 0) return -1;
  if (current < 0 || current >= count) return back ? count - 1 : 0;
  return (current + (back ? count - 1 : 1)) % count;
}

/** The arrow keys in a row of tabs: the tab a key moves to (wrapping round), or null for any other key. */
export function tabKey(key: string, at: number, count: number): number | null {
  if (count <= 0) return null;
  if (key === 'ArrowRight') return (at + 1) % count;
  if (key === 'ArrowLeft') return (at - 1 + count) % count;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return null;
}

/** Settings -> Storage: what each part of the data folder is, in plain words. */
export const STORAGE_PARTS: Record<StoragePartId, { label: string; text: string }> = {
  chats: { label: 'Chats', text: 'Your chats, their backup copy and what Gemini can look up from earlier replies.' },
  bin: { label: 'Deleted chats', text: 'Chats you deleted in the last 30 days, with their files and images.' },
  browser: { label: 'Google sign-in and browser data', text: 'The app’s own browser, which keeps you signed in to Gemini.' },
  undo: { label: 'Undo history', text: 'What Gemini’s edits replaced, so you can undo them, and files an undo removed (kept 30 days).' },
  checks: { label: 'Check results', text: 'The last output of each project’s checks.' },
  looks: { label: 'Images Gemini looked at', text: 'Small copies shown in the work steps.' },
  attachments: { label: 'Attachments', text: 'Files you attached or pasted into a message.' },
  worktrees: { label: 'Worktrees', text: 'Separate checkouts for chats on their own branch. Remove one from its chat.' },
  harness: { label: 'Harness runs', text: 'Records of runs and their private copies.' },
  other: { label: 'Settings and other files', text: 'Settings, the saved connection, agent files and the rest.' },
};

/** When a chat went to the bin, and when it goes for good (at the first start after its 30 days). */
export function binWhen(e: Pick<BinEntry, 'deleted_at' | 'goes_at'>, now: number): string {
  const days = Math.floor((now - e.deleted_at) / 86_400_000), left = Math.ceil((e.goes_at - now) / 86_400_000);
  const when = days < 1 ? 'today' : days === 1 ? 'yesterday' : `${days} days ago`;
  return `deleted ${when}, kept ${left < 1 ? 'until the next start' : `${left}\u00a0more\u00a0${left === 1 ? 'day' : 'days'}`}`;
}

/** The parts that hold anything, largest first, with each one's share of the total in whole percent. */
export function storageRows(report: StorageReport) {
  return report.parts.filter(p => p.bytes > 0).sort((a, b) => b.bytes - a.bytes)
    .map(p => ({ ...p, ...STORAGE_PARTS[p.id] }));
}

export const upper = (s: string) => s && s[0].toUpperCase() + s.slice(1);
/** One clock everywhere: "18:40". */
export const clock = (ms: number): string => { const at = new Date(ms); return `${String(at.getHours()).padStart(2, '0')}:${String(at.getMinutes()).padStart(2, '0')}`; };
/** One way to say a moment: "today at 18:40", "tomorrow at 09:00", "yesterday at 09:00", "12 Dec at 09:00". */
export function moment(ms: number, now = Date.now()): string {
  const midnight = (t: number) => new Date(t).setHours(0, 0, 0, 0), days = Math.round((midnight(ms) - midnight(now)) / 86_400_000);
  const day = days === 0 ? 'today' : days === 1 ? 'tomorrow' : days === -1 ? 'yesterday' : new Date(ms).toLocaleDateString(undefined, { day: 'numeric', month: 'short', ...(new Date(ms).getFullYear() !== new Date(now).getFullYear() ? { year: 'numeric' } : {}) });
  return `${day} at ${clock(ms)}`;
}

/** The line on messages held at Gemini's usage limit: when they go, in the 24-hour clock of this
 *  computer, with the day when it is not today. Null: the reset time is not known yet. */
export const heldText = (until?: number | null, now = Date.now()): string => (until ? `Sends ${resetTime(until, now)}, when the usage limit resets` : 'Sends when the usage limit resets');
/** What holds up the waiting messages of `chat`, or of all chats (null): the usage limit, or what the core says of
 *  that chat. Null when nothing does, or when the queue is paused (said elsewhere). */
export function waitText(queue: Pick<QueueSnapshot, 'paused' | 'held' | 'held_until' | 'holds'> | null, chat: string | null): string | null {
  if (!queue || queue.paused) return null;
  return queue.held ? heldText(queue.held_until) : (chat && queue.holds[chat]?.replace(/\.$/, '')) || null;
}
/** "at 18:40", "tomorrow at 18:40", "Friday at 18:40". */
export function resetTime(until: number, now = Date.now()): string {
  const at = new Date(until), today = new Date(now);
  const time = clock(until);
  const days = Math.round((new Date(at.getFullYear(), at.getMonth(), at.getDate()).getTime() - new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime()) / 86_400_000);
  return days <= 0 ? `at ${time}` : days === 1 ? `tomorrow at ${time}` : `${at.toLocaleDateString(undefined, { weekday: 'long' })} at ${time}`;
}

// math-core aligns the columns of aligned and cases with inline styles (and colours \color); only
// these properties, with plain values (no url(), no expressions), reach the element.
const MATH_STYLE: Record<string, string> = { 'text-align': 'textAlign', 'justify-items': 'justifyItems', 'padding-left': 'paddingLeft', 'padding-right': 'paddingRight', color: 'color' };
export function mathStyle(css: string): Record<string, string> | undefined {
  const out: Record<string, string> = {};
  for (const decl of css.split(';')) {
    const at = decl.indexOf(':');
    const prop = MATH_STYLE[decl.slice(0, at).trim().toLowerCase()];
    const value = decl.slice(at + 1).trim();
    if (at > 0 && prop && /^[#\w.\s-]{1,40}$/.test(value)) out[prop] = value;
  }
  return Object.keys(out).length ? out : undefined;
}

/** A deep research plan as Gemini's page writes it (research.rs, live 2026-12-20): a title, then
 *  numbered steps "(1) …", each with lettered sub-steps "(a) …" on their own lines. Text with no
 *  numbers keeps its lines as the steps. */
export type ResearchStep = { text: string; subs: string[] };
export function researchPlan(plan: string): { title: string; steps: ResearchStep[] } {
  const text = plan.replace(/\r/g, '').trim();
  const flat = (s: string) => s.replace(/\s+/g, ' ').trim();
  const at = text.search(/(?:^|\s)\(?1[).]\s/);
  if (at < 0) {
    const lines = text.split('\n').map(flat).filter(Boolean).map(t => ({ text: t, subs: [] as string[] }));
    return lines.length > 1 ? { title: lines[0].text, steps: lines.slice(1) } : { title: '', steps: lines };
  }
  const title = text.slice(0, at).split('\n').map(flat).filter(Boolean)[0] ?? '';
  const steps = text.slice(at).split(/(?:^|\s)\(?\d{1,2}[).]\s+/).filter(s => s.trim()).map(chunk => {
    const [head, ...subs] = chunk.split(/\n\s*\([a-z]\)\s+/);
    return { text: flat(head), subs: subs.map(flat).filter(Boolean) };
  });
  return { title, steps };
}

