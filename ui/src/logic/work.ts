// Work summaries, file diffs, reply receipts, Git helpers, check results, plans, and queue ordering.
import type { AgentCopy, AutoCheck, ChatSummary, CheckSummary, CommandSummary, GitFile, Message, PlanStep, Queued, ToolEvent } from '../tauri';
import { ago, clock, elapsed, lowerFirst, plural, upper } from './format';
import { changedSince, deniedStep, detailLines, fromList, isOutside, perFile, stepArg, stoppedStep, typedText, type LineKind } from './steps';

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

// ---------- the work fold and the activity panel ----------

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
