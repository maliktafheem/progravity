// The conversation: the user's messages, Gemini's steps and answers, and its requests for approval.
// Everything from Gemini is rendered as text, never as HTML.
import { createContext, createElement, memo, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from 'react';
import { useShallow } from 'zustand/react/shallow';
import {
  Check, ChevronRight, Copy, FilePen, FilePlus, FileText, FolderPlus, FolderTree, Hand, Image as ImageIcon, Keyboard, ListTodo,
  SquareTerminal, Wrench, BookOpen, FolderSearch, TextSearch, Files, Globe, MessageCircleQuestion, ListChecks, Bot, Hourglass,
  OctagonX, CircleAlert, CircleSlash, History, Users, Puzzle, BookmarkPlus, ScreenShare, Pencil, Play, RotateCcw, WrapText, ChevronUp, ChevronDown, Search, X, MessageSquareText, Square, CornerDownRight, Info,
} from 'lucide-react';
import { LimitCard } from './Accounts';
import type { BangBlock, CheckSummary, TurnReceipt, Block, Handoff, WebSource, HookRunEvent, Inline, InputRequest, StepRequest, MathNode, Message, Token, ToolEvent } from './tauri';
import { RequestCard, ResearchCard, StepCard } from './Input';
import { DeliveryCard, UndoEdits, UNCERTAIN } from './Recover';
import { GeneratedImage, LookStrip } from './Looks';
import { FindingCards } from './Findings';
import { extractFindings } from './review';
import { ago, mediaLabel, askView, ruleCoverage, blocksMarkdown, mdLink, changedFiles, checkView, replyDiff, detailLines, elapsed, filePath, fileSize, findQuery, foldText, PERM_ICON, PERM_TONE, PERMS, receiptLines, replyMeta, liveSegments, followScroll, steersOf, quietFor, quietText, stepArg, stepVerb, pendingGeneration, tokenCount, workBrief, workTitle, STOPPED_BY_USER, stoppedStep, forYou, stepSummary, typedText, mathStyle, type Line } from './logic';
import { addProject, approve, openCheck, openFile, openLink, openReplyDiff, send, setDraft, toggleBangEntry, toggleWrap, useApp, type Live } from './store';

/** Stop the open chat's running turn (send() stops it, as the composer's Stop button does). */
const stopTurn = () => { const s = useApp.getState(); if (s.running && s.running === s.chat) void send(); };
import { Button, IconButton, Link, Mark, Safe, Tip, cx } from './ui';

const TOOL_ICONS: Record<string, typeof FileText> = {
  list_context_folders: FolderTree, list_files: FolderTree, read_file: FileText, view_media: ImageIcon, edit_file: FilePen, write_file: FilePlus,
  exec_command: SquareTerminal, write_stdin: Keyboard, update_plan: ListTodo,
  glob: FolderSearch, grep_search: TextSearch, read_many_files: Files, web_fetch: Globe, screenshot: ScreenShare,
  ask_user: MessageCircleQuestion, exit_plan_mode: ListChecks, use_skill: Puzzle, remember: BookmarkPlus,
  start_agent: Bot, wait_agent: Hourglass, cancel_agent: OctagonX, list_agents: Users,
  mcp_list_tools: Wrench, mcp_call: Wrench,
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

/** The files a finished reply changed, each opening that reply's own diff in the wide panel. */
function ReplyChanges({ m }: { m: Message }) {
  const files = changedFiles([m]);
  const [all, setAll] = useState(false);
  if (!files.length) return null;
  const add = files.reduce((n, f) => n + f.add, 0), del = files.reduce((n, f) => n + f.del, 0);
  const shown = all || files.length <= 4 ? files : files.slice(0, 3);
  return (
    <section aria-label="Files this reply changed" className="card-surface mt-3.5 overflow-hidden rounded-xl text-[13px]">
      <div className="flex items-center gap-2 border-b border-line bg-fill/55 px-3 py-1.5 text-xs font-medium text-text-2">
        <FilePen size={13} className="text-muted" aria-hidden="true" />
        <span>Changed {files.length === 1 ? '1 file' : `${files.length} files`}</span>
        {(add > 0 || del > 0) && <span className="ml-auto font-mono text-[11.5px] tabular-nums"><span className="text-ok">+{add}</span> <span className="text-bad">−{del}</span></span>}
      </div>
      <ul className="divide-y divide-line/60">
        {shown.map(f => f.image ? (
          // An image has no text diff to open; the reply shows the picture itself.
          <li key={f.path} className="flex h-8 items-center gap-2.5 px-3">
            <span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px] text-text" dir="rtl"><bdi>{f.path}</bdi></span>
            <span className="shrink-0 text-[11.5px] text-muted">{mediaLabel(f.path)}</span>
          </li>
        ) : (
          <li key={f.path}>
            <Tip label={`${f.path}: open what this reply changed`}>
              <button type="button" onClick={() => openReplyDiff(f.path, replyDiff(m, f.path))}
                className="flex h-8 w-full items-center gap-2.5 px-3 text-left transition-colors hover:bg-fill">
                <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-text" dir="rtl"><bdi>{f.path}</bdi></span>
                {(f.add > 0 || f.del > 0) && <span className="shrink-0 font-mono text-[11.5px] tabular-nums"><span className="text-ok">+{f.add}</span> <span className="text-bad">−{f.del}</span></span>}
                <ChevronRight size={13} className="shrink-0 text-muted" aria-hidden="true" />
              </button>
            </Tip>
          </li>
        ))}
      </ul>
      {shown.length < files.length && (
        <button type="button" onClick={() => setAll(true)} className="w-full border-t border-line px-3 py-1.5 text-left text-xs text-muted hover:bg-fill hover:text-text">Show {files.length - shown.length} more</button>
      )}
    </section>
  );
}

export function CheckIcon({ c, size = 14 }: { c: CheckSummary; size?: number }) {
  const { tone } = checkView(c);
  const Icon = tone === 'ok' ? Check : tone === 'bad' ? CircleAlert : tone === 'stale' ? History : CircleSlash;
  return <Icon size={size} className={tone === 'ok' ? 'text-ok' : tone === 'bad' ? 'text-bad' : tone === 'stale' ? 'text-auto' : 'text-muted'} aria-hidden="true" />;
}

/** The project actions a reply ran, each with its latest result now (a later run or a file change can
 *  have replaced or outdated what the reply saw). A row opens that result. */
function ReplyChecks({ m }: { m: Message }) {
  const checks = useApp(s => s.checks);
  const names = [...new Set((m.tools ?? []).filter(t => t.name.replace(/ /g, '_') === 'run_action' && typeof t.args?.name === 'string').map(t => t.args!.name as string))];
  const rows = names.map(n => checks?.find(c => c.name === n)).filter((c): c is CheckSummary => !!c);
  if (!rows.length) return null;
  const now = Date.now();
  return (
    <section aria-label="Checks this reply ran" className="mt-3 text-[13px]">
      <p className="flex items-center gap-2 text-text-2"><ListChecks size={13} className="text-muted" />{rows.length === 1 ? 'Its check now' : 'Its checks now'}</p>
      <ul className="mt-1 flex flex-col pl-[21px]">
        {rows.map(c => {
          const v = checkView(c);
          return (
            <li key={c.id}>
              <button type="button" onClick={() => void openCheck(c.id)}
                className="-mx-2 flex h-7 w-[calc(100%+16px)] max-w-[560px] items-center gap-2.5 rounded-md px-2 text-left hover:bg-fill">
                <CheckIcon c={c} size={13} />
                <span className="font-mono text-[12.5px] text-text">{c.name}</span>
                <span className="min-w-0 flex-1 truncate text-xs text-muted">{v.word}{v.detail && `, ${v.detail}`}, {ago(c.ended_at ?? c.started_at, now)}</span>
                <ChevronRight size={13} className="shrink-0 text-muted" />
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** Copy, with a short check mark as confirmation. */
function CopyAction({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => navigator.clipboard.writeText(text).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); });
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

/** The same message again; its files are not kept, so one that had files waits in the composer. */
function tryAgain(m: Message) {
  const text = m.text ?? '';
  if (m.files?.length) editAsNew(text); else sendOrDraft(text);
}

/** Ask Gemini to pick up an interrupted reply. */
export const continueReply = () => sendOrDraft('Continue where you stopped.');

// Shown on hover, and while one of them has keyboard focus.
const HOVER_ACTIONS = 'flex gap-0.5 opacity-0 transition-opacity group-hover/msg:opacity-100 focus-within:opacity-100';

function CodeBlock({ lang, s, tok }: { lang?: string; s: string; tok?: Token[] }) {
  const wrap = useApp(st => st.wrap);
  const [copied, setCopied] = useState(false);
  const copy = () => navigator.clipboard.writeText(s).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); });
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-code shadow-[var(--card-shadow)]">
      <div className="flex h-8 items-center justify-between border-b border-line bg-fill/60 pr-1.5 pl-3 text-xs text-muted">
        <span className="font-mono text-[11.5px]">{lang || 'code'}</span>
        <span className="flex items-center gap-0.5">
        <WrapToggle />
        <button type="button" onClick={copy} className="inline-flex h-6 items-center gap-1 rounded-md px-2 transition-colors hover:bg-raised hover:text-text">
          {copied ? <Check size={12.5} className="text-ok" /> : <Copy size={12.5} />}
          {copied ? 'Copied' : 'Copy'}
        </button>
        </span>
      </div>
      <pre className={cx('overflow-x-auto px-3.5 py-3 font-mono text-[12.5px] leading-[1.6]', wrap && 'whitespace-pre-wrap [overflow-wrap:anywhere]')}>
        <code>{tok ? tok.map((t, i) => (t.k && TOKEN[t.k] ? <span key={i} className={TOKEN[t.k]}>{t.s}</span> : t.s)) : s}</code>
      </pre>
    </div>
  );
}

function Blocks({ blocks, bare }: { blocks: Block[]; bare?: boolean }) {
  return (
    <div className={bare ? undefined : 'prose'}>
      {blocks.map((b, i) => {
        switch (b.t) {
          case 'p': return <p key={i}><Inlines parts={b.c} /></p>;
          case 'quote': return <blockquote key={i}>{b.blocks ? <Blocks blocks={b.blocks} bare /> : <Inlines parts={b.c} />}</blockquote>;
          case 'h': {
            const H = (['h1', 'h2', 'h3', 'h4'] as const)[Math.min(4, Math.max(1, b.l)) - 1];
            return <H key={i}><Inlines parts={b.c} /></H>;
          }
          case 'ul': case 'ol': {
            const L = b.t;
            // A task list's boxes (☐ ☑ from the parser) are its markers: no bullet beside them.
            const tasks = b.t === 'ul' && b.items.every(it => /^[☐☑] /.test(it[0]?.s ?? ''));
            return <L key={i} className={tasks ? 'tasks' : undefined} start={b.t === 'ol' && b.start ? b.start : undefined}>{b.items.map((it, j) => <li key={j}><Inlines parts={it} />{b.subs?.[j] && <Blocks blocks={b.subs[j]!} bare />}</li>)}</L>;
          }
          case 'hr': return <hr key={i} />;
          case 'table': {
            const cell = (r: string[], j: number) => r.map((c, k) => {
              const v = b.cells?.[j]?.[k] ? <Inlines parts={b.cells[j][k]} /> : c;
              const style = b.align?.[k] ? { textAlign: b.align[k]! } : undefined;
              return j ? <td key={k} style={style}>{v}</td> : <th key={k} scope="col" style={style}>{v}</th>;
            });
            const [head, ...body] = b.rows ?? [];
            // The wrapper scrolls a wide table sideways; the table itself never squeezes a word apart.
            return (
              <div key={i} className="table-wrap" tabIndex={0} role="region" aria-label="Table">
                <table>
                  {head && <thead><tr>{cell(head, 0)}</tr></thead>}
                  <tbody>{body.map((r, j) => <tr key={j}>{cell(r, j + 1)}</tr>)}</tbody>
                </table>
              </div>
            );
          }
          case 'code': return <CodeBlock key={i} lang={b.lang} s={b.s} tok={b.tok} />;
          case 'math': return <Tip key={i} label={b.s}><div className="math-block"><MathView node={b.m} /></div></Tip>;
          case 'img': return <GeneratedImage key={i} id={b.id} alt={b.alt} />;
          default: return null;
        }
      })}
    </div>
  );
}

/** Lines of a diff, command or call; long lines follow the app-wide Wrap choice. */
export function Lines({ lines, className, wrap: forceWrap }: { lines: Line[]; className?: string; wrap?: boolean }) {
  const wrap = useApp(s => s.wrap) || forceWrap;
  return <pre className={cx('mono-block', wrap && 'wrap', className)}>{lines.map((l, i) => <span key={i} className={l.kind ?? undefined}>{l.text || ' '}</span>)}</pre>;
}

export function PlanList({ plan, live }: { plan: NonNullable<ToolEvent['args']>['plan']; live?: boolean }) {
  return (
    <ol className="flex flex-col gap-1 text-sm">
      {(plan ?? []).map((p, i) => (
        <li key={i} className={cx('flex items-start gap-2.5', p.status === 'completed' && 'text-muted', p.status === 'in_progress' && 'font-medium')}>
          <span className="mt-[3px] flex size-3.5 shrink-0 items-center justify-center">
            {p.status === 'completed' ? <Check size={14} className="text-ok" strokeWidth={2.5} />
              : p.status === 'in_progress' ? <span className={cx('size-2.5 rounded-full border-2 border-accent', live && 'border-t-transparent spin')} />
              : <span className="size-2.5 rounded-full border-[1.5px] border-line-2" />}
          </span>
          <span className="min-w-0">{p.step}</span>
        </li>
      ))}
    </ol>
  );
}

function Step({ t }: { t: ToolEvent }) {
  const Icon = TOOL_ICONS[t.name] ?? Wrench;
  const plan = t.name === 'update_plan' && Array.isArray(t.args?.plan) ? t.args.plan : null;
  const openable = !!t.detail || !!plan;
  const bad = !t.ok && !stoppedStep(t);
  const head = (
    <span className="flex h-7 min-w-0 items-center gap-2.5 text-sm">
      <span className="flex w-4 shrink-0 justify-center"><Icon size={14} className={bad ? 'text-bad' : 'text-muted'} /></span>
      <span className={cx('shrink-0 font-medium', bad ? 'text-bad' : t.ok ? 'text-text' : 'text-muted')}>{stepVerb(t)}</span>
      <span className={cx('min-w-0 truncate text-xs text-muted', t.name !== 'update_plan' && 'translate-y-px font-mono')}>{stepArg(t)}</span>
      <span className="ml-auto shrink-0 pl-3 text-xs text-muted tabular-nums">{stepSummary(t)}</span>
      {openable && <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open:rotate-90" />}
    </span>
  );
  // What a look showed Gemini stays in view under its step; the answer opens like any detail.
  const images = t.images?.length ? <LookStrip images={t.images} what={stepArg(t)} /> : null;
  if (!openable) return <li data-step className="-mx-2 px-2">{head}{images}<Steered t={t} /></li>;
  return (
    <li data-step className="-mx-2">
      <details className="group">
        <summary className="list-none rounded-lg px-2 hover:bg-fill [&::-webkit-details-marker]:hidden">{head}</summary>
        <div className="mt-1 mb-2 pl-[34px]">
          {plan ? <PlanList plan={plan} /> : <Lines lines={detailLines(t)} className="max-h-90" />}
        </div>
      </details>
      {images && <div className="px-2">{images}</div>}
      <div className="px-2"><Steered t={t} /></div>
    </li>
  );
}

/** Where a message typed while Gemini worked reached it: with the result of the step above, so what
 *  Gemini did after this line is its answer to the steer (Codex keeps the same order). */
function SteerMark({ text, after }: { text: string; after?: number }) {
  return (
    <p data-steer className="my-1 flex min-w-0 items-start gap-2 rounded-lg bg-fill/70 py-1.5 pr-2.5 pl-2 text-[13px] leading-snug">
      <CornerDownRight size={13} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />
      <span className="min-w-0 break-words whitespace-pre-wrap">
        <span className="text-muted">{after ? `You steered after step ${after}: ` : 'You steered here: '}</span>{text}
      </span>
    </p>
  );
}

function Steered({ t }: { t: ToolEvent }) {
  const items = (t.steered ?? []).filter(m => typeof m?.text === 'string' && m.text.trim());
  return items.length ? <div className="pl-[26px]">{items.map((m, i) => <SteerMark key={m.id ?? i} text={m.text} />)}</div> : null;
}

/** While Gemini works, the newest steps stay in view and older ones gather into one row. */
const LIVE_TAIL = 3;
function Steps({ tools, live, pending }: { tools: ToolEvent[]; live: boolean; pending: Block[] }) {
  const [all, setAll] = useState(false);
  const hidden = live && !all ? Math.max(0, tools.length - LIVE_TAIL) : 0;
  return (
    <ul className="mb-1 flex flex-col">
      {hidden > 0 && (
        <li className="-mx-2">
          <button type="button" onClick={() => setAll(true)} className="flex h-7 w-full items-center gap-2.5 rounded-lg px-2 text-sm text-muted hover:bg-fill">
            <span className="flex w-4 justify-center"><ChevronRight size={13} /></span>{hidden} earlier {hidden === 1 ? 'step' : 'steps'}
          </button>
        </li>
      )}
      {tools.slice(hidden).map((t, i) => <Step key={i + hidden} t={t} />)}
      {live && pending.length > 0 && <li data-between className="py-1 pl-[26px]"><Blocks blocks={pending} /></li>}
    </ul>
  );
}

/** A reply's work in order: what Gemini wrote between its steps, then each step. */
function Work({ work, tools }: { work: NonNullable<Message['segments']>['work']; tools: ToolEvent[] }) {
  return (
    <ul className="mb-1 flex flex-col">
      {work.map((w, i) => ('tool' in w
        ? tools[w.tool] && <Step key={i} t={tools[w.tool]} />
        : <li key={i} data-between className="py-1 pl-[26px]"><Blocks blocks={w.blocks} /></li>))}
    </ul>
  );
}

const HANDOFF_WHY: Record<Handoff['reason'], string> = {
  auto: 'This chat passed your Long chats setting',
  compact: 'You asked for a fresh conversation with /compact',
  account: 'This chat moved to another Google account',
  fork: 'You forked this chat with a reviewed summary',
  rewind: 'You rewound this chat to an earlier turn',
};

/** Where a chat's next Gemini conversation starts: Gemini got a summary instead of the whole chat. */
function HandoffDivider({ h }: { h: Handoff }) {
  return (
    <section data-handoff aria-label="New Gemini conversation" className="my-7">
      <div className="flex items-center gap-3 text-xs">
        <span className="h-px flex-1 bg-line" />
        <span className="flex items-center gap-1.5 font-medium text-text-2"><Info size={13} className="text-muted" aria-hidden="true" />New Gemini conversation</span>
        <span className="h-px flex-1 bg-line" />
      </div>
      <details className="group mx-auto mt-1.5 w-fit max-w-full text-xs text-muted">
        <summary className="flex list-none items-center justify-center gap-1 rounded-md px-1.5 hover:text-text [&::-webkit-details-marker]:hidden">
          {HANDOFF_WHY[h.reason]} at about {tokenCount(h.tokens)} tokens. Gemini got a summary of about {tokenCount(h.preamble_tokens)} tokens{h.snapshot ? ', with its own notes' : ''}.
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
    <div data-app-note className={cx('flex flex-wrap items-center gap-x-3 gap-y-1 text-xs', tone === 'bad' ? 'text-bad' : 'text-muted', className)}>
      <p className="flex min-w-0 flex-1 items-start gap-1.5 leading-snug">
        <Info size={13} className="mt-[1.5px] shrink-0" aria-hidden="true" /><span className="sr-only">Progravity: </span>
        <span className="min-w-0">{children}</span>
      </p>
      {action}
    </div>
  );
}

/** The mark beside a turn: the one thing that moves while Gemini works, grey once settled. */
export function TurnMark({ live }: { live: boolean }) {
  return <span className={cx('turn-mark', live && 'live')} aria-hidden="true" />;
}

function LiveClock({ started }: { started: number }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);
  return <>{elapsed(now - started)}</>;
}

/** The working line's clock, and under the line, once Gemini has been quiet for 2 minutes, how long and Stop
 *  (the one useful action: a quiet Gemini page has often lost the turn). Waiting for the user, or for a command
 *  that still runs, is not silence. */
function useNow(on: boolean) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!on) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [on]);
  return now;
}

