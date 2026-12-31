// The conversation: the user's messages, Gemini's steps and answers, and its requests for approval.
// Everything from Gemini is rendered as text, never as HTML.
import { flushSync } from 'react-dom';
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import {
  ArchiveRestore, ArrowRightLeft, ChevronRight, FilePen, FilePlus, FileText, FolderTree, Image as ImageIcon, Keyboard, ListTodo,
  SquareTerminal, Trash2, Wrench, BookOpen, FolderSearch, TextSearch, Files, Globe, MessageCircleQuestion, ListChecks, Bot, GitPullRequest, Hourglass,
  OctagonX, Braces, History, Users, Puzzle, BookmarkPlus, ScreenShare, Pencil, Play, RotateCcw, Square, CornerDownRight, Info, Film, Music, Telescope, UserCheck
} from 'lucide-react';
import { LimitCard } from './Accounts';
import type { BangBlock, Detached, TurnReceipt, Block, Handoff, HookRunEvent, InputRequest, StepRequest, Message, ToolEvent } from './tauri';
import { RequestCard, ResearchCard, StepCard } from './Input';
import { DeliveryCard, UNCERTAIN } from './Recover';
import { Lined, Receipt, TaskReport } from './Receipt';
import { WakeLine } from './Wakes';
import { LookStrip } from './Looks';
import { Earlier } from './Earlier';
import { ReplyThreads } from './Threads';
import { FindingCards } from './Findings';
import { extractFindings } from './review';
import { agentsLeft, answerText, apartText, asProgress, goingOn, wentOn, moment, blocksMarkdown, mdLink, changedFiles, clock, deniedStep, stepLines, elapsed, fileSize, findChat, findQuery, foldHolds, foldText, PERMS, QUIET_AFTER, receiptLines, scriptCode, scriptResult, scriptView, type ScriptRun, replyFiles, replyMeta, liveSegments, followScroll, steersOf, quietFor, quietText, stepArg, stepVerb, pendingGeneration, perFile, tokenCount, workBrief, workTitle, afterLimit, resetTime, STOPPED_BY_USER, stoppedStep, failureText, nextAction, stepSummary, typedText, typeErrors, noticedText, offeredNote, type NextAction } from './logic';
import { answerNote, cancelAfterLimit, CONTINUE, openLink, openRewindDialog, organizeChat, pauseAgents, send, setDraft, showNotice, stopAgents, toggleBangEntry, useApp, type Live, type ShownAsk } from './store';
import { Button, IconButton, Link, Safe, StatusMark, Tip, Trouble, cx } from './ui';
import { Blocks, CheckIcon, CiteSources, CopyAction, Lines, NO_SOURCES, PlanList, Searched, Sources, StreamingBlock, Suggests, WrapToggle } from './thread/Markdown';
import { AskCard, Fact } from './thread/AskCard';
import { FindBar, findRanges } from './thread/FindBar';

export { Blocks, CheckIcon, Fact, Lines, PlanList, WrapToggle, findRanges };

/** Stop the open chat's running turn (send() stops it, as the composer's Stop button does). */
const stopTurn = () => { const s = useApp.getState(); if (s.running && s.running === s.chat) void send(); };

const TOOL_ICONS: Record<string, typeof FileText> = {
  list_context_folders: FolderTree, list_files: FolderTree, read_file: FileText, view_media: ImageIcon, edit_file: FilePen, edit_many_files: FilePen, write_file: FilePlus, delete_file: Trash2, move_file: ArrowRightLeft,
  exec_command: SquareTerminal, write_stdin: Keyboard, update_plan: ListTodo,
  glob: FolderSearch, grep_search: TextSearch, read_many_files: Files, web_fetch: Globe, screenshot: ScreenShare,
  ask_user: MessageCircleQuestion, exit_plan_mode: ListChecks, use_skill: Puzzle, remember: BookmarkPlus,
  start_agent: Bot, propose_agents: Users, wait_agent: Hourglass, cancel_agent: OctagonX, list_agents: Users,
  mcp_list_tools: Wrench, mcp_call: Wrench, run_action: SquareTerminal, run_script: Braces, list_actions: SquareTerminal, recall: History, step_for_you: UserCheck,
  generate_image: ImageIcon, save_image: ImageIcon, generate_video: Film, generate_music: Music, deep_research: Telescope,
};

/** A sent message back in the composer to change and send again (Gemini cannot edit a sent message).
 *  A draft already there is kept: the message goes after it. */
function editAsNew(text: string) {
  const draft = useApp.getState().draft;
  setDraft(draft.trim() ? `${draft.replace(/\s+$/, '')}\n\n${text}` : text);
  const box = document.getElementById('prompt') as HTMLTextAreaElement | null;
  box?.focus();
  requestAnimationFrame(() => box?.setSelectionRange(box.value.length, box.value.length));
}

/** Sends `text` at once when the composer is empty, else adds it to the draft (attached files waiting
 *  there would otherwise go along with it). */
export function sendOrDraft(text: string) {
  const s = useApp.getState();
  // Never accidentally Stop a newly started turn if the user clicked Continue / Try again during a race.
  if (s.running && s.running === s.chat) return;
  if (s.draft.trim() || s.attachments.length) return editAsNew(text);
  setDraft(text);
  void send();
}

/** The same message again, as it was typed: `/imagine` asks first again. Its files are not kept, so one that
 *  had files waits in the composer for them. */
function tryAgain(m: Message) {
  const text = typedText(m.text ?? '');
  if (!m.files?.length) return sendOrDraft(text);
  editAsNew(text);
  showNotice(`Attach ${m.files.length === 1 ? 'the file' : 'the files'} again, then send the message.`);
}

/** Ask Gemini to pick up an interrupted reply. */
export const continueReply = () => sendOrDraft(CONTINUE);

// Shown on hover, and while one of them has keyboard focus.
const HOVER_ACTIONS = 'flex gap-0.5 opacity-0 transition-opacity group-hover/msg:opacity-100 focus-within:opacity-100';

/** A note Gemini offers for later chats. Only Keep saves it. */
function OfferedNote({ m }: { m: Message }) {
  const [busy, setBusy] = useState(false);
  const note = offeredNote(m);
  if (!note) return null;
  const answer = async (keep: boolean) => {
    setBusy(true);
    if (await answerNote(m.id!, keep)) document.getElementById('prompt')?.focus(); else setBusy(false);
  };
  return (
    <section data-offered-note aria-label="Remember this?" className="mt-4 rounded-xl border border-line-2 bg-surface px-3.5 py-3 text-sm">
      <p className="font-medium">Remember this {note.everywhere ? 'in every project' : 'for this project'}?</p>
      <p dir="auto" className="mt-1 whitespace-pre-wrap text-text-2 [overflow-wrap:anywhere]">{note.text}</p>
      <div className="mt-2.5 flex gap-2">
        <Button className="btn-sm" disabled={busy} onClick={() => void answer(true)}>Keep</Button>
        <Button variant="ghost" className="btn-sm" disabled={busy} onClick={() => void answer(false)}>No</Button>
      </div>
    </section>
  );
}

/** Exit codes other than 0, in the step's result. */
const FAILED_EXIT = /^exit (?!0$)/;

