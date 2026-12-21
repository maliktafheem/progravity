// Pure rules of the UI, kept apart from React so they can be tested.
import { FilePen, Map as MapIcon, ShieldCheck, ShieldOff, Zap, type LucideIcon } from 'lucide-react';
import type { StorageReport, StoragePartId, ActionApproval, CheckSummary, TurnReceipt, Ask, Block, ChatSummary, CommandSummary, Inline, Input, Message, Modes, Perm, PlanStep, StartupState, SuggestedRule, ToolEvent, Usage } from './tauri';

// What Gemini may do in a turn. The backend enforces it; these are the words the user sees.
/** Each mode in full (`text`) and in one line for the mode menu (`short`; the menu shows the full text of
 *  each mode in its tooltip, from the ⓘ beside its name). */
export const PERMS: Record<Perm, { label: string; short: string; text: string }> = {
  plan: { label: 'Plan', short: 'Reads and plans, changes nothing', text: 'Gemini can list files, read files, and update the plan. New file changes and commands are blocked.' },
  ask: { label: 'Ask first', short: 'Asks before every change or command', text: 'Gemini asks before changing files, running commands, reading web pages or taking screenshots.' },
  accept_edits: { label: 'Accept edits', short: 'Edits files, asks before commands', text: "Gemini edits files without asking, and you can undo a reply's edits. It asks before commands, web pages and screenshots. If this project has approved hooks or MCP servers, an edit can change what they run." },
  auto: { label: 'Auto', short: 'Asks before risky commands', text: 'Gemini works without asking, except before screenshots and commands that may delete files, discard Git changes, push, install software, change Git settings, touch secrets or Progravity\'s own settings, or do something unclear.' },
  full_access: { label: 'Full access', short: 'Runs commands without asking', text: 'Gemini can delete files, discard changes, push and take screenshots without asking. Media generation still needs your confirmation.' },
};
export const PERM_ICON: Record<Perm, LucideIcon> = { plan: MapIcon, ask: ShieldCheck, accept_edits: FilePen, auto: Zap, full_access: ShieldOff };
export const PERM_TONE: Record<Perm, string> = { plan: 'text-plan', ask: 'text-text-2', accept_edits: 'text-text-2', auto: 'text-auto', full_access: 'text-bad' };
export const isPerm = (v: unknown): v is Perm => typeof v === 'string' && Object.hasOwn(PERMS, v);

/** A saved choice wins; otherwise the old Auto switch decides once (on means Auto, else Ask first). */
/** The built-in project of chats without a project (store.rs PLAIN). */
export const PLAIN = 'chats';

/** What Gemini gets for /imagine, /video, /music and /deepresearch, by kind: the command and the
 *  instruction that goes before the user's words. */
export const COMMAND_ASKS = {
  image: ['imagine', 'Generate an image with generate_image (with a path if the project needs it):\n\n'],
  video: ['video', 'Generate a video with generate_video (with a path if the project needs it):\n\n'],
  music: ['music', 'Generate music with generate_music (with a path if the project needs it):\n\n'],
  research: ['deepresearch', 'Run a deep research with deep_research and save its report as a new Markdown file in the project (a fitting path such as docs/research/<topic>.md):\n\n'],
} as const;
/** A message as the user typed it: the chat shows `/imagine a cat`, not the instruction Gemini got
 *  (owner, 2026-12-20: "Show what I typed"). Other text is unchanged. */
export function typedText(text: string): string {
  for (const [command, ask] of Object.values(COMMAND_ASKS)) {
    if (text.startsWith(ask)) return `/${command} ${text.slice(ask.length)}`;
  }
  return text;
}

/** The folder a chat works in: its own for a chat without a project, else its worktree or project. */
export function chatRoot(p: { path: string; plain?: boolean } | undefined, chat: { id: string; worktree?: { path: string } | null } | null | undefined): string | null {
  if (!p) return null;
  if (p.plain) return chat ? `${p.path}\\${chat.id}` : null;
  return chat?.worktree?.path ?? p.path;
}

export function initialPerm(saved: unknown, oldAuto: unknown): Perm {
  return isPerm(saved) ? saved : oldAuto === true ? 'auto' : 'ask';
}

export type ConnState = 'ok' | 'busy' | 'you' | 'bad';
export interface ConnView { state: ConnState; text: string; action: string | null }

/** The core's connection string, in the user's words, with the one action that helps. */
export function connView(s: string): ConnView {
  const v = (state: ConnState, text: string, action: string | null = null) => ({ state, text, action });
  if (s === 'connected') return v('ok', 'Connected to Gemini');
  if (s.startsWith('sign in')) return v('you', 'Sign in to Gemini in the window that opened', 'Open Gemini');
  if (s.startsWith('Google asks')) return v('you', 'Google wants to check you are not a robot. Answer it in the Gemini window', 'Open Gemini');
  const retry = s.match(/trying again in (\d+) min/);
  if (s.startsWith('failed') && retry) return v('bad', `Gemini refused the connection. Trying again in ${retry[1]} min`, 'Show Gemini');
  if (s.startsWith('failed')) return v('bad', 'Could not connect to Gemini', 'Show Gemini');
  if (s.startsWith('waiting for network')) return v('busy', 'Waiting for the network');
  if (s.includes('still publishing')) return v('busy', 'Cloudflare is publishing the stable address');
  if (s.includes('set up the stable address again')) return v('bad', 'The stable address refused this app. Set it up again in Settings');
  if (s.startsWith('waiting for the stable address')) return v('busy', 'Connecting to the stable address');
  return v('busy', 'Connecting to Gemini');
}

// A step's verb. A call that failed did not happen, so it gets the plain verb ("Write README.md, denied").
const DONE: Record<string, string> = {
  list_context_folders: 'Listed context folders',
  list_files: 'Listed', read_file: 'Read', view_media: 'Asked to see', edit_file: 'Edited', write_file: 'Wrote', exec_command: 'Ran', write_stdin: 'Command', update_plan: 'Plan',
  glob: 'Found', grep_search: 'Searched', read_many_files: 'Read', web_fetch: 'Read page', ask_user: 'Asked you', exit_plan_mode: 'Plan sent',
  start_agent: 'Started subagent', wait_agent: 'Waited for', cancel_agent: 'Stopped subagent', list_agents: 'Listed subagents',
  use_skill: 'Used skill', remember: 'Remembered', screenshot: 'Looked at', generate_image: 'Generated image', generate_video: 'Generated video', generate_music: 'Generated music', deep_research: 'Deep research', save_image: 'Saved image',
  mcp_list_tools: 'Listed MCP tools', mcp_call: 'Called MCP tool',
};
const FAILED: Record<string, string> = {
  list_context_folders: 'List context folders',
  list_files: 'List', read_file: 'Read', view_media: 'Ask to see', edit_file: 'Edit', write_file: 'Write', exec_command: 'Run', write_stdin: 'Command', update_plan: 'Plan',
  glob: 'Find', grep_search: 'Search', read_many_files: 'Read', web_fetch: 'Read page', ask_user: 'Ask you', exit_plan_mode: 'Send plan',
  start_agent: 'Start subagent', wait_agent: 'Wait for', cancel_agent: 'Stop subagent', list_agents: 'List subagents',
  use_skill: 'Use skill', remember: 'Remember', screenshot: 'Look at', generate_image: 'Generate image', generate_video: 'Generate video', generate_music: 'Generate music', deep_research: 'Deep research', save_image: 'Save image',
  mcp_list_tools: 'List MCP tools', mcp_call: 'Call MCP tool',
};
/** view_media answers now (a look), unless Gemini asked for the real file with the next message. */
const looks = (t: ToolEvent) => t.name === 'view_media' && t.args?.attach !== true
  // Before looks existed every call queued the file; those saved steps have no answer.
  && (!t.ok || t.summary === 'answered');
