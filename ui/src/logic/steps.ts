// Permissions, connection state, tool step formatting, approval cards, and model picker logic.
import { FilePen, Map as MapIcon, ShieldCheck, ShieldOff, Zap, type LucideIcon } from 'lucide-react';
import type { ActionApproval, Ask, Message, Modes, Perm, QuitWork, SuggestedRule, ToolEvent, TurnReceipt } from '../tauri';
import { duration, moment, shortUrl } from './format';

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
export function quitText({ chats, commands, terminal, waiting = [], until, runners = [] }: QuitWork): string[] {
  const chat = chats === 1 ? 'a chat' : `${chats} chats`, waits = waiting.length, one = runners.length === 1;
  return [
    chats ? `Gemini is still working in ${chat}${commands ? ' and a command is running' : ''}. Quitting stops ${chats > 1 || commands ? 'them' : 'it'}. The text so far is kept, and you can continue ${chats === 1 ? 'the chat' : 'each chat'} next time.`
      : commands ? 'A command is still running. Quitting ends it.' : '',
    terminal ? 'A command in your terminal is still running. Quitting ends it.' : '',
    waits ? `${waits === 1 ? 'A chat waits' : `${waits} chats wait`} to go on by ${waits === 1 ? 'itself' : 'themselves'}${until ? `, when the usage limit resets ${moment(until)}` : ''}. That happens only while Progravity is open.` : '',
    one ? 'This command can go on without Progravity, which finds it again at the next start:'
      : runners.length ? `These ${runners.length} commands can go on without Progravity, which finds them again at the next start:` : '',
  ].filter(Boolean);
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
  // The core says what happened and what to do, in whole sentences.
  if (s.startsWith('failed')) return v('bad', s.replace(/^failed:?\s*/, '') || 'Could not connect to Gemini', s.includes('Connection settings') ? 'Open Settings' : 'Show Gemini');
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
  run_action: 'Ran action', run_script: 'Ran a script', look_again: 'Will look again', list_actions: 'Listed actions', recall: 'Looked back', step_for_you: 'Asked you to do',
};
const FAILED: Record<string, string> = {
  list_context_folders: 'List other folders',
  list_files: 'List', read_file: 'Read', view_media: 'Ask to see', edit_file: 'Edit', edit_many_files: 'Edit', write_file: 'Write', delete_file: 'Delete', move_file: 'Move', exec_command: 'Run', write_stdin: 'Command', update_plan: 'Plan',
  glob: 'Find', grep_search: 'Search', read_many_files: 'Read', web_fetch: 'Read page', ask_user: 'Ask you', exit_plan_mode: 'Send plan',
  start_agent: 'Start subagent', propose_agents: 'Propose', wait_agent: 'Wait for', cancel_agent: 'Stop subagent', list_agents: 'List subagents',
  use_skill: 'Use skill', remember: 'Remember', screenshot: 'Look at', generate_image: 'Generate image', generate_video: 'Generate video', generate_music: 'Generate music', deep_research: 'Deep research', save_image: 'Save image',
  mcp_list_tools: 'List MCP tools', mcp_call: 'Call MCP tool',
  run_action: 'Run action', run_script: 'Run a script', look_again: 'Look again', list_actions: 'List actions', recall: 'Look back', step_for_you: 'Ask you to do',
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


/** A file of a folder beside the project, as the core names it too (tools.rs `other_name`): "[web] src/a.ts". */
const inFolder = (folder: unknown, path: string) => (typeof folder === 'string' && folder ? (path ? `[${folder}] ${path}` : `[${folder}]`) : path);
export const isOutside = (path: string) => /^\[[\w.-]+\] /.test(path);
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


/** The core's error for a reply the user stopped (chat.rs STOPPED). Gemini reads it for each call it
 *  refuses; on the reply itself it only means the user pressed Stop, so it is not shown as a failure. */
export const STOPPED_BY_USER = 'The user stopped this reply, so this call was not run.';

/** A call that did not run because the user pressed Stop (its summary may lack the full stop). */
export const stoppedStep = (t: ToolEvent) => !t.ok && !!t.summary && STOPPED_BY_USER.startsWith(t.summary.replace(/\.$/, ''));

/** A call the user said no to: it did what they asked, so it is no failure. */
export const deniedStep = (t: ToolEvent) => !t.ok && (t.denialReason != null || /^(?:the user )?denied\b/i.test(t.summary ?? ''));

/** The handles of those that the user started from a list Gemini proposed ("agent-1, agent-2 started"). */
export const fromList = (t: ToolEvent): string[] => (t.ok && t.name === 'propose_agents' && / started$/.test(t.summary ?? '') && t.summary!.match(/agent-\d+/g)) || [];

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
    if (typeof a.cleanup === 'string') v.preview.push({ kind: 'hunk', text: 'And if it is stopped or cut off' }, ...lines(null, '> ', take('cleanup') as string));
    if (a.workdir || folder) v.workdir = inFolder(folder, a.workdir ? String(take('workdir')) : '');
    v.notes.push(...watchNotes(take, a));
    if (a.background === true && !a.watch) {
      take('background');
      // As shell.rs total_limit: half as long again as Gemini expects, from an hour to a day.
      const expected = typeof a.expected_runtime_ms === 'number' ? a.expected_runtime_ms : 0;
      const minutes = Math.min(24 * 60, Math.max(60, Math.round(expected * 1.5 / 60_000)));
      const most = minutes <= 60 ? '60 minutes' : `${+(minutes / 60).toFixed(1)} hours`;
      v.notes.push(`Runs on after the reply, for ${most} at most. Its end can start the next reply.`);
    }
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

