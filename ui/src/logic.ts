// Pure rules of the UI, kept apart from React so they can be tested.
import { FilePen, Map as MapIcon, ShieldCheck, ShieldOff, Zap, type LucideIcon } from 'lucide-react';
import type { AgentCopy, PullLink, PullStanding, Queued, BinEntry, StorageReport, StoragePartId, ActionApproval, AgentInfo, AutoCheck, CheckSummary, TurnReceipt, Ask, Block, ChatSummary, CommandSummary, GitFile, Inline, Input, Message, Modes, Perm, PlanStep, QueueSnapshot, QuitWork, StartupState, SuggestedRule, ToolEvent, Usage, Wakes } from './tauri';

// What Gemini may do in a turn. The backend enforces it; these are the words the user sees.
/** Each mode in full (`text`) and in one line for the mode menu (`short`; the menu shows the full text of
 *  each mode in its tooltip, from the ⓘ beside its name). */
/** What the user knows an answer style by. */
export const styleName = (name: string) => ({ short: 'Short', explaining: 'Explaining', teaching: 'Teaching' } as Record<string, string>)[name] ?? name;

export const PERMS: Record<Perm, { label: string; short: string; text: string }> = {
  plan: { label: 'Plan', short: 'Reads and plans, changes nothing', text: 'Gemini can list and read files, update the plan and save notes about the project. File changes and commands are blocked.' },
  ask: { label: 'Ask first', short: 'Asks before every change or command', text: 'Gemini asks before changing files, running commands, reading web pages or taking screenshots, unless one of your rules allows it.' },
  accept_edits: { label: 'Accept edits', short: 'Edits, moves and deletes files', text: "Gemini can create, edit, move and delete files without asking. You can undo these changes. It asks before commands, web pages and screenshots. If this project has approved hooks or MCP servers, an edit can change what they run." },
  auto: { label: 'Auto', short: 'Asks before risks and new programs', text: 'Gemini works without asking, except before screenshots, notes for every project and commands that may delete or overwrite files, discard Git changes, push, publish, deploy, install software, change system or Git settings, touch secrets or Progravity\'s own settings, or do something unclear. It asks once about each program that is new to the project.' },
  full_access: { label: 'Full access', short: 'Runs commands without asking', text: 'Gemini can delete files, discard changes, push and take screenshots without asking. Media generation still needs your confirmation.' },
};
export const PERM_ICON: Record<Perm, LucideIcon> = { plan: MapIcon, ask: ShieldCheck, accept_edits: FilePen, auto: Zap, full_access: ShieldOff };
/** Only Full access has a colour: the others differ in what they do, not in danger. */
export const permTone = (p: Perm): string => (p === 'full_access' ? 'text-bad' : 'text-muted');

/** The modes a new chat may start in by itself: never Auto or Full access. */
/** The modes from the strictest to the loosest, as the core ranks them (chat.rs `Permission::rank`). */
const STRICT_FIRST: readonly Perm[] = ['plan', 'ask', 'accept_edits', 'auto', 'full_access'];
export const stricter = (a: Perm, b: Perm): Perm => (STRICT_FIRST.indexOf(a) < STRICT_FIRST.indexOf(b) ? a : b);

export const NEW_CHAT_PERMS = ['plan', 'ask', 'accept_edits'] as const satisfies readonly Perm[];
export type NewChatPerm = (typeof NEW_CHAT_PERMS)[number];
export const isNewChatPerm = (v: unknown): v is NewChatPerm => NEW_CHAT_PERMS.includes(v as NewChatPerm);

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
/** A message as the user typed it: the chat shows `/imagine a cat`, not the instruction Gemini got.
 *  Other text is unchanged. */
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

/** What still runs when the user quits, and what quitting does to it. */
export function quitText({ chats, commands }: QuitWork): string {
  const chat = chats === 1 ? 'a chat' : `${chats} chats`;
  if (!chats) return 'A command is still running. Quitting ends it.';
  return `Gemini is still working in ${chat}${commands ? ' and a command is running' : ''}. Quitting stops ${chats > 1 || commands ? 'them' : 'it'}. The text so far is kept, and you can continue ${chats === 1 ? 'the chat' : 'each chat'} next time.`;
}

export type ConnState = 'ok' | 'busy' | 'you' | 'bad';
export interface ConnView { state: ConnState; text: string; action: string | null }

/** Its status mark (ui.tsx). */
export const CONN_MARK = { ok: 'ok', busy: 'work', you: 'you', bad: 'bad' } as const;

/** The core's connection string, in the user's words, with the one action that helps. */
export function connView(s: string): ConnView {
  const v = (state: ConnState, text: string, action: string | null = null) => ({ state, text, action });
  if (s === 'connected') return v('ok', 'Connected to Gemini');
  if (s.startsWith('sign in')) return v('you', 'Sign in to Gemini in the window that opened', 'Open Gemini');
  if (s.startsWith('Google asks')) return v('you', 'Google wants to check you are not a robot. Answer it in the Gemini window', 'Open Gemini');
  const retry = s.match(/trying again in (\d+) min/);
  if (s.startsWith('failed') && retry) return v('bad', `Gemini refused the connection. Trying again in ${retry[1]} min`, 'Show Gemini');
  if (s.startsWith('failed')) return v('bad', 'Could not connect to Gemini', 'Show Gemini');
  if (s.startsWith('waiting for network')) return v('busy', 'No internet connection. Progravity reconnects by itself');
  if (s.includes('still publishing')) return v('busy', 'Cloudflare is publishing the stable address');
  if (s.includes('set up the stable address again')) return v('bad', 'The stable address refused this app. Set it up again', 'Open Settings');
  if (s.startsWith('waiting for the stable address')) return v('busy', 'Connecting to the stable address');
  return v('busy', 'Connecting to Gemini');
}

// A step's verb. A call that failed did not happen, so it gets the plain verb ("Write README.md, denied").
const DONE: Record<string, string> = {
  list_context_folders: 'Listed other folders',
  list_files: 'Listed', read_file: 'Read', view_media: 'Asked to see', edit_file: 'Edited', edit_many_files: 'Edited', write_file: 'Wrote', delete_file: 'Deleted', move_file: 'Moved', exec_command: 'Ran', write_stdin: 'Command', update_plan: 'Plan',
  glob: 'Found', grep_search: 'Searched', read_many_files: 'Read', web_fetch: 'Read page', ask_user: 'Asked you', exit_plan_mode: 'Plan sent',
  start_agent: 'Started subagent', propose_agents: 'Proposed', wait_agent: 'Waited for', cancel_agent: 'Stopped subagent', list_agents: 'Listed subagents',
  use_skill: 'Used skill', remember: 'Remembered', screenshot: 'Looked at', generate_image: 'Generated image', generate_video: 'Generated video', generate_music: 'Generated music', deep_research: 'Deep research', save_image: 'Saved image',
  mcp_list_tools: 'Listed MCP tools', mcp_call: 'Called MCP tool',
  run_action: 'Ran action', run_script: 'Ran a script', list_actions: 'Listed actions', recall: 'Looked back', step_for_you: 'Asked you to do',
};
const FAILED: Record<string, string> = {
  list_context_folders: 'List other folders',
  list_files: 'List', read_file: 'Read', view_media: 'Ask to see', edit_file: 'Edit', edit_many_files: 'Edit', write_file: 'Write', delete_file: 'Delete', move_file: 'Move', exec_command: 'Run', write_stdin: 'Command', update_plan: 'Plan',
  glob: 'Find', grep_search: 'Search', read_many_files: 'Read', web_fetch: 'Read page', ask_user: 'Ask you', exit_plan_mode: 'Send plan',
  start_agent: 'Start subagent', propose_agents: 'Propose', wait_agent: 'Wait for', cancel_agent: 'Stop subagent', list_agents: 'List subagents',
  use_skill: 'Use skill', remember: 'Remember', screenshot: 'Look at', generate_image: 'Generate image', generate_video: 'Generate video', generate_music: 'Generate music', deep_research: 'Deep research', save_image: 'Save image',
  mcp_list_tools: 'List MCP tools', mcp_call: 'Call MCP tool',
  run_action: 'Run action', run_script: 'Run a script', list_actions: 'List actions', recall: 'Look back', step_for_you: 'Ask you to do',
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
  : t.name === 'recall' && t.args?.chat ? 'Read chat' : t.name === 'recall' && t.args?.scope === 'project' ? (t.ok ? 'Searched other chats' : 'Search other chats')
  : t.name === 'remember' && t.args?.suggest ? (t.ok ? 'Suggested a note' : 'Suggest a note')
  : t.ok && t.created ? 'Created' : (t.ok ? DONE : FAILED)[t.name] ?? t.name);

/** The note a reply offers for memory, which only the user's Keep saves. */
export function offeredNote(m: Message): { text: string; everywhere: boolean } | null {
  const a = m.tools?.find(t => t.name === 'remember' && t.ok && t.args?.suggest === true)?.args;
  return typeof a?.text === 'string' ? { text: a.text.trim(), everywhere: a.scope === 'global' } : null;
}

