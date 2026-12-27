// The conversation: the user's messages, Gemini's steps and answers, and its requests for approval.
// Everything from Gemini is rendered as text, never as HTML.
import { flushSync } from 'react-dom';
import { createContext, createElement, memo, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from 'react';
import { useShallow } from 'zustand/react/shallow';
import {
  ArchiveRestore, ArrowRightLeft, Check, ChevronRight, Clock, Copy, FilePen, FilePlus, FileText, Folder, FolderTree, Image as ImageIcon, Keyboard, ListTodo,
  SquareTerminal, Trash2, Wrench, BookOpen, FolderSearch, TextSearch, Files, Globe, MessageCircleQuestion, ListChecks, Bot, GitPullRequest, Hourglass,
  OctagonX, Braces, CircleAlert, CircleSlash, History, Users, Puzzle, BookmarkPlus, ScreenShare, Pencil, Play, RotateCcw, WrapText, ChevronUp, ChevronDown, Search, X, MessageSquareText, Square, CornerDownRight, Info, TriangleAlert, type LucideIcon, Film, Music, Telescope, UserCheck
} from 'lucide-react';
import { LimitCard } from './Accounts';
import type { BangBlock, CheckSummary, Detached, TurnReceipt, Block, Handoff, WebSource, HookRunEvent, Inline, InputRequest, StepRequest, MathNode, Message, Token, ToolEvent } from './tauri';
import { RequestCard, ResearchCard, StepCard } from './Input';
import { DeliveryCard, UNCERTAIN } from './Recover';
import { Lined, Receipt } from './Receipt';
import { highlightCode } from './highlight';
import { WakeLine } from './Wakes';
import { GeneratedImage, LookStrip } from './Looks';
import { Earlier } from './Earlier';
import { ReplyThreads } from './Threads';
import { FindingCards } from './Findings';
import { besideText } from './beside';
import { extractFindings } from './review';
import { agentsLeft, answerText, apartText, asProgress, goingOn, wentOn, askView, showUnseen, moment, ruleCoverage, ruleLabel, blocksMarkdown, mdLink, changedFiles, checkView, clock, deniedStep, stepLines, elapsed, filePath, fileSize, findChat, findQuery, firstUse, foldHolds, foldText, plainPlaces, plainText, PERMS, PLAIN, QUIET_AFTER, receiptLines, scriptCode, scriptResult, scriptView, type ScriptRun, replyFiles, replyMeta, liveSegments, followScroll, steersOf, quietFor, quietText, stepArg, stepVerb, pendingGeneration, perFile, tokenCount, workBrief, workTitle, withSuggestion, afterLimit, resetTime, STOPPED_BY_USER, stoppedStep, failureText, nextAction, stepSummary, typedText, typeErrors, mathStyle, noticedText, offeredNote, type Line, type NextAction } from './logic';
import { answerNote, approve, cancelAfterLimit, CONTINUE, openFile, openLink, openRewindDialog, organizeChat, pauseAgents, send, setDraft, showNotice, stopAgents, toggleBangEntry, toggleWrap, useApp, writeWhy, type Live, type ShownAsk, boxPerm } from './store';

/** Stop the open chat's running turn (send() stops it, as the composer's Stop button does). */
const stopTurn = () => { const s = useApp.getState(); if (s.running && s.running === s.chat) void send(); };
import { Button, IconButton, Link, Safe, StatusMark, Tip, Trouble, cx, DiffText } from './ui';

const TOOL_ICONS: Record<string, typeof FileText> = {
  list_context_folders: FolderTree, list_files: FolderTree, read_file: FileText, view_media: ImageIcon, edit_file: FilePen, edit_many_files: FilePen, write_file: FilePlus, delete_file: Trash2, move_file: ArrowRightLeft,
  exec_command: SquareTerminal, write_stdin: Keyboard, update_plan: ListTodo,
  glob: FolderSearch, grep_search: TextSearch, read_many_files: Files, web_fetch: Globe, screenshot: ScreenShare,
  ask_user: MessageCircleQuestion, exit_plan_mode: ListChecks, use_skill: Puzzle, remember: BookmarkPlus,
  start_agent: Bot, propose_agents: Users, wait_agent: Hourglass, cancel_agent: OctagonX, list_agents: Users,
  mcp_list_tools: Wrench, mcp_call: Wrench, run_action: SquareTerminal, run_script: Braces, list_actions: SquareTerminal, recall: History, step_for_you: UserCheck,
  generate_image: ImageIcon, save_image: ImageIcon, generate_video: Film, generate_music: Music, deep_research: Telescope,
};

function Inlines({ parts }: { parts?: Inline[] }) {
  return (parts ?? []).map((p, i) => {
    if (p.cite) return <span key={i}>{p.cite.map(n => <Cite key={n} n={n} />)}</span>;
    if (p.m) return <Tip key={i} label={p.s}><span className="math-inline"><MathView node={p.m} /></span></Tip>;
    if (p.br) return <br key={i} />;
    const file = p.code && !p.href ? filePath(p.s) : null;
    let node: ReactNode = p.code ? <code>{p.s}</code> : p.s;
    if (file) node = <Tip label={`Open ${file}`}><button type="button" className="file-link" onClick={() => void openFile(file)}>{node}</button></Tip>;
    if (p.b) node = <strong>{node}</strong>;
    if (p.i) node = <em>{node}</em>;
    if (p.del) node = <del>{node}</del>;
    if (p.href) node = <Link href={p.href}>{node}</Link>;
    return <span key={i}>{node}</span>;
  });
}

// MathML from Gemini's page, rebuilt from an allowlist of elements and attributes (chat.js sends data, never markup).
const MATH_TAGS = new Set(['math', 'mrow', 'mi', 'mn', 'mo', 'ms', 'mtext', 'mspace', 'msub', 'msup', 'msubsup', 'mfrac', 'msqrt', 'mroot',
  'mover', 'munder', 'munderover', 'mtable', 'mtr', 'mtd', 'mstyle', 'mpadded', 'mphantom', 'menclose']);
const MATH_ATTRS = new Set(['mathvariant', 'displaystyle', 'stretchy', 'fence', 'separator', 'lspace', 'rspace', 'width', 'height', 'depth', 'accent',
  'accentunder', 'columnalign', 'rowalign', 'columnspacing', 'rowspacing', 'linethickness', 'scriptlevel', 'form', 'largeop', 'movablelimits',
  'symmetric', 'minsize', 'maxsize', 'notation', 'display']);
function MathView({ node }: { node: MathNode | string }): ReactNode {
  if (typeof node === 'string') return node;
  const [tag, attrs, ...kids] = node;
  if (!MATH_TAGS.has(tag)) return null;
  const safe: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(attrs ?? {})) if (MATH_ATTRS.has(k) && typeof v === 'string') safe[k] = v;
  if (typeof attrs?.style === 'string') safe.style = mathStyle(attrs.style);
  return createElement(tag, safe, ...kids.map((k, i) => <MathView key={i} node={k} />));
}