function QuietLine({ started, heard, waits, onStop }: { started: number; heard: number; waits: boolean; onStop: () => void }) {
  const commandRuns = useApp(s => s.commands.some(c => c.ended_at == null));
  const now = useNow(!waits && !commandRuns);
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
  const quiet = quietFor({ started, heard: Math.max(heard, resumed) }, now, waits, commandRuns);
  if (quiet == null) return null;
  return <Quiet quiet={quiet} onStop={onStop} />;
}

/** The count goes up every minute on screen; screen readers hear the line once, when it appears. */
function Quiet({ quiet, onStop }: { quiet: number; onStop: () => void }) {
  const [said] = useState(() => `${quietText(quiet)}. It may still answer, or you can stop and try again.`);
  return (
    <p data-quiet className="mt-1 mb-1 flex flex-wrap items-center gap-x-3 gap-y-1 pl-[26px] text-[13px] text-auto">
      <span role="status" className="sr-only">{said}</span>
      <span aria-hidden="true">{quietText(quiet)}.</span>
      <span aria-hidden="true" className="text-muted">It may still answer, or you can stop and try again.</span>
      <Button variant="ghost" className="h-7 px-2 text-xs text-text" onClick={onStop}><Square size={11} aria-hidden="true" />Stop</Button>
    </p>
  );
}