export function pendingGeneration(t?: ToolEvent): string | undefined {
  if (t?.summary !== 'still running') return;
  if (t.name === 'generate_image') return 'Generating image';
  if (t.name === 'generate_video') return 'Generating video';
  if (t.name === 'generate_music') return 'Generating music';
}
export const stepVerb = (t: ToolEvent) => pendingGeneration(t) ?? (looks(t) ? (t.ok ? 'Looked at' : 'Look at')
  : t.ok && t.created ? 'Created' : (t.ok ? DONE : FAILED)[t.name] ?? t.name);

/** A URL as host and path, without the scheme ("example.com/docs/a"). */
export const shortUrl = (u: string) => u.replace(/^https?:\/\//i, '').replace(/\/$/, '');

export function stepArg(t: ToolEvent): string {
  const a = t.args ?? {};
  const s = (v: unknown) => (typeof v === 'string' ? v : '');
  const ctx = s(a.context_folder);
  const withCtx = (text: string) => (ctx ? (text ? `[${ctx}] ${text}` : `[${ctx}]`) : text);
  const where = (dir: unknown) => (s(dir) && s(dir) !== '.' ? ` in ${s(dir)}` : '');
  switch (t.name) {
    case 'list_context_folders': return '';
    case 'exec_command': return s(a.cmd);
    case 'write_stdin': return `${a.kill ? 'stop' : 'session'} ${a.session_id ?? ''}`;
    case 'update_plan': return s(a.explanation);
    case 'glob': return withCtx(s(a.pattern) + where(a.dir_path));
    case 'grep_search': return withCtx(s(a.pattern) + where(a.dir_path));
    case 'read_many_files': {
      const items = [...(Array.isArray(a.files) ? a.files.map(f => s((f as { path?: unknown })?.path)) : []), ...(Array.isArray(a.include) ? a.include.map(s) : [])].filter(Boolean);
      const joined = items.length > 3 ? `${items.slice(0, 3).join(', ')} and ${items.length - 3} more` : items.join(', ');
      return withCtx(joined);
    }
    case 'web_fetch': return shortUrl(s(a.url));
    case 'ask_user': case 'exit_plan_mode': return '';
    case 'start_agent': return s(a.agent) || s(a.brief);
    case 'wait_agent': return Array.isArray(a.handles) ? a.handles.map(s).join(', ') : 'subagents';
    case 'cancel_agent': return s(a.handle);
    case 'use_skill': return s(a.name) + (s(a.file) ? ` / ${s(a.file)}` : '');
    case 'remember': return s(a.text);
    case 'screenshot': return s(a.window) || 'the screen';
    case 'generate_image': case 'generate_video': case 'generate_music': return s(a.path) || s(a.prompt);
    case 'deep_research': return s(a.path) || s(a.question);
    case 'mcp_list_tools': return s(a.server) || 'configured servers';
    case 'mcp_call': return [s(a.server), s(a.tool)].filter(Boolean).join('/');
  }
  const base = s(a.path) || (t.name === 'list_files' ? (ctx ? '' : 'project root') : '');
  return withCtx(base);
}

export type LineKind = 'add' | 'del' | 'hunk' | null;
export interface Line { kind: LineKind; text: string }

/** A diff (edit_file, write_file) or command output, line by line. */
// Sentences that only instruct Gemini; the app's own text for it, never shown to the person.
const FOR_GEMINI = /^(Ask the user|Do not retry|Proceed with implementation|Stay in Plan mode|Treat this output)/;

/** The core's text for Gemini (a refused call, an approval, a stopped command), worded for the person
 *  who uses the app: "the user" becomes "you", and sentences that only instruct Gemini are left out
 *  (owner, 2026-12-14). Gemini itself still gets the original. */
export function forYou(text: string): string {
  if (!/\buser\b/i.test(text) && !/(^|\s)(Ask the user|Do not retry)/.test(text)) return text;
  const sentences = text.split(/(?<=[.!?])\s+/);
  const kept = sentences.filter(s => !FOR_GEMINI.test(s));
  return (kept.length ? kept : sentences).join(' ')
    .replace(/\bThe user decision\b/g, 'Your decision')
    .replace(/\bThe user's\b/g, 'Your').replace(/\bthe user's\b/g, 'your')
    .replace(/\bThe user\b/g, 'You').replace(/\bthe user\b/g, 'you')
    .replace(/ in Progravity\./g, '.');
}

/** Whether a step's text is the app's own message rather than a tool's output: refusals and errors,
 *  and the plan approval's answer. */
const appWorded = (t: ToolEvent) => !t.ok || t.name === 'exit_plan_mode';

/** A step's short result beside it, in the app's words where they are the app's. */
export function stepSummary(t: ToolEvent): string {
  const s = t.summary || (t.ok ? 'done' : 'failed');
  return appWorded(t) ? forYou(s) : s;
}

export function detailLines(t: ToolEvent): Line[] {
  const diff = t.name === 'edit_file' || t.name === 'write_file';
  return String(appWorded(t) ? forYou(String(t.detail ?? '')) : t.detail ?? '').replace(/\n$/, '').split('\n').map(text => {
    let kind: LineKind = null;
    if (diff && !/^(\+\+\+|---) /.test(text)) kind = text[0] === '+' ? 'add' : text[0] === '-' ? 'del' : text.startsWith('@@') ? 'hunk' : null;
    return { kind, text };
  });
}

const ASK_TEXT: Record<string, string> = { edit_file: 'edit a file', write_file: 'write a file', exec_command: 'run a command', write_stdin: 'send input to a command', web_fetch: 'read a web page', screenshot: 'take a screenshot', mcp_call: 'call an MCP tool', generate_image: 'generate an image', generate_video: 'generate a video', generate_music: 'generate music', deep_research: 'run a deep research and save its report into a file', save_image: 'save an image into a file',
  // Listing may start the local MCP servers (programs on this computer), so the card says so.
  mcp_list_tools: 'start your local MCP servers and list their tools' };

export interface AskView {
  title: string;
  path: string | null;
  workdir: string | null;
  session: string | null;
  preview: Line[];
  notes: string[];
  /** An action's resolved program and arguments ("Starts …"), and its time limit, as sentences. */
  starts: string | null;
  limit: string | null;
  /** Every field not shown above, as "key: JSON", so nothing that changes the call is hidden. */
  rest: string[];
  /** The call our server holds; it has a deadline and its exact arguments can be shown. */
  held: boolean;
  /** A held run_action: the user can allow it once or remember the exact action. */
  remember: boolean;
  /** Safe project-scoped allow rule suggested by the core for one-click "Always allow". */
  suggestRule: SuggestedRule | null;
  args: Record<string, unknown>;
}

/** A program and its arguments as one readable line (display only: arguments with spaces are quoted). */
export const commandLine = (program: string, args: string[]) =>
  [program, ...args].map(a => (!a || /[\s"]/.test(a) ? `"${a.replace(/"/g, '\\"')}"` : a)).join(' ');

/** Gemini's request to use a tool, asked here because Gemini's own page is hidden. */
/** What an "Always allow" rule will let through, said exactly (permissions.rs: command rules match the
 *  words given plus any further arguments; web rules one exact host; MCP rules one tool). */
export function ruleCoverage(rule: SuggestedRule): string {
  const tail = ' Deny rules and Plan still apply; manage rules in Settings, Permissions.';
  switch (rule.kind) {
    case 'command': return `Always allow covers ${rule.pattern} with any further arguments, run on its own. Chains, shell wrappers and full program paths still ask.${tail}`;
    case 'web_fetch': return `Always allow covers pages on ${rule.pattern} only; its subdomains and other sites still ask.${tail}`;
    case 'mcp': {
      const [server, tool] = rule.pattern.split('/');
      return `Always allow covers ${tool} on the ${server} server, with any arguments.${tail}`;
    }
    default:
      return rule.pattern === 'write_file' ? `Always allow lets Gemini create and overwrite any file in this project.${tail}`
        : rule.pattern === 'edit_file' ? `Always allow lets Gemini change any file in this project.${tail}`
        : `Always allow covers ${rule.pattern} in this project.${tail}`;
  }
}

export function askView(ask: Ask): AskView {
  const tool = (ask.tool || '').replace(/ /g, '_');
  const a = ask.args && typeof ask.args === 'object' ? ask.args : {};
  const shown = new Set<string>(['yield_ms']); // yield_ms is only how long to wait for output
  const take = (k: string) => { shown.add(k); return a[k]; };
  const lines = (kind: LineKind, mark: string, text: string) => text.split('\n').map(t => ({ kind, text: mark + t }));
  const v: AskView = {
    title: ASK_TEXT[tool] ? `Allow ${ask.worker ? `subagent ${ask.worker}` : 'Gemini'} to ${ASK_TEXT[tool]}?`
      : ask.worker ? `Allow subagent ${ask.worker} to use a tool?` : ask.title || 'Allow Gemini to use a tool?',
    path: null, workdir: null, session: null, preview: [], notes: [], starts: null, limit: null, rest: [], held: ask.kind === 'call', remember: false, suggestRule: ask.suggest_rule ?? null, args: a,
  };
  const action = tool === 'run_action' && (a.action as ActionApproval['action'] | undefined)?.definition ? (a as unknown as ActionApproval) : null;
  if (typeof a.path === 'string') v.path = take('path') as string;
  if (action) {
    // The resolved program and arguments, exactly as the app starts them; why it asks again, if it does.
    const { definition: d, program_path, launch_args } = action.action;
    take('action'); take('changes');
    v.title = `Allow ${ask.worker ? `subagent ${ask.worker}` : 'Gemini'} to run the action "${d.name}"?`;
    v.preview = lines(null, '> ', commandLine(d.program, d.args));
    v.workdir = d.folder === '.' ? 'the project folder' : d.folder;
    v.starts = `Starts ${commandLine(program_path, launch_args)}`;
    if (d.timeout_ms) v.limit = `Stopped after ${duration(d.timeout_ms)} if still running.`;
    const changes = Array.isArray(action.changes) ? action.changes : [];
    if (changes.length) v.notes.push(`Changed since you allowed it: ${changes.map(c => c.replace(/\.$/, '')).join('; ')}.`);
    v.remember = v.held;
  } else if (tool === 'edit_file' && typeof a.old_string === 'string') {
    v.preview = [...lines('del', '-', take('old_string') as string), ...lines('add', '+', String(take('new_string') ?? ''))];
    if (take('replace_all') === true) v.notes.push('Replaces every occurrence in the file, not just one.');
  } else if (tool === 'edit_file' && Array.isArray(a.edits) && a.edits.every(e => e && typeof e === 'object' && typeof (e as Record<string, unknown>).old_string === 'string')) {
    // Several replacements, applied in order: each one shown, numbered as the file will see them.
    const edits = take('edits') as { old_string: string; new_string?: unknown; replace_all?: unknown }[];
    v.preview = edits.flatMap((e, i) => [
      { kind: 'hunk' as const, text: `Edit ${i + 1} of ${edits.length}${e.replace_all === true ? ', every occurrence' : ''}` },
      ...lines('del', '-', e.old_string), ...lines('add', '+', String(e.new_string ?? '')),
    ]);
    if (edits.some(e => e.replace_all === true)) v.notes.push('Some edits replace every occurrence in the file, not just one.');
  } else if (tool === 'screenshot') {
    // The question is what the user decides on; and Gemini sees the whole picture, so say what it can hold.
    const q = take('question'), w = take('window');
    if (typeof q === 'string' && q.trim()) v.notes.push(`Gemini asks: "${q.trim()}"`);
    v.notes.push(typeof w === 'string' && w.trim()
      ? `Shows the first open window whose title contains "${w.trim()}" (any case), with everything in it.`
      : 'Shows everything on every screen, including other apps and notifications.');
    v.notes.push('Gemini looks at it in a temporary chat; the picture is not kept.');
  } else if (tool === 'web_fetch' && typeof a.url === 'string') {
    // offset and max_chars only page through the same URL: listed with the rest, nothing hidden.
    v.path = take('url') as string;
  } else if (tool === 'write_file' && typeof a.content === 'string') {
    v.preview = lines('add', '+', take('content') as string);
  } else if (tool === 'exec_command' && typeof a.cmd === 'string') {
    v.preview = lines(null, '> ', take('cmd') as string);
    if (a.workdir) v.workdir = String(take('workdir'));
  } else if (tool === 'mcp_call' && typeof a.server === 'string' && typeof a.tool === 'string') {
    v.path = `${take('server')}/${take('tool')}`;
    if (a.arguments && typeof a.arguments === 'object') {
      v.preview = lines(null, '  ', JSON.stringify(take('arguments'), null, 2));
    }
  } else if (tool === 'write_stdin' && a.session_id != null) {
    v.session = String(take('session_id'));
    // A card shows every value as text, so "true" counts too.
    if ([true, 'true'].includes(take('kill') as never)) v.notes.push('Stops the command.');
    if (typeof a.chars === 'string' && a.chars) v.preview = lines(null, '> ', take('chars') as string);
    else shown.add('chars');
  }
  v.rest = Object.keys(a).filter(k => !shown.has(k)).map(k => `${k}: ${JSON.stringify(a[k])}`);
  return v;
}

// ---------- model picker ----------
// Modes are read live from Gemini; `choice` is what the user picked (saved).
export interface ModeChoice { mode?: string; level?: string }
export const levelsOf = (modes: Modes | null, mode: string | null) => modes?.modes.find(m => m.label === mode)?.levels ?? [];
export function selectedMode(modes: Modes | null, choice: ModeChoice): string | null {
  return choice.mode || modes?.modes.find(m => m.on)?.label || null;
}
export function selectedLevel(modes: Modes | null, choice: ModeChoice): string | null {
  const levels = levelsOf(modes, selectedMode(modes, choice));
  if (choice.level && levels.some(l => l.label === choice.level)) return choice.level;
  return levels.find(l => l.on)?.label ?? null;
}
/** The model and level to send with a message; before the list loads, the saved choice as is. */
export function sendChoice(modes: Modes | null, choice: ModeChoice): { mode: string | null; level: string | null } {
  if (!modes) return { mode: choice.mode || null, level: choice.level || null };
  return { mode: selectedMode(modes, choice), level: selectedLevel(modes, choice) };
}
export function modeLabel(modes: Modes | null, choice: ModeChoice): string {
  const { mode, level } = sendChoice(modes, choice);
  return [mode, level].filter(Boolean).join(' ') || 'Model';
}

const DELIVERY: Record<TurnReceipt['delivery'], string> = {
  not_sent: 'Not sent', pending: 'Sending', delivered: 'Delivered', uncertain: 'Delivery uncertain',
  marked_delivered: 'You marked it as delivered', resent: 'Sent again as a new message',
};

/** A reply's send record in a few lines (the tooltip on its model and mode): when it went, what
 *  Gemini's page showed, whether the project tools were attached, and how delivery ended. */
export function receiptLines(r: TurnReceipt, time: (ms: number) => string): string[] {
  const a = r.attempts.at(-1);
  const lines = [DELIVERY[r.delivery]];
  if (a) {
    lines.push(`Sent at ${time(a.at_ms)}${r.attempts.length > 1 ? ` (attempt ${r.attempts.length})` : ''}`);
    lines.push(a.model ? `Gemini showed ${[a.model.mode, a.model.level].filter(Boolean).join(' ')}` : 'The model Gemini used was not seen');
    if (a.connector !== 'unchecked') lines.push(a.connector === 'verified' ? 'Project tools attached and checked' : 'Project tools were not attached');
  }
  return lines;
}

/** A reply's saved label ("4 Neon High · Ask first", or the mode alone) as its model and mode. */
export function replyMeta(label: string): { model: string; perm: Perm | null } {
  const i = label.lastIndexOf(' · ');
  const tail = i < 0 ? label : label.slice(i + 3);
  const perm = (Object.keys(PERMS) as Perm[]).find(p => PERMS[p].label === tail) ?? null;
  if (!perm) return { model: label, perm: null };
  return { model: i < 0 ? '' : label.slice(0, i), perm };
}

// ---------- composer ----------
/** Whether Enter (with these modifiers) sends: Ctrl+Enter always, plain Enter unless turned off.
 *  Shift+Enter and Alt+Enter never do. */
export function enterSends(k: { ctrl: boolean; shift: boolean; alt: boolean }, enterOn: boolean): boolean {
  return !k.alt && (k.ctrl || (enterOn && !k.shift));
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
  const m = /^(?:\.[\\/])?((?:[\w@.-]+[\\/])*[\w@-][\w@.-]*\.[a-z][a-z0-9]{0,7})(?::\d+(?::\d+)?)?$/i.exec(s.trim());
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

// ---------- chats ----------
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

export function matchesSearch(c: ChatSummary, q: string): boolean {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  const title = (c.title || '').toLowerCase();
  return words.every(w => title.includes(w));
}

/** The shortcut sheet's search: a row matches by what it does (every word) or by its keys, typed with
 *  spaces or plus signs ("ctrl k", "Ctrl+K"). An empty search keeps every row. */
export function keyRowsFor<T extends [string, string]>(rows: T[], q: string): T[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return rows;
  const keys = q.toLowerCase().replace(/\+/g, ' ').replace(/\s+/g, ' ').trim();
  return rows.filter(([k, what]) => {
    const own = k.toLowerCase();
    return (!!keys && own.includes(keys)) || words.every(w => what.toLowerCase().includes(w));
  });
}

/** Ctrl-click in the sidebar: adds or removes one chat. The first Ctrl-click keeps the open chat picked
 *  too (as in a file list), when it is on screen in the sidebar. */
export function togglePick(picked: string[], id: string, open: string | null, shown: string[]): string[] {
  if (picked.includes(id)) return picked.filter(x => x !== id);
  const start = !picked.length && open && open !== id && shown.includes(open) ? [open] : [];
  return [...start, ...picked, id];
}

/** Shift-click in the sidebar: every chat from the last one clicked to this one, in the sidebar's order. */
export function pickRange(shown: string[], anchor: string | null, id: string): string[] {
  const a = anchor ? shown.indexOf(anchor) : -1;
  const b = shown.indexOf(id);
  if (b < 0) return [];
  if (a < 0) return [id];
  return shown.slice(Math.min(a, b), Math.max(a, b) + 1);
}

/** What the picked chats' Archive or Move does: the chats it acts on and how many it leaves (a chat Gemini is
 *  working in, or one in a worktree, cannot move; Archive restores them instead when every one is archived). */
export function bulkPlan(chats: ChatSummary[], picked: string[], running: string | null, to: 'archive' | 'move', project?: string) {
  const mine = picked.map(id => chats.find(c => c.id === id)).filter((c): c is ChatSummary => !!c);
  if (to === 'archive') {
    const restore = mine.length > 0 && mine.every(c => c.archived);
    return { restore, ids: mine.filter(c => !!c.archived === restore).map(c => c.id), left: 0 };
  }
  const ids = mine.filter(c => c.id !== running && !c.worktree && c.project !== project).map(c => c.id);
  const left = mine.filter(c => c.id === running || !!c.worktree).length;
  return { restore: false, ids, left };
}

/** The chat's newest plan (the last update_plan that ran), with the live turn's steps counted last. */
export function latestPlan(messages: Message[], liveTools: ToolEvent[] = []): PlanStep[] | null {
  const tools = [...messages.flatMap(m => m.tools ?? []), ...liveTools];
  for (let i = tools.length - 1; i >= 0; i--) {
    const t = tools[i];
    if (t.name === 'update_plan' && t.ok && Array.isArray(t.args?.plan) && t.args.plan.length) return t.args.plan;
  }
  return null;
}

/** The latest plan and whether it is from an earlier reply than the running one (or, with nothing
 *  running, than the last): Gemini often finishes without ticking its plan off, or works on without
 *  writing a new one, and that plan must not look active (2026-12-14). */
export function planState(messages: Message[], liveTools: ToolEvent[], running: boolean): { plan: PlanStep[]; earlier: boolean; ended: boolean } | null {
  const isPlan = (t: ToolEvent) => t.name === 'update_plan' && t.ok && Array.isArray(t.args?.plan) && t.args.plan.length > 0;
  const live = [...liveTools].reverse().find(isPlan);
  if (live) return { plan: live.args!.plan!, earlier: false, ended: false };
  const lastReply = messages.map(m => m.role).lastIndexOf('gemini');
  for (let i = messages.length - 1; i >= 0; i--) {
    const t = [...(messages[i].tools ?? [])].reverse().find(isPlan);
    if (t) { const earlier = running || i !== lastReply; return { plan: t.args!.plan!, earlier, ended: !earlier }; }
  }
  return null;
}

/** The one-line plan above the message box when the panel is folded away: the step Gemini is on (or the
 *  next one), as "Step 3 of 7: Write tests". Null with no plan, or once every step is done. */
export function planLine(plan: PlanStep[] | null): string | null {
  if (!plan?.length) return null;
  let at = plan.findIndex(p => p.status === 'in_progress');
  if (at < 0) at = plan.findIndex(p => p.status !== 'completed');
  if (at < 0) return null;
  return `Step ${at + 1} of ${plan.length}: ${plan[at].step.split('\n')[0].trim()}`;
}

// ---------- queue ----------
export type QueueKey = { chat: string; id: string };
const sameKey = (a: QueueKey, b: QueueKey) => a.chat === b.chat && a.id === b.id;

/** Where a queued message goes when it moves one place up (-1) or down (1) in the send order across
 *  chats (`items`, as `queue_list` gives it): just before that message, or to the end (null). With
 *  `own`, it passes the next message of its own chat only, as the chat's list above the message box
 *  shows it. Undefined: it cannot move that way. */
export function queueMove(items: QueueKey[], key: QueueKey, dir: -1 | 1, own = false): QueueKey | null | undefined {
  const peers = own ? items.filter(q => q.chat === key.chat) : items;
  const i = peers.findIndex(q => sameKey(q, key));
  if (i < 0) return undefined;
  const pick = (q: QueueKey) => ({ chat: q.chat, id: q.id });
  if (dir < 0) return i === 0 ? undefined : pick(peers[i - 1]);
  if (i === peers.length - 1) return undefined;
  const after = items[items.findIndex(q => sameKey(q, peers[i + 1])) + 1];
  return after ? pick(after) : null;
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
 *  `answerTop`: where the live reply's answer starts in the thread's content (null: no answer text yet).
 *  It follows the end while Gemini works; once following would push the answer's first line above the top
 *  (less `margin`), it stops there with the answer's start in view (`anchor`), so a long answer is read from
 *  its start. `follow`: the user chose to follow the end in this turn (Jump to latest), which always wins. */
export function followScroll(f: { scrollHeight: number; viewHeight: number; answerTop: number | null; margin: number; follow: boolean }): { top: number; anchor: boolean } {
  const end = Math.max(0, f.scrollHeight - f.viewHeight);
  if (f.follow || f.answerTop == null) return { top: end, anchor: false };
  const start = Math.max(0, f.answerTop - f.margin);
  return end > start ? { top: start, anchor: true } : { top: end, anchor: false };
}

/** Up in an empty message box: the chat's last sent message, to change and send again. Never over a draft
 *  (Claude's VS Code extension changed Up to keep the draft), and null when nothing was sent yet. */
export function recallLast(messages: Message[], draft: string): string | null {
  if (draft.trim()) return null;
  const text = messages.findLast(m => m.role === 'user' && !!m.text?.trim())?.text;
  return text ?? null;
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

// ---------- the work fold and the activity panel ----------
const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const fileName = (p: unknown) => (typeof p === 'string' ? p.split(/[\\/]/).pop() || p : '');

/** A turn's folded line after its title: what it changed, ran and failed ("Edited session.ts, ran 1 command,
 *  1 failed"). Reads, looks and searches are in the fold. A turn that changed nothing shows its step count when
 *  the title already gives its time (else the title holds the count). Failed calls did not happen. */
const middle = (s: string, max: number) => {
  const c = [...s];
  return c.length > max ? `${c.slice(0, max - 13).join('')}…${c.slice(-12).join('')}` : s;
};

export function workBrief(tools: ToolEvent[], timed: boolean): string {
  const ok = tools.filter(t => t.ok);
  const count = (name: string) => ok.filter(t => t.name === name).length;
  const name = (t: ToolEvent) => fileName(t.args?.path);
  // A file made in this turn counts as created, even if it was edited after.
  const created = [...new Set(ok.filter(t => t.created).map(name))];
  const edited = [...new Set(ok.filter(t => t.name === 'edit_file' || t.name === 'write_file').map(name))].filter(f => !created.includes(f));
  // A call the user's Stop kept from running is not a failure: the title already says Stopped.
  const failed = tools.filter(t => !t.ok && !stoppedStep(t)).length;
  // A long name is cut in the middle, so the line still reaches "1 failed" and keeps the extension.
  const files = (verb: string, list: string[]) => list.length && (list.length === 1 ? `${verb} ${middle(list[0], 28)}` : `${verb} ${list.length} files`);
  const parts = [
    files('created', created),
    files('edited', edited),
    count('exec_command') && `ran ${plural(count('exec_command'), 'command')}`,
    count('start_agent') && `started ${plural(count('start_agent'), 'subagent')}`,
    failed && `${failed} failed`,
  ].filter(Boolean) as string[];
  if (!parts.length && timed && tools.length) parts.push(plural(tools.length, 'step'));
  const s = parts.join(', ');
  return s ? s[0].toUpperCase() + s.slice(1) : '';
}

/** "Worked for 1m 48s" when the time is known, else the step count (older replies kept no time). */
export function workTitle(tools: ToolEvent[], ms?: number, stopped = false): string {
  if (stopped) return ms != null ? `Stopped after ${elapsed(ms)}` : `Stopped after ${plural(tools.length, 'step')}`;
  return ms != null ? `Worked for ${elapsed(ms)}` : `Worked through ${plural(tools.length, 'step')}`;
}

/** The core's error for a reply the user stopped (chat.rs STOPPED). Gemini reads it for each call it
 *  refuses; on the reply itself it only means the user pressed Stop, so it is not shown as a failure. */
export const STOPPED_BY_USER = 'The user stopped this reply, so this call was not run.';

/** A call that did not run because the user pressed Stop (its summary may lack the full stop). */
export const stoppedStep = (t: ToolEvent) => !t.ok && !!t.summary && STOPPED_BY_USER.startsWith(t.summary.replace(/\.$/, ''));

export interface Changed { path: string; add: number; del: number; image?: boolean }
/** The Changed list's word for a file a tool made: an image, video, track or deep_research report. */
export const mediaLabel = (path: string) => /\.mp4$/i.test(path) ? 'new video' : /\.mp3$/i.test(path) ? 'new track' : /\.md$/i.test(path) ? 'new report' : 'new image';
/** Files this chat changed, in the order first changed, with their +/− from each edit's summary ("+9 −2").
 *  An image or video Gemini saved (save_image, generate_image, generate_video) has no lines: it is marked as one. */
export function changedFiles(messages: Message[], liveTools: ToolEvent[] = []): Changed[] {
  const out = new Map<string, Changed>();
  for (const t of [...messages.flatMap(m => m.tools ?? []), ...liveTools]) {
    if (t.ok && t.saved) { out.set(t.saved, { path: t.saved, add: 0, del: 0, image: true }); continue; }
    if (!t.ok || (t.name !== 'edit_file' && t.name !== 'write_file') || typeof t.args?.path !== 'string') continue;
    const c = out.get(t.args.path) ?? { path: t.args.path, add: 0, del: 0 };
    const m = /^\+(\d+)\s*[−-](\d+)/.exec(t.summary ?? '');
    if (m) { c.add += +m[1]; c.del += +m[2]; }
    out.set(c.path, c);
  }
  return [...out.values()];
}

/** What one reply did to one file, from its own edit and write steps, in order (no Git needed). */
export function replyDiff(m: Message, path: string): string {
  return (m.tools ?? [])
    .filter(t => t.ok && (t.name === 'edit_file' || t.name === 'write_file') && t.args?.path === path && t.detail)
    .map(t => String(t.detail).replace(/\n$/, ''))
    .join('\n');
}

/** One line of a diff with its line numbers: `next` in the file after the change (added and
 *  unchanged lines), `prev` before it (removed and unchanged lines). Headers have neither.
 *  Hunk headers carry their 0-based `hunk` index for single-hunk staging. */
export interface DiffLine { kind: LineKind; text: string; prev: number | null; next: number | null; hunk?: number }

export function diffLines(diff: string): DiffLine[] {
  let prev = 1, next = 1, hunk = -1;
  return detailLines({ name: 'edit_file', ok: true, detail: diff }).map(({ kind, text }) => {
    const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(text);
    if (h) { prev = +h[1]; next = +h[2]; hunk += 1; return { kind, text, prev: null, next: null, hunk }; }
    if (/^(\+\+\+|---) |^diff |^index |^\\ /.test(text)) return { kind, text, prev: null, next: null };
    if (kind === 'add') return { kind, text, prev: null, next: next++ };
    if (kind === 'del') return { kind, text, prev: prev++, next: null };
    return { kind, text, prev: prev++, next: next++ };
  });
}

/** Builds a single-hunk unified patch for `git_stage_hunk` / `git_unstage_hunk`.
 *  Returns null for whole-file additions or deletions (`/dev/null`), missing hunks, or unchanged hunks. */
export function extractHunkPatch(path: string, diff: string, hunkIndex: number): string | null {
  if (hunkIndex < 0 || !diff) return null;
  const lines = diff.replace(/\n$/, '').split('\n');
  let oldHeader: string | null = null;
  let newHeader: string | null = null;
  let currentHunk = -1;
  let hunkHeader: string | null = null;
  const body: string[] = [];
  for (const line of lines) {
    if (currentHunk < 0) {
      if (line.startsWith('--- ')) { oldHeader = line; continue; }
      if (line.startsWith('+++ ')) { newHeader = line; continue; }
    }
    if (/^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/.test(line)) {
      currentHunk += 1;
      if (currentHunk === hunkIndex) { hunkHeader = line; continue; }
      if (currentHunk > hunkIndex) break;
      continue;
    }
    if (currentHunk === hunkIndex) {
      if (/^diff --git /.test(line)) break;
      body.push(line);
    }
  }
  if (!hunkHeader) return null;
  if (oldHeader?.startsWith('--- /dev/null') || newHeader?.startsWith('+++ /dev/null')) return null;
  if (!body.some(l => l.startsWith('+') || l.startsWith('-'))) return null;
  const from = oldHeader ?? `--- a/${path}`;
  const to = newHeader ?? `+++ b/${path}`;
  return `${from}\n${to}\n${hunkHeader}\n${body.join('\n')}\n`;
}

/** A comment on one line of a diff, sent with the next message of its chat. A new chat has no id
 *  yet (null) in any project, so the project tells those apart. */
export interface DiffComment { id: number; project: string | null; chat: string | null; path: string; line: number; removed: boolean; code: string; text: string }

/** Whether a comment belongs to the open chat of the open project. */
export const ownComment = (c: DiffComment, at: { project: string | null; chat: string | null }) => c.project === at.project && c.chat === at.chat;

/** The comments as plain text after the user's message, so Gemini reads exactly what the user sees. */
export function withComments(text: string, comments: DiffComment[]): string {
  if (!comments.length) return text;
  const lines = comments.map(c => {
    const code = c.code.replace(/^[+\- ]/, '').trim().slice(0, 120);
    return `- \`${c.path}\` ${c.removed ? 'removed line' : 'line'} ${c.line}${code ? ` (\`${code}\`)` : ''}: ${c.text.trim()}`;
  });
  return `${text ? text + '\n\n' : ''}My comments on the changes:\n${lines.join('\n')}`;
}

/** The branch line under the project: its name (or the detached commit) and how it stands
 *  against its upstream, in words. */
export function gitBranchLine(g: { branch: string | null; head?: string; upstream?: string; ahead: number; behind: number }): { name: string; state: string; title: string } {
  const name = g.branch ?? `detached at ${g.head ?? 'a commit'}`;
  const parts = [g.ahead > 0 && `${g.ahead} ahead`, g.behind > 0 && `${g.behind} behind`].filter(Boolean).join(', ');
  const state = !g.branch ? '' : !g.upstream ? 'not pushed yet' : parts || 'up to date';
  return { name, state, title: g.upstream ? `${name}: ${state} with ${g.upstream}` : name };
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

/** A question, plan or step that the user has not decided yet. */
export function inputWaits(input: Input | null | undefined): boolean {
  const r = input?.request ?? input?.step_request;
  return !!r && r.staged == null;
}

/** The chat the user can see, which the core marks read: none on the Settings page, and none while
 *  the start screen covers the workspace (not launched, failed, or a step that needs the user). */
export function shownChat(s: { view: 'chat' | 'settings'; launched: boolean; startup: StartupState | null; chat: string | null }): string | null {
  const covered = !s.launched || !!s.startup?.fatal || !!s.startup?.steps.some(x => x.status === 'needs_user');
  return s.view === 'settings' || covered ? null : s.chat;
}

/** The chats that wait for the user, in list order: an undecided question, plan or step, and the
 *  running turn when it holds an approval or asks about another account. */
export function waitingChats(chats: ChatSummary[], running: string | null,
  live: { ask?: unknown; offer?: { automatic: boolean; answered?: string } | null } | null): string[] {
  const ids = chats.filter(c => c.waiting).map(c => c.id);
  const asks = !!live && (!!live.ask || (!!live.offer && !live.offer.automatic && !live.offer.answered));
  if (running && asks && !ids.includes(running)) ids.push(running);
  return ids;
}

/** How a command stands, in a word or two, and its tone. */
export function commandState(c: CommandSummary): { word: string; tone: 'run' | 'ok' | 'bad' | 'muted' } {
  if (c.ended_at == null) return c.stopped ? { word: 'Stopping', tone: 'muted' } : { word: 'Running', tone: 'run' };
  if (c.stopped) return { word: c.stop_reason === 'turn_end_limit' || c.stop_reason === 'total_limit' || c.stop_reason === 'timeout' ? 'Timed out' : 'Stopped', tone: 'muted' };
  if (c.exit_code === 0) return { word: 'Done', tone: 'ok' };
  return c.exit_code == null ? { word: 'Ended', tone: 'muted' } : { word: `Exit code ${c.exit_code}`, tone: 'bad' };
}

const STOPPED_BY: Record<string, string> = {
  user: 'You stopped it.',
  tool: 'Gemini stopped it.',
  turn: "It stopped when Gemini's reply was stopped.",
  timeout: "It reached the project action's time limit.",
  turn_end_limit: "It stopped by itself 10 minutes after Gemini's reply ended.",
  total_limit: 'It stopped by itself after running for 60 minutes.',
};

/** Why a command stopped, or when it will stop by itself (ADR 0021); null when there is nothing to say. */
export function commandLimit(c: CommandSummary): string | null {
  if (c.stop_reason) return STOPPED_BY[c.stop_reason] ?? null;
  if (c.ended_at != null || c.expires_at == null) return null;
  const at = new Date(c.expires_at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  return `Stops by itself at ${at} if it is still running.`;
}

/** Where a command ran: null in the project folder itself, a relative path inside it, else the full path. */
export function commandFolder(folder: string, project: string | undefined): string | null {
  const f = folder.replace(/[\\/]+$/, '');
  if (!project) return f;
  const root = project.replace(/[\\/]+$/, '');
  if (f.toLowerCase() === root.toLowerCase()) return null;
  return f.toLowerCase().startsWith(`${root.toLowerCase()}\\`) ? f.slice(root.length + 1) : f;
}

// ---------- check results (ADR 0014) ----------
export type CheckTone = 'ok' | 'bad' | 'muted' | 'stale';

/** A check result in words: its state, and how it ended. "Out of date" keeps what it said before. */
export function checkView(c: CheckSummary): { word: string; tone: CheckTone; detail: string } {
  const ended = c.exit_code === 0 ? 'passed' : c.exit_code != null ? `failed with exit code ${c.exit_code}` : 'ended';
  switch (c.state) {
    case 'passed': return { word: 'Passed', tone: 'ok', detail: '' };
    case 'failed': return c.stop_reason === 'failed_to_start'
      ? { word: 'Did not start', tone: 'bad', detail: '' }
      : { word: 'Failed', tone: 'bad', detail: c.exit_code != null ? `exit code ${c.exit_code}` : '' };
    case 'stopped': return { word: c.stop_reason === 'timeout' ? 'Timed out' : 'Stopped', tone: 'muted', detail: c.ended_at == null ? 'the app closed while it ran' : '' };
    case 'stale': return { word: 'Out of date', tone: 'stale', detail: `${ended} before files changed` };
  }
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

/** While tools are running, the trailing text can still precede another step.
 *  Keep it in the work list until the completed reply gives us the final split. */
export function liveSegments(seg: Message['segments'] | null | undefined, tools: number): Message['segments'] | null {
  if (!seg) return null;
  const order = seg.work.flatMap(w => ('tool' in w ? [w.tool] : []));
  if (order.length > tools || !order.every((t, i) => t === i)) return null;
  if (order.length === tools && !seg.answer.length) return seg;
  const rest = Array.from({ length: tools - order.length }, (_, i) => ({ tool: order.length + i }));
  return { work: [...seg.work, ...(seg.answer.length ? [{ blocks: seg.answer }] : []), ...rest], answer: [] };
}

/** What a screen reader needs to know about the open chat, sampled from the store. */
export interface Spoken { chat: string | null; turn: number | null; running: boolean; asks: boolean; waits: boolean; error: string | null }

/** Samples the store for `announcement`. A chat counts as opened only once its messages are read:
 *  opening one clears them, and a question that loads with them is not news. */
export function spokenOf(s: { chat: string | null; turn: number | null; running: string | null; input: Input | null; messages: Message[];
  live: { ask?: unknown; offer?: { automatic: boolean; answered?: string } | null } | null }): Spoken {
  const here = s.chat != null && s.running === s.chat;
  return {
    chat: s.messages.length ? s.chat : null, turn: s.turn, running: here, waits: inputWaits(s.input),
    asks: here && !!s.live && (!!s.live.ask || (!!s.live.offer && !s.live.offer.automatic && !s.live.offer.answered)),
    error: here ? null : s.messages.findLast(m => m.role === 'gemini')?.error ?? null,
  };
}

/** The one sentence a screen reader hears when the open chat's turn changes: it started, it needs a
 *  decision, it ended or failed. Never the streamed text. Null when nothing worth saying changed. */
export function announcement(prev: Spoken, now: Spoken): string | null {
  // A new turn in the open chat. Keyed by the turn, not the chat: a new chat gets its id as it sends.
  const started = now.running && now.turn !== prev.turn;
  if (prev.chat !== now.chat) return started ? 'Gemini started.' : null;
  const say: string[] = [];
  if (started) say.push('Gemini started.');
  if (prev.running && !now.running) say.push(now.error ? `Gemini failed: ${now.error}` : 'Gemini finished.');
  if (!prev.asks && now.asks) say.push('Gemini needs your approval.');
  if (!prev.waits && now.waits) say.push('Gemini is waiting for your answer.');
  return say.length ? say.join(' ') : null;
}

// Markers hug the text: "** now**" is not bold in Markdown, " **now**" is.
const mark = (t: string, m: string) => {
  const core = t.trim(), at = t.indexOf(core);
  return core ? t.slice(0, at) + m + core + m + t.slice(at + core.length) : t;
};
const inlineMarkdown = (c: Inline[]) => c.map(x => {
  if (x.cite) return x.cite.map(n => `[${n}]`).join('');
  if (x.m) return `$${x.s}$`;
  if (x.br) return '  \n';
  let t = x.code ? `\`${x.s}\`` : x.s;
  if (x.b) t = mark(t, '**');
  if (x.i) t = mark(t, '*');
  if (x.del) t = mark(t, '~~');
  return x.href ? `[${t}](${mdUrl(x.href)})` : t;
}).join('').replaceAll('****', ''); // adjacent bold pieces ("**a (**`b`**)**") read as one bold run

/** A link destination that stays one in Markdown: brackets, spaces and angle brackets escaped. */
const mdUrl = (url: string) => url.replace(/[()\s<>]/g, c => `%${c.charCodeAt(0).toString(16).toUpperCase().padStart(2, '0')}`);
/** A Windows path without its verbatim prefix, for display: \\?\C:\x is C:\x, \\?\UNC\host\x is \\host\x. */
export const plainPath = (p: string) => p.startsWith('\\\\?\\UNC\\') ? `\\${p.slice(7)}` : p.startsWith('\\\\?\\') ? p.slice(4) : p;

/** A Markdown link whose text is plain words (a page title), so its brackets and backslashes stay text. */
export const mdLink = (text: string, url: string) => `[${text.replace(/[\\[\]]/g, c => `\\${c}`)}](${mdUrl(url)})`;

/** A reply's blocks as Markdown, for Copy: what Gemini wrote, in the form it would be pasted elsewhere. */
export function blocksMarkdown(blocks: Block[], indent = ''): string {
  return blocks.map(b => {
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
function blocksText(blocks: Block[]): string {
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

/** What a reply's fold shows (its steps, and the text between them), in lower case, for find in chat. */
/** The user's steering messages in a reply, each with the step (counted from 1) whose result carried it to Gemini. */
export function steersOf(tools: ToolEvent[]): { after: number; text: string }[] {
  return tools.flatMap((t, i) => (t.steered ?? []).filter(m => typeof m?.text === 'string' && m.text.trim()).map(m => ({ after: i + 1, text: m.text })));
}

export function foldText(tools: ToolEvent[], work?: NonNullable<Message['segments']>['work']): string {
  const steps = tools.map(t => [stepVerb(t), stepArg(t), t.summary || (t.ok ? 'done' : 'failed'), ...(t.steered ?? []).map(m => m.text),
    ...detailLines(t).map(l => l.text), ...(t.args?.plan ?? []).map(p => p.step)].join('\n'));
  const between = (work ?? []).map(w => ('blocks' in w ? blocksText(w.blocks) : ''));
  return [...steps, ...between].join('\n').toLowerCase();
}

/** The words find in chat looks for, in lower case ('' while the bar is shut or empty). */
export const findQuery = (find: string | null) => (find ?? '').trim().toLowerCase();

/** Active chats in display order: pinned first, then most recently updated. */
export function orderedChats(chats: ChatSummary[]): ChatSummary[] {
  return [...chats].filter(c => !c.archived).sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned) || b.updated - a.updated);
}

/** Next or previous active chat for Ctrl+Tab / Ctrl+Shift+Tab (wraps around). */
export function stepChat(chats: ChatSummary[], current: string | null, delta: 1 | -1): ChatSummary | null {
  const list = orderedChats(chats);
  if (!list.length) return null;
  const i = current ? list.findIndex(c => c.id === current) : -1;
  if (i < 0) return delta > 0 ? list[0] : list[list.length - 1];
  return list[(i + delta + list.length) % list.length];
}

/** 1-based quick jump slot (Ctrl+1 through Ctrl+9). */
export function chatAtSlot(chats: ChatSummary[], slot: number): ChatSummary | null {
  if (!Number.isInteger(slot) || slot < 1) return null;
  return orderedChats(chats)[slot - 1] ?? null;
}

/** Next waiting chat ID for Ctrl+Alt+A (cycles when multiple wait). */
export function nextWaitingChat(waiting: string[], current: string | null): string | null {
  if (!waiting.length) return null;
  const i = current ? waiting.indexOf(current) : -1;
  if (i < 0) return waiting[0];
  return waiting[(i + 1) % waiting.length];
}

export interface PaletteMatchable {
  title: string;
  subtitle?: string;
  keywords?: string;
}

/** Filters and ranks command palette items by multi-word case-insensitive match (title prefix > title hit > metadata). */
export function rankPalette<T extends PaletteMatchable>(items: T[], query: string): T[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return items;
  const scored: { item: T; score: number; index: number }[] = [];
  items.forEach((item, index) => {
    const title = item.title.toLowerCase();
    const hay = `${title} ${(item.subtitle ?? '').toLowerCase()} ${(item.keywords ?? '').toLowerCase()}`;
    if (!words.every(w => hay.includes(w))) return;
    let score = 0;
    for (const w of words) {
      if (title.startsWith(w)) score += 30;
      else if (title.includes(w)) score += 15;
      else score += 5;
    }
    scored.push({ item, score, index });
  });
  scored.sort((a, b) => b.score - a.score || a.index - b.index);
  return scored.map(s => s.item);
}

/** One suggestion on the new-chat screen: what the app knows about the project, most useful first. */
export interface Suggestion {
  key: 'review' | 'check' | 'agents' | 'continue' | 'explore' | 'bugs' | 'research' | 'image' | 'script';
  label: string;
  /** Short fact on the right: "3 files", "2h ago". */
  meta?: string;
  /** Text it puts in the composer; absent for review (its own action) and continue (opens the chat). */
  text?: string;
  /** The chat Continue opens. */
  chat?: string;
}

export function newChatSuggestions(p: {
  uncommitted: number; failedCheck: string | null; noAgents: boolean;
  lastChat: { id: string; title: string; updated: number } | null; now: number;
  /** A chat without a project: starters for one-off work instead of the project's. */
  plain?: boolean;
}): Suggestion[] {
  const out: Suggestion[] = [];
  if (p.plain) {
    if (p.lastChat) out.push({ key: 'continue', label: `Continue “${p.lastChat.title}”`, meta: ago(p.lastChat.updated, p.now), chat: p.lastChat.id });
    out.push({ key: 'research', label: 'Research a topic in depth', meta: 'Deep research', text: '/deepresearch ' });
    out.push({ key: 'image', label: 'Make an image', text: '/imagine ' });
    out.push({ key: 'script', label: 'Write a small script', text: 'Write a small script that ' });
    return out;
  }
  if (p.uncommitted > 0) out.push({ key: 'review', label: 'Review my uncommitted changes', meta: `${p.uncommitted} ${p.uncommitted === 1 ? 'file' : 'files'}` });
  if (p.failedCheck) out.push({ key: 'check', label: `Fix the failing ${p.failedCheck} check`, text: `The ${p.failedCheck} check fails. Run it, find the cause and fix it.` });
  if (p.noAgents) out.push({ key: 'agents', label: 'Create AGENTS.md', meta: 'Gemini reads it in every chat', text: 'Write an AGENTS.md for this project: how to build, test and run it, and the rules to follow.' });
  if (p.lastChat) out.push({ key: 'continue', label: `Continue “${p.lastChat.title}”`, meta: ago(p.lastChat.updated, p.now), chat: p.lastChat.id });
  out.push({ key: 'explore', label: 'Explain how this project is organised', text: 'Explain how this project is organised and where to start reading.' });
  out.push({ key: 'bugs', label: 'Find likely bugs', text: 'Look for likely bugs and list them with the file and line.' });
  return out.slice(0, 4);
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

/** The start-up list of interrupted chats: each chat whose last reply the app closed on, newest first.
 *  The core finds them once at start; a chat leaves the list when a new turn starts or it is kept paused. */
export function interruptedChats(chats: ChatSummary[]): ChatSummary[] {
  return chats.filter(c => c.interrupted && !c.archived).sort((a, b) => b.updated - a.updated);
}

/** The heading of that list. */
export function interruptedHeading(n: number): string {
  return n === 1 ? 'A chat stopped when the app closed' : `${n} chats stopped when the app closed`;
}

/** Settings -> Storage: what each part of the data folder is, in plain words. */
export const STORAGE_PARTS: Record<StoragePartId, { label: string; text: string }> = {
  chats: { label: 'Chats', text: 'Your chats, their backup copy and what Gemini can recall from older turns.' },
  browser: { label: 'Google sign-in and browser data', text: 'The app’s own browser, which keeps you signed in to Gemini.' },
  undo: { label: 'Undo history', text: 'What Gemini’s edits replaced, so you can undo them, and files an undo removed (kept 30 days).' },
  checks: { label: 'Check results', text: 'The last output of each project’s checks.' },
  looks: { label: 'Images Gemini looked at', text: 'Small copies shown in the work steps.' },
  attachments: { label: 'Attachments', text: 'Files you attached or pasted into a message.' },
  worktrees: { label: 'Worktrees', text: 'Separate checkouts for chats on their own branch. Remove one from its chat.' },
  harness: { label: 'Harness runs', text: 'Records of runs and their private copies.' },
  other: { label: 'Settings and other files', text: 'Settings, the saved connection, agent files and the rest.' },
};

/** The parts that hold anything, largest first, with each one's share of the total in whole percent. */
export function storageRows(report: StorageReport) {
  return report.parts.filter(p => p.bytes > 0).sort((a, b) => b.bytes - a.bytes)
    .map(p => ({ ...p, ...STORAGE_PARTS[p.id], share: report.total ? Math.round((p.bytes / report.total) * 100) : 0 }));
}

/** The line on messages held at Gemini's usage limit: when they go, in the 24-hour clock of this
 *  computer, with the day when it is not today. */
export function heldText(until: number, now = Date.now()): string {
  const at = new Date(until), today = new Date(now);
  const time = `${String(at.getHours()).padStart(2, '0')}:${String(at.getMinutes()).padStart(2, '0')}`;
  const days = Math.round((new Date(at.getFullYear(), at.getMonth(), at.getDate()).getTime() - new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime()) / 86_400_000);
  const when = days <= 0 ? time : days === 1 ? `tomorrow at ${time}` : `${at.toLocaleDateString(undefined, { weekday: 'long' })} at ${time}`;
  return `Sends ${days <= 0 ? 'at ' : ''}${when}, when the usage limit resets`;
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

/** The columns the user can resize by dragging their inner edge (owner, 2026-12-20: "the side bars
 *  should have that arrow thing to resize"): the sidebar, the panel's lists, and its wide views (a
 *  file, a diff, a subagent). Each keeps its own width; when the window is too small for all of them, the columns give way
 *  together (flex shrink down to their `min`) and the chat keeps CHAT_MIN. */
export type Column = 'sidebar' | 'panel' | 'view';
export const COLUMNS: Record<Column, { min: number; max: number; reset: number }> = {
  sidebar: { min: 200, max: 420, reset: 264 },
  panel: { min: 260, max: 560, reset: 320 },
  view: { min: 320, max: 960, reset: 560 },
};
export const CHAT_MIN = 440;
/** A saved width brought within its column's limits (a missing or broken one is the default). */
export function columnWidth(c: Column, w: unknown): number {
  const { min, max, reset } = COLUMNS[c];
  return typeof w === 'number' && Number.isFinite(w) ? Math.round(Math.min(max, Math.max(min, w))) : reset;
}
/** The widest a column may be dragged with `others` px taken by the rest of the row. */
export function columnMax(c: Column, viewport: number, others: number): number {
  const { min, max } = COLUMNS[c];
  return Math.max(min, Math.min(max, viewport - others - CHAT_MIN));
}