/** What one edit did to each of its files. */
const StepFiles = ({ t }: { t: ToolEvent }) => (
  <ul className="flex flex-col gap-2.5">
    {perFile(t).map((f, i) => {
      const lined = /^\+(\d+) [−-](\d+)$/.exec(f.summary ?? '');
      return (
        <li key={i}>
          <p className="mb-1 flex items-baseline gap-2.5 pr-2 text-xs">
            <span className="min-w-0 truncate font-mono text-[12.5px] text-text-2">{stepArg(f)}</span>
            {f.created && <span className="shrink-0 text-muted">new file</span>}
            {lined && <span className="ml-auto shrink-0 tabular-nums"><Lined add={+lined[1]} del={+lined[2]} /></span>}
          </p>
          {f.detail && <Lines lines={stepLines(f)} className="max-h-60" />}
        </li>
      );
    })}
  </ul>
);

const Step = memo(function Step({ t, at }: { t: ToolEvent; at?: number }) {
  const Icon = TOOL_ICONS[t.name] ?? Wrench;
  const plan = t.name === 'update_plan' && Array.isArray(t.args?.plan) ? t.args.plan : null;
  const openable = !!t.detail || !!plan || !!t.files || !!t.args?.code;
  const diff = /^\+(\d+) [−-](\d+)$/.exec(t.summary ?? '');
  const open = useApp(s => !!t.waits && Object.values(s.asks).some(list => list.some(a => a.waits === t.waits)));
  const allowed = useApp(s => !!t.waits && s.allowed.includes(t.waits));
  const errors = typeErrors(t);
  const bad = !t.ok && !t.waits && !stoppedStep(t) && !deniedStep(t);
  const head = (
    <span className="flex h-[30px] min-w-0 items-center gap-2.5 text-sm">
      <span className="flex w-4 shrink-0 justify-center"><Icon size={14} className={bad ? 'text-bad' : 'text-muted'} /></span>
      <span className={cx('shrink-0 font-medium', bad ? 'text-bad' : t.ok ? 'text-text' : 'text-text-2')}>{stepVerb(t)}</span>
      <span className={cx('min-w-0 truncate text-text-2', t.name !== 'update_plan' && t.name !== 'run_script' && 'font-mono text-[12.5px]')}>{stepArg(t)}</span>
      <span className={cx('ml-auto shrink-0 pl-3 text-xs tabular-nums', t.waits && open ? 'font-medium text-accent' : t.ok && FAILED_EXIT.test(t.summary ?? '') ? 'text-bad' : 'text-muted')}>{errors && <span className="mr-2.5 text-bad">{errors.count} type error{errors.count === 1 ? '' : 's'}</span>}{t.ok && diff ? <Lined add={+diff[1]} del={+diff[2]} /> : stepSummary(t, open, allowed)}</span>
      {openable ? <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open:rotate-90" /> : <span className="w-3.5 shrink-0" />}
    </span>
  );
  // What a look showed Gemini stays in view under its step; the answer opens like any detail.
  const images = t.images?.length ? <LookStrip images={t.images} what={stepArg(t)} /> : null;
  if (!openable) return <li data-step={at ?? ''} className="-mx-2 px-2">{head}{images}<Steered t={t} /></li>;
  return (
    <li data-step={at ?? ''} className="-mx-2">
      <details className="group">
        <summary className="list-none rounded-lg px-2 hover:bg-fill [&::-webkit-details-marker]:hidden">{head}</summary>
        <div className="mt-1 mb-2 pl-[34px]">
          {plan ? <PlanList plan={plan} /> : t.files ? <StepFiles t={t} /> : <Lines lines={stepLines(t)} className="max-h-90" />}
          {errors && <p className="mt-1.5 text-xs text-text-2">Gemini was told of {errors.count === 1 ? 'this new type error' : 'these new type errors'}</p>}
          {errors && <ul className="mt-0.5 font-mono text-[12.5px] text-bad">{errors.lines.map((l, i) => <li key={i} className="[overflow-wrap:anywhere]">{l}</li>)}</ul>}
        </div>
      </details>
      {images && <div className="px-2">{images}</div>}
      <div className="px-2"><Steered t={t} /></div>
    </li>
  );
});

/** Where a message typed while Gemini worked reached it: with the result of the step above, so what
 *  Gemini did after this line is its answer to the steer (Codex keeps the same order). */
function SteerMark({ text, after }: { text: string; after?: number }) {
  return (
    <p data-steer className="my-1.5 ml-auto flex w-fit max-w-[560px] min-w-0 items-start gap-2 rounded-[14px] rounded-br-[4px] bg-raised px-3 py-2 text-sm">
      <CornerDownRight size={13} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />
      <span className="min-w-0 break-words whitespace-pre-wrap">
        <span className="text-muted">{after ? `You added after step ${after}: ` : 'You added: '}</span>{text}
      </span>
    </p>
  );
}

function Steered({ t }: { t: ToolEvent }) {
  const items = (t.steered ?? []).filter(m => typeof m?.text === 'string' && m.text.trim());
  return items.length ? <div>{items.map((m, i) => <SteerMark key={m.id ?? i} text={m.text} />)}</div> : null;
}

/** Steps that only look at the project. */
const LOOKS = new Set(['list_files', 'read_file', 'read_many_files', 'glob', 'grep_search', 'list_context_folders']);
type Piece = { blocks: Block[]; at: number } | { step: number; at: number } | { looks: number[]; at: number } | { script: ScriptRun; at: number };

/** Three or more looks in a row become one line, so what Gemini changed and ran stands out, and a script's calls stand
 *  in its row. `apart`: nothing gathers. */
function pieces(work: NonNullable<Message['segments']>['work'], tools: ToolEvent[], apart: boolean, inScript = false): Piece[] {
  const out: Piece[] = [];
  let run: Extract<Piece, { step: number }>[] = [];
  const flush = () => { out.push(...(run.length > 2 && !apart ? [{ looks: run.map(x => x.step), at: run[0].at }] : run)); run = []; };
  const scripts = new Map<string, ScriptRun>();
  work.forEach((w, at) => {
    if ('blocks' in w) { flush(); out.push({ blocks: w.blocks, at }); return; }
    const t = tools[w.tool];
    if (!t) return;
    const id = !apart && !inScript && (t.script ?? t.run);
    if (id) {
      let script = scripts.get(id);
      if (!script) { flush(); scripts.set(id, script = { steps: [], own: [] }); out.push({ script, at }); }
      script[t.script ? 'steps' : 'own'].push(w.tool);
      return;
    }
    if (t.ok && LOOKS.has(t.name) && !t.steered?.length) run.push({ step: w.tool, at }); else { flush(); out.push({ step: w.tool, at }); }
  });
  flush();
  return out;
}

/** "Read 4 files, searched twice": looks in a row, each of them a click away. */
function Looked({ steps, tools, live }: { steps: number[]; tools: ToolEvent[]; live: boolean }) {
  const n = (...names: string[]) => steps.filter(i => names.includes(tools[i].name)).length;
  const files = n('read_file') + steps.filter(i => tools[i].name === 'read_many_files').reduce((k, i) => k + (Array.isArray(tools[i].args?.files) ? (tools[i].args!.files as unknown[]).length : 1), 0);
  const searches = n('glob', 'grep_search'), lists = n('list_files', 'list_context_folders');
  const said = [files && `read ${files} ${files === 1 ? 'file' : 'files'}`, searches && `searched ${searches === 1 ? 'once' : searches === 2 ? 'twice' : `${searches} times`}`,
    lists && `listed ${lists} ${lists === 1 ? 'folder' : 'folders'}`].filter(Boolean).join(', ');
  return (
    <li data-looks className="-mx-2">
      <details className="group/looks">
        <summary className="flex h-[30px] list-none items-center gap-2.5 rounded-lg px-2 text-sm hover:bg-fill [&::-webkit-details-marker]:hidden">
          <span className="flex w-4 shrink-0 justify-center"><FolderSearch size={14} className="text-muted" aria-hidden="true" /></span>
          <span className="shrink-0 font-medium">{said[0].toUpperCase() + said.slice(1)}</span>
          {/* While it goes on, the last one says where Gemini looks now. */}
          <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-muted">{live && stepArg(tools[steps.at(-1)!])}</span>
          <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open/looks:rotate-90" aria-hidden="true" />
        </summary>
        <ul className="px-2 pl-[34px]">{steps.map(i => <Step key={i} t={tools[i]} at={i} />)}</ul>
      </details>
    </li>
  );
}

/** A script of Gemini's: its calls, each a step like any other, then its code and what it came to. */
function Script({ run, tools, live }: { run: ScriptRun; tools: ToolEvent[]; live: boolean }) {
  const v = scriptView(run, tools, live);
  return (
    <li data-script className="-mx-2">
      <details className="group/script">
        <summary className="flex h-[30px] min-w-0 list-none items-center gap-2.5 rounded-lg px-2 text-sm hover:bg-fill [&::-webkit-details-marker]:hidden">
          <span className="flex w-4 shrink-0 justify-center"><Braces size={14} className={v.bad ? 'text-bad' : 'text-muted'} aria-hidden="true" /></span>
          <span className={cx('shrink-0 font-medium', v.bad && 'text-bad')}>{v.verb}</span>
          <span className={cx('min-w-0 flex-1 truncate text-text-2', v.mono && 'font-mono text-[12.5px]')}>{v.what}</span>
          <span className="shrink-0 pl-3 text-xs text-muted tabular-nums">{v.summary}</span>
          <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open/script:rotate-90" aria-hidden="true" />
        </summary>
        <div className="px-2 pb-2 pl-[34px]">
          <ul><Pieces rows={pieces(run.steps.map(tool => ({ tool })), tools, false, true)} tools={tools} live={live} /></ul>
          {v.step?.args?.code != null && <Lines lines={scriptCode(v.step)} className="mt-1 max-h-90" />}
          {v.step?.detail && <><p className="mt-2 mb-1 text-xs text-muted">{v.step.ok ? 'Result' : 'Error'}</p><Lines lines={scriptResult(v.step)} className="max-h-60" /></>}
          {run.own.map(i => <Steered key={i} t={tools[i]} />)}
        </div>
      </details>
    </li>
  );
}

const Pieces = ({ rows, tools, live }: { rows: Piece[]; tools: ToolEvent[]; live: boolean }) => rows.map((p, i) => {
  const now = live && i === rows.length - 1;
  return 'blocks' in p ? <li key={p.at} data-between className="py-2.5"><Blocks blocks={p.blocks} /></li>
    : 'looks' in p ? <Looked key={p.at} steps={p.looks} tools={tools} live={now} />
    : 'script' in p ? <Script key={p.at} run={p.script} tools={tools} live={live} />
    : <Step key={p.at} t={tools[p.step]} at={p.step} />;
});

/** While Gemini works, the newest steps stay in view and older ones gather into one row. */
const LIVE_TAIL = 3;
/** A reply's work in order: each step, and what Gemini wrote between them. `all`: nothing gathers (find in chat
 *  looks for something in it). */
function Work({ work, tools, live, all }: { work: NonNullable<Message['segments']>['work']; tools: ToolEvent[]; live: boolean; all: boolean }) {
  const [opened, setOpened] = useState(false);
  const rows = pieces(work, tools, all);
  const count = (p: Piece) => ('looks' in p ? p.looks.length : 'step' in p || 'script' in p ? 1 : 0);
  // The first row shown: the third newest step, with the text that leads to it.
  let from = 0;
  if (live && !all && !opened) {
    for (let i = rows.length - 1, n = 0; i >= 0 && n < LIVE_TAIL; i--) if (count(rows[i]) && ++n === LIVE_TAIL) from = i;
    while (from > 0 && 'blocks' in rows[from - 1]) from--;
  }
  const hidden = rows.slice(0, from).reduce((n, p) => n + count(p), 0);
  if (!hidden) from = 0;
  return (
    <ul className="mt-1.5 flex flex-col">
      {hidden > 0 && (
        <li className="-mx-2">
          <button type="button" onClick={() => setOpened(true)} className="flex h-[30px] w-full items-center gap-2.5 rounded-lg px-2 text-sm text-muted hover:bg-fill hover:text-text">
            <span className="flex w-4 justify-center"><History size={14} aria-hidden="true" /></span>{hidden} earlier {hidden === 1 ? 'step' : 'steps'}
          </button>
        </li>
      )}
      <Pieces rows={rows.slice(from)} tools={tools} live={live} />
    </ul>
  );
}

const HANDOFF_WHY: Record<Handoff['reason'], string> = {
  auto: 'This chat reached the length set in Settings',
  compact: 'You asked for it',
  account: 'This chat moved to another Google account',
  fork: 'You continued an earlier chat here',
  rewind: 'You went back to an earlier point in this chat',
};

const DETACHED_WHY: Record<Detached, string> = {
  bin: 'You brought this chat back, and its earlier conversation was deleted',
  import: 'This chat came from another copy of Progravity',
};

const HANDOFF_TITLE: Record<Handoff['reason'], string> = {
  auto: 'Chat memory shortened', compact: 'Chat memory shortened', account: 'Moved to another Google account',
  fork: 'Continued from an earlier chat', rewind: 'Went back to an earlier point',
};

/** Where a chat's next Gemini conversation starts: Gemini got a summary instead of the whole chat. */
function HandoffDivider({ h }: { h: Handoff }) {
  return (
    <section data-handoff aria-label="New Gemini conversation" className="my-7">
      <div className="flex items-center gap-3 text-xs">
        <span className="h-px flex-1 bg-line" />
        <span className="flex items-center gap-1.5 font-medium text-text-2"><History size={13} className="text-muted" aria-hidden="true" />{h.detached || h.recovered ? 'New Gemini conversation' : HANDOFF_TITLE[h.reason]}</span>
        <span className="h-px flex-1 bg-line" />
      </div>
      <details className="group mx-auto mt-1.5 w-fit max-w-full text-xs text-muted">
        <summary className="flex list-none items-center justify-center gap-1 rounded-md px-1.5 hover:text-text [&::-webkit-details-marker]:hidden">
          {h.detached ? DETACHED_WHY[h.detached] : h.recovered ? 'Progravity could not continue the previous Gemini conversation' : `${HANDOFF_WHY[h.reason]} at about ${tokenCount(h.tokens)} tokens`}. Gemini goes on from a summary of about {tokenCount(h.preamble_tokens)} tokens{h.snapshot ? ', with its own notes' : ''}.
          <ChevronRight size={13} className="shrink-0 transition-transform group-open:rotate-90" />
        </summary>
        <pre className="mono-block mt-2 max-h-80 text-left whitespace-pre-wrap">{h.preamble}</pre>
        {h.previous && <p className="mt-1.5 text-center"><Link href={`https://gemini.google.com${h.previous}`} className="underline underline-offset-2 hover:text-text">Open the earlier conversation in Gemini</Link></p>}
      </details>
    </section>
  );
}

/** A line the app itself writes into the thread (an account switch, a delivery note, an interrupted reply,
 *  an error): always this one mark, so it never reads as Gemini's words. `bad`: something failed. */
export function AppNote({ children, tone = 'muted', className, action }: { children: ReactNode; tone?: 'muted' | 'bad'; className?: string; action?: ReactNode }) {
  return (
    <div data-app-note className={cx('flex flex-wrap items-center gap-x-3 gap-y-1 text-sm', tone === 'bad' ? 'text-bad' : 'text-muted', className)}>
      <p className="flex min-w-0 flex-1 items-start gap-2.5">
        <span className="mt-0.5 flex w-4 shrink-0 justify-center"><Info size={14} aria-hidden="true" /></span><span className="sr-only">Progravity: </span>
        <span className="min-w-0">{children}</span>
      </p>
      {action}
    </div>
  );
}

/** Gemini's own reply has ended and its subagents go on (after Stop, or when it did not wait for them). */
function AgentsLeft() {
  const left = useApp(useShallow(s => (s.running === s.chat ? null : agentsLeft(s.agents))));
  // The user is not locked out: a message goes out beside them, unless one waits already.
  const free = useApp(s => !s.queue?.held && !s.input?.queue.length);
  if (!left) return null;
  // The button goes once they are stopping, so its focus goes to the message box first.
  const stop = () => { document.getElementById('prompt')?.focus(); void stopAgents(null); };
  return (
    <AppNote className="mb-4" action={left.paused ? <Button variant="ghost" className="btn-sm" onClick={() => { document.getElementById('prompt')?.focus(); void pauseAgents(false); }}><Play size={11} aria-hidden="true" />Continue</Button> : left.stop && <Button variant="ghost" className="btn-sm" onClick={stop}><Square size={11} aria-hidden="true" />{left.stop}</Button>}>
      <span role="status">{left.text}.{left.stop && free && ' You can go on writing.'}</span>
    </AppNote>
  );
}

/** The open chat is archived: it is in none of the lists, so say so where the next message is written. */
function ArchivedLine() {
  const chat = useApp(s => (s.chat && findChat(s, s.chat)?.archived ? s.chat : null));
  if (!chat) return null;
  const restore = () => { document.getElementById('prompt')?.focus(); void organizeChat({ archived: false }, chat); };
  return (
    <AppNote className="mb-4" action={<Button variant="ghost" className="btn-sm" onClick={restore}><ArchiveRestore size={12} aria-hidden="true" />Unarchive</Button>}>
      This chat is archived.
    </AppNote>
  );
}

function LiveClock({ started }: { started: number }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);
  return <>{elapsed(now - started)}</>;
}