function Countdown({ due }: { due?: number }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!due) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [due]);
  if (!due) return <p className="text-xs text-muted">Gemini waits less than a minute for this answer.</p>;
  const s = Math.max(0, Math.ceil((due - now) / 1000));
  return <p className={cx('text-xs tabular-nums', s && s <= 15 ? 'text-auto' : 'text-muted')}>{s ? `Answer within ${s} s, or the call is not run.` : 'This approval expired, so the call was not run.'}</p>;
}

/** Gemini's request to use a tool, asked here because Gemini's own page is hidden. */
function AskCard({ ask }: { ask: NonNullable<Live['ask']> }) {
  const v = askView(ask);
  const [answered, setAnswered] = useState(false);
  const cardRef = useRef<HTMLElement>(null);
  // The answered buttons turn disabled: focus held in the card goes back to the composer, not to nowhere.
  const answer = (allow: boolean, remember?: boolean) => {
    if (cardRef.current?.contains(document.activeElement)) document.getElementById('prompt')?.focus();
    setAnswered(true); void approve(ask.id, allow, undefined, remember);
  };
  // "Deny and tell Gemini why": a one-line reason goes back to Gemini with the denial.
  const [why, setWhy] = useState<string | null>(null);
  const [whyError, setWhyError] = useState('');
  const whyRef = useRef<HTMLInputElement>(null);
  const whyOpener = useRef<HTMLButtonElement>(null);
  // The thread follows only its own renders: the opened form (or its error line) is brought into view.
  const whyForm = useRef<HTMLFormElement>(null);
  const whyOpen = why != null;
  useLayoutEffect(() => { whyForm.current?.scrollIntoView({ block: 'nearest' }); }, [whyOpen, whyError]);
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
  const [first, setFirst] = useState(false);
  useLayoutEffect(() => { setFirst(!answered && document.querySelector('[data-approval]:not([data-answered])') === cardRef.current); });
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
      answer(allow);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });
  const onKey = (e: React.KeyboardEvent) => {
    // Esc with the reason field open closes it; it never denies without the reason.
    if (e.key === 'Escape' && !answered) { e.preventDefault(); e.stopPropagation(); if (!whyOpen) answer(false); else closeWhy(); }
    else if ((e.target as HTMLElement).closest('form')) return; // typing in the reason form stays there
    else if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey && e.key !== ' ') document.getElementById('prompt')?.focus();
  };
  return (
    <section ref={cardRef} data-ask data-approval data-answered={answered || undefined} onKeyDown={onKey} className="group/ask my-3.5 overflow-clip rounded-xl border border-auto/35 bg-surface shadow-[var(--shadow)]" aria-label="Approval needed">
      <div className="flex items-center gap-2.5 border-b border-line bg-auto/[0.06] px-4 py-2.5">
        <span className="flex size-6 items-center justify-center rounded-full bg-auto/15 text-auto"><Hand size={13} aria-hidden="true" /></span>
        <h3 className="font-display text-[14.5px] font-semibold tracking-[-0.01em]">{v.title}</h3>
      </div>
      <div className="flex flex-col gap-2.5 px-4 py-3">
        {v.path && <p className="font-mono text-xs break-all text-text-2">{v.path}</p>}
        {v.session && <p className="font-mono text-xs text-text-2">command session {v.session}</p>}
        {/* Always wrapped: a long command never hides its end (what follows && or a pipe) off to the side. */}
        {v.preview.length > 0 && <Lines lines={v.preview} wrap className="max-h-65" />}
        {v.workdir && <p className="font-mono text-xs break-all text-muted">in {v.workdir}</p>}
        {v.starts && <p className="font-mono text-xs break-all text-muted">{v.starts}</p>}
        {v.limit && <p className="text-xs text-muted">{v.limit}</p>}
        {v.notes.map(n => <p key={n} className="text-sm font-semibold text-bad">{n}</p>)}
        {v.remember && <p className="text-xs text-muted">Allow and remember runs this exact action without asking until it, or a file it reads, changes.</p>}
        {!v.remember && v.held && v.suggestRule && <p className="text-xs text-muted">{ruleCoverage(v.suggestRule)}</p>}
        {v.rest.length > 0 && (
          <ul className="max-h-55 overflow-auto font-mono text-xs break-all whitespace-pre-wrap text-text-2">
            {v.rest.map(r => <li key={r}>{r}</li>)}
          </ul>
        )}
        {v.held && (
          <>
            <details className="group text-xs">
              <summary className="flex list-none items-center gap-1 text-muted hover:text-text [&::-webkit-details-marker]:hidden">
                <ChevronRight size={13} className="transition-transform group-open:rotate-90" />Show the exact call
              </summary>
              <pre className="mono-block mt-2 max-h-65 px-3 py-2">{JSON.stringify(v.args, null, 2)}</pre>
            </details>
            <Countdown due={ask.due} />
          </>
        )}
      </div>
      {whyOpen ? (
        <form ref={whyForm} className="sticky bottom-0 flex flex-col gap-2 border-t border-line bg-fill px-4 py-2.5" onSubmit={e => { e.preventDefault(); void denyWithReason(); }}>
          <label htmlFor={`why-${ask.id}`} className="text-xs text-text-2">Tell Gemini why, or what to do instead</label>
          {/* Read-only, not disabled, while it is sent: a disabled field drops focus. */}
          <input ref={whyRef} id={`why-${ask.id}`} autoFocus maxLength={500} value={why} readOnly={answered}
            onChange={e => { setWhy(e.target.value); setWhyError(''); }}
            aria-invalid={!!whyError} aria-describedby={whyError ? `why-error-${ask.id}` : undefined}
            placeholder="For example: use the test fixture instead of the real file"
            className="h-8 rounded-lg border border-line bg-surface px-2.5 text-sm outline-none focus:border-accent" />
          {whyError && <p id={`why-error-${ask.id}`} role="alert" className="text-xs text-bad">{whyError}</p>}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={answered} onClick={closeWhy}>Cancel</Button>
            <Button type="submit" disabled={answered || !why.trim()}>Deny and tell Gemini</Button>
          </div>
        </form>
      ) : (
      // Sticky: on a card taller than the view (long command, high zoom) the buttons stay reachable.
      <div className="sticky bottom-0 flex flex-wrap items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
        <Button ref={whyOpener} variant="ghost" className="mr-auto -ml-2 text-xs" disabled={answered} onClick={() => setWhy('')}><MessageSquareText size={13} aria-hidden="true" />Deny and tell Gemini why</Button>
        <Button disabled={answered} onClick={() => answer(false)} aria-keyshortcuts={first ? 'Escape' : undefined}>Deny{first && <kbd>Esc</kbd>}</Button>
        {v.remember && <Button disabled={answered} onClick={() => answer(true, true)}>Allow and remember</Button>}
        {!v.remember && v.held && v.suggestRule && (
          <Button disabled={answered} onClick={() => answer(true, true)}>{v.suggestRule.label}</Button>
        )}
        <Button variant="primary" disabled={answered} onClick={() => answer(true)} aria-keyshortcuts={first ? 'Control+Enter' : undefined}>{v.remember || (v.held && v.suggestRule) ? 'Allow once' : 'Allow'}{first && <kbd className="border-on-primary/20 bg-on-primary/15 text-on-primary">Ctrl+Enter</kbd>}</Button>
      </div>
      )}
    </section>
  );
}