/** highlight.js token kinds, folded into the few colours the app uses. */
const TOKEN: Record<string, string> = {
  keyword: 'tk-key', 'selector-tag': 'tk-key', tag: 'tk-key', meta: 'tk-key',
  string: 'tk-str', regexp: 'tk-str', symbol: 'tk-str', char: 'tk-str', link: 'tk-str', 'template-tag': 'tk-str',
  number: 'tk-num', literal: 'tk-num', bullet: 'tk-num',
  comment: 'tk-com', quote: 'tk-com', doctag: 'tk-com',
  title: 'tk-fn', section: 'tk-fn', name: 'tk-fn', 'selector-id': 'tk-fn', 'selector-class': 'tk-fn',
  built_in: 'tk-fn', type: 'tk-fn', class: 'tk-fn', attr: 'tk-fn', attribute: 'tk-fn', property: 'tk-fn',
};

/** The app-wide Wrap switch for long lines, as a small toggle in a code, diff, file or output header. */
/** The web pages an answer cites from Gemini's own Google Search (protocol.rs `web_sources`), as
 *  Gemini's site shows them under an answer. Each opens in the browser; two pages of one site differ by title. */
/** The reply's cited pages, for the citation marks in its text (numbered from 1). */
const CiteSources = createContext<WebSource[]>([]);

/** What a cited page says, in a tooltip: the site, the page, and the words that back the answer. */
function SourceTip({ s }: { s: WebSource }) {
  return (
    <span className="block">
      <span className="block font-semibold">{s.site}</span>
      {s.title !== s.site && <span className="block">{s.title}</span>}
      {s.quote && <span className="mt-1 block opacity-80">“{s.quote}”</span>}
    </span>
  );
}

/** A page opens in the browser, never in the app. */
function SourceLink({ s, className, label, children }: { s: WebSource; className: string; label?: string; children: ReactNode }) {
  return (
    <Tip label={<SourceTip s={s} />}>
      <a href={s.url} aria-label={label} className={className} onClick={e => { e.preventDefault(); openLink(s.url); }} onAuxClick={e => e.preventDefault()}>{children}</a>
    </Tip>
  );
}

/** A citation mark after a claim, as Claude marks its search citations: the page's number in Sources. */
function Cite({ n }: { n: number }) {
  const s = useContext(CiteSources)[n - 1];
  return s ? <SourceLink s={s} className="cite" label={`Source ${n}: ${s.site}, ${s.title}`}>{n}</SourceLink> : null;
}

function Sources({ sources, className }: { sources: WebSource[]; className?: string }) {
  return (
    <div className={cx('flex items-start gap-2', className)}>
      <span className="inline-flex h-7 shrink-0 items-center gap-1.5 text-xs text-muted"><Globe size={13} aria-hidden="true" />Sources</span>
      <ol aria-label="Sources" className="flex min-w-0 flex-wrap gap-1.5">
        {sources.map((s, i) => (
          <li key={s.url} className="min-w-0">
            <SourceLink s={s} className="inline-flex h-7 max-w-[300px] min-w-0 items-center gap-1.5 rounded-lg pr-2.5 pl-1.5 text-xs text-text-2 ring-1 ring-line hover:bg-fill hover:text-text">
              <span className="cite !ml-0 shrink-0" aria-hidden="true">{i + 1}</span>
              <span className="shrink-0 font-medium">{s.site}</span>
              {s.title !== s.site && <span className="min-w-0 truncate text-muted">{s.title}</span>}
            </SourceLink>
          </li>
        ))}
      </ol>
    </div>
  );
}

/** Gemini searched Google before it answered, as Codex shows its searches: how often, and the
 *  pages it found, cited or not. Gemini does not send the words it searched for. */
function Searched({ m }: { m: Message }) {
  const n = m.searches ?? 0;
  const pages = m.searched ?? [];
  if (!n) return null;
  return (
    <details data-searched className="group -mx-2 mb-1">
      <summary className="flex h-7 cursor-pointer list-none items-center gap-2.5 rounded-lg px-2 text-sm hover:bg-fill [&::-webkit-details-marker]:hidden">
        <span className="flex w-4 shrink-0 justify-center"><Search size={14} className="text-muted" aria-hidden="true" /></span>
        <span className="shrink-0 font-medium">{n === 1 ? 'Searched the web' : `Searched the web ${n} times`}</span>
        <span className="ml-auto shrink-0 pl-3 text-xs text-muted tabular-nums">{pages.length} {pages.length === 1 ? 'page' : 'pages'}</span>
        <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open:rotate-90" aria-hidden="true" />
      </summary>
      <ul aria-label="Pages found" className="mt-1 mb-2 flex flex-col pl-[34px]">
        {pages.map(p => (
          <li key={p.url} className="min-w-0">
            <SourceLink s={p} className="-mx-1.5 flex h-6 min-w-0 items-center gap-2 rounded-md px-1.5 text-xs hover:bg-fill">
              <span className="shrink-0 font-medium text-text-2">{p.site}</span>
              {p.title !== p.site && <span className="min-w-0 truncate text-muted">{p.title}</span>}
            </SourceLink>
          </li>
        ))}
      </ul>
    </details>
  );
}