/** `value`, but a new one at most once a second, so a line that follows Gemini stays calm to read. Gone at once. */
function useSteady(value: string | null): string | null {
  const [shown, setShown] = useState(value);
  const since = useRef(0);
  useEffect(() => {
    if (value === shown) return;
    const put = () => { if (value != null) since.current = Date.now(); setShown(value); };
    const wait = value == null ? 0 : since.current + 1000 - Date.now();
    if (wait <= 0) { put(); return; }
    const id = setTimeout(put, wait);
    return () => clearTimeout(id);
  }, [value, shown]);
  return value == null ? null : shown;
}

/** Under the working line, once Gemini has been quiet for 2 minutes, how long and Stop
 *  (the one useful action: a quiet Gemini page has often lost the turn). Waiting for the user, or for a command
 *  that still runs, is not silence. */
function QuietLine({ started, heard, waits, onStop }: { started: number; heard: number; waits: boolean; onStop: () => void }) {
  const commandRuns = useApp(s => s.commands.some(c => c.ended_at == null));
  // Time spent on a card waiting for the user, or on a running command, is not Gemini being quiet:
  // the count starts again when that ends (2026-12-14: an 8-minute plan decision showed "Nothing new
  // from Gemini for 8 minutes" the moment it was sent).
  const paused = waits || commandRuns;
  const was = useRef(paused);
  const [resumed, setResumed] = useState(0);
  useEffect(() => {
    if (was.current && !paused) setResumed(Date.now());
    was.current = paused;
  }, [paused]);
  const since = Math.max(heard, resumed, started);
  const [now, setNow] = useState(Date.now);
  // Sleep until QUIET_AFTER elapses (zero timers during normal turns), then refresh every second once stalled.
  useEffect(() => {
    if (paused) return;
    let id: ReturnType<typeof setTimeout>;
    const look = () => {
      const current = Date.now(), left = QUIET_AFTER - (current - since);
      setNow(current);
      id = setTimeout(look, left > 0 ? left + 50 : 1000);
    };
    look();
    return () => clearTimeout(id);
  }, [paused, since]);
  const quiet = quietFor({ started, heard: Math.max(heard, resumed) }, now, waits, commandRuns);
  if (quiet == null) return null;
  return <Quiet quiet={quiet} onStop={onStop} />;
}