const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });

/** The model and the mode a reply ran with: the mode in its own colour and icon, as in the composer.
 *  A finished reply's send record is its tooltip. */
function ReplyMeta({ label, receipt }: { label: string; receipt?: TurnReceipt }) {
  const { model, perm } = replyMeta(label);
  const Icon = perm ? PERM_ICON[perm] : null;
  const lines = receipt ? receiptLines(receipt, clock).join('\n') : '';
  // With a send record it takes focus, so the keyboard opens the same tooltip and a screen reader reads it.
  const meta = (
    <span data-meta tabIndex={receipt ? 0 : undefined} aria-label={receipt ? `${[model, perm && PERMS[perm].label].filter(Boolean).join(', ')}. ${lines}` : undefined}
      className="flex min-w-0 items-center gap-2.5 rounded-sm text-xs font-normal text-muted focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent">
      {model && <span className="min-w-0 truncate">{model}</span>}
      {perm && Icon && <span className={cx('inline-flex items-center gap-1', PERM_TONE[perm])}><Icon size={12} />{PERMS[perm].label}</span>}
    </span>
  );
  return receipt ? <Tip label={lines}>{meta}</Tip> : meta;
}

// Memoised: while a reply streams, only the live turn renders again, not the whole chat.
// No rail and no box: the turn mark and one summary line; the work opens under it, the answer is always shown.
export const GeminiTurn = memo(function GeminiTurn({ m, live, request, step, prompt, undo, last, onStop }: {
  m: Message & Partial<Omit<Live, 'blocks'>> & { blocks?: Block[] | BangBlock }; live: boolean; request?: InputRequest | null; step?: StepRequest | null;
  /** The user's message this reply answers (for Copy prompt and Send again). */
  prompt?: Message;
  /** The reply's file edits can be undone (it has a checkpoint). */
  undo?: boolean;
  /** The chat's last message, and the chat is not running: an interrupted reply can be continued. */
  last?: boolean;
  /** Stops the running turn: offered when Gemini has gone quiet (the open chat's reply only). */
  onStop?: () => void;
}) {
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
  const parsedReview = useMemo(() => (live ? { findings: [], blocks: answer, cleanReview: false } : extractFindings(answer)), [live, answer]);
  // Find in chat opens the fold that holds a match (its steps are not on the page while it is shut).
  // Its text is read only while something is looked for, and the turn renders again only when the answer flips.
  const fold = useMemo(() => { let text: string | undefined; return () => (text ??= foldText(tools, seg?.work)); }, [tools, seg]);
  const found = useApp(s => { const q = findQuery(s.find); return q.length > 1 && fold().includes(q); });
  // A reply you stopped is your own doing, not a failure: it folds shut like a finished one.
  const stopped = !live && m.error === STOPPED_BY_USER;
  const open = found || (override ?? (live || !answer.length || (!!m.error && !stopped) || expandedWork));
  // Shut: how long it took and what it changed. The model and mode show once the fold is open; while
  // Gemini works the steps are open below, so the line holds only the clock.
  const took = !live && m.time && m.done && m.done >= m.time ? m.done - m.time : undefined;
  const what = live || waiting ? '' : workBrief(tools, took != null);
  const hasWork = tools.length > 0 || live;
  const steers = steersOf(tools);
  const delivery = m.receipt?.delivery;
  const uncertain = !live && delivery === 'uncertain' && !!m.id;
  return (
    <CiteSources.Provider value={m.sources ?? []}>
    <article data-turn data-live={live || undefined} className="group/msg mb-8">
      {m.account_note && <AppNote className="mb-2">{m.account_note}</AppNote>}
      {hasWork && (
        // The whole row folds and unfolds (the button's ::after covers it), but the model and mode sit
        // beside the button, not in it: they take focus for their send record, and a focusable inside
        // a button is lost to Narrator. The row shows the button's focus ring.
        <div className="relative -mx-2 flex h-8 w-[calc(100%+16px)] min-w-0 items-center gap-2.5 rounded-lg px-2 text-sm hover:bg-fill has-[[data-fold]:focus-visible]:outline-2 has-[[data-fold]:focus-visible]:outline-offset-2 has-[[data-fold]:focus-visible]:outline-accent">
          <button type="button" data-fold aria-expanded={open} onClick={() => setOverride(!open)}
            className="flex min-w-0 flex-1 items-center gap-2.5 text-left outline-none after:absolute after:inset-0 after:rounded-lg">
            <TurnMark live={live} />
            {waiting ? <span className="shrink-0 font-semibold text-auto">Waiting for you</span>
              : live ? <span className="gem-text shrink-0 font-semibold tabular-nums">Working{m.started ? <> for <LiveClock started={m.started} /></> : null}</span>
              : <span className="shrink-0 font-semibold tabular-nums">{workTitle(tools, took, stopped)}</span>}
            {what && <span className="min-w-0 truncate text-muted">{what}</span>}
          </button>
          {open && m.mode && <span className="relative z-[1] flex min-w-0 shrink pl-1"><ReplyMeta label={m.mode} receipt={live ? undefined : m.receipt} /></span>}
          <ChevronRight size={14} aria-hidden="true" className={cx('pointer-events-none shrink-0 text-muted transition-transform', open && 'rotate-90')} />
        </div>
      )}
      {!live && (open || !hasWork) && <div className={cx(hasWork ? 'pl-[26px]' : 'mb-1.5')}><Searched m={m} /></div>}
      {open && (seg ? <Work work={seg.work} tools={tools} /> : (tools.length > 0 || (live && blocks.length > 0)) && <Steps tools={tools} live={live} pending={blocks} />)}
      {/* A shut fold still shows what the user said while Gemini worked, and after which step. */}
      {!open && steers.length > 0 && <div className="pl-[26px]">{steers.map((x, i) => <SteerMark key={i} text={x.text} after={x.after} />)}</div>}
      {live && m.reconnecting && !waiting && <p role="status" className="pl-[26px] text-[13px] text-muted">Connection interrupted. Reconnecting to the same reply…</p>}
      {live && !m.reconnecting && !blocks.length && !m.ask && !m.offer && !request && !step && <p className="gem-text pl-[26px] text-[13px] font-medium">{pendingGeneration(tools.at(-1)) || m.status || 'Thinking'}</p>}
      {/* Under an open fold with text between steps, a wider gap sets the answer apart from that text. */}
      {parsedReview.blocks.length > 0 && <div data-answer className={cx(hasWork && 'pl-[26px]', hasWork && (open && seg ? 'mt-5' : 'mt-1.5'))}><Blocks blocks={parsedReview.blocks} /></div>}
      {!live && !!m.sources?.length && <Sources sources={m.sources} className={cx('mt-3', hasWork && 'pl-[26px]')} />}
      {/* A deep research's plan, progress and report stay in view under its reply, whatever the fold. */}
      {!live && m.id && tools.filter(t => t.name === 'deep_research' && t.research).map(t => <div key={t.research!.id} className={cx(hasWork && 'pl-[26px]')}><ResearchCard reply={m.id!} ev={t} /></div>)}
      {(parsedReview.cleanReview || parsedReview.findings.length > 0) && <div className={cx(hasWork && 'pl-[26px]')}><FindingCards findings={parsedReview.findings} cleanReview={parsedReview.cleanReview} /></div>}
      {live && m.offer && <div className={cx(hasWork && 'pl-[26px]')}><LimitCard offer={m.offer} /></div>}
      {live && m.ask ? <Safe key={String(m.ask.id)} what="approval"><AskCard ask={m.ask} /></Safe> : null}
      {request && <div className={cx(hasWork && 'pl-[26px]')}><RequestCard req={request} /></div>}
      {step && <div className={cx(hasWork && 'pl-[26px]')}><StepCard key={step.id} req={step} /></div>}
      {live && !m.reconnecting && onStop && m.started != null && <QuietLine started={m.started} heard={m.heard ?? 0} waits={waiting} onStop={onStop} />}
      {live && m.note && <AppNote className="mt-2 pl-[26px]">{m.note}</AppNote>}
      {/* Gemini's own skills apply to Progravity chats too (live 2026-12-19), so say when one did. */}
      {!live && m.skills && <AppNote className={cx('mt-2', hasWork && 'pl-[26px]')}>Gemini also used a skill from your Google account for this reply. You can turn skills off in Gemini under Customize, Skills.</AppNote>}
      {/* Saved steps but no answer and no error: the app closed while Gemini was still working. */}
      {!live && !blocks.length && !m.error && (
        <AppNote className="mt-1 pl-[26px]" action={last && <Button variant="ghost" className="h-7 px-2 text-xs" onClick={continueReply}><Play size={12} />Continue</Button>}>
          This reply was interrupted: the app closed before Gemini finished.
        </AppNote>
      )}
      {stopped && (
        <AppNote className="mt-1 pl-[26px]" action={last && <Button variant="ghost" className="h-7 px-2 text-xs" onClick={continueReply}><Play size={12} />Continue</Button>}>
          You stopped this reply.
        </AppNote>
      )}
      {m.error && !stopped && !(uncertain && m.error === UNCERTAIN) && (
        <div data-error data-app-note className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 rounded-xl border border-bad/30 bg-bad/8 py-2 pr-2 pl-3.5 text-sm text-bad">
          <p className="flex min-w-0 flex-1 items-start gap-2 py-0.5"><Info size={14} className="mt-[3px] shrink-0" aria-hidden="true" /><span className="sr-only">Progravity: </span><span className="min-w-0">{forYou(m.error)}</span></p>
          {/* One way on from a failed last reply: pick up its work, or ask the same again. */}
          {last && (blocks.length || tools.length
            ? <Button variant="ghost" className="h-7 px-2 text-xs text-text" onClick={continueReply}><Play size={12} />Continue</Button>
            : prompt?.text && <Button variant="ghost" className="h-7 px-2 text-xs text-text" onClick={() => tryAgain(prompt)}><RotateCcw size={12} />Try again</Button>)}
        </div>
      )}
      {uncertain && <div className={cx(hasWork && 'pl-[26px]')}><DeliveryCard m={m} prompt={typedText(prompt?.text ?? '')} files={prompt?.files?.length ?? 0} /></div>}
      {!live && delivery === 'marked_delivered' && <AppNote className="mt-1 pl-[26px]">You marked this message as delivered.</AppNote>}
      {!live && delivery === 'resent' && <AppNote className="mt-1 pl-[26px]">You sent this message again; the reply is below.</AppNote>}
      {!live && <div className={cx(hasWork && 'pl-[26px]')}><ReplyChanges m={m} /><ReplyChecks m={m} /></div>}
      {!live && undo && m.id && <div className={cx(hasWork && 'pl-[26px]')}><UndoEdits key={m.id} m={m} /></div>}
      {!live && answer.length > 0 && <div className={cx(HOVER_ACTIONS, '-mb-7 mt-1', hasWork && 'pl-[26px]', !hasWork && '-ml-1.5')}><CopyAction text={blocksMarkdown(answer) + (m.sources?.length ? `\n\nSources:\n${m.sources.map((x, i) => `${i + 1}. ${mdLink(x.title, x.url)}`).join('\n')}` : '')} label="Copy reply" /></div>}
    </article>
    </CiteSources.Provider>
  );
});