/** A URL as host and path, without the scheme ("example.com/docs/a"). */
export const shortUrl = (u: string) => u.replace(/^https?:\/\//i, '').replace(/\/$/, '');

/** A file of a folder beside the project, as the core names it too (tools.rs `other_name`): "[web] src/a.ts". */
const inFolder = (folder: unknown, path: string) => (typeof folder === 'string' && folder ? (path ? `[${folder}] ${path}` : `[${folder}]`) : path);
const isOutside = (path: string) => /^\[[\w.-]+\] /.test(path);
/** A step as one step for each file it changed, under the name that sets files of other folders apart. A step that
 *  changed one in the project, and any other, is itself. */
export const perFile = (t: ToolEvent): ToolEvent[] => {
  const folder = t.args?.context_folder;
  if (t.files) return t.files.map(({ path, summary, detail, created }) => ({ name: created ? 'write_file' : 'edit_file', ok: t.ok, args: { path: inFolder(folder, path) }, summary, detail, created }));
  return folder && (t.name === 'edit_file' || t.name === 'write_file') && typeof t.args?.path === 'string' ? [{ ...t, args: { path: inFolder(folder, t.args.path) } }] : [t];
};
/** "a.ts, b.ts, c.ts and 2 more" */
const listed = (names: string[]) => (names.length > 3 ? `${names.slice(0, 3).join(', ')} and ${names.length - 3} more` : names.join(', '));

export function stepArg(t: ToolEvent): string {
  const a = t.args ?? {};
  const s = (v: unknown) => (typeof v === 'string' ? v : '');
  const ctx = s(a.context_folder);
  const withCtx = (text: string) => inFolder(ctx, text);
  const where = (dir: unknown) => (s(dir) && s(dir) !== '.' ? ` in ${s(dir)}` : '');
  switch (t.name) {
    case 'list_context_folders': return '';
    case 'exec_command': return withCtx(s(a.cmd));
    case 'write_stdin': return `${a.kill ? 'stop' : 'session'} ${a.session_id ?? ''}${s(a.watch) && !a.kill ? `, watch for ${s(a.watch)}` : ''}`;
    case 'update_plan': return s(a.explanation);
    case 'glob': return withCtx(s(a.pattern) + where(a.dir_path));
    case 'grep_search': return withCtx(s(a.pattern) + where(a.dir_path));
    case 'read_many_files': {
      const items = [...(Array.isArray(a.files) ? a.files.map(f => s((f as { path?: unknown })?.path)) : []), ...(Array.isArray(a.include) ? a.include.map(s) : [])].filter(Boolean);
      return withCtx(listed(items));
    }
    case 'edit_many_files': {
      const items = (Array.isArray(a.files) ? a.files.map(f => s((f as { path?: unknown })?.path)) : []).filter(Boolean);
      return items.length > 3 ? `${items.slice(0, 3).join(', ')} and ${items.length - 3} more` : items.join(', ');
    }
    case 'move_file': {
      const from = s(a.from), to = s(a.to);
      return from && to ? `${from} → ${to}` : from || to;
    }
    case 'edit_file': if (Array.isArray(a.files)) return withCtx(listed(a.files.map(f => s((f as { path?: unknown })?.path)).filter(Boolean))); break;
    case 'web_fetch': return shortUrl(s(a.url));
    case 'ask_user': case 'exit_plan_mode': return '';
    case 'start_agent': return s(a.name) || s(a.agent) || s(a.brief);
    case 'propose_agents': {
      const names = Array.isArray(a.agents) ? a.agents.map(x => s((x as { name?: unknown })?.name)).filter(Boolean) : [];
      return listed(names) || 'subagents';
    }
    case 'wait_agent': return Array.isArray(a.handles) ? a.handles.map(s).join(', ') : 'subagents';
    case 'cancel_agent': return s(a.handle);
    case 'use_skill': return s(a.name) + (s(a.file) ? ` / ${s(a.file)}` : '');
    case 'remember': return s(a.text);
    case 'screenshot': return s(a.window) || 'the screen';
    case 'generate_image': case 'generate_video': case 'generate_music': return s(a.path) || s(a.prompt);
    case 'deep_research': return s(a.path) || s(a.question);
    case 'run_action': return s(a.name);
    case 'run_script': return s(a.purpose) || (a.script ? 'waited for it' : '');
    case 'list_actions': return '';
    // Which chat it read stands in the summary.
    case 'recall': return a.chat ? '' : s(a.query);
    case 'step_for_you': return s(a.title) || s(a.step);
    case 'mcp_list_tools': return s(a.server) || 'configured servers';
    case 'mcp_call': return [s(a.server), s(a.tool)].filter(Boolean).join('/');
  }
  const base = s(a.path) || (t.name === 'list_files' ? (ctx ? '' : 'top folder') : '');
  return withCtx(base);
}

export type LineKind = 'add' | 'del' | 'hunk' | null;
export interface Line { kind: LineKind; text: string }

/** A diff (edit_file, write_file) or command output, line by line. */
// Sentences that only instruct Gemini; the app's own text for it, never shown to the person.
const FOR_GEMINI = /^(Ask the user|Do not retry|Proceed with implementation|Stay in Plan mode|Treat this output|Or call start_agent)/;

/** The core's text for Gemini (a refused call, an approval, a stopped command), worded for the person
 *  who uses the app: "the user" becomes "you", and sentences that only instruct Gemini are left out
 *  Gemini itself still gets the original. What the core calls a turn is a reply here. */
export function forYou(said: string): string {
  const text = said.replace(/\b(the|this|that) turn\b/gi, '$1 reply');
  if (!/\buser\b/i.test(text) && !/(^|\s)(Ask the user|Do not retry)/.test(text)) return text;
  const sentences = text.split(/(?<=[.!?])\s+/);
  const kept = sentences.filter(s => !FOR_GEMINI.test(s));
  return (kept.length ? kept : sentences).join(' ')
    .replace(/\bThe user decision\b/g, 'Your decision')
    .replace(/\bThe user's\b/g, 'Your').replace(/\bthe user's\b/g, 'your')
    .replace(/\bThe user\b/g, 'You').replace(/\bthe user\b/g, 'you')
    .replace(/ in Progravity\./g, '.');
}

/** A message of the app that goes on with a reply the usage limit cut off. */
export const afterLimit = (q: { background?: { wake?: { limit?: boolean }[] } }): boolean => !!q.background?.wake?.some(n => n.limit);

/** The way on from a failed reply: Continue picks up the work it did, Try again asks the same once more. */
export type NextAction = 'Try again' | 'Continue';
/** What a failed reply's text and button say. The chat's last reply always has a button, and its text names that
 *  one; an older reply has none, so its text does not send the user looking for it. */
export function failureText(error: string, action: NextAction | null): string {
  const text = forYou(error);
  if (!action) {
    const kept = text.replace(/, (?:and )?then press (?:Try again|Continue)\b[^.]*\./gi, '.')
      .split(/(?<=[.!?])\s+/).filter(s => !/^(?:then )?(?:press )?(?:try again|continue)\b[^.]*\.$/i.test(s)).join(' ');
    return kept || text;
  }
  return text.replace(/\b(p)ress (?:Try again|Continue)\b/gi, `$1ress ${action}`)
    .replace(/(^|[.!?] )(?:Try again|Continue)\b(?= in a moment|[.,])/g, action === 'Try again' ? '$1Try again' : '$1Press Continue');
}
/** Continue when the reply got anywhere (its steps must not run twice), else Try again. */
export const nextAction = (m: Pick<Message, 'blocks' | 'tools'>): NextAction =>
  ((Array.isArray(m.blocks) && m.blocks.length) || m.tools?.length ? 'Continue' : 'Try again');

/** Whether a step's text is the app's own message rather than a tool's output: refusals and errors,
 *  and the plan approval's answer. */
const appWorded = (t: ToolEvent) => !t.ok || t.name === 'exit_plan_mode';

/** A step's short result beside it, in the app's words where they are the app's. `open`: it waits for the user
 *  and its approval is there to answer. `allowed`: they allowed it, and it runs now. */
export function stepSummary(t: ToolEvent, open = false, allowed = false): string {
  if (t.waits) return open ? 'Waits for you' : allowed ? 'Runs now' : 'Not answered, so it did not run';
  if (deniedStep(t)) return 'Denied by you';
  const s = t.summary || (t.ok ? 'done' : 'failed');
  return appWorded(t) ? forYou(s) : s;
}

const plainLines = (text: unknown): Line[] => (typeof text === 'string' && text ? text.replace(/\n$/, '').split('\n').map(line => ({ kind: null, text: line })) : []);
export const scriptCode = (t: ToolEvent) => plainLines(t.args?.code);
/** An error keeps its lines, which say where in the script it came from. */
export const scriptResult = (t: ToolEvent) => plainLines(t.detail).map(l => (t.ok ? l : { ...l, text: forYou(l.text) }));

/** A script and the steps of its calls. `steps` are those of the calls in `tools`. */
export interface ScriptRun { steps: number[]; own: number[] }
/** What its row says. It runs until a step of its own says how it ended. */
export function scriptView(r: ScriptRun, tools: ToolEvent[], live: boolean): { verb: string; what: string; mono: boolean; summary: string; bad: boolean; step: ToolEvent | null } {
  const own = r.own.map(i => tools[i]), end = own.find(t => t.summary !== 'still running'), code = own.find(t => t.args?.code);
  const running = !end && live, last = tools[r.steps.at(-1) ?? -1], n = r.steps.length;
  const calls = `${n} ${n === 1 ? 'call' : 'calls'}`, failed = r.steps.filter(i => !tools[i].ok && !tools[i].waits && !deniedStep(tools[i])).length;
  const purpose = stepArg({ name: 'run_script', ok: true, args: { purpose: own.map(t => t.args?.purpose).find(p => typeof p === 'string' && p) } });
  return {
    verb: running ? 'Running a script' : end?.ok ? 'Ran a script' : 'Script', mono: running && !!last,
    what: running && last ? `${stepVerb(last)} ${stepArg(last)}` : purpose, bad: !!end && !end.ok,
    summary: `${calls}${end && !end.ok ? ', then an error' : !end && !live ? ', then stopped' : failed ? `, ${failed} failed` : ''}`,
    // Its code and its result, also when a later call heard the result.
    step: code || end ? { name: 'run_script', ok: end?.ok ?? true, args: { code: code?.args?.code }, detail: end?.detail } : null,
  };
}

/** A step's detail as the thread shows it: an edit without the file names and line counts a patch carries (the step
 *  itself names the file), only where each part of it begins. */
export function stepLines(t: ToolEvent): Line[] {
  if (t.files) return perFile(t).flatMap(f => [{ kind: 'hunk' as const, text: stepArg(f) }, ...stepLines(f)]);
  if (t.name === 'run_script') return [...scriptCode(t), ...(t.detail ? [{ kind: 'hunk' as const, text: t.ok ? 'Result' : 'Error' }, ...scriptResult(t)] : [])];
  const lines = detailLines(t);
  if (t.name !== 'edit_file' && t.name !== 'edit_many_files' && t.name !== 'write_file' && t.name !== 'delete_file') return lines;
  if (t.name === 'edit_many_files') {
    const out: Line[] = [];
    for (const l of lines) {
      if (!l.kind && l.text.startsWith('--- ')) continue;
      if (!l.kind && l.text.startsWith('+++ ')) {
        out.push({ kind: 'hunk', text: l.text.replace(/^\+\+\+ b\//, '').replace(/^\+\+\+ /, '') });
        continue;
      }
      const at = l.kind === 'hunk' && /^@@ -\d+(?:,\d+)? \+(\d+)/.exec(l.text);
      out.push(at ? { kind: 'hunk', text: `Line ${at[1]}` } : l);
    }
    return out;
  }
  return lines.filter(l => l.kind || !/^(\+\+\+|---) /.test(l.text)).map(l => {
    const at = l.kind === 'hunk' && /^@@ -\d+(?:,\d+)? \+(\d+)/.exec(l.text);
    return at ? { kind: 'hunk', text: `Line ${at[1]}` } : l;
  });
}

export function detailLines(t: ToolEvent): Line[] {
  const diff = t.name === 'edit_file' || t.name === 'edit_many_files' || t.name === 'write_file' || t.name === 'delete_file';
  return String(appWorded(t) ? forYou(String(t.detail ?? '')) : t.detail ?? '').replace(/\n$/, '').split('\n').map(text => {
    let kind: LineKind = null;
    if (diff && !/^(\+\+\+|---) /.test(text)) kind = text[0] === '+' ? 'add' : text[0] === '-' ? 'del' : text.startsWith('@@') ? 'hunk' : null;
    return { kind, text };
  });
}

const ASK_TEXT: Record<string, string> = { edit_file: 'edit a file', edit_many_files: 'edit files', write_file: 'write a file', delete_file: 'delete a file', move_file: 'move a file', exec_command: 'run a command', write_stdin: 'send input to a command', web_fetch: 'read a web page', screenshot: 'take a screenshot', mcp_call: 'call an MCP tool', generate_image: 'generate an image', generate_video: 'generate a video', generate_music: 'generate music', deep_research: 'run a deep research and save its report into a file', save_image: 'save an image into a file',
  // A project's own notes are never asked about.
  remember: 'save a note for every project',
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
  /** What the step does, in Gemini's own words (`purpose`). Nothing is decided by it. */
  purpose: string | null;
  /** A held run_action: the user can allow it once or remember the exact action. */
  remember: boolean;
  /** Safe project-scoped allow rule suggested by the core for one-click "Always allow". */
  suggestRule: SuggestedRule | null;
  args: Record<string, unknown>;
}

/** Why Auto asks about a command that is not risky: a program it did not see in this project before (programs.rs). */
export function firstUse(programs: string[], plain: boolean): string {
  const names = programs.map(showUnseen), last = names.pop()!;
  return `First use of ${names.length ? `${names.join(', ')} and ${last}` : last} in ${plain ? 'your chats without a project' : 'this project'}. Allow remembers ${names.length ? 'them' : 'it'}.`;
}

/** A program and its arguments as one readable line (display only: arguments with spaces are quoted). */
export const commandLine = (program: string, args: string[]) =>
  [program, ...args].map(a => (!a || /[\s"]/.test(a) ? `"${a.replace(/"/g, '\\"')}"` : a)).join(' ');

const ruleScope = (plain: boolean) => (plain ? 'in chats without a project' : 'in this project');
/** The button that saves the rule. */
export const ruleLabel = ({ kind, pattern }: SuggestedRule, plain: boolean): string =>
  `Always allow ${kind !== 'tool' ? `“${pattern}”`
    : pattern === 'write_file' ? 'writing files'
    : pattern === 'edit_file' ? 'edits'
    : pattern === 'edit_many_files' ? 'multi-file edits'
    : pattern === 'delete_file' ? 'deleting files'
    : pattern === 'move_file' ? 'moving files'
    : pattern} ${ruleScope(plain)}`;

/** What an "Always allow" rule will let through, said exactly (permissions.rs: command rules match the
 *  words given plus any further arguments; web rules one exact host; MCP rules one tool). */
export function ruleCoverage(rule: SuggestedRule, plain: boolean): string {
  const tail = ' “Never” rules and Plan mode still win. Change it in Settings, Permissions.';
  switch (rule.kind) {
    case 'command': return `“Always allow” covers ${rule.pattern} and whatever follows it. Joined to another command, run through another shell or by its full path, it still asks.${tail}`;
    case 'web_fetch': return `“Always allow” covers pages on ${rule.pattern} only. Its subdomains and other sites still ask.${tail}`;
    case 'mcp': {
      const [server, tool] = rule.pattern.split('/');
      return `“Always allow” covers ${tool} on the ${server} server, with any input.${tail}`;
    }
    default:
      return rule.pattern === 'write_file' ? `“Always allow” lets Gemini create and overwrite any file ${ruleScope(plain)}.${tail}`
        : rule.pattern === 'edit_file' ? `“Always allow” lets Gemini change any file ${ruleScope(plain)}.${tail}`
        : rule.pattern === 'edit_many_files' ? `“Always allow” lets Gemini edit multiple files at once ${ruleScope(plain)}.${tail}`
        : rule.pattern === 'delete_file' ? `“Always allow” lets Gemini delete any file ${ruleScope(plain)}.${tail}`
        : rule.pattern === 'move_file' ? `“Always allow” lets Gemini move or rename any file ${ruleScope(plain)}.${tail}`
        : `“Always allow” covers ${rule.pattern} ${ruleScope(plain)}.${tail}`;
  }
}

// Characters that are not drawn, or that change the order the rest is drawn in: controls (not tab or line
// feed), bidirectional and zero-width marks, fillers and variation selectors. An emoji's own are part of it.
const EMOJI = /\p{Extended_Pictographic}(?:\uFE0F|\p{Emoji_Modifier}|\u200D\p{Extended_Pictographic})+|[0-9#*]\uFE0F\u20E3/u;
const UNSEEN = /(?![\t\n])[\p{Cc}\p{Cf}\u034F\u115F\u1160\u2028\u2029\u3164\uFE00-\uFE0F\uFFA0\u{E0100}-\u{E01EF}]/u;
const UNSEEN_OR_EMOJI = new RegExp(`${EMOJI.source}|(${UNSEEN.source})`, 'gu');
/** `text` with each such character as a mark (⟨U+202E⟩), so what is read is what runs. CR LF is a line end. */
export function showUnseen(text: string): string {
  return text.replace(/\r\n/g, '\n').replace(UNSEEN_OR_EMOJI, (all, c?: string) =>
    c ? `⟨U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}⟩` : all);
}

const hasUnseen = (x: unknown): boolean => typeof x === 'string' ? showUnseen(x) !== x.replace(/\r\n/g, '\n')
  : !!x && typeof x === 'object' && Object.entries(x).some(([k, v]) => hasUnseen(k) || hasUnseen(v));

/** More empty lines than this in a row are counted instead of drawn, so they push nothing out of view. */
const EMPTY_LINES = 3;
function askLines(kind: LineKind, mark: string, text: string): Line[] {
  const out: Line[] = [];
  let empty: Line[] = [];
  const flush = () => {
    if (empty.length > EMPTY_LINES) out.push({ kind: 'hunk', text: `${empty.length} empty lines${kind === 'add' ? ' added' : kind === 'del' ? ' removed' : ''}` });
    else out.push(...empty);
    empty = [];
  };
  for (const t of showUnseen(text).split('\n')) {
    if (t.trim()) { flush(); out.push({ kind, text: mark + t }); } else empty.push({ kind, text: mark + t });
  }
  flush();
  return out;
}

const ACTION_FIELDS: Record<string, string> = { name: 'its name', program: 'its program', arguments: 'its arguments', folder: 'its folder', timeout: 'its time limit' };
/** What changed since a project action was allowed, in one sentence. The app reports fields and files apart. */
export function changedSince(changes: string[]) {
  const what = changes.map(c => {
    const field = /^Action (\w+) changed\.?$/.exec(c)?.[1];
    return (field && ACTION_FIELDS[field]) ?? /^Project input changed: (.+)$/.exec(c)?.[1] ?? c.replace(/\.$/, '');
  });
  return `Changed since you allowed it: ${new Intl.ListFormat('en-GB').format(what)}.`;
}

/** What an approval card shows. Nothing in it is hidden from the user: unseen characters are marked, and
 *  a card that has some says so first. */
/** `name`: what the user knows the asking subagent by. */
export function askView(ask: Ask, name?: string): AskView {
  const v = askFields(ask, name);
  const see = (s: string | null) => s && showUnseen(s);
  const shown: AskView = {
    ...v, title: showUnseen(v.title), path: see(v.path), purpose: see(v.purpose), workdir: see(v.workdir), session: see(v.session), starts: see(v.starts),
    rest: v.rest.map(showUnseen), notes: v.notes.map(showUnseen),
    suggestRule: v.suggestRule && { ...v.suggestRule, pattern: showUnseen(v.suggestRule.pattern) },
  };
  if (hasUnseen([ask.args, ask.title])) shown.notes.unshift('This holds characters that cannot be seen or that change the reading order. They are shown as marks, such as ⟨U+202E⟩.');
  return shown;
}

/** A watch, in words: what Gemini waits for in the output, and how long. */
function watchNotes(take: (k: string) => unknown, a: Record<string, unknown>): string[] {
  if (typeof a.watch !== 'string') return [];
  const text = String(take('watch')).trim(), minutes = take('watch_minutes') ?? 10;
  if (!text) return ['Ends the watch of its output. The command goes on.'];
  if (a.background === true) take('background');
  return [`Gemini watches its output for "${text}" for ${minutes} ${minutes === 1 ? 'minute' : 'minutes'}. Lines that match, and its end, can start the next reply.`];
}

/** Gemini's words about its step, on one line and no longer than a sentence or two. */
function purposeLine(text: string): string | null {
  const line = text.replace(/\s+/g, ' ').trim();
  return line.length > 240 ? `${line.slice(0, 239)}…` : line || null;
}

/** The replacements in one file as lines, numbered in the order they apply when there are several. Null when the
 *  arguments are something else, which the card then shows as they are. */
function editText(a: Record<string, unknown>): { lines: Line[]; every: boolean } | null {
  type Edit = { old_string?: unknown; new_string?: unknown; replace_all?: unknown };
  const several = Array.isArray(a.edits), edits: Edit[] = several ? a.edits as Edit[] : [a];
  if (!edits.length || !edits.every(e => typeof e?.old_string === 'string')) return null;
  return { every: edits.some(e => e.replace_all === true), lines: edits.flatMap((e, i) => [
    ...(several ? [{ kind: 'hunk' as const, text: `Edit ${i + 1} of ${edits.length}${e.replace_all === true ? ', every occurrence' : ''}` }] : []),
    ...askLines('del', '-', e.old_string as string), ...askLines('add', '+', String(e.new_string ?? '')),
  ]) };
}

function askFields(ask: Ask, name?: string): AskView {
  const who = ask.worker ? `${name ? 'the ' : ''}subagent ${name || ask.worker}` : 'Gemini';
  const tool = (ask.tool || '').replace(/ /g, '_');
  const a = ask.args && typeof ask.args === 'object' ? ask.args : {};
  const shown = new Set<string>(['yield_ms']); // yield_ms is only how long to wait for output
  const take = (k: string) => { shown.add(k); return a[k]; };
  const lines = askLines;
  const files = tool === 'edit_file' && Array.isArray(a.files) ? a.files as Record<string, unknown>[] : null;
  const v: AskView = {
    title: files && files.length > 1 ? `Allow ${who} to change ${files.length} files?` : files && 'content' in (files[0] ?? {}) ? `Allow ${who} to write a file?` : ASK_TEXT[tool] ? `Allow ${who} to ${ASK_TEXT[tool]}?`
      : ask.worker ? `Allow ${who} to use a tool?` : ask.title || 'Allow Gemini to use a tool?',
    path: null, workdir: null, session: null, preview: [], notes: [], starts: null, limit: null, rest: [], held: ask.kind === 'call', purpose: null, remember: false, suggestRule: ask.suggest_rule ?? null, args: a,
  };
  if (typeof a.purpose === 'string') v.purpose = purposeLine(take('purpose') as string);
  const action = tool === 'run_action' && (a.action as ActionApproval['action'] | undefined)?.definition ? (a as unknown as ActionApproval) : null;
  // A folder beside the project: its name stands before each path.
  const folder = ['edit_file', 'write_file', 'exec_command'].includes(tool) && typeof a.context_folder === 'string' ? take('context_folder') : '';
  if (typeof a.path === 'string') v.path = inFolder(folder, take('path') as string);
  if (action) {
    // The resolved program and arguments, exactly as the app starts them; why it asks again, if it does.
    const { definition: d, program_path, launch_args } = action.action;
    take('action'); take('changes');
    v.title = `Allow ${who} to run the action "${d.name}"?`;
    v.preview = lines(null, '> ', commandLine(d.program, d.args));
    v.workdir = d.folder === '.' ? 'the project folder' : d.folder;
    v.starts = `Starts ${commandLine(program_path, launch_args)}`;
    if (d.timeout_ms) v.limit = `Stopped after ${duration(d.timeout_ms)} if still running.`;
    const changes = Array.isArray(action.changes) ? action.changes : [];
    if (changes.length) v.notes.push(changedSince(changes));
    v.remember = v.held;
  } else if (files && files.every(f => typeof f?.path === 'string' && (typeof f.content === 'string' || editText(f)))) {
    take('files');
    // One yes covers all of them: each is named above, and shown whole.
    v.path = inFolder(folder, files.map(f => f.path).join(', '));
    v.preview = files.flatMap(f => {
      const edit = editText(f);
      if (edit?.every) v.notes.push(`Replaces every occurrence in ${f.path}.`);
      return [{ kind: 'hunk' as const, text: `${f.path}${edit ? '' : ' (new file)'}` }, ...(edit?.lines ?? lines('add', '+', f.content as string))];
    });
  } else if (tool === 'edit_file' && editText(a)) {
    const edit = editText(a)!;
    ['old_string', 'new_string', 'replace_all', 'edits'].forEach(take);
    v.preview = edit.lines;
    if (edit.every) v.notes.push(a.edits ? 'Some edits replace every occurrence in the file, not just one.' : 'Replaces every occurrence in the file, not just one.');
  } else if (tool === 'edit_many_files' && Array.isArray(a.files)) {
    const files = take('files') as { path?: unknown; old_string?: unknown; new_string?: unknown; replace_all?: unknown; edits?: { old_string: string; new_string?: unknown; replace_all?: unknown }[] }[];
    let anyAll = false;
    v.preview = files.flatMap(f => {
      const label = typeof f?.path === 'string' ? f.path : '';
      if (Array.isArray(f?.edits)) {
        return f.edits.flatMap((e, i) => {
          if (e.replace_all === true) anyAll = true;
          return [
            { kind: 'hunk' as const, text: `${label} (${i + 1} of ${f.edits!.length}${e.replace_all === true ? ', every occurrence' : ''})` },
            ...lines('del', '-', String(e.old_string ?? '')),
            ...lines('add', '+', String(e.new_string ?? '')),
          ];
        });
      }
      if (f?.replace_all === true) anyAll = true;
      return [
        { kind: 'hunk' as const, text: `${label}${f?.replace_all === true ? ' (every occurrence)' : ''}` },
        ...lines('del', '-', String(f?.old_string ?? '')),
        ...lines('add', '+', String(f?.new_string ?? '')),
      ];
    });
    if (anyAll) v.notes.push('Some edits replace every occurrence in a file, not just one.');
  } else if (tool === 'delete_file') {
    v.notes.push('Deletes this file from the project. You can undo it afterwards.');
  } else if (tool === 'move_file') {
    const from = take('from'), to = take('to');
    if (typeof from === 'string' && typeof to === 'string') v.path = `${from} → ${to}`;
    v.notes.push('Moves or renames this file inside the project. You can undo it afterwards.');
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
  } else if (tool === 'remember' && a.scope === 'global' && typeof a.text === 'string') {
    take('scope');
    v.preview = lines(null, '', take('text') as string);
    v.notes.push('Gemini will read this note in every new chat, in all your projects.');
  } else if (tool === 'exec_command' && typeof a.cmd === 'string') {
    v.preview = lines(null, '> ', take('cmd') as string);
    if (a.workdir || folder) v.workdir = inFolder(folder, a.workdir ? String(take('workdir')) : '');
    v.notes.push(...watchNotes(take, a));
    if (a.background === true && !a.watch) { take('background'); v.notes.push('Runs on after the reply, for 60 minutes at most. Its end can start the next reply.'); }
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
    v.notes.push(...watchNotes(take, a));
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

export const DELIVERY: Record<TurnReceipt['delivery'], string> = {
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

/** A setting: its page, its name there, and other words for it. */
export type SettingEntry<S extends string = string> = [S, string, string];
/** The settings a search finds, names that start with it first; null while nothing is typed. */
export function settingsFor<S extends string>(all: SettingEntry<S>[], query: string, page: (s: S) => string): SettingEntry<S>[] | null {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return null;
  const rank = (e: SettingEntry<S>) => (e[1].toLowerCase().startsWith(words[0]) ? 0 : e[1].toLowerCase().includes(words[0]) ? 1 : e[2].includes(words[0]) ? 2 : 3);
  return all.filter(e => { const text = `${e[1]} ${e[2]} ${page(e[0])}`.toLowerCase(); return words.every(w => text.includes(w)); }).sort((a, b) => rank(a) - rank(b));
}

/** The shortcut sheet's search: a row matches by what it does (every word) or by its keys, typed with
 *  spaces or plus signs ("ctrl k", "Ctrl+K"). An empty search keeps every row. */
export function keyRowsFor<T extends [string, string, ...string[]]>(rows: T[], q: string): T[] {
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

/** Under a reply that worked in a copy of the project (chat/apart.rs): where its changes are. Nothing when it changed none. */
export function apartText(a: AgentCopy): string | null {
  if (a.state === 'branch') return `Gemini worked in its own copy of the project. Its commits are on the branch ${a.branch}, not in the project folder.`;
  if (a.state === 'kept') return 'Gemini worked in its own copy of the project, and you deleted that copy with its changes.';
  if (a.state !== 'back' || !(a.files.length || a.left.length || a.commits)) return null;
  return ['Gemini worked in its own copy of the project, because another chat worked in the folder.', a.files.length && 'Its changes are in the project now.',
    a.commits && `The commits it made are on the branch ${a.commits}.`, a.left.length && `Left out, because only you change such files: ${a.left.join(', ')}.`].filter(Boolean).join(' ');
}

/** What the picked chats' Archive or Move does: the chats it acts on and how many it leaves (a chat Gemini is
 *  working in, or one in a worktree, cannot move; Archive restores them instead when every one is archived). */
export function bulkPlan(chats: ChatSummary[], picked: string[], working: string[], to: 'archive' | 'move', project?: string) {
  const mine = picked.map(id => chats.find(c => c.id === id)).filter((c): c is ChatSummary => !!c);
  if (to === 'archive') {
    const restore = mine.length > 0 && mine.every(c => c.archived);
    return { restore, ids: mine.filter(c => !!c.archived === restore).map(c => c.id), left: 0 };
  }
  const stays = (c: ChatSummary) => working.includes(c.id) || !!c.worktree || !!c.copy;
  const ids = mine.filter(c => !stays(c) && c.project !== project).map(c => c.id);
  const left = mine.filter(stays).length;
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

/** A commit message for just these files, in the words the core uses for all of them (git.rs, suggest_message). */
export function commitWords(files: Pick<GitFile, 'path' | 'status'>[]): string {
  if (!files.length) return '';
  const verb = files.every(f => f.status === 'A' || f.status === '?') ? 'Add' : files.every(f => f.status === 'D') ? 'Remove' : 'Update';
  const more = files.length - 1;
  return `${verb} ${files.map(f => f.path).sort()[0].split('/').pop()}${more ? ` and ${more} more ${more === 1 ? 'file' : 'files'}` : ''}`;
}

/** How many changed files these lines stand for: a folder of new files is one line. */
export const fileCount = (files: GitFile[]) => files.reduce((n, f) => n + (f.files ?? 1), 0);
/** "1 file", "1,204 files". */
export const filesText = (n: number) => `${n.toLocaleString('en-US')} ${n === 1 ? 'file' : 'files'}`;

/** Why the panel shows no Git state, in words. A computer without Git is no fault to put right. */
export const gitTrouble = (error: string): string => /^Could not start Git: (program not found|No such file)/i.test(error)
  ? 'Git was not found on this computer, so changes are not shown here.' : `Git could not be read. ${error}`;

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

/** How many waiting messages of a chat can go as one: the first of the user's own in a row for one model and mode.
 *  The app joins the same ones (`joinable` in chat/interaction.rs). */
export function joinable(queue: Queued[]): number {
  const own = (q: Queued) => q.kind === 'message' && !q.background && !q.alone && !q.confirmed_media;
  const same = (a: Queued, b: Queued) => own(a) && own(b) && a.account === b.account
    && a.config.mode === b.config.mode && a.config.level === b.config.level && a.config.permission === b.config.permission;
  const start = queue.findIndex((q, i) => i + 1 < queue.length && same(q, queue[i + 1]));
  if (start < 0) return 0;
  const end = queue.findIndex((q, i) => i > start && !same(queue[start], q));
  return (end < 0 ? queue.length : end) - start;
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

/** Up and Down in the message box go through the chat's sent messages, as they were typed: `step` 1 is an older one, -1 a
 *  newer one, and after the newest comes the empty box. Never over a draft, so a message that was changed stays. `null`:
 *  the key does what it always does. */
export function recallSent(messages: Message[], draft: string, step: 1 | -1): string | null {
  const sent: string[] = [];
  for (const m of messages) {
    if (m.role !== 'user' || m.wake || !m.text?.trim()) continue;
    const text = typedText(m.text);
    const earlier = sent.indexOf(text);
    if (earlier >= 0) sent.splice(earlier, 1);
    sent.unshift(text);
  }
  const at = draft.trim() ? sent.indexOf(draft) : -1;
  if (draft.trim() && at < 0) return null;
  const to = at + step;
  return to === -1 ? (at < 0 ? null : '') : sent[to] ?? null;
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
export const fileName = (p: unknown) => (typeof p === 'string' ? p.split(/[\\/]/).pop() || p : '');

/** A turn's line after its title: how much it did, and what did not go as asked ("14 steps, ran 2 commands,
 *  1 denied by you"). The files it changed are in its receipt. The title holds the step count when it has no time. */
export function workBrief(tools: ToolEvent[], timed: boolean): string {
  const ok = tools.filter(t => t.ok);
  const commands = ok.filter(t => t.name === 'exec_command' || t.name === 'run_action').length;
  const started = ok.filter(t => t.name === 'start_agent').length + ok.flatMap(fromList).length;
  const denied = tools.filter(deniedStep).length;
  // A call that Stop kept from running, or that you denied, is not a failure.
  const failed = tools.filter(t => !t.ok && !t.waits && !stoppedStep(t) && !deniedStep(t)).length;
  const s = [
    timed && tools.length && plural(tools.length, 'step'),
    commands && `ran ${plural(commands, 'command')}`,
    started && `started ${plural(started, 'subagent')}`,
    failed && `${failed} failed`,
    denied && `${denied} denied by you`,
  ].filter(Boolean).join(', ');
  return upper(s);
}

/** "Worked for 1m 48s" when the time is known, else the step count (older replies kept no time). */
export function workTitle(tools: ToolEvent[], ms?: number, stopped = false, cutOff = false): string {
  if (cutOff || stopped) return `${cutOff ? 'Cut off' : 'Stopped'} after ${ms != null ? elapsed(ms) : plural(tools.length, 'step')}`;
  return ms != null ? `Worked for ${elapsed(ms)}` : `Worked through ${plural(tools.length, 'step')}`;
}

/** The core's error for a reply the user stopped (chat.rs STOPPED). Gemini reads it for each call it
 *  refuses; on the reply itself it only means the user pressed Stop, so it is not shown as a failure. */
export const STOPPED_BY_USER = 'The user stopped this reply, so this call was not run.';

/** A call that did not run because the user pressed Stop (its summary may lack the full stop). */
export const stoppedStep = (t: ToolEvent) => !t.ok && !!t.summary && STOPPED_BY_USER.startsWith(t.summary.replace(/\.$/, ''));

/** A call the user said no to: it did what they asked, so it is no failure. */
export const deniedStep = (t: ToolEvent) => !t.ok && (t.denialReason != null || /^(?:the user )?denied\b/i.test(t.summary ?? ''));

/** `image`: a step saved it (a picture, a video, a report). `made`: it appeared or changed while Gemini worked, and
 *  no step names it. `fresh`: a document that a step wrote as a new file. Each of them opens as a file, the rest as a diff. */
export interface Changed { path: string; add: number; del: number; image?: boolean; made?: boolean; fresh?: boolean;
  /** Undo took it back since. */
  undone?: boolean }
/** The Changed list's word for a file a tool made: an image, video, track or deep_research report. */
export const mediaLabel = (path: string) => /\.mp4$/i.test(path) ? 'new video' : /\.mp3$/i.test(path) ? 'new track' : /\.md$/i.test(path) ? 'new report' : 'new image';

export type DocumentKind = 'picture' | 'table' | 'slides' | 'page' | 'video' | 'sound' | 'document';
const DOCUMENTS: [RegExp, DocumentKind, string][] = [
  [/^(png|jpe?g|gif|webp|avif|svg|bmp|tiff?|ico)$/, 'picture', 'picture'],
  [/^(xlsx?|xlsm|ods)$/, 'table', 'spreadsheet'], [/^(csv|tsv)$/, 'table', 'table'],
  [/^(pptx?|odp)$/, 'slides', 'presentation'], [/^html?$/, 'page', 'web page'],
  [/^(mp4|webm|mov)$/, 'video', 'video'], [/^(mp3|wav)$/, 'sound', 'sound'],
  [/^pdf$/, 'document', 'PDF'], [/^(docx?|odt|rtf)$/, 'document', 'Word document'], [/^(md|epub)$/, 'document', 'document'],
];
/** What kind of document a file is by its name, with the word for it. Null for code and everything else. */
export function documentKind(path: string): { kind: DocumentKind; word: string } | null {
  const ext = /\.([^./\\]+)$/.exec(path)?.[1].toLowerCase() ?? '';
  const found = DOCUMENTS.find(([kinds]) => kinds.test(ext));
  return found ? { kind: found[1], word: found[2] } : null;
}

/** A table column's letters: A, Z, AA. */
export function columnName(i: number): string {
  return (i >= 26 ? columnName(Math.floor(i / 26) - 1) : '') + String.fromCharCode(65 + i % 26);
}

/** Split a multi-file unified diff (`--- a/path` / `+++ b/path`) into per-file sections and line counts. */
function splitUnifiedDiff(detail: string): Map<string, { diff: string; add: number; del: number }> {
  const out = new Map<string, { diff: string; add: number; del: number }>();
  if (!detail) return out;
  let path = '';
  let buf: string[] = [];
  let add = 0;
  let del = 0;
  const flush = () => {
    if (!path || !buf.length) return;
    const prev = out.get(path);
    const text = buf.join('\n');
    if (prev) {
      prev.diff += `\n${text}`;
      prev.add += add;
      prev.del += del;
    } else {
      out.set(path, { diff: text, add, del });
    }
    buf = [];
    add = 0;
    del = 0;
  };
  const lines = detail.replace(/\n$/, '').split('\n');
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith('--- ') && lines[i + 1]?.startsWith('+++ ')) {
      flush();
      const next = lines[i + 1];
      path = next.replace(/^\+\+\+ b\//, '').replace(/^\+\+\+ /, '');
      buf.push(line, next);
      i++;
      continue;
    }
    if (!path) continue;
    buf.push(line);
    if (line.startsWith('+') && !line.startsWith('+++ ')) add++;
    else if (line.startsWith('-') && !line.startsWith('--- ')) del++;
  }
  flush();
  return out;
}

/** Files this chat changed, in the order first changed, with their +/− from each edit's summary ("+9 −2").
 *  An image or video Gemini saved (save_image, generate_image, generate_video) has no lines: it is marked as one. */
export function changedFiles(messages: Message[], liveTools: ToolEvent[] = []): Changed[] {
  const out = new Map<string, Changed>();
  const touch = (path: string, add: number, del: number, m?: Message, fresh?: boolean) => {
    if (isUndone(m, path)) return;
    const first = !out.has(path);
    const c = out.get(path) ?? { path, add: 0, del: 0 };
    c.add += add;
    c.del += del;
    if (first && fresh) c.fresh = true;
    out.set(path, c);
  };
  const step = (t: ToolEvent, m?: Message) => {
    if (t.ok && t.saved) { if (!isUndone(m, t.saved)) out.set(t.saved, { path: t.saved, add: 0, del: 0, image: true }); return; }
    if (!editsFile(t)) return;
    if (t.name === 'edit_many_files') {
      const parts = splitUnifiedDiff(String(t.detail ?? ''));
      if (parts.size) {
        for (const [path, info] of parts) touch(path, info.add, info.del, m);
      } else if (Array.isArray(t.args?.files)) {
        for (const item of t.args.files as { path?: unknown }[]) {
          if (typeof item?.path === 'string') touch(item.path, 0, 0, m);
        }
      }
      return;
    }
    if (t.name === 'move_file') {
      if (typeof t.args?.to === 'string') touch(t.args.to, 0, 0, m);
      return;
    }
    if (typeof t.args?.path !== 'string') return;
    const lines = /^\+(\d+)\s*[−-](\d+)/.exec(t.summary ?? '');
    const add = lines ? +lines[1] : 0;
    const del = lines ? +lines[2] : 0;
    const fresh = t.name === 'write_file' && !!lines && del === 0 && !!documentKind(t.args.path) && !isOutside(t.args.path);
    touch(t.args.path, add, del, m, fresh);
  };
  for (const m of messages) {
    m.tools?.flatMap(perFile).forEach(t => step(t, m));
    for (const path of m.made ?? []) if (!out.has(path)) out.set(path, { path, add: 0, del: 0, made: true });
  }
  liveTools.flatMap(perFile).forEach(t => step(t));
  return [...out.values()];
}

const samePath = (p: string) => p.replace(/\\/g, '/').replace(/^(?:\.\/)+/, '').toLowerCase();
/** Whether Undo took back what this reply did to a file (Message.undone). */
export function isUndone(m: Message | undefined, path: string): boolean {
  if (!m?.undone) return false;
  const p = samePath(path);
  // A step may name the file by its whole path.
  return Object.keys(m.undone).some(k => { const u = samePath(k); return p === u || (/^(?:[a-z]:)?\//.test(p) && p.endsWith(`/${u}`)); });
}

/** Every file one reply changed, those Undo took back since included and marked. */
export function replyFiles(m: Message): Changed[] {
  return changedFiles([{ ...m, undone: undefined }]).map(f => (!f.made && isUndone(m, f.path) ? { ...f, undone: true } : f));
}

/** What the chat did to a file and still stands, as one diff. */
export const chatDiff = (messages: Message[], path: string): string =>
  messages.map(m => (isUndone(m, path) ? '' : replyDiff(m, path))).filter(Boolean).join('\n');

/** What one reply did to one file, from its own edit and write steps, in order (no Git needed). */
export function replyDiff(m: Message, path: string): string {
  const out: string[] = [];
  for (const t of (m.tools ?? []).flatMap(perFile)) {
    if (!t.ok || !t.detail) continue;
    if ((t.name === 'edit_file' || t.name === 'write_file' || t.name === 'delete_file') && t.args?.path === path) {
      out.push(String(t.detail).replace(/\n$/, ''));
    } else if (t.name === 'edit_many_files') {
      const part = splitUnifiedDiff(String(t.detail)).get(path);
      if (part) out.push(part.diff);
    }
  }
  return out.join('\n');
}

/** Commands whose exit code says whether the project still works: a test, build, lint or type check. */
const CHECK_COMMAND = new RegExp(String.raw`^(?:(?:npx|bunx|pnpm exec|pnpm dlx|yarn dlx|uv run|poetry run|py(?:thon3?)? -m)\s+(?:--?\S+\s+)*)?(?:`
  + [String.raw`(?:npm|pnpm|yarn|bun)\s+(?:run\s+|run-script\s+)?(?:t|[\w:.-]*(?:test|lint|check|build|verify)[\w:.-]*)`,
    String.raw`(?:cargo|go|dotnet|deno|swift|zig|mix|flutter|dart|make|just|(?:\.[\\/])?gradlew?(?:\.bat)?|(?:\.[\\/])?mvnw?(?:\.cmd)?)\s+(?:\S+\s+){0,3}?(?:test|check|clippy|build|vet|lint|analyze|verify|assemble|compile|package)`,
    String.raw`(?:pytest|unittest|vitest|jest|mocha|playwright\s+test|cypress\s+run|tsc|vue-tsc|eslint|stylelint|biome\s+(?:check|lint|ci)|prettier\s+--check|ruff\s+check|flake8|pylint|mypy|pyright|phpunit|rspec|ctest|tox)`,
    // A test file run as a script: python test_a.py, node a.test.js, node --test.
    String.raw`(?:py(?:thon3?)?|node|bun|tsx|deno\s+run|ruby|php)\s+(?:--?[\w-]+\s+)*?(?:--test|(?:\S*[\\/])?(?:test_[\w.-]+|[\w.-]+[._](?:test|spec)\.\w+|tests?\.\w+))`].join('|')
  + String.raw`)(?=[\s;&|]|$)`, 'i');
const HELP = /\s(?:--help|--version|-h)(?=\s|$)/;
const parts = (cmd: string) => cmd.split(/&&|\|\||[;\n]/).map(p => p.trim()).filter(Boolean);
export const isCheckCommand = (cmd: string) => parts(cmd).some(p => CHECK_COMMAND.test(p) && !HELP.test(p));
/** Commands that only look, or only move work that is done: they say nothing about whether it works. */
const looksOnly = (cmd: string) => parts(cmd).every(p => HELP.test(p) || /^(?:git|cd|ls|dir|cat|type|head|tail|echo|pwd|rg|grep|find|where|which|Get-\w+)\b/i.test(p));
/** What a command step ran, without the folder it ran in. */
const commandOf = (t: ToolEvent) => String(t.args?.cmd ?? '');
/** Whether an edit left a file other than it was. */
const editsFile = (t: ToolEvent) => t.ok && (
  ((t.name === 'edit_file' || t.name === 'edit_many_files' || t.name === 'write_file') && (!!t.created || !/^\+0 [−-]0$/.test(t.summary ?? '')))
  || t.name === 'delete_file'
  || (t.name === 'move_file' && t.summary !== 'unchanged')
);

/** One test or build of a reply, and how it stands. `check`: the saved result it opens. `step`: where it ran. */
export interface CheckedLine { text: string; tone: 'ok' | 'bad' | 'hold'; said: string; step: number; check?: string;
  /** It was still running, was stopped or ran out of time: it says nothing about the work. */
  unfinished?: boolean;
  /** The app ran it by itself after the reply. */
  auto?: AutoCheck['state'] }
/** Why a check did not run: what changed about it, one change to a line, or an error. */
const refusedWhy = (why: string) => { const lines = why.split('\n'); return lines.every(l => /^Action \w+ changed|^Project input changed: /.test(l)) ? changedSince(lines) : why; };
/** How the automatic check of a reply stands. */
function autoLine(a: AutoCheck, saved: CheckSummary | undefined, now: number): CheckedLine {
  const at = saved?.ended_at ? `, ${ago(saved.ended_at, now)}` : '';
  const line = { text: a.name, step: -1, check: a.id, auto: a.state };
  switch (a.state) {
    case 'running': return { ...line, tone: 'hold', unfinished: true, said: 'runs by itself after the edits' };
    case 'passed': return saved?.state !== 'passed' ? { ...line, tone: 'hold', said: saved?.state === 'stale' ? 'passed before files changed' : 'passed earlier, current result unavailable' } : { ...line, tone: 'ok', said: `passed, after the last edit${at}` };
    case 'failed': return { ...line, tone: 'bad', said: `${a.why}. ${a.fix ? `Gemini goes on to fix it (${a.fix} of 3)` : 'Gemini hears of it with your next message'}` };
    case 'stopped': return { ...line, tone: 'hold', unfinished: true, said: `was stopped${a.why ? `: ${a.why}` : ''}` };
    case 'refused': return { ...line, tone: 'hold', unfinished: true, said: `did not run. ${a.why ? refusedWhy(a.why) : 'It needs your approval.'}` };
  }
}
/** The type errors that an edit brought: how many, and one line for each. Null when nothing was found or looked. */
export function typeErrors(t: ToolEvent): { count: number; lines: string[] } | null {
  const count = [...(t.type_errors ?? '').matchAll(/ finds (\d+) new errors? after this edit\./g)].reduce((n, m) => n + +m[1], 0);
  return count ? { count, lines: t.type_errors!.split('\n').filter(l => /^\S.*:\d+ |^and \d+ more$/.test(l)) } : null;
}
/** What a reply left behind, from recorded facts only: never from what Gemini says it did. */
export interface ReplyReceipt {
  files: Changed[]; add: number; del: number; checks: CheckedLine[];
  /** It changed code, and nothing that could show whether it works ran after that. */
  unchecked: boolean;
  /** Other commands and MCP tools: Undo does not take them back. */
  ran: { text: string; step: number }[];
}
export function replyReceipt(m: Message, saved: CheckSummary[] | null | undefined, now: number): ReplyReceipt {
  const tools = m.tools ?? [], files = replyFiles(m), left = files.filter(f => !f.undone), undone = left.length < files.length;
  // A step the user allowed late ran after those that follow it, so the clock counts. Older chats have only the order.
  const timed = tools.every(t => t.time != null);
  const end = (step: number) => (timed ? tools[step].time! : step), start = (step: number) => (timed ? tools[step].time! - (tools[step].ms ?? 0) : step);
  const lastEdit = tools.reduce((last, t, step) => (editsFile(t) ? Math.max(last, end(step)) : last), -1);
  const checks = new Map<string, CheckedLine>(), ran = new Map<string, number>();
  tools.map((_, step) => step).sort((a, b) => end(a) - end(b)).forEach(step => {
    const t = tools[step];
    if (!t.ok || t.waits) return;
    const text = stepArg(t).trim();
    if (t.name === 'mcp_call' && text) { ran.set(text, step); return; }
    if ((t.name !== 'exec_command' && t.name !== 'run_action') || !text) return;
    // Gemini may have read the end of a long one with a later step.
    const later = t.recall_output ? tools.filter(x => x.ok && x.name === 'write_stdin' && x.recall_output === t.recall_output) : [];
    const stopped = later.some(x => x.args?.kill === true);
    const code = stopped ? undefined : [t, ...later].map(x => /^exit (-?\d+)$/.exec(x.summary ?? '')?.[1]).find(x => x != null);
    // A project action keeps its own result, which says when files have changed since.
    const c = t.check ? saved?.find(x => x.id === t.check) : undefined;
    if (c) {
      const v = checkView(c);
      checks.set(text, { text, step, check: c.id, unfinished: c.state === 'stopped', tone: v.tone === 'ok' || v.tone === 'bad' ? v.tone : 'hold',
        said: `${lowerFirst(v.word)}${v.detail && `, ${v.detail}`}, ${ago(c.ended_at ?? c.started_at, now)}` });
      return;
    }
    if (t.name !== 'run_action' && !isCheckCommand(commandOf(t))) { ran.delete(text); ran.set(text, step); return; }
    // After a pipe, a semicolon, a new line, "|| true" or in the background, the exit code need not be the test's.
    const own = !/[|;\n]|(?<![&>])&(?!&)/.test(text);
    const said = stopped ? 'was stopped' : code == null ? 'was still running when the reply ended' : code === '0' ? (own ? 'passed' : 'ended with exit code 0') : `failed, exit code ${code}`;
    const late = lastEdit < 0 || code == null ? '' : undone ? ', before the undo' : start(step) >= lastEdit ? ', after the last edit' : ', before the last edit';
    checks.delete(text);
    checks.set(text, { text, step, unfinished: code == null, said: said + late, tone: code == null ? 'hold' : code !== '0' ? 'bad' : own && start(step) >= lastEdit && !undone ? 'ok' : 'hold' });
  });
  const a = m.auto_check;
  if (a) checks.delete(a.name);
  const lines = [...checks.values(), ...(a ? [autoLine(a, undone ? undefined : saved?.find(c => c.id === a.id), now)] : [])], others = [...ran].map(([text, step]) => ({ text, step }));
  const code = left.some(f => !f.image && !f.made && !documentKind(f.path));
  return {
    files, add: left.reduce((n, f) => n + f.add, 0), del: left.reduce((n, f) => n + f.del, 0), checks: lines, ran: others,
    unchecked: code && !lines.length && !others.some(o => start(o.step) >= lastEdit && !(tools[o.step].name === 'exec_command' && looksOnly(commandOf(tools[o.step])))),
  };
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

/** Builds all single-hunk unified patches in one O(L) scan instead of rescanning the diff per hunk. */
export function extractAllHunkPatches(path: string, diff: string): Map<number, string> {
  const map = new Map<number, string>();
  if (!diff) return map;
  const lines = diff.replace(/\n$/, '').split('\n');
  let oldHeader: string | null = null;
  let newHeader: string | null = null;
  let currentHunk = -1;
  let hunkHeader: string | null = null;
  let body: string[] = [];
  let hasChange = false;
  const flush = () => {
    if (currentHunk < 0 || !hunkHeader || !hasChange) return;
    if (oldHeader?.startsWith('--- /dev/null') || newHeader?.startsWith('+++ /dev/null')) return;
    const from = oldHeader ?? `--- a/${path}`;
    const to = newHeader ?? `+++ b/${path}`;
    map.set(currentHunk, `${from}\n${to}\n${hunkHeader}\n${body.join('\n')}\n`);
  };
  for (const line of lines) {
    if (currentHunk < 0) {
      if (line.startsWith('--- ')) { oldHeader = line; continue; }
      if (line.startsWith('+++ ')) { newHeader = line; continue; }
    }
    if (/^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/.test(line)) {
      flush();
      currentHunk += 1;
      hunkHeader = line;
      body = [];
      hasChange = false;
      continue;
    }
    if (currentHunk >= 0) {
      if (/^diff --git /.test(line)) break;
      if (line.startsWith('+') || line.startsWith('-')) hasChange = true;
      body.push(line);
    }
  }
  flush();
  return map;
}

/** Computes the exact changed substring range `[start, end)` within a paired removed/added diff line
 *  (excluding the leading `-`/`+` sign) so intra-line edits stand out clearly. Returns null when the two
 *  lines share no meaningful context or are too long to compare cheaply. */
export function inlineDiffRange(delText: string, addText: string): { del: [number, number]; add: [number, number] } | null {
  if (!delText || !addText || delText.length > 600 || addText.length > 600) return null;
  let start = 0;
  const minLen = Math.min(delText.length, addText.length);
  while (start < minLen && delText[start] === addText[start]) start++;
  let delEnd = delText.length;
  let addEnd = addText.length;
  while (delEnd > start && addEnd > start && delText[delEnd - 1] === addText[addEnd - 1]) {
    delEnd--;
    addEnd--;
  }
  // If almost nothing matched (< 15% of the shorter line), whole-line tint is cleaner than highlighting everything.
  const common = start + (delText.length - delEnd);
  if (common === 0 || common < Math.min(3, minLen * 0.15)) return null;
  if (start === delEnd && start === addEnd) return null;
  return { del: [start, delEnd], add: [start, addEnd] };
}

/** A comment on one line of a diff, sent with the next message of its chat. A new chat has no id
 *  yet (null) in any project, so the project tells those apart. */
export interface DiffComment { id: number; project: string | null; chat: string | null; path: string; line: number; removed: boolean; code: string; text: string;
  /** On a line of the file as it stands, not of a change. */
  file?: boolean }

/** Whether a comment belongs to the open chat of the open project. */
export const ownComment = (c: DiffComment, at: { project: string | null; chat: string | null }) => c.project === at.project && c.chat === at.chat;

/** The comments as plain text after the user's message, so Gemini reads exactly what the user sees. */
export function withComments(text: string, comments: DiffComment[]): string {
  if (!comments.length) return text;
  const lines = comments.map(c => {
    const code = (c.file ? c.code : c.code.replace(/^[+\- ]/, '')).trim().slice(0, 120);
    return `- \`${c.path}\` ${c.removed ? 'removed line' : 'line'} ${c.line}${code ? ` (\`${code}\`)` : ''}: ${c.text.trim()}`;
  });
  return `${text ? text + '\n\n' : ''}My comments${comments.some(c => c.file) ? '' : ' on the changes'}:\n${lines.join('\n')}`;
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

/** The chat with this id, also an archived one: those are listed apart from `chats` (null until read). */
export const findChat = (s: { chats: ChatSummary[]; archived: ChatSummary[] | null }, id: string | null | undefined): ChatSummary | undefined =>
  (id ? s.chats.find(c => c.id === id) ?? s.archived?.find(c => c.id === id) : undefined);

type LiveAsks = { ask?: unknown; offer?: { automatic: boolean; answered?: string } | null } | null;
/** The running turn holds an approval or asks about another account. */
const liveAsks = (live: LiveAsks) => !!live && (!!live.ask || (!!live.offer && !live.offer.automatic && !live.offer.answered));

/** The chats that wait for the user, in list order: an undecided question, plan or step, a subagent's
 *  approval (`asks`, by chat), and each running turn that waits. */
export function waitingChats(chats: ChatSummary[], running: string | null, live: LiveAsks, asks: Record<string, unknown[]> = {}, others: Record<string, { live: LiveAsks }> = {}): string[] {
  const ids = chats.filter(c => c.waiting || asks[c.id]?.length).map(c => c.id);
  if (running && liveAsks(live)) ids.push(running);
  for (const [id, t] of Object.entries(others)) if (liveAsks(t.live)) ids.push(id);
  return [...new Set(ids)];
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

/** Why a command stopped, or when it will stop by itself; null when there is nothing to say. */
export function commandLimit(c: CommandSummary): string | null {
  if (c.stop_reason) return STOPPED_BY[c.stop_reason] ?? null;
  if (c.ended_at != null || c.expires_at == null) return null;
  return `Stops by itself at ${clock(c.expires_at)} if it is still running.`;
}

/** Where a command ran: null in the project folder itself, a relative path inside it, else the full path. */
export function commandFolder(folder: string, project: string | undefined): string | null {
  const f = folder.replace(/[\\/]+$/, '');
  if (!project) return f;
  const root = project.replace(/[\\/]+$/, '');
  if (f.toLowerCase() === root.toLowerCase()) return null;
  return f.toLowerCase().startsWith(`${root.toLowerCase()}\\`) ? f.slice(root.length + 1) : f;
}

// ---------- check results ----------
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

type Work = NonNullable<Message['segments']>['work'];
/** Everything of a reply in order, its last words included: progress, when the task went on after it. */
const allWork = (m: Message): Work => {
  const text = (blocks: Block[]) => (blocks.length ? [{ blocks }] : []);
  return m.segments ? [...m.segments.work, ...text(m.segments.answer)] : [...(m.tools ?? []).map((_, tool) => ({ tool })), ...text(Array.isArray(m.blocks) ? m.blocks : [])];
};

/** A reply with open steps, which the app went on with by itself: its words are progress, so they fold with its steps. */
export const asProgress = <T extends Message>(m: T): T => ({ ...m, segments: { work: allWork(m), answer: [] } });

/** Whether the app went on from a reply with its open plan: `next` is the message after it. */
export const wentOn = (next?: Message): boolean => !!next?.wake?.some(n => n.plan || n.cut);

/** A subagent's replies as the one they are to the user. Gemini ends a reply after about ten rounds of steps, and the app
 *  goes on with the task in a new one: what the earlier ones say is progress, and the last one has the answer. `live`: the
 *  last one is being written. `more`: it is not the end either. Without a plan each one can hold a part of the answer. */
export function oneReply<T extends Message>(replies: T[], live: boolean, more: boolean): T | null {
  const last = replies.at(-1);
  if (!last) return null;
  const tools = replies.flatMap(m => m.tools ?? []);
  const planned = tools.some(t => t.ok && t.name === 'update_plan' && !!t.args?.plan?.length);
  const work: Work = [], answer: Block[] = [];
  let from = 0;
  for (const m of replies) {
    const own = m.tools?.length ?? 0;
    const seg = (live && m === last ? liveSegments(m.segments, own) : m.segments) ?? undefined;
    const progress = more || live || (planned && m !== last);
    const part = progress ? allWork({ ...m, segments: seg }) : seg?.work ?? (m.tools ?? []).map((_, tool) => ({ tool }));
    work.push(...part.map(w => ('tool' in w ? { tool: w.tool + from } : w)));
    if (!progress) answer.push(...(seg?.answer ?? (Array.isArray(m.blocks) ? m.blocks : [])));
    // It went on after an error too, which is no answer.
    if (m !== last && m.error) work.push({ blocks: [{ t: 'p', c: [{ s: forYou(m.error) }] }] });
    from += own;
  }
  return { ...last, time: replies[0].time, tools, segments: { work, answer }, ...(live ? {} : { blocks: answer }) };
}

/** The handles of those that the user started from a list Gemini proposed ("agent-1, agent-2 started"). */
const fromList = (t: ToolEvent): string[] => (t.ok && t.name === 'propose_agents' && / started$/.test(t.summary ?? '') && t.summary!.match(/agent-\d+/g)) || [];

export const pullKey = (l: PullLink) => `${l.repo}#${l.number}`;
/** A linked pull request in a word. What needs somebody goes before what does not. */
export function standingWord(s: PullStanding): { word: string; tone: 'bad' | 'ok' | 'calm' } {
  if (s.state === 'merged') return { word: 'Merged', tone: 'ok' };
  if (s.state === 'closed') return { word: 'Closed', tone: 'calm' };
  if (s.conflicts) return { word: 'Has conflicts', tone: 'bad' };
  if (s.checks === 'failed' || s.checks === 'cancelled') return { word: 'Checks fail', tone: 'bad' };
  if (s.checks === 'running') return { word: 'Checks run', tone: 'calm' };
  if (s.state === 'draft') return { word: 'Draft', tone: 'calm' };
  return s.checks === 'passed' ? { word: 'Checks passed', tone: 'ok' } : { word: 'Open', tone: 'calm' };
}

/** The handles of the subagents that a reply started, from its steps ("agent-2 queued"). */
export function startedThreads(tools: ToolEvent[]): string[] {
  return [...new Set(tools.flatMap(t => (t.ok && t.name === 'start_agent' && /^agent-\d+/.exec(t.summary ?? '')) || fromList(t)))];
}

/** work: it runs. you: it asks the user. line: it waits its turn. hold: the user paused it. off: somebody stopped it. */
export type ThreadTone = 'work' | 'you' | 'ok' | 'line' | 'hold' | 'off' | 'bad';
/** A subagent's state in a word, with what the user may want to know about it now. `asks`: one of its steps waits for the user. */
export function threadState(a: AgentInfo, asks: boolean): { tone: ThreadTone; word: string; line: string } {
  const st = stateOf(a, asks);
  return a.copy?.state === 'kept' && !asks ? { ...st, tone: st.tone === 'bad' ? 'bad' : 'you', line: 'its changes are not in the project' } : st;
}
function stateOf(a: AgentInfo, asks: boolean): { tone: ThreadTone; word: string; line: string } {
  const took = a.ms ? `after ${elapsed(a.ms)}` : '';
  if (asks) return { tone: 'you', word: 'Needs you', line: 'open the question in this chat' };
  if (a.paused) return a.status === 'running' ? { tone: 'work', word: 'Pausing', line: 'after this step' } : { tone: 'hold', word: 'Paused', line: '' };
  switch (a.status) {
    case 'queued': return { tone: 'line', word: 'Waiting in line', line: queuedFor(a.waiting) };
    case 'running': return { tone: 'work', word: 'Working', line: lastStep(a.recent_steps?.at(-1)) };
    case 'stopping': return { tone: 'line', word: 'Stopping', line: '' };
    case 'done': return { tone: 'ok', word: 'Done', line: took };
    case 'cancelled': return { tone: 'off', word: 'Stopped', line: '' };
    case 'interrupted': return { tone: 'bad', word: 'Interrupted', line: a.error?.startsWith('The app closed') ? 'the app closed before it was done' : lowerFirst(forYou(a.error ?? '')) };
    default: return { tone: 'bad', word: 'Failed', line: lowerFirst(forYou(a.error ?? '')) };
  }
}

/** The subagents of a chat by what the user can do about them, for the panel. An empty group is left out. */
export function threadGroups(agents: AgentInfo[], asking: string[]): { title: string; agents: AgentInfo[] }[] {
  const place = (a: AgentInfo) => {
    if (asking.includes(a.handle)) return 'Needs you';
    if (a.paused || ['queued', 'running', 'stopping'].includes(a.status)) return 'Working';
    if (a.status === 'failed' || a.status === 'interrupted' || a.copy?.state === 'kept') return 'Needs you';
    return a.status === 'done' && !a.looked ? 'Ready to look at' : 'Done';
  };
  return ['Needs you', 'Working', 'Ready to look at', 'Done'].map(title => ({ title, agents: agents.filter(a => place(a) === title) })).filter(g => g.agents.length);
}

/** Why a subagent waits, when it is more than its turn (agents.rs `dispatch`, chat.rs `start_turn`). */
function queuedFor(why?: string): string {
  if (!why || /free subagent page|free connection|message to go first/.test(why)) return '';
  if (/usage limit/.test(why)) return 'until the usage limit resets';
  return lowerFirst(forYou(why).replace(/^Waiting: /, '').replace(/^Waiting for /, 'for ').replace(/\.$/, ''));
}

export const lowerFirst = (s: string) => (/^(?!Gemini|Progravity|Google|Windows)[A-Z][a-z]/.test(s) ? s[0].toLowerCase() + s.slice(1) : s);

/** "exec_command npm test: exit 0" (agents.rs `progress`) as the thread says a step: "Ran npm test". */
function lastStep(step?: string): string {
  const m = /^([a-z_]+)(?: ([\s\S]*?))?: /.exec(step ?? '');
  if (!m) return '';
  const verb = stepVerb({ name: m[1], ok: true });
  return lowerFirst([verb, m[2]].filter(Boolean).join(' '));
}

/** The line under a chat whose own reply has ended while its subagents go on: how they stand, and the button
 *  that ends them (none once all are stopping). Null when none is left. */
export function agentsLeft(agents: Pick<AgentInfo, 'status' | 'paused'>[]): { text: string; stop: string | null; paused?: boolean } | null {
  const held = agents.filter(a => a.paused && a.status !== 'stopping'), ends = held.filter(a => a.status === 'running').length;
  if (held.length) return { text: ends ? `Pausing: ${ends === 1 ? 'one subagent finishes' : `${ends} subagents finish`} the step ${ends === 1 ? 'it is' : 'they are'} in` : `${plural(held.length, 'subagent')} ${held.length === 1 ? 'is' : 'are'} paused`, stop: null, paused: true };
  const n = (s: AgentInfo['status']) => agents.filter(a => a.status === s).length;
  const running = n('running'), queued = n('queued'), stopping = n('stopping'), them = running + queued;
  if (!them) return stopping ? { text: `Stopping ${plural(stopping, 'subagent')}`, stop: null } : null;
  const text = running ? `${plural(running, 'subagent')} ${running === 1 ? 'is' : 'are'} still working${queued ? `, ${queued} more ${queued === 1 ? 'waits' : 'wait'} to start` : ''}`
    : `${plural(queued, 'subagent')} ${queued === 1 ? 'waits' : 'wait'} to start`;
  return { text, stop: them === 1 ? 'Stop it' : 'Stop them' };
}

/** The last reply left its plan open, and the next one goes out by itself. */
export const goingOn = (w?: Wakes): boolean => !!w?.plan && w.pending && !w.held;

/** What a screen reader needs to know about the open chat, sampled from the store. */
export interface Spoken { chat: string | null; turn: number | null; running: boolean; /** Approvals waiting. */ asks: number; waits: boolean; error: string | null; /** The user stopped the last reply: that is no failure. */ stopped?: boolean; /** Gemini goes on with its open plan at once: nothing has finished. */ goesOn?: boolean }

/** Samples the store for `announcement`. A chat counts as opened only once its messages are read:
 *  opening one clears them, and a question that loads with them is not news. */
export function spokenOf(s: { chat: string | null; turn: number | null; running: string | null; input: Input | null; messages: Message[];
  live: LiveAsks; asks: Record<string, unknown[]>; wakes?: Record<string, Wakes> }): Spoken {
  const here = s.chat != null && s.running === s.chat;
  const last = s.messages.findLast(m => m.role === 'gemini');
  return {
    chat: s.messages.length ? s.chat : null, turn: s.turn, running: here, waits: inputWaits(s.input),
    asks: (here && liveAsks(s.live) ? 1 : 0) + ((s.chat && s.asks[s.chat]?.length) || 0),
    error: here ? null : failureOf(last, !!s.messages.findLast(m => m.role === 'user')?.wake), stopped: !here && last?.error === STOPPED_BY_USER,
    goesOn: !here && !!s.chat && goingOn(s.wakes?.[s.chat]),
  };
}

/** The last reply's error as its line on screen says it. `woken`: background work started it, so it is not sent again. */
const failureOf = (m?: Message, woken = false) => (m?.role === 'gemini' && m.error ? failureText(m.error, woken ? 'Continue' : nextAction(m)) : null);

/** The one sentence a screen reader hears when the open chat's turn changes: it started, it needs a
 *  decision, it ended or failed. Never the streamed text. Null when nothing worth saying changed. */
export function announcement(prev: Spoken, now: Spoken): string | null {
  // A new turn in the open chat. Keyed by the turn, not the chat: a new chat gets its id as it sends.
  const started = now.running && now.turn !== prev.turn;
  if (prev.chat !== now.chat) return started ? 'Gemini started.' : null;
  const say: string[] = [];
  if (started) say.push('Gemini started.');
  if (prev.running && !now.running && !now.goesOn) say.push(now.stopped ? 'You stopped this reply.' : now.error?.startsWith('Delivery uncertain') ? now.error : now.error ? `Gemini failed: ${now.error}` : 'Gemini finished.');
  if (now.asks > prev.asks) say.push('Gemini needs your approval.');
  if (!prev.waits && now.waits) say.push('Gemini is waiting for your answer.');
  return say.length ? say.join(' ') : null;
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

/** The user's steering messages in a reply, each with the step (counted from 1) whose result carried it to Gemini. */
export function steersOf(tools: ToolEvent[]): { after: number; text: string }[] {
  return tools.flatMap((t, i) => (t.steered ?? []).filter(m => typeof m?.text === 'string' && m.text.trim()).map(m => ({ after: i + 1, text: m.text })));
}

/** What a reply's fold shows (its steps, and the text between them), as search compares it. */
export function foldText(tools: ToolEvent[], work?: NonNullable<Message['segments']>['work']): string {
  const steps = tools.map(t => [stepVerb(t), stepArg(t), t.summary || (t.ok ? 'done' : 'failed'), ...(t.steered ?? []).map(m => m.text),
    ...stepLines(t).map(l => l.text), ...(t.args?.plan ?? []).map(p => p.step)].join('\n'));
  const between = (work ?? []).map(w => ('blocks' in w ? blocksText(w.blocks) : ''));
  return plainText([...steps, ...between].join('\n'));
}

/** An answer's text, as search compares it. */
export const answerText = (blocks: Block[]) => plainText(blocksText(blocks));

/** Whether find in chat opens a reply's fold: what is looked for is in it. Several words count together, and
 *  some of them may be in the answer, which shows anyway. */
export function foldHolds(words: string[], fold: () => string, answer: () => string): boolean {
  if (!words.length || (words.length === 1 && !searchable(words[0])) || !words.some(w => fold().includes(w))) return false;
  return words.length === 1 || words.every(w => fold().includes(w) || answer().includes(w));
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
  if (p.uncommitted > 0) out.push({ key: 'review', label: 'Review the changes that are not committed', meta: filesText(p.uncommitted) });
  if (p.failedCheck) out.push({ key: 'check', label: `Fix the failing ${p.failedCheck} check`, text: `The ${p.failedCheck} check fails. Run it, find the cause and fix it.` });
  if (p.noAgents) out.push({ key: 'agents', label: 'Create AGENTS.md', meta: 'Gemini reads it in every chat', text: 'Write an AGENTS.md for this project: how to build, test and run it, and the rules to follow.' });
  if (p.lastChat) out.push({ key: 'continue', label: `Continue “${p.lastChat.title}”`, meta: ago(p.lastChat.updated, p.now), chat: p.lastChat.id });
  out.push({ key: 'explore', label: 'Explain how this project is organised', text: 'Explain how this project is organised and where to start reading.' });
  out.push({ key: 'bugs', label: 'Find likely bugs', text: 'Look for likely bugs and list them with the file and line.' });
  return out.slice(0, 4);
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

/** The start-up list of interrupted chats: each chat whose last reply the app closed on, newest first.
 *  The core finds them once at start; a chat leaves the list when a new turn starts or it is kept paused. */
export function interruptedChats(chats: ChatSummary[]): ChatSummary[] {
  return chats.filter(c => c.interrupted && !c.archived).sort((a, b) => b.updated - a.updated);
}

/** How a chat stands. `says`: in two or three words, on its mark in the sidebar. `line`: a sentence, on the start page. */
export interface ChatMark { status: 'you' | 'bad' | 'hold' | 'work' | 'new' | 'todo'; says: string; line: string }
/** `others`: the ones at work beside `running`. `step`: where a working one stands. */
export interface Around { waiting: string[]; running: string | null; others?: Record<string, unknown>; step?: (chat: string) => string | null; queue?: QueueSnapshot | null; open: string | null; now: number }
/** One mark says it all: the first of these that is so. An unread reply is one that ended while you were elsewhere. */
export function chatMark(c: ChatSummary, { waiting, running, others, step, queue, open, now }: Around): ChatMark | null {
  const m = (status: ChatMark['status'], says: string, line = says): ChatMark => ({ status, says, line });
  if (waiting.includes(c.id)) return m('you', 'Waiting for you', 'Waits for your answer');
  if (c.id === queue?.unclear?.chat) return m('you', 'Did your message arrive?', 'It is not clear whether your message reached Gemini');
  if (c.id === running || others?.[c.id]) return m('work', 'Working', step?.(c.id) ?? 'Gemini works in it');
  if (c.unread_file) return m('bad', 'This chat could not be read');
  if (c.interrupted) return m('bad', 'Cut off when the app closed', 'Cut off when the app closed. What it did is saved.');
  const waits = !!queue?.items.some(q => q.chat === c.id);
  const why = queue?.holds?.[c.id];
  if (waits && queue!.paused) return m('hold', 'A message waits, paused', 'A message waits here until you press Continue');
  // Changes that wait for another chat come back by themselves: nothing for the user to do.
  if (c.copy?.why?.startsWith('Waits for ') && !waits) return m('todo', 'Its changes wait', c.copy.why.replace(/\.$/, ''));
  if (c.copy && !waits) return m('you', 'Its changes are not in the project', 'Its changes are still in its own copy of the project');
  if (c.unread && c.id !== open) return m('new', 'New reply', `Finished ${ago(c.updated, now)}`);
  return waits ? m('todo', 'A message waits its turn', queue!.held_until ? `A message goes out ${resetTime(queue!.held_until, now)}, when the usage limit resets` : why ? `A message waits: ${why[0].toLowerCase()}${why.slice(1).replace(/\.$/, '')}` : 'A message goes out when Gemini is free') : null;
}
export type OtherChat = ChatMark & { chat: ChatSummary };
const OTHER_ORDER = ['you', 'bad', 'hold', 'work', 'new', 'todo'] as const;
/** The other chats worth a look, the most pressing kind first and the newest first within it. */
export function otherChats(chats: ChatSummary[], around: Around): OtherChat[] {
  return chats.filter(c => !c.archived && !c.unread_file && c.id !== around.open)
    .flatMap((chat): OtherChat[] => { const mark = chatMark(chat, around); return mark ? [{ chat, ...mark }] : []; })
    .sort((a, b) => OTHER_ORDER.indexOf(a.status) - OTHER_ORDER.indexOf(b.status) || b.chat.updated - a.chat.updated);
}

/** The heading of that list. */
export function interruptedHeading(n: number): string {
  return n === 1 ? 'A chat stopped when the app closed' : `${n} chats stopped when the app closed`;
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
 *  computer, with the day when it is not today. */
export const heldText = (until: number, now = Date.now()): string => `Sends ${resetTime(until, now)}, when the usage limit resets`;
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

/** The columns the user can resize by dragging their inner edge: the sidebar, the panel's lists, and its wide views (a
 *  file, a diff, a subagent). Each keeps its own width; when the window is too small for all of them, the columns give way
 *  together (flex shrink down to their `min`) and the chat keeps CHAT_MIN. */
export type Column = 'sidebar' | 'panel' | 'view';
export const COLUMNS: Record<Column, { min: number; max: number; reset: number }> = {
  sidebar: { min: 200, max: 420, reset: 264 },
  panel: { min: 360, max: 560, reset: 400 },
  view: { min: 360, max: 960, reset: 640 },
};
export const CHAT_MIN = 440;
/** Whether a chat has something for the panel to show: a plan, a subagent or a file it changed. Then the panel opens by itself. */
export const panelHasWork = (messages: Message[], liveTools: ToolEvent[], agents: number): boolean =>
  agents > 0 || planState(messages, liveTools, false) != null || changedFiles(messages, liveTools).length > 0;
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

type Noticed = NonNullable<Message['noticed']>;
/** What a message told Gemini had changed, the first few by name. */
export function noticedText(noticed: Noticed): string {
  const names = noticed.map(n => n.how === 'undone' ? `${n.name} (undone)` : n.how === 'gone' ? `${n.name} (gone)` : n.name), rest = names.length - 4;
  return `Gemini was told what changed: ${(rest > 1 ? [...names.slice(0, 4), `${rest} more`] : names).join(', ')}`;
}
