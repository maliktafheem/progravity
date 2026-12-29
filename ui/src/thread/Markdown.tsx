// Markdown, code, math, citations, and plan rendering for conversation turns.
// Everything from Gemini is rendered as text, never as HTML.
import { createContext, createElement, memo, useContext, useMemo, useState, type ReactNode } from 'react';
import { Check, ChevronRight, Copy, CircleAlert, CircleSlash, Globe, History, Search, WrapText } from 'lucide-react';
import type { Block, CheckSummary, Inline, MathNode, Message, Token, ToolEvent, WebSource } from '../tauri';
import { highlightCode } from '../highlight';
import { GeneratedImage } from '../Looks';
import { checkView, filePath, mathStyle, withSuggestion, type Line } from '../logic';
import { openFile, openLink, setDraft, showNotice, toggleWrap, useApp } from '../store';
import { DiffText, IconButton, Link, StatusMark, Tip, cx } from '../ui';

/** The reply's cited pages, for the citation marks in its text (numbered from 1). */
export const NO_SOURCES: WebSource[] = [];
export const CiteSources = createContext<WebSource[]>(NO_SOURCES);
export const StreamingBlock = createContext(false);
/** Whether the reply is the chat's last one and nothing runs: only then its suggestions are of use. */
export const Suggests = createContext(false);

export function Inlines({ parts }: { parts?: Inline[] }) {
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

export function Sources({ sources, className }: { sources: WebSource[]; className?: string }) {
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
export function Searched({ m }: { m: Message }) {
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
export function CopyAction({ text, label }: { text: string | (() => string); label: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => navigator.clipboard.writeText(typeof text === 'function' ? text() : text).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); });
  return (
    <>
      <IconButton label={copied ? 'Copied' : label} onClick={() => void copy()}>{copied ? <Check size={14} /> : <Copy size={14} />}</IconButton>
      <span role="status" className="sr-only">{copied ? 'Copied' : ''}</span>
    </>
  );
}

function CodeBlock({ lang, s, tok }: { lang?: string; s: string; tok?: Token[] }) {
  const wrap = useApp(st => st.wrap);
  const streaming = useContext(StreamingBlock);
  const [copied, setCopied] = useState(false);
  const hl = useMemo(() => (tok ? null : highlightCode(s, lang, !streaming)), [tok, s, lang, streaming]);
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
        <span role="status" className="sr-only">{copied ? 'Copied' : ''}</span>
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