/** The count goes up every minute on screen; screen readers hear the line once, when it appears. */
function Quiet({ quiet, onStop }: { quiet: number; onStop: () => void }) {
  const [said] = useState(() => `${quietText(quiet)}. It may still answer, or you can stop and try again.`);
  return (
    <div data-quiet className="mt-3 flex items-start gap-2.5 text-sm">
      <StatusMark status="hold" className="mt-px" />
      <span role="status" className="sr-only">{said}</span>
      <p aria-hidden="true" className="min-w-0 text-text">{quietText(quiet)}. <span className="text-muted">It may still answer, or you can stop and try again.</span></p>
      <Button variant="ghost" className="btn-sm -my-1 text-text" onClick={onStop}><Square size={11} aria-hidden="true" />Stop</Button>
    </div>
  );
}

/** To the second, for the record of how a message was sent. */
const exactTime = (ms: number) => `${clock(ms)}:${String(new Date(ms).getSeconds()).padStart(2, '0')}`;
/** When a reply ended: the time today, with its day before that. */
const endedAt = (ms: number) => moment(ms).replace('today at ', '');

/** Under a finished reply: the model and the mode it ran with, and when it ended. Its send record is the tooltip. */
function ReplyMeta({ label, receipt, done }: { label?: string; receipt?: TurnReceipt; done?: number }) {
  const { model, perm } = label ? replyMeta(label) : { model: '', perm: null };
  const said = [model, perm && PERMS[perm].label, done && endedAt(done)].filter(Boolean).join(', ');
  if (!said) return null;
  const lines = receipt ? receiptLines(receipt, exactTime).join('\n') : '';
  // With a send record it takes focus, so the keyboard opens the same tooltip and a screen reader reads it.
  const meta = (
    <span data-meta tabIndex={receipt ? 0 : undefined} aria-label={receipt ? `${said}. ${lines}` : undefined}
      className={cx('min-w-0 truncate rounded-sm text-xs text-muted tabular-nums', perm === 'full_access' && 'text-bad')}>{said}</span>
  );
  return receipt ? <Tip label={lines}>{meta}</Tip> : meta;
}

/** What is safe after a reply that did not finish, from its own steps. */
function keptText(m: { tools?: ToolEvent[]; undone?: Message['undone'] }, undo?: boolean): string {
  const tools = m.tools ?? [], files = changedFiles([m as Message]).length;
  if (!files && replyFiles(m as Message).length) return 'Its file edits were undone. Its steps are kept.';
  if (files) return `${files === 1 ? 'The file it changed is' : `The ${files} files it changed are`} saved${undo ? ', and you can undo that below' : ''}.`;
  return tools.some(t => t.ok && (t.name === 'exec_command' || t.name === 'run_action')) ? 'The steps it finished are kept.' : tools.length ? 'It changed no files, and its steps are kept.' : 'Your message is kept.';
}

/** An error's first sentence as the title, the rest under it. */
function titled(text: string): { title: string; more: string } {
  const at = /[.!?](?=\s)/.exec(text)?.index;
  if (text.length > 90 && (at == null || at > 90)) return { title: 'This reply did not finish', more: text };
  return at == null ? { title: text.replace(/\.$/, ''), more: '' } : { title: text.slice(0, at + 1).replace(/\.$/, ''), more: text.slice(at + 1).trim() };
}