export function WrapToggle({ className }: { className?: string }) {
  const wrap = useApp(s => s.wrap);
  return (
    <IconButton label="Wrap long lines" aria-pressed={wrap} onClick={toggleWrap}
      className={cx('size-6', wrap && 'text-text', className)}><WrapText size={13} /></IconButton>
  );
}

export function CheckIcon({ c, size = 14 }: { c: CheckSummary; size?: number }) {
  const { tone } = checkView(c);
  const Icon = tone === 'ok' ? Check : tone === 'bad' ? CircleAlert : tone === 'stale' ? History : CircleSlash;
  return <Icon size={size} className={tone === 'ok' ? 'text-ok' : tone === 'bad' ? 'text-bad' : 'text-muted'} aria-hidden="true" />;
}

/** Copy, with a short check mark as confirmation. Accepts a lazy getter so markdown formatting runs only on click. */
function CopyAction({ text, label }: { text: string | (() => string); label: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => navigator.clipboard.writeText(typeof text === 'function' ? text() : text).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); });
  return <IconButton label={copied ? 'Copied' : label} onClick={() => void copy()}>{copied ? <Check size={14} /> : <Copy size={14} />}</IconButton>;
}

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

function CodeBlock({ lang, s, tok }: { lang?: string; s: string; tok?: Token[] }) {
  const wrap = useApp(st => st.wrap);
  const [copied, setCopied] = useState(false);
  const hl = useMemo(() => (tok ? null : highlightCode(s, lang)), [tok, s, lang]);
  const copy = () => navigator.clipboard.writeText(s).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); });
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-code">
      <div className="flex h-8 items-center justify-between border-b border-line bg-fill/60 pr-1.5 pl-3 text-xs text-muted">
        <span className="font-mono text-xs">{lang || 'code'}</span>
        <span className="flex items-center gap-0.5">
        <WrapToggle />
        <button type="button" onClick={copy} className="inline-flex h-6 items-center gap-1 rounded-md px-2 transition-colors hover:bg-raised hover:text-text">
          {copied ? <Check size={12.5} className="text-ok" /> : <Copy size={12.5} />}
          {copied ? 'Copied' : 'Copy'}
        </button>
        </span>
      </div>
      <pre className={cx('overflow-x-auto px-3.5 py-3 font-mono text-[12.5px] leading-[1.6]', wrap && 'whitespace-pre-wrap [overflow-wrap:anywhere]')}>
        <code>{tok ? tok.map((t, i) => (t.k && TOKEN[t.k] ? <span key={i} className={TOKEN[t.k]}>{t.s}</span> : t.s))
          : hl ? hl.map((t, i) => (t.c ? <span key={i} className={t.c}>{t.s}</span> : t.s))
          : s}</code>
      </pre>
    </div>
  );
}

// Memoised: a piece of a streamed reply brings the same blocks again but for the last (logic.ts `share`).
export const Blocks = memo(function Blocks({ blocks, bare }: { blocks: Block[]; bare?: boolean }) {
  return <div className={bare ? undefined : 'prose'}>{blocks.map((b, i) => <OneBlock key={i} b={b} />)}</div>;
});

const OneBlock = memo(function OneBlock({ b }: { b: Block }): ReactNode {
  switch (b.t) {
    case 'p': return <p><Inlines parts={b.c} /></p>;
    case 'quote': return <blockquote>{b.blocks ? <Blocks blocks={b.blocks} bare /> : <Inlines parts={b.c} />}</blockquote>;
    case 'h': {
      const H = (['h1', 'h2', 'h3', 'h4'] as const)[Math.min(4, Math.max(1, b.l)) - 1];
      return <H><Inlines parts={b.c} /></H>;
    }
    case 'ul': case 'ol': {
      const L = b.t;
      // A task list's boxes (☐ ☑ from the parser) are its markers: no bullet beside them.
      const tasks = b.t === 'ul' && b.items.every(it => /^[☐☑] /.test(it[0]?.s ?? ''));
      return <L className={tasks ? 'tasks' : undefined} start={b.t === 'ol' && b.start ? b.start : undefined}>{b.items.map((it, j) => <li key={j}><Inlines parts={it} />{b.subs?.[j] && <Blocks blocks={b.subs[j]!} bare />}</li>)}</L>;
    }
    case 'hr': return <hr />;
    case 'table': {
      const cell = (r: string[], j: number) => r.map((c, k) => {
        const v = b.cells?.[j]?.[k] ? <Inlines parts={b.cells[j][k]} /> : c;
        const style = b.align?.[k] ? { textAlign: b.align[k]! } : undefined;
        return j ? <td key={k} style={style}>{v}</td> : <th key={k} scope="col" style={style}>{v}</th>;
      });
      const [head, ...body] = b.rows ?? [];
      // The wrapper scrolls a wide table sideways; the table itself never squeezes a word apart.
      return (
        <div className="table-wrap" tabIndex={0} role="region" aria-label="Table">
          <table>
            {head && <thead><tr>{cell(head, 0)}</tr></thead>}
            <tbody>{body.map((r, j) => <tr key={j}>{cell(r, j + 1)}</tr>)}</tbody>
          </table>
        </div>
      );
    }
    case 'code': return <CodeBlock lang={b.lang} s={b.s} tok={b.tok} />;
    case 'math': return <Tip label={b.s}><div className="math-block"><MathView node={b.m} /></div></Tip>;
    case 'img': return <GeneratedImage id={b.id} alt={b.alt} />;
    case 'next': return <Suggested message={b.message} items={b.items} />;
    default: return null;
  }
});

/** Whether the reply is the chat's last one and nothing runs: only then its suggestions are of use. */
const Suggests = createContext(false);