/** No project yet: one sentence and the button. How Gemini is limited is said where it applies (the modes in the composer). */
function Welcome() {
  return (
    <div className="m-auto flex max-w-[440px] flex-col items-center px-6 text-center">
      <div className="relative mb-6">
        <div className="absolute -inset-12 bg-[radial-gradient(closest-side,#ff8a3d33,transparent)]" />
        <Mark size={48} className="relative" />
      </div>
      <h1 className="font-display text-[26px] font-semibold tracking-[-0.02em]">Add a project to start</h1>
      <p className="mt-3 text-balance text-[14.5px] leading-relaxed text-text-2">
        Choose a folder on this computer. Gemini reads and changes files only inside it, and its commands start there with your
        Windows rights.
      </p>
      <Button variant="primary" className="mt-6 h-9 px-4" onClick={() => void addProject()}><FolderPlus size={15} aria-hidden="true" />Add project folder</Button>
    </div>
  );
}

const BangMessage = memo(function BangMessage({ m }: { m: Message }) {
  const data = (m.blocks && !Array.isArray(m.blocks) ? m.blocks : null) as BangBlock | null;
  const pending = useApp(s => (data?.id ? s.pendingBangs.find(b => b.id === data.id) : undefined));
  const ok = data?.exit_code === 0;
  const output = data?.output ?? '';
  return (
    <section aria-label="Local shell command" className="my-4 overflow-hidden rounded-xl border border-line bg-surface">
      <div className="flex flex-wrap items-center gap-2 border-b border-line bg-fill/60 px-3.5 py-2 text-xs">
        <SquareTerminal size={13} className="shrink-0 text-accent" aria-hidden="true" />
        <code className="min-w-0 flex-1 truncate font-mono text-text">! {m.text ?? ''}</code>
        {data && (
          <span className={cx('shrink-0 font-mono text-[11px] tabular-nums', ok ? 'text-ok' : 'text-bad')}>
            {ok ? 'exit 0' : data.exit_code != null ? `exit ${data.exit_code}` : 'timed out'}
          </span>
        )}
        {data && <span className="shrink-0 text-muted tabular-nums">{data.duration_ms < 1000 ? `${data.duration_ms} ms` : elapsed(data.duration_ms)}</span>}
        {pending && (
          <button
            type="button"
            onClick={() => void toggleBangEntry(pending.id, !pending.included)}
            className={cx('shrink-0 rounded px-1.5 py-0.5 text-[11px] font-medium transition-colors',
              pending.included ? 'bg-accent/15 text-accent hover:bg-accent/25' : 'bg-raised text-muted hover:text-text')}
          >
            {pending.included ? 'In next prompt' : 'Excluded'}
          </button>
        )}
        {output && <CopyAction text={output} label="Copy output" />}
      </div>
      {output ? (
        <pre className="max-h-60 overflow-auto bg-code px-3.5 py-2.5 font-mono text-xs leading-relaxed whitespace-pre-wrap text-text-2">
          {output}
          {data?.truncated && '\n[Output truncated.]'}
        </pre>
      ) : (
        <p className="px-3.5 py-2 text-xs text-muted">No output.</p>
      )}
    </section>
  );
});