// Memoised: while a reply streams, only the live turn renders again, not the whole chat.
// No rail and no box: the turn mark and one summary line; the work opens under it, the answer is always shown.
export const GeminiTurn = memo(function GeminiTurn({ m: reply, live, request, step, prompt, undo, last, onStop, subagent, progress }: {
  m: Message & Partial<Omit<Live, 'blocks'>> & { blocks?: Block[] | BangBlock }; live: boolean; request?: InputRequest | null; step?: StepRequest | null;
  /** The user's message this reply answers (for Copy message and Send again). */
  prompt?: Message;
  /** The reply's file edits can be undone (it has a checkpoint). */
  undo?: boolean;
  /** The chat's last message, and the chat is not running: an interrupted reply can be continued. */
  last?: boolean;
  /** Stops the running turn: offered when Gemini has gone quiet (the open chat's reply only). */
  onStop?: () => void;
  /** A subagent's reply: nobody writes in its chat, so an unclear delivery is said and not asked about. */
  subagent?: boolean;
  /** The app goes on with its open plan: its words fold with its steps, and the reply after it has the answer. */
  progress?: boolean;
}) {
  const m = useMemo(() => (progress && !live ? asProgress(reply) : reply), [reply, progress, live]);
  const tools = m.tools ?? [];
  const blocks: Block[] = Array.isArray(m.blocks) ? m.blocks : [];
  // A question or plan waits after its turn ended too (the answer then goes as the next message).
  const waiting = (live && (!!m.ask || (!!m.offer && !m.offer.automatic && !m.offer.answered))) || (!!request && request.staged == null) || (!!step && step.staged == null);
  // Open while Gemini works, when expanded density (Ctrl+O) is on, and whenever there is no answer to read.
  const expandedWork = useApp(s => s.expandedWork);
  const [override, setOverride] = useState<boolean | null>(null);
  useEffect(() => { setOverride(null); }, [expandedWork]);
  // A finished reply with text between its steps: that text goes in the fold, the rest is the answer.
  const seg = (live ? liveSegments(m.segments, tools.length) : m.segments) ?? undefined;
  const answer = live ? [] : seg?.answer ?? blocks;
  // Without a split, the steps come first and the text so far last.
  const work = seg?.work ?? [...tools.map((_, tool) => ({ tool })), ...(live && blocks.length ? [{ blocks }] : [])];
  const parsedReview = useMemo(() => (live ? { findings: [], blocks: answer, cleanReview: false } : extractFindings(answer)), [live, answer]);
  // Find in chat opens the fold that holds a match (its steps are not on the page while it is shut).
  // Its text is read only while something is looked for, and the turn renders again only when the answer flips.
  const fold = useMemo(() => { let text: string | undefined; return () => (text ??= foldText(tools, seg?.work)); }, [tools, seg]);
  const said = useMemo(() => { let text: string | undefined; return () => (text ??= answerText(answer)); }, [answer]);
  const found = useApp(s => foldHolds(s.foundAt?.words ?? [findQuery(s.find)], fold, said));
  // A reply you stopped is your own doing, not a failure: it folds shut like a finished one.
  const stopped = !live && m.error === STOPPED_BY_USER;
  // The app closed while Gemini worked on it: with the text up to then (`partial`; the core words the error),
  // or with its steps alone.
  const cutOff = !live && !(progress && !m.error) && (m.partial ? !!m.error : !blocks.length && !m.error);
  const open = found || (override ?? (live || (!answer.length && (!progress || subagent)) || (!!m.error && !stopped) || expandedWork));
  // Shut: how long it took and what it changed. The model and mode show once the fold is open; while
  // Gemini works the steps are open below, so the line holds only the clock.
  const took = !live && m.time && m.done && m.done >= m.time ? m.done - m.time : undefined;
  const what = live || waiting ? '' : workBrief(tools, took != null);
  const hasWork = tools.length > 0 || live;
  const steers = steersOf(tools);
  // What Gemini does now, under the steps: until it writes, and again while it thinks between two steps.
  const making = live ? pendingGeneration(tools.at(-1)) : null;
  const thought = useSteady((live && !making && m.thought) || null);
  const now = live && !m.reconnecting && !m.ask && !m.offer && !request && !step && (!blocks.length || thought) ? making || m.status || 'Thinking' : null;
  const delivery = m.receipt?.delivery;
  // The app's own message about background work is not the user's to send again: Gemini goes on from it.
  const next = last ? (prompt && !prompt.wake ? nextAction(m) : 'Continue') : null;
  // The usage limit cut it off, and the app goes on with it by itself.
  const goesOn = useApp(s => (last && !live && !subagent && !!m.error && !!s.chat && !!s.wakes[s.chat]?.limit && !!s.input?.queue.some(afterLimit) ? s.queue?.held_until ?? 0 : null));
  const uncertain = !live && delivery === 'uncertain' && !!m.id && !subagent;
  /** It ended before Gemini was done, for whatever reason but the user's own Stop. */
  const short = !stopped && !uncertain && !progress && (cutOff || !!m.error);
  const failed = !!m.error && !progress && goesOn == null && !stopped && !cutOff && !(uncertain && m.error === UNCERTAIN);
  const again = (label: NextAction) => (label === 'Try again' && prompt
    ? <Button variant="you" onClick={() => tryAgain(prompt)}><RotateCcw size={13} />Try again</Button>
    : <Button variant="you" onClick={continueReply}><Play size={13} />Continue</Button>);
  const turn = useRef<HTMLElement>(null);
  /** Opens the fold at one step, with its output. */
  const showStep = (step: number) => {
    flushSync(() => setOverride(true));
    const row = turn.current?.querySelector(`[data-step="${step}"]`);
    row?.querySelector('details')?.setAttribute('open', '');
    row?.scrollIntoView({ block: 'center' });
    row?.querySelector('summary')?.focus({ preventScroll: true });
  };
  return (
    <CiteSources.Provider value={m.sources ?? NO_SOURCES}>
    <StreamingBlock.Provider value={live}>
    <Suggests.Provider value={!!last && !live && !waiting && !progress}>
    <article ref={turn} data-turn data-live={live || undefined} className="group/msg mb-9">
      {m.account_note && <AppNote className="mb-2">{m.account_note}</AppNote>}
      {!!m.noticed?.length && <AppNote className="mb-2">{noticedText(m.noticed)}</AppNote>}
      {hasWork && (
        // While Gemini works, the line stays at the top of the view: how long, and the way to fold the steps.
        <button type="button" data-fold aria-expanded={open} onClick={() => setOverride(!open)}
          className={cx('-mx-2 flex h-8 w-[calc(100%+16px)] min-w-0 items-center gap-2.5 rounded-lg px-2 text-left text-sm', live ? 'sticky top-0 z-[2] bg-panel hover:bg-raised' : 'hover:bg-fill')}>
          <StatusMark status={waiting ? 'you' : live ? 'work' : stopped || uncertain || goesOn != null ? 'hold' : short ? 'bad' : 'ok'} className={cx(!live && !waiting && (!short || goesOn != null) && 'text-muted!')} />
          {waiting ? <span className="shrink-0 font-semibold text-accent">Waiting for you</span>
            : live ? <span className="shrink-0 font-semibold text-work tabular-nums">Working{m.started ? <> for <LiveClock started={m.started} /></> : null}</span>
            : <span className="shrink-0 font-medium text-text-2 tabular-nums">{workTitle(tools, took, stopped, short)}</span>}
          {what && <span className="min-w-0 truncate text-muted">{what}</span>}
          <ChevronRight size={14} aria-hidden="true" className={cx('shrink-0 text-muted transition-transform', open && 'rotate-90')} />
        </button>
      )}
      {!live && (open || !hasWork) && <Searched m={m} />}
      {open && work.length > 0 && <Work work={work} tools={tools} live={live} all={found} />}
      {/* A shut fold still shows what the user said while Gemini worked, and after which step. */}
      {!open && steers.map((x, i) => <SteerMark key={i} text={x.text} after={x.after} />)}
      {live && m.reconnecting && !waiting && <p role="status" className="mt-2 text-sm text-text-2">The connection dropped. Reconnecting to the same reply. Nothing is sent twice.</p>}
      {/* One line at every length. No live region: screen readers hear the announcements, not every thought. */}
      {now && (
        <p data-now className="mt-1.5 flex min-w-0 gap-2 pl-[26px] text-sm">
          <span className={cx('font-medium text-work', thought && 'shrink-0')}>{now}</span>
          {thought && <span data-thought dir="auto" className="min-w-0 truncate text-text-2">{thought}</span>}
        </p>
      )}
      {parsedReview.blocks.length > 0 && <div data-answer className={cx(hasWork && (open ? 'mt-5' : 'mt-2.5'))}><Blocks blocks={parsedReview.blocks} /></div>}
      {!subagent && <ReplyThreads m={m} />}
      {!live && !!m.sources?.length && <Sources sources={m.sources} className="mt-4" />}
      {/* A deep research's plan, progress and report stay in view under its reply, whatever the fold. */}
      {!live && m.id && tools.filter(t => t.name === 'deep_research' && t.research).map(t => <ResearchCard key={t.research!.id} reply={m.id!} ev={t} />)}
      {(parsedReview.cleanReview || parsedReview.findings.length > 0) && <FindingCards findings={parsedReview.findings} cleanReview={parsedReview.cleanReview} />}
      {!live && !subagent && m.id && m.note_answer == null && <OfferedNote m={m} />}
      {!live && m.note_answer && <AppNote className="mt-3">Kept. Gemini reads this note in new chats{offeredNote(m)?.everywhere ? '' : ' of this project'}. You can change it in Settings, under Instructions.</AppNote>}
      {live && m.offer && <LimitCard offer={m.offer} />}
      {live && m.ask ? <Safe key={String(m.ask.id)} what="approval"><AskCard ask={m.ask} /></Safe> : null}
      {live && !m.reconnecting && onStop && m.started != null && <QuietLine started={m.started} heard={m.heard ?? 0} waits={waiting} onStop={onStop} />}
      {live && m.note && <AppNote className="mt-3">{m.note}</AppNote>}
      {/* Gemini's own skills apply to Progravity chats too (live 2026-12-19), so say when one did. */}
      {!live && m.skills && <AppNote className="mt-3">Gemini also used a skill from your Google account for this reply. You can turn skills off in Gemini under Customize, Skills.</AppNote>}
      {cutOff && goesOn == null && (last
        ? <Trouble data-app-note status="bad" label="Reply cut off" title={(m.error ?? 'The app closed before Gemini finished this reply.').replace(/\.$/, '')} safe={keptText(m, undo)} actions={again('Continue')} />
        : <AppNote className="mt-3">{m.error ?? 'The app closed before Gemini finished this reply.'}</AppNote>)}
      {stopped && (
        <AppNote className="mt-3" action={last && <Button className="btn-sm" onClick={continueReply}><Play size={12} />Continue</Button>}>You stopped this reply.</AppNote>
      )}
      {goesOn != null && (
        <Trouble data-app-note status="hold" label="Usage limit" title="Gemini reached its usage limit" safe={keptText(m, undo)}
          actions={<Button onClick={() => { document.getElementById('prompt')?.focus(); cancelAfterLimit(); }}>Do not continue</Button>}>
          <p>This continues by itself {goesOn ? resetTime(goesOn) : 'when the limit resets'}.</p>
        </Trouble>
      )}
      {failed && (() => {
        const { title, more } = titled(failureText(m.error!, next));
        // One way on from a failed last reply: pick up its work, or ask the same again. The text names the same one.
        return (
          <Trouble data-error data-app-note status="bad" label="Reply failed" title={title} safe={next ? keptText(m, undo) : undefined} actions={next && again(next)}>
            {more && <p>{more}</p>}
          </Trouble>
        );
      })()}
      {uncertain && <DeliveryCard m={m} prompt={typedText(prompt?.text ?? '')} files={prompt?.files?.length ?? 0} />}
      {!live && delivery === 'marked_delivered' && <AppNote className="mt-3">You said that this message arrived.</AppNote>}
      {!live && delivery === 'resent' && <AppNote className="mt-3">You sent this message again. The reply is below.</AppNote>}
      {!live && m.apart && apartText(m.apart) && <AppNote className="mt-3">{apartText(m.apart)}</AppNote>}
      {!live && <Receipt key={m.id} m={m} undo={!!undo && !!m.id} onStep={showStep} here={!subagent} />}
      {/* What Gemini waits for comes last, right above the message box: nothing under it pushes it out of view. */}
      {request && <RequestCard req={request} />}
      {step && <StepCard key={step.id} req={step} />}
      {!live && (answer.length > 0 || m.mode) && (
        <div className={cx('mt-2 -mb-6 -ml-1.5 flex h-[30px] items-center gap-0.5', !last && 'opacity-0 transition-opacity group-hover/msg:opacity-100 focus-within:opacity-100')}>
          {answer.length > 0 && <CopyAction text={() => blocksMarkdown(answer) + (m.sources?.length ? `\n\nSources:\n${m.sources.map((x, i) => `${i + 1}. ${mdLink(x.title, x.url)}`).join('\n')}` : '')} label="Copy reply" />}
          {m.id && !subagent && <IconButton label="Go back to this point" onClick={() => openRewindDialog(undefined, m.id)}><History size={14} /></IconButton>}
          <span className="ml-1.5 flex min-w-0"><ReplyMeta label={m.mode} receipt={m.receipt} done={m.done} /></span>
        </div>
      )}
    </article>
    </Suggests.Provider>
    </StreamingBlock.Provider>
    </CiteSources.Provider>
  );
});