/** Next messages that Gemini suggests. A click puts one in the message box, where the user reads it before it goes out. */
function Suggested({ message, items }: Omit<Extract<Block, { t: 'next' }>, 't'>) {
  if (!useContext(Suggests)) return null;
  const choose = (query: string) => {
    const { draft } = useApp.getState();
    if (/^[!/]/.test(query.trimStart()) || /^[!/]/.test(draft.trimStart())) {
      showNotice('Clear the command before choosing a suggested message.');
      return;
    }
    setDraft(withSuggestion(draft, query, items.map(i => i.query)));
    const box = document.getElementById('prompt') as HTMLTextAreaElement | null;
    box?.focus();
    requestAnimationFrame(() => box?.setSelectionRange(box.value.length, box.value.length));
  };
  return (
    <div data-suggested role="group" aria-label={message || 'Suggested next messages'} className="mt-4 text-sm">
      {message && <p className="mb-2! text-text-2">{message}</p>}
      <div className="flex flex-wrap gap-2">
        {items.map(({ label, query }) => (
          <Tip key={query} label={query === label ? 'Put it in the message box' : query}>
            <button type="button" onClick={() => choose(query)} className="btn btn-secondary h-auto! min-h-8 max-w-full py-1.5 text-left whitespace-normal!">{label}</button>
          </Tip>
        ))}
      </div>
    </div>
  );
}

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

/** Lines of a diff, command or call; long lines follow the app-wide Wrap choice. */
export function Lines({ lines, className, wrap: forceWrap }: { lines: Line[]; className?: string; wrap?: boolean }) {
  const wrap = useApp(s => s.wrap) || forceWrap;
  return <pre className={cx('mono-block', wrap && 'wrap', className)}>{lines.map((l, i) => <span key={i} className={l.kind ?? undefined}><DiffText l={l} /></span>)}</pre>;
}

export function PlanList({ plan, live }: { plan: NonNullable<ToolEvent['args']>['plan']; live?: boolean }) {
  return (
    <ol className="flex flex-col gap-2 text-sm">
      {(plan ?? []).map((p, i) => (
        <li key={i} className={cx('flex items-start gap-2.5', p.status === 'completed' && 'text-muted', p.status === 'in_progress' && 'font-semibold')}>
          <StatusMark status={p.status === 'completed' ? 'ok' : p.status === 'in_progress' && live ? 'work' : 'todo'} size={14} className="mt-0.5" />
          <span className="min-w-0">{p.step}</span>
        </li>
      ))}
    </ol>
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
  // The user is not locked out: says so, or what a message waits for.
  const next = useApp(s => (s.running ? null : besideText(s.queue, s.chat, boxPerm(s))));
  if (!left) return null;
  // The button goes once they are stopping, so its focus goes to the message box first.
  const stop = () => { document.getElementById('prompt')?.focus(); void stopAgents(null); };
  return (
    <AppNote className="mb-4" action={left.paused ? <Button variant="ghost" className="btn-sm" onClick={() => { document.getElementById('prompt')?.focus(); void pauseAgents(false); }}><Play size={11} aria-hidden="true" />Continue</Button> : left.stop && <Button variant="ghost" className="btn-sm" onClick={stop}><Square size={11} aria-hidden="true" />{left.stop}</Button>}>
      <span role="status">{left.text}.{left.stop && next && ` ${next}`}</span>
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
    const current = Date.now();
    setNow(current);
    const elapsed = Math.max(0, current - since);
    const wait = elapsed < QUIET_AFTER ? QUIET_AFTER - elapsed + 50 : 1000;
    const id = setTimeout(() => setNow(Date.now()), wait);
    return () => clearTimeout(id);
  }, [paused, since, now]);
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

function Countdown({ due, stays }: { due?: number; stays?: boolean }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!due) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [due]);
  if (!due) return <>Gemini waits less than a minute for this answer.</>;
  const s = Math.max(0, Math.ceil((due - now) / 1000));
  if (stays) return <span className="tabular-nums">{s ? `Gemini waits ${s} s for this. Later answers count too.` : 'Gemini goes on without this. Your answer still counts.'}</span>;
  return <span className={cx('tabular-nums', s > 0 && s <= 15 && 'font-medium text-text')}>{s ? `Answer within ${s} s, or it does not run.` : 'Nobody answered in time, so it did not run.'}</span>;
}

/** A long text on the approval card: a box that scrolls until it is opened whole, and that always says how
 *  many lines are still below. `onBelow` hears that number, 0 once its end has been on screen. */