function HookRunsStrip({ runs }: { runs: HookRunEvent[] }) {
  if (!runs.length) return null;
  const recent = runs.slice(-5);
  return (
    <details className="group my-3 rounded-lg border border-line bg-fill/50 px-3 py-2 text-xs">
      <summary className="flex list-none flex-wrap items-center gap-2 text-text-2 [&::-webkit-details-marker]:hidden">
        <ChevronRight size={12} className="shrink-0 transition-transform group-open:rotate-90" />
        <span className="font-medium">Lifecycle hooks ({runs.length})</span>
        <span className="ml-auto flex flex-wrap items-center gap-1.5">
          {recent.map((r, idx) => (
            <span key={idx} className={cx('rounded-full px-1.5 py-0.5 text-[11px] font-medium',
              r.status === 'ok' ? 'bg-ok/15 text-ok' : r.status === 'blocked' || r.status === 'timeout' ? 'bg-bad/15 text-bad' : 'bg-auto/15 text-auto')}>
              {r.event}{r.tool ? ` (${r.tool})` : ''}
            </span>
          ))}
        </span>
      </summary>
      <ul className="mt-2 flex flex-col gap-1.5 border-t border-line pt-2">
        {runs.map((r, idx) => (
          <li key={idx} className="flex flex-col gap-0.5">
            <div className="flex items-center gap-2">
              <span className={cx('font-medium', r.status === 'ok' ? 'text-ok' : r.status === 'blocked' || r.status === 'timeout' ? 'text-bad' : 'text-auto')}>{r.status}</span>
              <span className="text-text">{r.event}{r.tool ? ` (${r.tool})` : ''}</span>
              <span className="text-muted">{r.command_label}</span>
              <span className="ml-auto text-muted tabular-nums">{r.duration_ms} ms</span>
            </div>
            {r.output_preview && <pre className="max-h-24 overflow-auto rounded bg-code px-2 py-1 font-mono text-[11px] whitespace-pre-wrap text-text-2">{r.output_preview}</pre>}
          </li>
        ))}
      </ul>
    </details>
  );
}