/** What ran beside the reply, under it: each gets its place among the messages with the user's next one. */
function BesideReply() {
  const bangs = useApp(useShallow(s => s.pendingBangs.filter(b => b.later)));
  return bangs.map(b => <Safe key={b.id} what="command"><BangMessage m={{ role: 'bang', text: b.command, time: b.time, blocks: b as BangBlock }} /></Safe>);
}

const BangMessage = memo(function BangMessage({ m }: { m: Message }) {
  const data = (m.blocks && !Array.isArray(m.blocks) ? m.blocks : null) as BangBlock | null;
  const pending = useApp(s => (data?.id ? s.pendingBangs.find(b => b.id === data.id) : undefined));
  const ok = data?.exit_code === 0;
  const output = data?.output ?? '';
  const page = data?.page;
  return (
    <section aria-label={page ? 'From GitHub' : 'Local shell command'} className="card-surface my-5 overflow-hidden rounded-xl">
      <div className="flex min-h-10 flex-wrap items-center gap-2 border-b border-line py-1.5 pr-1.5 pl-4 text-sm">
        {page ? (
          <button type="button" onClick={() => openLink(page)} className="flex min-w-0 flex-1 items-center gap-2 rounded text-left font-medium text-text hover:underline">
            <GitPullRequest size={14} className="shrink-0 text-muted" aria-hidden="true" /><span className="min-w-0 truncate">{m.text ?? ''}</span><span className="sr-only">, opens on GitHub</span>
          </button>
        ) : (
          <>
            <SquareTerminal size={14} className="shrink-0 text-muted" aria-hidden="true" />
            <code className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-text">! {m.text ?? ''}</code>
          </>
        )}
        {data && !page && (
          <span className={cx('shrink-0 font-mono text-xs tabular-nums', ok ? 'text-ok' : 'text-bad')}>
            {ok ? 'exit 0' : data.exit_code != null ? `exit ${data.exit_code}` : 'timed out'}
          </span>
        )}
        {data && !page && <span className="shrink-0 text-muted tabular-nums">{data.duration_ms < 1000 ? `${data.duration_ms} ms` : elapsed(data.duration_ms)}</span>}
        {pending?.told ? <span className="shrink-0 text-xs text-muted">Gemini has read it</span> : pending && (
          <button
            type="button"
            aria-pressed={pending.included}
            onClick={() => void toggleBangEntry(pending.id, !pending.included)}
            className={cx('shrink-0 rounded px-1.5 py-0.5 text-xs font-medium transition-colors',
              pending.included ? 'bg-nav text-text' : 'text-muted hover:bg-fill hover:text-text')}
          >
            {pending.included ? 'In your next message' : 'Left out'}
          </button>
        )}
        {output && <CopyAction text={output} label="Copy output" />}
      </div>
      {output ? (
        <pre className="max-h-60 overflow-auto bg-code px-4 py-3 font-mono text-[12.5px] leading-5 whitespace-pre-wrap text-text-2">
          {output}
          {data?.truncated && '\n[Output truncated.]'}
        </pre>
      ) : (
        <p className="px-4 py-2.5 text-sm text-muted">No output.</p>
      )}
    </section>
  );
});