function Clipped({ open, onOpen, onBelow, children }: { open: boolean; onOpen: () => void; onBelow: (n: number) => void; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const [below, setBelow] = useState(0);
  const ended = useRef(false);
  const measure = () => {
    const el = box.current;
    if (!el) return;
    const end = el.getBoundingClientRect().bottom;
    const n = open || el.scrollHeight - el.clientHeight - el.scrollTop <= 2 ? 0
      : Math.max(1, [...el.querySelectorAll('.mono-block > span, li')].filter(l => l.getBoundingClientRect().bottom > end + 2).length);
    if (!n) ended.current = true;
    setBelow(n);
    onBelow(ended.current ? 0 : n);
  };
  const latest = useRef(measure);
  latest.current = measure;
  useLayoutEffect(() => { measure(); }, [open, children]);
  // A narrower window or panel, or larger text, wraps the lines anew.
  useEffect(() => { const o = new ResizeObserver(() => latest.current()); o.observe(box.current!); return () => o.disconnect(); }, []);
  return (
    <div className="overflow-hidden rounded-[10px] border border-line bg-code">
      <div ref={box} data-clip onScroll={measure} className={cx('[&>.mono-block]:!rounded-none [&>.mono-block]:!border-0', !open && 'max-h-65 overflow-y-auto')}>{children}</div>
      {below > 0 && (
        <button type="button" onClick={onOpen} className="flex w-full items-center gap-1.5 border-t border-line bg-fill px-3 py-1.5 text-left text-xs font-medium text-text-2 hover:text-text">
          <ChevronDown size={13} aria-hidden="true" />Show {below} more {below === 1 ? 'line' : 'lines'}
        </button>
      )}
    </div>
  );
}

/** One thing to know before the answer, with a small sign of what it is about. */
export function Fact({ icon: Icon, children, className, ...p }: { icon: LucideIcon; children: ReactNode; className?: string } & Record<`data-${string}`, unknown>) {
  return <li {...p} className={cx('flex items-start gap-2.5', className)}><Icon size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" /><span className="min-w-0 break-words">{children}</span></li>;
}

/** Gemini's request to use a tool, asked here because Gemini's own page is hidden. */
function AskCard({ ask }: { ask: ShownAsk }) {
  // The same call keeps its arguments' identity while a reason is typed.
  const name = useApp(s => (ask.worker ? s.agents.find(a => a.handle === ask.worker)?.name : undefined));
  const v = useMemo(() => askView(ask, name), [ask.id, ask.args, name]); // eslint-disable-line react-hooks/exhaustive-deps
  const plain = useApp(s => s.project === PLAIN);
  const [answered, setAnswered] = useState(false);
  const cardRef = useRef<HTMLElement>(null);
  // The core did not take the answer (a rule that could not be saved): the call still waits for one.
  const [failed, setFailed] = useState('');
  // The answered buttons turn disabled: focus held in the card goes back to the composer, not to nowhere.
  const answer = async (allow: boolean, remember?: boolean) => {
    if (cardRef.current?.contains(document.activeElement)) document.getElementById('prompt')?.focus();
    setAnswered(true); setFailed('');
    const error = await approve(ask.id, allow, undefined, remember);
    if (error) { setAnswered(false); setFailed(error); }
  };
  // "Deny and tell Gemini why": a one-line reason goes back to Gemini with the denial.
  const why = ask.why ?? null;
  const setWhy = (next: string | null) => writeWhy(ask.id, next);
  // The field takes focus when it is opened here, not when the card comes back with it open.
  const whyOpened = useRef(false);
  const [whyError, setWhyError] = useState('');
  const whyRef = useRef<HTMLInputElement>(null);
  const whyOpener = useRef<HTMLButtonElement>(null);
  // The thread follows only its own renders: the opened form (or its error line) is brought into view.
  const whyForm = useRef<HTMLFormElement>(null);
  const whyOpen = why != null;
  useLayoutEffect(() => { if (whyOpened.current) whyForm.current?.scrollIntoView({ block: 'nearest' }); }, [whyOpen, whyError]);
  // Closing the field puts focus back on the button that opened it.
  const closeWhy = () => { setWhy(null); setWhyError(''); requestAnimationFrame(() => whyOpener.current?.focus()); };
  const denyWithReason = async () => {
    const reason = why?.trim();
    if (!reason) return;
    // Read before the buttons turn disabled: a disabled button drops focus.
    const held = cardRef.current?.contains(document.activeElement);
    setAnswered(true);
    const error = await approve(ask.id, false, reason);
    if (!error) { if (held) document.getElementById('prompt')?.focus(); return; }
    setAnswered(false); setWhyError(error);
    if (held) whyRef.current?.focus();
  };
  // The core can settle the call while the card has focus (it expired, or Stop): focus goes to the
  // composer, not to nowhere, so what the user types next is not lost.
  useLayoutEffect(() => {
    const card = cardRef.current;
    return () => { if (card?.contains(document.activeElement)) document.getElementById('prompt')?.focus(); };
  }, []);
  // Ctrl+Enter allows and Esc denies, also from an empty composer, and focus stays where it is: a bare
  // Enter never approves, so a reflex second Enter after sending cannot run a command. Only the first
  // open approval answers, and only while it is in view; a key press on one out of view brings it in.
  // It also allows only what has been on screen: a long text opens whole first, and the card's own top and
  // end come into view, one press at a time. (A click on Allow is the user's own choice, beside the count.)
  const [whole, setWhole] = useState(false);
  const below = useRef({ preview: 0, rest: 0 });
  const seen = useRef({ top: false, end: false });
  const look = () => {
    const th = document.getElementById('thread')?.getBoundingClientRect(), c = cardRef.current?.getBoundingClientRect();
    if (!th || !c) return;
    if (c.top >= th.top - 1 && c.top <= th.bottom) seen.current.top = true;
    if (c.bottom <= th.bottom + 1 && c.bottom >= th.top) seen.current.end = true;
  };
  useEffect(() => {
    // After the thread's own scroll to a card that just arrived.
    const frame = requestAnimationFrame(look);
    document.addEventListener('scroll', look, { capture: true, passive: true });
    return () => { cancelAnimationFrame(frame); document.removeEventListener('scroll', look, { capture: true }); };
  }, []);
  const showWhole = () => {
    flushSync(() => setWhole(true));
    seen.current.end = false;
    // The thread is told, or it would still think it is at its end and follow it.
    document.getElementById('thread')?.dispatchEvent(new Event('scroll'));
  };
  const [again, setAgain] = useState(false);
  /** Brings what was not on screen yet into view; false when everything has been. */
  const showUnread = () => {
    look();
    const { top, end } = seen.current, clipped = !whole && below.current.preview + below.current.rest > 0;
    if (top && end && !clipped) return false;
    flushSync(() => setAgain(true));
    if (top && clipped) showWhole();
    cardRef.current?.scrollIntoView({ block: top ? 'end' : 'start' });
    look();
    return true;
  };
  // Guessed for the first drawing, so the key hints on the buttons do not make the card taller after the
  // thread has scrolled to its end. Re-checks whenever this card answers or another approval arrives/leaves.
  const askCount = useApp(s => (s.chat && s.asks[s.chat]?.length) || 0);
  const [first, setFirst] = useState(() => !document.querySelector('[data-approval]:not([data-answered])'));
  useLayoutEffect(() => { setFirst(!answered && document.querySelector('[data-approval]:not([data-answered])') === cardRef.current); }, [answered, askCount]);
  useEffect(() => {
    if (answered || whyOpen) return;
    const onKey = (e: KeyboardEvent) => {
      const allow = e.key === 'Enter' && e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
      const deny = e.key === 'Escape' && !e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
      if ((!allow && !deny) || e.defaultPrevented || e.isComposing) return;
      if (document.querySelector('[data-popup-open], [role="dialog"], [role="menu"]')) return;
      const card = cardRef.current, at = document.activeElement;
      if (document.querySelector('[data-approval]:not([data-answered])') !== card) return;
      const inCard = !!at && !!card?.contains(at);
      const idle = !at || at === document.body || (at.id === 'prompt' && !useApp.getState().draft.trim());
      if (!card || (!inCard && !idle)) return;
      e.preventDefault(); e.stopPropagation();
      const th = document.getElementById('thread')?.getBoundingClientRect(), c = card.getBoundingClientRect();
      if (th && (c.bottom < th.top + 40 || c.top > th.bottom - 40)) { card.scrollIntoView({ block: 'nearest' }); return; }
      if (allow && (e.repeat || showUnread())) return;
      void answer(allow);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });
  const onKey = (e: React.KeyboardEvent) => {
    // Esc with the reason field open closes it; it never denies without the reason.
    if (e.key === 'Escape' && !answered) { e.preventDefault(); e.stopPropagation(); if (!whyOpen) void answer(false); else closeWhy(); }
    else if ((e.target as HTMLElement).closest('form')) return; // typing in the reason form stays there
    else if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey && e.key !== ' ') document.getElementById('prompt')?.focus();
  };
  return (
    <section ref={cardRef} data-ask data-approval data-answered={answered || undefined} onKeyDown={onKey} className="ask my-4 overflow-clip rounded-[14px] border text-sm" aria-label={ask.worker ? `Approval needed for ${ask.worker}` : 'Approval needed'}>
      <div className="flex flex-col gap-3 px-5 pt-4 pb-4">
        <h3 className="font-display text-md font-semibold tracking-[-0.01em] break-words">{v.title}</h3>
        {v.purpose && <p data-purpose dir="auto" className="text-base break-words text-text"><span className="text-text-2">Gemini says: </span>{v.purpose}</p>}
        {v.path && <p className="font-mono text-[12.5px] break-all text-text">{v.path}</p>}
        {v.session && <p className="font-mono text-[12.5px] text-text-2">command session {v.session}</p>}
        {/* Always wrapped: a long command never hides its end (what follows && or a pipe) off to the side. */}
        {v.preview.length > 0 && <Clipped open={whole} onOpen={showWhole} onBelow={n => { below.current.preview = n; }}><Lines lines={v.preview} wrap /></Clipped>}
        <ul className="flex flex-col gap-2 text-text-2">
          {v.notes.map(n => <Fact key={n} icon={TriangleAlert} className="font-medium text-text">{n}</Fact>)}
          {v.workdir && <Fact icon={Folder}>Runs in <span className="font-mono text-[12.5px] break-all">{v.workdir}</span></Fact>}
          {v.starts && <Fact icon={SquareTerminal}><span className="font-mono text-[12.5px] break-all">{v.starts}</span></Fact>}
          {ask.new_programs?.length ? <Fact icon={Puzzle} data-first-use>{firstUse(ask.new_programs, plain)}</Fact> : null}
          {v.limit && <Fact icon={Clock}>{v.limit}</Fact>}
          {v.remember && <Fact icon={ListChecks}>Allow and remember runs this exact action without asking until it, or a file it reads, changes.</Fact>}
          {!v.remember && v.held && v.suggestRule && <Fact icon={ListChecks}>{ruleCoverage(v.suggestRule, plain)}</Fact>}
          {v.held && (ask.waits ? <Fact icon={Clock}>Gemini did not wait for this. When you allow it, Progravity runs it and tells Gemini.</Fact>
            : <Fact icon={Clock}><Countdown due={ask.due} stays={ask.stays} /></Fact>)}
        </ul>
        {v.rest.length > 0 && (
          <Clipped open={whole} onOpen={showWhole} onBelow={n => { below.current.rest = n; }}>
            <ul className="px-3 py-2 font-mono text-[12.5px] break-all whitespace-pre-wrap text-text-2">
              {v.rest.map(r => <li key={r}>{r}</li>)}
            </ul>
          </Clipped>
        )}
        {v.held && (
          <details className="group">
            <summary className="flex w-fit list-none items-center gap-1 rounded text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
              <ChevronRight size={14} className="-ml-0.5 transition-transform group-open:rotate-90" aria-hidden="true" />Show the exact call
            </summary>
            <pre className="mono-block mt-2 max-h-65 px-3 py-2">{showUnseen(JSON.stringify(v.args, null, 2))}</pre>
          </details>
        )}
        {failed && <p role="alert" className="text-bad">{failed}</p>}
        {again && !answered && <p role="status" className="text-text">There was more to read, shown now. Press Ctrl+Enter again to allow it.</p>}
      </div>
      {whyOpen ? (
        <form ref={whyForm} className="ask-foot sticky bottom-0 flex flex-col gap-2 border-t border-line px-5 py-3" onSubmit={e => { e.preventDefault(); void denyWithReason(); }}>
          <label htmlFor={`why-${ask.id}`} className="font-medium">Tell Gemini why, or what to do instead</label>
          {/* Read-only, not disabled, while it is sent: a disabled field drops focus. */}
          <input ref={whyRef} id={`why-${ask.id}`} autoFocus={whyOpened.current} maxLength={500} value={why} readOnly={answered}
            onChange={e => { setWhy(e.target.value); setWhyError(''); }}
            aria-invalid={!!whyError} aria-describedby={whyError ? `why-error-${ask.id}` : undefined}
            placeholder="For example: use the test fixture instead of the real file"
            className="h-9 rounded-lg border border-line-2 bg-surface px-3 text-sm outline-none focus:border-accent" />
          {whyError && <p id={`why-error-${ask.id}`} role="alert" className="text-bad">{whyError}</p>}
          <div className="flex gap-2">
            <Button type="submit" variant="you" disabled={answered || !why.trim()}>Deny and tell Gemini</Button>
            <Button variant="ghost" disabled={answered} onClick={closeWhy}>Cancel</Button>
          </div>
        </form>
      ) : (
      // Sticky: on a card taller than the view (long command, high zoom) the buttons stay reachable.
      <div className="ask-foot sticky bottom-0 flex flex-wrap items-center gap-2 border-t border-line px-5 py-3">
        <Button variant="you" disabled={answered} onClick={() => void answer(true)} aria-keyshortcuts={first ? 'Control+Enter' : undefined}>{v.remember || (v.held && v.suggestRule) ? 'Allow once' : 'Allow'}{first && <kbd className="border-0! p-0!">Ctrl+Enter</kbd>}</Button>
        {v.remember && <Button disabled={answered} onClick={() => void answer(true, true)}>Allow and remember</Button>}
        {!v.remember && v.held && v.suggestRule && (
          <Button className="max-w-full" disabled={answered} onClick={() => void answer(true, true)}><span className="truncate">{ruleLabel(v.suggestRule, plain)}</span></Button>
        )}
        <span className="ml-auto flex items-center">
          <Button variant="ghost" className="text-bad hover:text-bad" disabled={answered} onClick={() => void answer(false)} aria-keyshortcuts={first ? 'Escape' : undefined}>Deny{first && <kbd>Esc</kbd>}</Button>
          <IconButton ref={whyOpener} label="Deny and tell Gemini why" disabled={answered} onClick={() => { whyOpened.current = true; setWhy(''); }}><MessageSquareText size={15} /></IconButton>
        </span>
      </div>
      )}
    </section>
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
    <CiteSources.Provider value={m.sources ?? []}>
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

// A match may run across styled pieces (Gemini streams a sentence in many) but not out of its block
// (a step's detail lines are blocks too).
const BLOCK = 'p, li, pre, td, th, h1, h2, h3, h4, h5, h6, blockquote, summary, [data-step], [data-error], div, .mono-block > span';

/** Each place one of `words` (see `plainText`) shows in the text under `root`, in reading order. Nothing unless
 *  all of them do. */
export function findRanges(root: Node, words: string[]): Range[] {
  const nodes: Text[] = [], starts: number[] = [], places: (number[] | null)[] = [];
  let text = '', block: Element | null = null;
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode() as Text | null; n; n = walk.nextNode() as Text | null) {
    const el = n.parentElement;
    // Text that is not drawn is skipped, except inside a shut step, which opens when its match is reached.
    if (!el || (!el.getClientRects().length && !el.closest('details:not([open])'))) continue;
    const b = el.closest(BLOCK);
    if (b !== block) { text += '\u0000'; block = b; }
    const plain = plainPlaces(n.data);
    starts.push(text.length); nodes.push(n); places.push(plain.at);
    text += plain.text;
  }
  const hits = words.map(w => { const at: number[] = []; for (let i = text.indexOf(w); i >= 0; i = text.indexOf(w, i + w.length)) at.push(i); return at; });
  if (!hits.every(at => at.length)) return [];
  const found = hits.flatMap((at, w) => at.map(i => ({ from: i, to: i + words[w].length }))).sort((a, b) => a.from - b.from || b.to - a.to);
  // Where the character at `i` of the text stands in its own node.
  const place = (k: number, i: number) => { const at = places[k]; return at ? at[i - starts[k]] ?? nodes[k].data.length : i - starts[k]; };
  const out: Range[] = [];
  let k = 0;
  for (const { from, to } of found) {
    while (k + 1 < nodes.length && starts[k + 1] <= from) k++;
    let e = k;
    while (e + 1 < nodes.length && starts[e + 1] < to) e++;
    const r = document.createRange();
    r.setStart(nodes[k], place(k, from)); r.setEnd(nodes[e], place(e, to));
    out.push(r);
  }
  return out;
}

const message = (body: Element, at: number) => body.querySelector(`[data-message="${at}"]`);

/** Find in chat (Ctrl+F): a small bar over the thread; every match is marked with the browser's own
 *  highlights (the chat's text is not changed), Enter and Shift+Enter move between them, Esc closes.
 *  A search in the messages opens it too (`foundAt`): it starts at the message that was found, and marks each
 *  word in every message that has them all. `moved`: the bar has scrolled the thread. */
function FindBar({ box, moved }: { box: RefObject<HTMLDivElement | null>; moved: () => void }) {
  const { find, foundAt } = useApp(useShallow(s => ({ find: s.find, foundAt: s.foundAt })));
  // What the bar shows; `found` holds the ranges and the current one between renders.
  const [shown, setShown] = useState({ at: 0, count: 0 });
  const found = useRef({ ranges: [] as Range[], at: 0 });
  const q = findQuery(find);
  /** Marks the current match; `jump` (the words changed, or Enter) brings it into view. */
  const mark = (jump: boolean) => {
    const f = found.current;
    if (f.at >= f.ranges.length) f.at = 0;
    setShown(s => (s.at === f.at && s.count === f.ranges.length ? s : { at: f.at, count: f.ranges.length }));
    const r = f.ranges[f.at], view = box.current;
    if (!r || !view) { CSS.highlights.delete('find-now'); return; }
    // Above every match's tint, whichever highlight was registered last.
    const now = new Highlight(r);
    now.priority = 1;
    CSS.highlights.set('find-now', now);
    if (!jump) return;
    const el = r.startContainer.parentElement;
    for (let d = el?.closest('details:not([open])'); d; d = d.closest('details:not([open])')) d.setAttribute('open', '');
    // First any box inside the thread that scrolls on its own (a step's lines, code, a wide table),
    // then the thread, with the match a third of the way down.
    for (let b = el; b && b !== view; b = b.parentElement) {
      if (b.scrollHeight <= b.clientHeight && b.scrollWidth <= b.clientWidth) continue;
      // Not a clipped one-line label (its overflow is hidden): that would stay shifted.
      const s = getComputedStyle(b);
      if (!/auto|scroll/.test(s.overflowX + s.overflowY)) continue;
      const a = r.getBoundingClientRect(), f = b.getBoundingClientRect();
      if (a.top < f.top || a.bottom > f.bottom) b.scrollTop += a.top - f.top - b.clientHeight / 3;
      if (a.left < f.left || a.right > f.right) b.scrollLeft += a.left - f.left - b.clientWidth / 3;
    }
    const rect = r.getBoundingClientRect(), frame = view.getBoundingClientRect();
    if (rect.top < frame.top + 56 || rect.bottom > frame.bottom - 16) view.scrollTop += rect.top - frame.top - frame.height / 3;
    // At once, or a render before the scroll event takes a thread that was at its end back there.
    moved();
  };
  // After the commit, so folds that hold a match are already open; then again whenever the thread's
  // text changes (a reply streams, a fold opens or shuts), at most every 200 ms, without moving the view.
  useEffect(() => {
    const view = box.current, body = view?.querySelector('[data-thread-body]');
    const words = foundAt?.words ?? (q ? [q] : []);
    // The message to go to first: an older one may still have to be read (Earlier.tsx).
    let target = foundAt?.message ?? null;
    const scan = (jump: boolean) => {
      const before = found.current.ranges[found.current.at];
      const ranges = found.current.ranges = !body || !words.length ? [] : words.length === 1 ? findRanges(body, words)
        : [...body.querySelectorAll('[data-message]')].flatMap(m => findRanges(m, words));
      if (ranges.length) CSS.highlights.set('find', new Highlight(...ranges)); else CSS.highlights.delete('find');
      const aim = target != null && body ? message(body, target) : null;
      if (aim) {
        target = null;
        // The line the search showed, or the first match in the message.
        const own = ranges.filter(r => aim.contains(r.startContainer)), line = foundAt!.line;
        const shows = (r: Range) => plainText(r.startContainer.parentElement?.closest(BLOCK)?.textContent ?? '').replace(/\s+/g, ' ').includes(line);
        const at = ranges.indexOf(own.find(shows) ?? own[0]);
        found.current.at = Math.max(0, at);
        mark(at >= 0);
        // Its match is in something the thread cuts short, as a list of files: show the message.
        const top = aim.firstElementChild?.getBoundingClientRect().top;
        if (at < 0 && top != null) { view!.scrollTop += top - view!.getBoundingClientRect().top - 56; moved(); }
        return;
      }
      // The match the user is at stays the current one when others come in above it.
      const same = jump || !before ? -1 : ranges.findIndex(r => r.startContainer === before.startContainer && r.startOffset === before.startOffset);
      if (same >= 0) found.current.at = same;
      mark(jump && target == null);
    };
    found.current = { ranges: [], at: 0 };
    scan(true);
    if (!words.length || !body) return;
    let timer = 0;
    const watch = new MutationObserver(() => { if (!timer) timer = window.setTimeout(() => { timer = 0; scan(false); }, target == null ? 200 : 0); });
    watch.observe(body, { childList: true, subtree: true, characterData: true });
    return () => { watch.disconnect(); clearTimeout(timer); };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `mark` and `moved` read only refs and setters.
  }, [q, foundAt, box]);
  useEffect(() => () => { CSS.highlights.delete('find'); CSS.highlights.delete('find-now'); }, []);
  if (find === null) return null;
  const { at, count } = shown;
  const go = (step: number) => { if (count) { found.current.at = (found.current.at + step + count) % count; mark(true); } };
  const close = () => { useApp.setState({ find: null, foundAt: null }); document.getElementById('prompt')?.focus(); };
  return (
    // Esc closes from any of its controls, not only the field.
    // The field has no outline of its own: the bar's border shows where focus is. It never runs wider
    // than the chat, so the field shrinks first in a narrow window or at large text.
    <div role="search" className="absolute top-2 right-5 z-10 flex max-w-[calc(100%-2.5rem)] items-center gap-0.5 rounded-xl border border-line bg-surface py-1 pr-1 pl-2.5 shadow-[var(--pop-shadow)] focus-within:border-accent"
      onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } }}>
      <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
      <input id="find" aria-label="Find in chat" placeholder="Find in chat" value={find} autoFocus spellCheck={false}
        onChange={e => useApp.setState({ find: e.target.value, foundAt: null })}
        onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); go(e.shiftKey ? -1 : 1); } }}
        className="w-44 min-w-0 bg-transparent px-1.5 text-sm outline-none placeholder:text-muted" />
      <span className="min-w-[68px] pr-1 text-right text-xs text-muted tabular-nums" aria-live="polite">
        {q ? (count ? `${at + 1} of ${count}` : 'No matches') : ''}
      </span>
      <IconButton label="Previous match (Shift+Enter)" tipSide="bottom" disabled={!count} onClick={() => go(-1)}><ChevronUp size={15} /></IconButton>
      <IconButton label="Next match (Enter)" tipSide="bottom" disabled={!count} onClick={() => go(1)}><ChevronDown size={15} /></IconButton>
      <IconButton label="Close (Esc)" tipSide="bottom" onClick={close}><X size={15} /></IconButton>
    </div>
  );
}

const NO_HOOK_RUNS: HookRunEvent[] = [];
const NO_ASKS: ShownAsk[] = [];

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
        {!!chat && earlier > 0 && <Earlier key={chat} chat={chat} total={earlier} target={foundAt} box={box} row={(m, prompt, next) => (
          <Safe what="message">{m.role === 'user' ? <UserMessage m={m} /> : m.role === 'bang' ? <BangMessage m={m} /> : <GeminiTurn m={m} live={false} prompt={prompt} progress={wentOn(next)} />}</Safe>
        )} />}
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
