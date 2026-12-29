// Subagent thread views, screen reader announcements, chat ordering/marks, palette ranking, and layout columns.
import type { AgentInfo, Block, ChatSummary, Input, Message, PullLink, PullStanding, QueueSnapshot, StartupState, ToolEvent, Wakes } from '../tauri';
import { ago, blocksText, elapsed, lowerFirst, plainText, plural, resetTime, searchable } from './format';
import { failureText, forYou, fromList, nextAction, stepArg, stepLines, stepVerb, STOPPED_BY_USER } from './steps';
import { changedFiles, filesText, planState } from './work';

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

// ---------- Settings, Connection, Other apps ----------

export type AppId = 't3' | 'zed' | 'jetbrains' | 'other';
export const APPS: { value: AppId; label: string }[] = [
  { value: 't3', label: 'T3 Code' }, { value: 'zed', label: 'Zed' }, { value: 'jetbrains', label: 'JetBrains IDEs' }, { value: 'other', label: 'Another app' }];

/** How to add Progravity in another app: what to press there, and what to paste. `program` is the full path of progravity-cli. */
export function connectSteps(app: AppId, program: string): { text: string; copy?: { name: string; text: string } }[] {
  const entry = (more: object) => ({ name: 'Settings entry', text: JSON.stringify({ agent_servers: { Progravity: { ...more, command: program, args: ['acp'] } } }, null, 2) });
  switch (app) {
    case 't3': return [
      { text: 'In T3 Code open Settings, Providers, Add provider. Next to More agents press Set up manually, then Run a local command.' },
      { text: 'Paste this as the command and save. It needs no arguments.', copy: { name: 'Command', text: program } },
      { text: 'Pick Progravity where you choose the model.' }];
    case 'zed': return [
      { text: 'In Zed open the settings of its agent, External Agents. Press Add Agent, then Add Custom Agent.' },
      { text: 'Zed opens its settings file. Put this entry there.', copy: entry({ type: 'custom' }) },
      { text: 'Start a new thread and pick Progravity.' }];
    case 'jetbrains': return [
      { text: 'In the IDE open AI Chat, press the menu with the three dots and choose Add Custom Agent.' },
      { text: 'The IDE opens the file acp.json. Put this entry there.', copy: entry({}) },
      { text: 'Pick Progravity in AI Chat. If it is not there, restart the IDE.' }];
    case 'other': return [
      { text: 'Any app that takes agents over the Agent Client Protocol (ACP) works. Add a custom agent there that starts with this command.', copy: { name: 'Command', text: `${/\s/.test(program) ? `"${program}"` : program} acp` } },
      { text: 'If the app asks for the arguments in a field of their own, the only one is acp.' }];
  }
}