const HOOK_STATUS: Record<HookRunEvent['status'], string> = { ok: 'ran', error: 'failed', blocked: 'blocked', timeout: 'timed out' };
const HOOK_EVENT: Record<HookRunEvent['event'], string> = {
  SessionStart: 'at the start of the chat', UserPromptSubmit: 'before your message', PreToolUse: 'before', PostToolUse: 'after', PostToolUseFailure: 'after a failed',
  Stop: 'at the end of the reply', SubagentStart: 'before a subagent', SubagentStop: 'after a subagent', Notification: 'with a notification',
};
/** How a run ended. What a hook says after the fact stops nothing: it goes to Gemini. */
const hookEnd = (r: HookRunEvent) => (r.status !== 'blocked' || r.event === 'PreToolUse' || r.event === 'UserPromptSubmit' ? HOOK_STATUS[r.status]
  : r.event === 'Stop' || r.event === 'SubagentStop' ? 'sent back' : 'had a remark');

/** The user's own hooks that ran in this chat: how many, what went wrong, and each run on a click. */
function HookRunsStrip({ runs }: { runs: HookRunEvent[] }) {
  if (!runs.length) return null;
  const trouble = ['blocked', 'sent back', 'had a remark', 'failed', 'timed out'].flatMap(end => { const n = runs.filter(r => hookEnd(r) === end).length; return n ? [`${n} ${end}`] : []; });
  return (
    <details className="group my-3 rounded-xl border border-line px-4 py-2.5 text-sm">
      <summary className="flex list-none flex-wrap items-center gap-2 text-text-2 [&::-webkit-details-marker]:hidden">
        <ChevronRight size={12} className="shrink-0 transition-transform group-open:rotate-90" />
        <span className="font-medium">{runs.length === 1 ? '1 hook ran' : `${runs.length} hooks ran`}</span>
        {trouble.length > 0 && <span className="text-bad">{trouble.join(', ')}</span>}
      </summary>
      <ul className="mt-2 flex flex-col gap-1.5 border-t border-line pt-2">
        {runs.map((r, idx) => (
          <li key={idx} className="flex flex-col gap-0.5">
            <div className="flex items-center gap-2">
              <span className={cx('font-medium', r.status === 'ok' ? 'text-ok' : 'text-bad')}>{hookEnd(r)}</span>
              <span className="text-text">{HOOK_EVENT[r.event]}{r.tool ? ` ${r.tool}` : ''}</span>
              <span className="text-muted">{r.command_label}</span>
              <span className="ml-auto text-muted tabular-nums">{r.duration_ms} ms</span>
            </div>
            {r.output_preview && <pre className="max-h-24 overflow-auto rounded bg-code px-2 py-1 font-mono text-xs whitespace-pre-wrap text-text-2">{r.output_preview}</pre>}
          </li>
        ))}
      </ul>
    </details>
  );
}

/** The user's words. A long text (a pasted log) shows its start until it is opened, or while find in chat looks. */
function Said({ text }: { text: string }) {
  const [all, setAll] = useState(false);
  const finding = useApp(s => s.find !== null);
  const lines = text.split('\n').length, long = lines > 16 || text.length > 1500, cut = long && !all && !finding;
  return (
    <div className="max-w-[min(560px,90%)] rounded-2xl rounded-br-[4px] bg-raised px-4 py-2.5 text-base break-words whitespace-pre-wrap">
      <div className={cx(cut && 'max-h-[264px] overflow-hidden')}>{text}</div>
      {long && !finding && <button type="button" aria-expanded={all} onClick={() => setAll(!all)} className="mt-1.5 rounded text-sm font-medium text-text-2 hover:text-text">{all ? 'Show less' : lines > 16 ? `Show all ${lines} lines` : 'Show all of it'}</button>}
    </div>
  );
}

// Memoised like GeminiTurn: its hover actions must not render again for each streamed chunk.
const UserMessage = memo(function UserMessage({ m }: { m: Message }) {
  if (m.wake) return <>{m.handoff && <HandoffDivider h={m.handoff} />}<WakeLine news={m.wake} /></>;
  return (
    <div className="group/msg mb-7 flex flex-col items-end gap-1.5">
      {m.handoff && <div className="w-full"><HandoffDivider h={m.handoff} /></div>}
      {!!m.files?.length && (
        <ul aria-label="Attached files" className="flex max-w-[85%] flex-wrap justify-end gap-1.5">
          {m.files.map((f, j) => {
            const Icon = f.image ? ImageIcon : FileText;
            return (
              <li key={j} className="inline-flex h-7 min-w-0 items-center gap-1.5 rounded-lg px-2.5 text-xs text-text-2 ring-1 ring-line">
                <Icon size={13} className="shrink-0 text-muted" />
                <span className="max-w-[240px] truncate">{f.name}</span>
                <span className="text-muted tabular-nums">{fileSize(f.size)}</span>
              </li>
            );
          })}
        </ul>
      )}
      {m.text && <Said text={typedText(m.text)} />}
      {m.text && (
        <div className={cx(HOVER_ACTIONS, '-mt-1 -mb-5')}>
          <IconButton label="Edit as new message" onClick={() => editAsNew(typedText(m.text!))}><Pencil size={14} /></IconButton>
          <CopyAction text={typedText(m.text)} label="Copy message" />
        </div>
      )}
      {!!m.instructions?.length && (
        <Tip label={m.instructions.map(f => `${f.name} (${fileSize(f.bytes)})`).join('\n')}><p className="flex max-w-[85%] items-center gap-1.5 text-xs text-muted">
          <BookOpen size={12} className="shrink-0" />
          <span className="truncate">With {m.instructions.map(f => f.name).join(', ')}</span>
        </p></Tip>
      )}
    </div>
  );
});

const NO_HOOK_RUNS: HookRunEvent[] = [];
const NO_ASKS: ShownAsk[] = [];
const renderEarlierRow = (m: Message, prompt: Message | undefined, next: Message | undefined) => (
  <Safe what="message">{m.role === 'user' ? <UserMessage m={m} /> : m.role === 'bang' ? <BangMessage m={m} /> : <GeminiTurn m={m} live={false} prompt={prompt} progress={wentOn(next)} />}</Safe>
);