// Memoised like GeminiTurn: its hover actions must not render again for each streamed chunk.
const UserMessage = memo(function UserMessage({ m }: { m: Message }) {
  return (
    <div className="group/msg mb-5 flex flex-col items-end gap-1.5">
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
      {m.text && <div className="max-w-[85%] rounded-[18px] rounded-br-md border border-line/80 bg-raised px-4 py-2.5 text-[14.5px] leading-relaxed break-words whitespace-pre-wrap shadow-[0_1px_2px_rgb(0_0_0/0.04)]">{typedText(m.text)}</div>}
      {m.text && (
        <div className={cx(HOVER_ACTIONS, '-mt-1 -mb-3')}>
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

/** Each place `q` (lower case) shows in the text under `root`, in reading order. */
export function findRanges(root: Node, q: string): Range[] {
  const nodes: Text[] = [], starts: number[] = [];
  let text = '', block: Element | null = null;
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode() as Text | null; n; n = walk.nextNode() as Text | null) {
    const el = n.parentElement;
    // Text that is not drawn is skipped, except inside a shut step, which opens when its match is reached.
    if (!el || (!el.getClientRects().length && !el.closest('details:not([open])'))) continue;
    const b = el.closest(BLOCK);
    if (b !== block) { text += '\u0000'; block = b; }
    starts.push(text.length); nodes.push(n);
    // ponytail: lower-casing that changes a text's length (rare letters like İ) shifts that block's matches.
    text += n.data.toLowerCase();
  }
  const out: Range[] = [];
  let k = 0;
  for (let i = text.indexOf(q); i >= 0; i = text.indexOf(q, i + q.length)) {
    while (k + 1 < nodes.length && starts[k + 1] <= i) k++;
    let e = k;
    while (e + 1 < nodes.length && starts[e + 1] < i + q.length) e++;
    const r = document.createRange();
    r.setStart(nodes[k], i - starts[k]); r.setEnd(nodes[e], i + q.length - starts[e]);
    out.push(r);
  }
  return out;
}

/** Find in chat (Ctrl+F): a small bar over the thread; every match is marked with the browser's own
 *  highlights (the chat's text is not changed), Enter and Shift+Enter move between them, Esc closes. */
function FindBar({ box }: { box: RefObject<HTMLDivElement | null> }) {
  const find = useApp(s => s.find);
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
    el?.closest('details:not([open])')?.setAttribute('open', '');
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
  };
  // After the commit, so folds that hold a match are already open; then again whenever the thread's
  // text changes (a reply streams, a fold opens or shuts), at most every 200 ms, without moving the view.
  useEffect(() => {
    const body = box.current?.querySelector('[data-thread-body]');
    const scan = (jump: boolean) => {
      const ranges = found.current.ranges = q && body ? findRanges(body, q) : [];
      if (ranges.length) CSS.highlights.set('find', new Highlight(...ranges)); else CSS.highlights.delete('find');
      mark(jump);
    };
    found.current.at = 0;
    scan(true);
    if (!q || !body) return;
    let timer = 0;
    const watch = new MutationObserver(() => { if (!timer) timer = window.setTimeout(() => { timer = 0; scan(false); }, 200); });
    watch.observe(body, { childList: true, subtree: true, characterData: true });
    return () => { watch.disconnect(); clearTimeout(timer); };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `mark` reads only refs and setters.
  }, [q, box]);
  useEffect(() => () => { CSS.highlights.delete('find'); CSS.highlights.delete('find-now'); }, []);
  if (find === null) return null;
  const { at, count } = shown;
  const go = (step: number) => { if (count) { found.current.at = (found.current.at + step + count) % count; mark(true); } };
  const close = () => { useApp.setState({ find: null }); document.getElementById('prompt')?.focus(); };
  return (
    // Esc closes from any of its controls, not only the field.
    // The field has no outline of its own: the bar's border shows where focus is. It never runs wider
    // than the chat, so the field shrinks first in a narrow window or at large text.
    <div role="search" className="absolute top-2 right-5 z-10 flex max-w-[calc(100%-2.5rem)] items-center gap-0.5 rounded-xl border border-line bg-surface py-1 pr-1 pl-2.5 shadow-[var(--pop-shadow)] focus-within:border-accent"
      onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } }}>
      <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
      <input id="find" aria-label="Find in chat" placeholder="Find in chat" value={find} autoFocus spellCheck={false}
        onChange={e => useApp.setState({ find: e.target.value })}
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

export function Thread() {
  const { messages, chat, running, live, toBottom, hasProjects, request, step, checkpoints, queued, hookRuns } = useApp(useShallow(s => ({
    queued: !!s.chat && (s.input?.queue.length ?? 0) > 0,
    // Only the open chat's reply: a reply streaming in another chat must not render this thread again.
    messages: s.messages, chat: s.chat, running: s.running, live: s.running === s.chat ? s.live : null, toBottom: s.toBottom, hasProjects: s.projects.length > 0,
    request: s.input?.request ?? null, step: s.input?.step_request ?? null, checkpoints: s.checkpoints,
    hookRuns: s.chat ? (s.hookRuns[s.chat] ?? NO_HOOK_RUNS) : NO_HOOK_RUNS,
  })));
  const box = useRef<HTMLDivElement>(null);
  // Room above the first message for the find bar.
  const finding = useApp(s => s.find !== null);
  const near = useRef(true);
  // Keeping the reader's place: once a long answer's start reached the top, the thread stops there
  // (`anchored`: the tools count and scroll position then). `chose`: the user asked to follow the end in
  // this turn (Jump to latest, or a card brought into view), which ends that for the turn.
  const anchored = useRef<{ tools: number; top: number } | null>(null);
  const chose = useRef(false);
  const seen = useRef<{ chat: string | null; turn: number | null }>({ chat: null, turn: null });
  /** A new turn or another chat starts with the thread following again. */
  const fresh = () => {
    const st = useApp.getState();
    if (seen.current.chat === st.chat && seen.current.turn === st.turn) return false;
    seen.current = { chat: st.chat, turn: st.turn };
    anchored.current = null; chose.current = false;
    return true;
  };
  const onScroll = () => {
    const el = box.current!;
    near.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
    // Scrolled to the end by hand after the thread stopped at an answer: the user follows from here.
    if (near.current && anchored.current) { anchored.current = null; chose.current = true; }
    if (useApp.getState().scrolledUp === near.current) useApp.setState({ scrolledUp: !near.current });
  };
  // Follow the reply while the user is at the end, until a long answer's start reaches the top.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    fresh();
    const answer = el.querySelector<HTMLElement>('[data-turn][data-live] [data-answer]');
    const tools = el.querySelectorAll('[data-turn][data-live] [data-step]').length;
    // Gemini went on with another step after the stop: that text was not the answer, so follow again.
    if (anchored.current && tools > anchored.current.tools && Math.abs(el.scrollTop - anchored.current.top) < 2) {
      anchored.current = null; near.current = true;
      if (useApp.getState().scrolledUp) useApp.setState({ scrolledUp: false });
    }
    if (!near.current) return;
    const answerTop = answer ? answer.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop : null;
    const go = followScroll({ scrollHeight: el.scrollHeight, viewHeight: el.clientHeight, answerTop, margin: useApp.getState().find !== null ? 56 : 16, follow: chose.current });
    el.scrollTop = go.top;
    if (go.anchor) {
      anchored.current = { tools, top: el.scrollTop }; near.current = false;
      if (!useApp.getState().scrolledUp) useApp.setState({ scrolledUp: true });
    }
  });
  // Jump to the end when asked (chat opened, sent, Jump to latest, a card that waits for the user).
  const asked = useRef('');
  useLayoutEffect(() => {
    fresh();
    // Asked again within the same turn: the user (or a card) wants the end, so keep following it.
    const st = useApp.getState(), at = `${st.chat}/${st.turn}`;
    if (asked.current === at) { chose.current = true; anchored.current = null; }
    asked.current = at;
    near.current = true;
    if (useApp.getState().scrolledUp) useApp.setState({ scrolledUp: false });
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [toBottom, chat]);

  // The open question or plan sits under the reply that asked it, else under the last reply.
  let asker = request ? messages.findIndex(m => m.role === 'gemini' && m.id === request.reply) : -1;
  if (request && asker < 0) asker = messages.findLastIndex(m => m.role === 'gemini');
  let stepAsker = step ? messages.findIndex(m => m.role === 'gemini' && m.id === step.reply) : -1;
  if (step && stepAsker < 0) stepAsker = messages.findLastIndex(m => m.role === 'gemini');
  // A new chat whose first message waits in the queue: say so instead of offering to start.
  if (hasProjects && !messages.length && queued) {
    return <div className="flex min-h-0 flex-1 items-center justify-center px-8"><p className="max-w-[420px] text-center text-sm text-muted">Your message waits in the queue below. It goes out when Gemini is free.</p></div>;
  }
  if (!hasProjects) return <div className="flex min-h-0 flex-1 overflow-y-auto"><Welcome /></div>;
  // A chat whose messages are still being read (a new chat is NewChat).
  if (!messages.length) return <div className="min-h-0 flex-1" />;
  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
    <FindBar box={box} />
    {/* Focusable, so the arrow and Page keys scroll the conversation; F6 lands here too. */}
    <div ref={box} onScroll={onScroll} data-region="conversation" tabIndex={0} role="region" aria-label="Conversation"
      className="min-h-0 flex-1 overflow-y-auto outline-none focus-visible:shadow-[inset_0_0_0_2px_var(--accent)]" id="thread">
      <div data-thread-body className={cx('mx-auto max-w-[780px] px-8 pb-10 max-[559px]:px-4', finding ? 'pt-16' : 'pt-6')}>
        {messages.map((m, i) => {
          // Keyed by chat too: an opened diff or step list must not stay open in the next chat.
          const key = `${chat}:${i}`;
          if (m.role === 'user') return <Safe key={key} what="message"><UserMessage m={m} /></Safe>;
          if (m.role === 'bang') return <Safe key={key} what="command"><BangMessage m={m} /></Safe>;
          const isLive = running === chat && i === messages.length - 1 && !!live;
          return <Safe key={key} what="reply"><GeminiTurn m={isLive ? { ...m, ...live } : m} live={isLive} request={i === asker ? request : null} step={i === stepAsker ? step : null}
            prompt={messages[i - 1]?.role === 'user' ? messages[i - 1] : undefined} undo={!!m.id && checkpoints.includes(m.id)}
            last={i === messages.length - 1 && running !== chat} onStop={isLive ? stopTurn : undefined} /></Safe>;
        })}
        <HookRunsStrip runs={hookRuns} />
      </div>
    </div>
    </div>
  );
}