export function Thread() {
  const { messages, chat, earlier, running, live, toBottom, request, step, checkpoints, queued, hookRuns, asks } = useApp(useShallow(s => ({
    queued: !!s.chat && (s.input?.queue.length ?? 0) > 0,
    // Only the open chat's reply: a reply streaming in another chat must not render this thread again.
    messages: s.messages, chat: s.chat, earlier: s.earlier, running: s.running, live: s.running === s.chat ? s.live : null, toBottom: s.toBottom,
    request: s.input?.request ?? null, step: s.input?.step_request ?? null, checkpoints: s.checkpoints,
    hookRuns: s.chat ? (s.hookRuns[s.chat] ?? NO_HOOK_RUNS) : NO_HOOK_RUNS,
    asks: (s.chat && s.asks[s.chat]) || NO_ASKS,
  })));
  const goesOn = useApp(s => !!s.chat && goingOn(s.wakes[s.chat]));
  const box = useRef<HTMLDivElement>(null);
  // Room above the first message for the find bar.
  const finding = useApp(s => s.find !== null);
  const foundAt = useApp(s => s.foundAt);
  // Room under the last line for what shows above the message box; one pill fits without moving the thread.
  const near = useRef(true);
  // Where the thread stopped at a long answer's first line: that place is not the end, however close.
  const stopped = useRef<number | null>(null);
  const atEnd = (el: HTMLElement) => el.scrollHeight - el.scrollTop - el.clientHeight < 80;
  const showUp = (up: boolean) => { if (useApp.getState().scrolledUp !== up) useApp.setState({ scrolledUp: up }); };
  const onScroll = () => {
    const el = box.current!;
    near.current = atEnd(el) && (stopped.current === null || Math.abs(el.scrollTop - stopped.current) > 1);
    showUp(!atEnd(el));
  };
  // Follow the reply while the user is at the end. When it is done, its steps fold and its answer shows
  // whole: one taller than the view is then read from its first line, unless a card under it waits.
  const waits = (!!request && request.staged == null) || (!!step && step.staged == null) || asks.length > 0;
  const was = useRef({ chat, live: false });
  useLayoutEffect(() => {
    const el = box.current;
    const ended = was.current.live && was.current.chat === chat && !live;
    was.current = { chat, live: !!live };
    if (!el || !near.current) return;
    const answer = ended ? [...el.querySelectorAll('[data-turn]')].at(-1)?.querySelector('[data-answer]') : null;
    const answerTop = answer ? answer.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop : null;
    const go = followScroll({ scrollHeight: el.scrollHeight, viewHeight: el.clientHeight, answerTop, margin: useApp.getState().find !== null ? 56 : 16, follow: waits });
    el.scrollTop = go.top;
    if (go.anchor) { stopped.current = el.scrollTop; near.current = false; showUp(!atEnd(el)); }
  }, [chat, messages, live, waits, finding]);
  // Jump to the end when asked (chat opened, sent, Jump to latest, a card that waits for the user).
  useLayoutEffect(() => {
    near.current = true;
    stopped.current = null;
    showUp(false);
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [toBottom, chat]);
  // The terminal opens or the message box grows with a long draft: the view gets shorter, and a reader at
  // the end stays there.
  const shown = messages.length > 0;
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const o = new ResizeObserver(() => { if (near.current) el.scrollTop = el.scrollHeight; });
    o.observe(el);
    return () => o.disconnect();
  }, [shown, chat]);

  // The open question or plan sits under the reply that asked it, else under the last reply.
  let asker = request ? messages.findIndex(m => m.role === 'gemini' && m.id === request.reply) : -1;
  // An own `!` command may stand under the last reply.
  const newest = messages.findLastIndex(m => m.role !== 'bang');
  if (request && asker < 0) asker = messages.findLastIndex(m => m.role === 'gemini');
  let stepAsker = step ? messages.findIndex(m => m.role === 'gemini' && m.id === step.reply) : -1;
  if (step && stepAsker < 0) stepAsker = messages.findLastIndex(m => m.role === 'gemini');
  // A new chat whose first message waits in the queue: say so instead of offering to start.
  if (!messages.length && queued) {
    return <div className="flex min-h-0 flex-1 items-center justify-center px-8"><p className="max-w-[420px] text-center text-sm text-muted">Your message waits in the queue below. It goes out when Gemini is free.</p></div>;
  }
  // A chat whose messages are still being read (a new chat is NewChat).
  if (!messages.length) return <div className="min-h-0 flex-1" />;
  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
    <FindBar box={box} moved={onScroll} />
    {/* The scroll bar's room is kept on both sides, so the text stays in line with the message box with and without it.
        Focusable, so the arrow and Page keys scroll the conversation; F6 lands here too.
        The padding for scrolling keeps a control that takes the focus clear of the button back to the end. */}
    <div ref={box} onScroll={onScroll} data-region="conversation" tabIndex={0} role="region" aria-label="Conversation"
      className="min-h-0 flex-1 scroll-pb-16 overflow-y-auto outline-none [scrollbar-gutter:stable_both-edges] focus-visible:shadow-[inset_0_0_0_2px_var(--accent)]" id="thread">
      <div data-thread-body data-finding={finding || undefined} className={cx('mx-auto max-w-[772px] px-[14px] pb-12 max-[559px]:px-1.5', finding ? 'pt-16' : 'pt-5')}>
        {/* What stands in the messages are headings of the third level. */}
        <h2 className="sr-only">Conversation</h2>
        {!!chat && earlier > 0 && <Earlier key={chat} chat={chat} total={earlier} target={foundAt} box={box} row={renderEarlierRow} />}
        {messages.map((m, i) => {
          // Keyed by chat and stable message id when available: an opened diff or step list never shifts across edits.
          const key = m.id ? `${chat}:${m.id}` : `${chat}:${i}`;
          const place = { 'data-message': earlier + i, className: 'contents' };
          if (m.role === 'user') return <div key={key} {...place}><Safe what="message"><UserMessage m={m} /></Safe></div>;
          if (m.role === 'bang') return <div key={key} {...place}><Safe what="command"><BangMessage m={m} /></Safe></div>;
          const isLive = running === chat && i === newest && !!live;
          return <div key={key} {...place}><Safe what="reply"><GeminiTurn m={isLive ? { ...m, ...live } : m} live={isLive} request={i === asker ? request : null} step={i === stepAsker ? step : null}
            prompt={i === newest ? messages.findLast(p => p.role === 'user') : messages[i - 1]?.role === 'user' ? messages[i - 1] : undefined} undo={!!m.id && checkpoints.includes(m.id)}
            last={i === newest && running !== chat} progress={i === newest ? running !== chat && goesOn : wentOn(messages[i + 1])} onStop={isLive ? stopTurn : undefined} /></Safe></div>;
        })}
        {chat && newest >= 0 && <TaskReport chat={chat} ended={running === chat ? null : messages[newest].done ?? null}
          shown={() => { const el = box.current; if (el && near.current) el.scrollTop = el.scrollHeight; }} />}
        <BesideReply />
        <HookRunsStrip runs={hookRuns} />
        <AgentsLeft />
        <ArchivedLine />
        {/* A subagent asks while this chat runs no reply that could hold the card: each waits here, the oldest first. */}
        {asks.map(a => <Safe key={a.id} what="approval"><AskCard ask={a} /></Safe>)}
      </div>
    </div>
    </div>
  );
}
