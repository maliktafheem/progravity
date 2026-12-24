// The panel's Changes: what one reply, this chat, the working tree or the branch changed, one file open at a time in
// place, with comments for Gemini on its lines; and at the foot what goes into the commit. Pushing always asks first,
// and names where it goes.
import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, FileMinus, FilePen, FilePlus, FileSymlink, FileText, FileWarning, FileSearch2, GitBranch, MessageSquareText, RefreshCw, Square, X } from 'lucide-react';
import type { CheckState, CheckSummary, GitFile, GitStatus } from './tauri';
import { ago, changedFiles, chatDiff, commitWords, diffLines, documentKind, extractHunkPatch, fileCount, filesText, gitBranchLine, gitTrouble, mediaLabel, ownComment, replyDiff, replyFiles, slashes, type Changed, type DiffComment, type DiffLine } from './logic';
import { diffChecks } from './review';
import {
  addComment, gitCommit, gitCommitStop, gitPush, gitStageFile, gitStageHunk, gitUnstageFile, gitUnstageHunk, loadGit, openDiff, openFile,
  removeComment, restoreRemoved, reviewChanges, setChangesOf, showDiff, useApp, type ChangesScope,
} from './store';
import { DocumentIcon } from './Looks';
import { WrapToggle } from './Thread';
import { Lined, PathName } from './Receipt';
import { Button, cx, DiffText, IconButton, Segmented, Tip, useKept } from './ui';

type Repo = Extract<GitStatus, { repo: true }>;
export type Workspace = { project: string; chat?: string };
export const workspaceKey = (w: Workspace) => `${w.project}:${w.chat ?? ''}`;

// ---------- one diff ----------

const NO_NOTES: DiffComment[] = [];
const lineNumber = (l: DiffLine) => l.next ?? l.prev;
const focusDiffLine = (i: number) => requestAnimationFrame(() => document.getElementById(`cl-${i}`)?.focus());

interface HunkAction {
  label: string;
  disabled: boolean;
  onApply: (patch: string) => void;
}

/** A diff whose lines can take a comment for Gemini: "+" on a line (hover, or Tab into the diff and
 *  move with the arrow keys), type, Enter. The whole diff is one Tab stop, however long it is. The
 *  comments gather in the message box and go with the chat's next message. */
const CommentableDiff = memo(function CommentableDiff({ path, text, hunkAction }: { path: string; text: string; hunkAction?: HunkAction }) {
  const lines = useMemo(() => diffLines(text), [text]);
  const hunkPatches = useMemo(() => {
    const map = new Map<number, string>();
    if (!hunkAction) return map;
    for (const l of lines) {
      if (l.hunk != null) {
        const patch = extractHunkPatch(path, text, l.hunk);
        if (patch) map.set(l.hunk, patch);
      }
    }
    return map;
  }, [path, text, lines, hunkAction]);
  const wrap = useApp(s => s.wrap);
  const mine = useApp(useShallow(s => s.comments.filter(c => ownComment(c, s) && c.path === path)));
  // Each line's comments, by its side of the change and its number there.
  const byLine = useMemo(() => {
    const m = new Map<string, DiffComment[]>();
    for (const c of mine) { const k = `${c.removed ? '-' : '+'}${c.line}`; m.set(k, [...(m.get(k) ?? []), c]); }
    return m;
  }, [mine]);
  const [open, setOpen] = useState<number | null>(null);
  // Roving focus: only one line's "+" is in the Tab order (the last one focused, else the first).
  // Kept in the DOM, not in state, so moving between thousands of lines re-renders nothing.
  const box = useRef<HTMLDivElement>(null);
  const active = useRef(-1);
  const rove = (i: number) => {
    const to = document.getElementById(`cl-${i}`);
    if (!to) return;
    box.current?.querySelectorAll<HTMLElement>('button[data-line][tabindex="0"]').forEach(b => { b.tabIndex = -1; });
    to.tabIndex = 0;
    active.current = i;
  };
  useLayoutEffect(() => {
    if (!document.getElementById(`cl-${active.current}`)) rove(lines.findIndex(l => lineNumber(l) != null));
    else rove(active.current);
  });
  const close = useCallback((i: number) => { setOpen(null); focusDiffLine(i); }, []);
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const from = Number((e.target as HTMLElement).dataset.line ?? NaN);
    if (Number.isNaN(from)) return; // the comment form keeps its own keys
    const numbered = (i: number) => lines[i] && lineNumber(lines[i]) != null;
    let to = -1;
    if (e.key === 'ArrowDown') { for (let i = from + 1; i < lines.length; i++) if (numbered(i)) { to = i; break; } }
    else if (e.key === 'ArrowUp') { for (let i = from - 1; i >= 0; i--) if (numbered(i)) { to = i; break; } }
    else if (e.key === 'Home') to = lines.findIndex(l => lineNumber(l) != null);
    else if (e.key === 'End') to = lines.findLastIndex(l => lineNumber(l) != null);
    else return;
    e.preventDefault();
    if (to >= 0) document.getElementById(`cl-${to}`)?.focus();
  };
  return (
    <div ref={box} className={cx('mono-block max-h-none rounded-none! border-x-0! py-1.5', wrap && 'wrap')} role="group" aria-label={`Diff of ${path}`} aria-describedby="diff-keys"
      onKeyDown={onKeyDown} onFocus={e => { const i = Number((e.target as HTMLElement).dataset.line ?? NaN); if (!Number.isNaN(i)) rove(i); }}>
      <span id="diff-keys" className="sr-only">Up and Down arrows move between lines; Enter adds a comment.</span>
      {lines.map((l, i) => {
        const n = lineNumber(l);
        const hunkPatch = l.hunk != null ? hunkPatches.get(l.hunk) : undefined;
        // Git's own lines about the file say nothing that its row does not.
        if (n == null && l.hunk == null && !/^\\ /.test(l.text)) return null;
        return (
          <DiffRow key={i} l={l} i={i} path={path} wrap={wrap} editing={open === i}
            notes={n == null ? NO_NOTES : byLine.get(`${l.next == null ? '-' : '+'}${n}`) ?? NO_NOTES}
            hunkAction={hunkPatch ? hunkAction : undefined} hunkPatch={hunkPatch}
            onOpen={setOpen} onClose={close} />
        );
      })}
    </div>
  );
});

/** Where a part of a diff starts: "Line 12" and what it sits in, for Git's "@@ -10,4 +12,6 @@ function x". */
function hunkText(text: string): string {
  const m = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@ ?(.*)$/.exec(text);
  return m ? `Line ${m[1]}${m[2] ? `, in ${m[2]}` : ''}` : text;
}

/** One diff line, its comments and (when open) the form for a new one. Memoised: a long diff only
 *  re-renders the lines that change. */
const DiffRow = memo(function DiffRow({ l, i, path, wrap, editing, notes, hunkAction, hunkPatch, onOpen, onClose }: {
  l: DiffLine; i: number; path: string; wrap: boolean; editing: boolean; notes: DiffComment[];
  hunkAction?: HunkAction; hunkPatch?: string;
  onOpen: (i: number) => void; onClose: (i: number) => void;
}) {
  const n = lineNumber(l);
  const name = `${l.next == null ? 'removed ' : ''}line ${n}`;
  return (
    <>
      <div className={cx('group/line flex', wrap ? 'min-w-0' : 'min-w-max', l.kind, l.hunk != null && 'min-h-8 items-center')}>
        <span className="w-11 shrink-0 pr-1.5 text-right text-muted tabular-nums select-none">{n ?? ''}</span>
        {n != null ? (
          // A "+" drawn as text, not an icon: thousands of lines must stay cheap to render.
          <button id={`cl-${i}`} data-line={i} type="button" tabIndex={-1} aria-label={`Comment on ${name}`} aria-describedby={`ct-${i}`}
            onClick={() => onOpen(i)}
            className="mx-0.5 flex size-[18px] shrink-0 items-center justify-center self-center rounded bg-you pb-px font-sans text-sm leading-none font-semibold text-white opacity-0 select-none group-hover/line:opacity-100 focus-visible:opacity-100">
            +
          </button>
        ) : <span className="mx-0.5 w-[18px] shrink-0" />}
        <span id={`ct-${i}`} className={cx('pr-3', l.hunk != null && 'font-sans text-xs', wrap ? 'min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]' : 'whitespace-pre')}>{l.hunk != null ? hunkText(l.text) : <DiffText l={l} />}</span>
        {hunkAction && hunkPatch && (
          <Button className="sticky right-2 mr-2 ml-auto h-6 shrink-0 px-2 font-sans text-xs" disabled={hunkAction.disabled} onClick={() => hunkAction.onApply(hunkPatch)}>{hunkAction.label}</Button>
        )}
      </div>
      {notes.map(c => (
        <div key={c.id} className="sticky left-14 my-1.5 mr-3 ml-14 flex max-w-[560px] items-start gap-2 rounded-lg border border-line-2 bg-surface py-1 pr-1 pl-3 font-sans text-sm whitespace-normal text-text">
          <MessageSquareText size={13} className="mt-1.5 shrink-0 text-muted" />
          <span className="min-w-0 flex-1 py-1 break-words">{c.text}</span>
          <IconButton label="Remove this comment" className="size-7" onClick={() => { removeComment(c.id); focusDiffLine(i); }}><X size={13} /></IconButton>
        </div>
      ))}
      {editing && n != null && <CommentForm name={name} onClose={() => onClose(i)}
        onAdd={text => addComment({ path, line: n, removed: l.next == null, code: l.text, text })} />}
    </>
  );
});

/** The form for one comment. Its own state, so typing never re-renders the diff. */
function CommentForm({ name, onAdd, onClose }: { name: string; onAdd: (text: string) => void; onClose: () => void }) {
  const [note, setNote] = useState('');
  const id = useId();
  const save = () => { if (!note.trim()) return; onAdd(note.trim()); onClose(); };
  return (
    <form className="sticky left-14 my-1.5 mr-3 ml-14 flex max-w-[560px] flex-col gap-2 rounded-xl border border-line-2 bg-surface p-2 font-sans whitespace-normal focus-within:border-control"
      onSubmit={e => { e.preventDefault(); save(); }}>
      <label htmlFor={id} className="sr-only">Comment on {name}</label>
      <textarea id={id} autoFocus rows={2} value={note} onChange={e => setNote(e.target.value)} maxLength={2000}
        onKeyDown={e => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onClose(); }
          else if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); save(); }
        }}
        placeholder="What should Gemini change here?"
        className="resize-none bg-transparent px-1.5 py-1 text-base text-text outline-none placeholder:text-muted" />
      <div className="flex items-center gap-1.5">
        <span className="mr-auto pl-1.5 text-xs text-muted">Goes with your next message</span>
        <Button variant="ghost" className="btn-sm" onClick={onClose}>Cancel</Button>
        <Button type="submit" variant="primary" className="btn-sm" disabled={!note.trim()}>Add comment</Button>
      </div>
    </form>
  );
}

// ---------- the files ----------

const STATUS: Record<string, { icon: typeof FilePen; word: string; tone?: string }> = {
  M: { icon: FilePen, word: 'Changed' }, A: { icon: FilePlus, word: 'New' }, '?': { icon: FilePlus, word: 'New, not in Git yet' }, D: { icon: FileMinus, word: 'Deleted' },
  R: { icon: FileSymlink, word: 'Renamed' }, C: { icon: FilePlus, word: 'Copied' }, T: { icon: FilePen, word: 'Its type changed' }, U: { icon: FileWarning, word: 'Conflict: decide what to keep', tone: 'text-bad' },
};

/** How much of a file is in the next commit. */
type Ticked = 'all' | 'part' | 'none';
interface Item { path: string; add: number; del: number; status?: string; binary?: boolean; files?: number; ticked?: Ticked; show?: Changed }

/** Everything that is not committed, one row a file, however much of it is in the commit already. */
export function uncommittedItems(git: Repo): Item[] {
  const staged = new Set(git.staged?.map(f => f.path)), unstaged = new Set(git.unstaged?.map(f => f.path));
  const byPath = new Map<string, GitFile>();
  for (const f of [...git.uncommitted, ...(git.staged ?? []), ...(git.unstaged ?? [])]) if (!byPath.has(f.path)) byPath.set(f.path, f);
  return [...byPath.values()].map(f => ({
    path: f.path, add: f.added, del: f.removed, status: f.status, binary: f.binary, files: f.files,
    ticked: f.files != null ? undefined : staged.has(f.path) ? (unstaged.has(f.path) ? 'part' : 'all') : 'none',
  }));
}

function Tick({ item, busy, onToggle }: { item: Item; busy: boolean; onToggle: () => void }) {
  const box = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => { if (box.current) box.current.indeterminate = item.ticked === 'part'; }, [item.ticked]);
  const label = item.ticked === 'all' ? 'In the commit' : item.ticked === 'part' ? 'Part of it is in the commit' : 'Put it in the commit';
  return <Tip label={label}><input ref={box} type="checkbox" checked={item.ticked === 'all'} disabled={busy} onChange={onToggle} aria-label={`${item.path} in the commit`} /></Tip>;
}

function FileRow({ item, scope, workspace, text }: { item: Item; scope: ChangesScope; workspace: Workspace; text?: string }) {
  const { diff, busy } = useApp(useShallow(s => ({ diff: s.panelDiff?.path === item.path ? s.panelDiff : null, busy: !!s.gitBusy })));
  const own = diff && (scope === 'uncommitted' ? diff.scope === 'staged' || diff.scope === 'unstaged' || diff.scope === 'uncommitted' : diff.scope === scope) ? diff : null;
  const git = item.status ? STATUS[item.status] ?? STATUS.M : null;
  const Icon = git?.icon ?? FilePen;
  const f = item.show, gone = f?.undone, plain = f && !gone && (f.image || f.made || f.fresh);
  // Many new files under one folder are one line: there is no single file to open or to put in the commit.
  if (item.files != null) {
    return (
      <li className="border-b border-line">
        <Tip label="New folder, not in Git yet"><div tabIndex={0} className="flex h-10 items-center gap-2.5 px-4 text-sm">
          <span className="w-4 shrink-0" /><FilePlus size={14} className="shrink-0 text-muted" aria-hidden="true" />
          <span className="min-w-0 flex-1 truncate">{item.path}</span>
          <span className="shrink-0 text-xs text-muted tabular-nums">{filesText(item.files)}</span>
        </div></Tip>
      </li>
    );
  }
  const open = () => {
    if (plain) return void openFile(item.path);
    if (own) return void openDiff(null);
    if (scope === 'reply' || scope === 'chat') return showDiff(scope, item.path, text ?? '');
    void openDiff(item.path, scope !== 'uncommitted' ? scope : item.ticked === 'all' ? 'staged' : item.ticked ? 'unstaged' : 'uncommitted');
  };
  const toggle = async () => {
    const out = item.ticked === 'all';
    if (await (out ? gitUnstageFile : gitStageFile)(item.path, workspace) && own) void openDiff(item.path, out ? 'unstaged' : 'staged');
  };
  return (
    <li className="border-b border-line">
      <div className={cx('sticky top-0 z-[1] flex h-10 items-center gap-2.5 bg-panel pr-2 pl-4', own && 'border-b border-line')}>
        {item.ticked && <Tick item={item} busy={busy} onToggle={() => void toggle()} />}
        <Tip label={git ? `${git.word}: ${item.path}` : item.path}>
          <button type="button" data-diff={own ? 'open' : ''} aria-expanded={plain ? undefined : !!own} onClick={open} className="group/row flex h-full min-w-0 flex-1 items-center gap-2.5 rounded-md text-left text-sm">
            {plain ? <DocumentIcon path={item.path} className="shrink-0 text-muted" /> : <Icon size={14} className={cx('shrink-0', git?.tone ?? 'text-muted')} aria-hidden="true" />}
            <PathName path={item.path} className="flex-1 group-hover/row:underline decoration-line-2 underline-offset-2" />
            {gone ? <span className="shrink-0 text-xs text-muted">undone</span> : item.binary ? <span className="shrink-0 text-xs text-muted">not text</span>
              : plain ? <span className="shrink-0 text-xs text-muted">{f.image ? mediaLabel(f.path) : documentKind(f.path)?.word}</span>
              : <Lined add={item.add} del={item.del} />}
            {!plain && <ChevronRight size={14} className={cx('shrink-0 text-muted transition-transform', own && 'rotate-90')} aria-hidden="true" />}
          </button>
        </Tip>
        {own && item.status !== 'D' && !gone && <IconButton label="Open the whole file" className="size-7" onClick={() => void openFile(item.path)}><FileText size={14} /></IconButton>}
      </div>
      {own && <DiffBody key={`${own.scope}:${own.path}`} d={own} item={item} />}
    </li>
  );
}

/** One file's diff, under its row. */
function DiffBody({ d, item }: { d: NonNullable<ReturnType<typeof useApp.getState>['panelDiff']>; item: Item }) {
  const busy = useApp(s => !!s.gitBusy);
  const stageable = d.scope === 'staged' || d.scope === 'unstaged';
  const hunkAction = useMemo<HunkAction | undefined>(() => {
    // A patch made from a text that is not exactly the file's would not fit it.
    if (!stageable || d.truncated || d.lossy) return undefined;
    return {
      label: d.scope === 'staged' ? 'Take this part out' : 'Put this part in the commit',
      disabled: busy,
      onApply: patch => void (d.scope === 'staged' ? gitUnstageHunk(d.path, patch, d.workspace) : gitStageHunk(d.path, patch, d.workspace)),
    };
  }, [stageable, d.truncated, d.lossy, d.scope, d.path, d.workspace, busy]);
  const note = 'px-4 py-2.5 text-sm text-muted';
  return (
    <div className="bg-code">
      {item.ticked === 'part' && stageable && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 bg-panel px-4 py-2 text-sm text-text-2">
          Part of this file is in the commit.
          <Segmented<'staged' | 'unstaged'> label="Which part" value={d.scope as 'staged' | 'unstaged'} onChange={s => void openDiff(d.path, s)} items={[{ value: 'unstaged', label: 'Not in it' }, { value: 'staged', label: 'In it' }]} />
        </div>
      )}
      {d.lossy && d.text && <p className={note}>This file is not UTF-8 text, so some characters may look wrong here{stageable ? ', and it can only go into the commit whole' : ''}.</p>}
      {d.text ? <CommentableDiff path={d.path} text={d.text} hunkAction={hunkAction} />
        : <p className={note}>{d.loading ? 'Reading the changes' : d.truncated ? 'This change is too large to show.' : d.scope === 'reply' || d.scope === 'chat' ? 'No text was kept for this change.' : 'No line of its text changed.'}</p>}
      {d.truncated && d.text && <p className={note}>Only the first 512 KB of this change is shown.</p>}
    </div>
  );
}

/** Files Undo or going back deleted (Gemini had created them): their copies stay 30 days. */
function Removed() {
  const { removed, busy } = useApp(useShallow(s => ({ removed: s.removed, busy: !!s.running || s.sending })));
  const [restoring, setRestoring] = useState<string | null>(null);
  if (!removed.length) return null;
  const putBack = async (id: string) => { setRestoring(id); try { await restoreRemoved(id); } finally { setRestoring(null); } };
  return (
    <section className="px-4 py-3.5">
      <h3 className="text-sm font-semibold">Deleted by Undo</h3>
      <p className="mb-1 text-xs text-muted">Copies are kept for 30 days.</p>
      <ul className="flex flex-col">
        {removed.map(r => (
          <li key={r.id} className="flex h-8 items-center gap-2.5 text-sm">
            <FileMinus size={14} className="shrink-0 text-muted" aria-hidden="true" />
            <Tip label={`${slashes(r.path)}, deleted ${ago(r.removed_at, Date.now())}`}><span className="flex min-w-0 flex-1"><PathName path={slashes(r.path)} /></span></Tip>
            <Button variant="ghost" className="btn-sm shrink-0" disabled={busy || restoring !== null} aria-label={`Put back ${slashes(r.path)}`}
              onClick={() => void putBack(r.id)}>{restoring === r.id ? 'Putting back…' : 'Put back'}</Button>
          </li>
        ))}
      </ul>
    </section>
  );
}

const sum = (files: Item[]) => files.filter(f => !f.show?.undone).reduce((a, f) => ({ add: a.add + f.add, del: a.del + f.del }), { add: 0, del: 0 });
const gitItems = (files: GitFile[]): Item[] => files.map(f => ({ path: f.path, add: f.added, del: f.removed, status: f.status, binary: f.binary, files: f.files }));

export function Changes({ workspace }: { workspace: Workspace }) {
  const { git, messages, of, chat, reviewBusy, conn, busy, live } = useApp(useShallow(s => ({
    git: s.git?.repo ? s.git : null, messages: s.messages, of: s.changesOf, chat: s.chat, reviewBusy: s.reviewBusy, conn: s.conn, busy: !!s.gitBusy,
    live: s.running === s.chat && s.live ? s.live.tools : undefined,
  })));
  const reply = of.reply ? messages.find(m => m.id === of.reply) : undefined;
  const scopes: { value: ChangesScope; label: string }[] = [
    ...(reply ? [{ value: 'reply' as const, label: 'This reply' }] : []),
    ...(git ? [{ value: 'uncommitted' as const, label: 'Not committed' }] : []),
    ...(git?.vs_base && git.base ? [{ value: 'base' as const, label: `Against ${git.base}` }] : []),
    ...(chat ? [{ value: 'chat' as const, label: 'This chat' }] : []),
  ];
  const scope = (scopes.find(s => s.value === of.scope) ?? scopes[0])?.value;
  const items = useMemo<Item[]>(() => {
    if (scope === 'uncommitted' && git) return uncommittedItems(git);
    if (scope === 'base' && git?.vs_base) return gitItems(git.vs_base.files);
    const files = scope === 'reply' ? (reply ? replyFiles(reply) : []) : scope === 'chat' ? changedFiles(messages, live) : [];
    return files.map(f => ({ path: f.path, add: f.add, del: f.del, show: f }));
  }, [scope, git, messages, reply, live]);
  const textOf = (path: string) => (scope === 'reply' ? reply && replyDiff(reply, path) : scope === 'chat' ? chatDiff(messages, path) : undefined);
  const total = sum(items), n = items.reduce((a, f) => a + (f.files ?? 1), 0);
  const list = useRef<HTMLDivElement>(null);
  const opened = useApp(s => s.panelDiff && `${s.panelDiff.scope}:${s.panelDiff.path}`);
  // Opened from elsewhere, or after a long one above it closed: the file's own row is in view.
  useLayoutEffect(() => { if (opened) list.current?.querySelector('[data-diff="open"]')?.closest('li')?.scrollIntoView({ block: 'nearest' }); }, [opened]);
  return (
    <>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 border-b border-line px-3 py-2">
        {scopes.length === 1 ? <span className="px-1 text-sm font-medium">{scope === 'chat' ? 'Changed in this chat' : 'Not committed'}</span> : scopes.length > 0 && <Segmented<ChangesScope> label="Which changes" value={scope!} onChange={s => { void openDiff(null); setChangesOf(s); }} items={scopes} />}
        <span className="ml-auto flex items-center gap-0.5">
          <WrapToggle className="size-[30px]" />
          {git && <IconButton label="Read Git again" onClick={() => void loadGit()}><RefreshCw size={14} /></IconButton>}
        </span>
      </div>
      <div ref={list} data-panel-lists className="relative min-h-0 flex-1 overflow-y-auto overscroll-contain">
        {items.length > 0 ? <>
          <div className="flex min-h-11 items-center gap-2 border-b border-line py-1 pr-3 pl-4 text-sm">
            <span className="tabular-nums">{filesText(n)}</span><Lined add={total.add} del={total.del} />
            {(scope === 'uncommitted' || scope === 'base') && (
              <Tip label="Gemini reads these changes in a new chat, in Plan mode, and lists what it would fix">
                <Button className="btn-sm ml-auto" disabled={reviewBusy || conn !== 'connected'} onClick={() => void reviewChanges(scope)}><FileSearch2 size={13} aria-hidden="true" />{reviewBusy ? 'Getting ready…' : 'Let Gemini review them'}</Button>
              </Tip>
            )}
          </div>
          <ul aria-label="Changed files" aria-busy={busy || undefined}>{items.map(f => <FileRow key={f.path} item={f} scope={scope!} workspace={workspace} text={textOf(f.path)} />)}</ul>
        </> : (
          <p className="px-4 py-3.5 text-sm text-muted">{scope === 'uncommitted' ? 'Everything is committed.' : scope === 'base' ? `Nothing differs from ${git?.base}.` : 'Gemini has not changed a file in this chat.'}</p>
        )}
        <Removed />
      </div>
      {git ? (scope === 'uncommitted' || scope === 'base' ? <CommitBox key={workspaceKey(workspace)} git={git} workspace={workspace} />
        : <div className="border-t border-line px-4 py-3"><BranchRow git={git} /></div>) : <GitTrouble className="border-t border-line px-4 py-3" />}
    </>
  );
}

// ---------- commit and push ----------

const EMPTY_CHECKS: CheckSummary[] = [];
const EMPTY_BASELINE: Record<string, CheckState> = {};

/** Something committed that the remote does not have yet: ahead of its upstream, or no upstream at all. */
const unpushedOf = (git: Repo) => !!git.branch && (git.upstream ? git.ahead > 0 : !!git.base && git.branch !== git.base);

/** The branch and how it stands, with the way to commit or push it. */
export function BranchRow({ git, extra }: { git: Repo; extra?: ReactNode }) {
  const branch = gitBranchLine(git), n = fileCount(git.uncommitted), push = unpushedOf(git);
  return (
    <div className="flex min-w-0 items-center gap-2.5 text-sm">
      <GitBranch size={14} className="shrink-0 text-muted" aria-hidden="true" />
      <Tip label={branch.title}><span className="min-w-0 flex-1">
        <span className="block truncate font-medium text-text">{branch.name}</span>
        <span className="block truncate text-xs text-muted">{[n ? `${filesText(n)} not committed` : 'Everything committed', branch.state].filter(Boolean).join(', ')}</span>
      </span></Tip>
      {extra}
      {(n > 0 || push) && <Button className="btn-sm shrink-0" onClick={() => setChangesOf('uncommitted', undefined, true)}>{n > 0 ? 'Commit…' : 'Push…'}</Button>}
    </div>
  );
}

/** When Git could not be read: why, and another try. Without this line the project would look as if it had no Git. */
export function GitTrouble({ className }: { className?: string }) {
  const error = useApp(s => (s.projects.find(p => p.id === s.project)?.plain ? '' : s.gitError));
  if (!error) return null;
  return (
    <section aria-label="Git" className={cx('flex items-start gap-2.5 text-sm text-text-2', className)}>
      <GitBranch size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />
      <p role="status" className="line-clamp-4 min-w-0 flex-1 [overflow-wrap:anywhere]">{gitTrouble(error)}</p>
      <Button className="btn-sm -my-1 shrink-0" onClick={() => void loadGit()}>Try again</Button>
    </section>
  );
}

const SLOW = 'Still committing. Hooks or signing can take a while.';

function CommitBox({ git, workspace }: { git: Repo; workspace: Workspace }) {
  const { busy, suggest, checks, baseline } = useApp(useShallow(s => ({
    busy: s.gitBusy, suggest: s.gitSuggest,
    checks: s.checks ?? EMPTY_CHECKS, baseline: (s.project ? s.checkBaselines[s.project] : undefined) ?? EMPTY_BASELINE,
  })));
  const [message, setMessage] = useKept(`commit:${workspaceKey(workspace)}`, '');
  const [confirm, setConfirm] = useState<null | 'commit-push' | 'push'>(null);
  // A commit that is not done at once runs hooks (tests, a formatter) or waits to be signed: it can be stopped.
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (busy !== 'commit') return setSlow(false);
    const id = setTimeout(() => setSlow(true), 1000);
    return () => clearTimeout(id);
  }, [busy]);
  const ticked = git.staged?.length ?? 0, all = fileCount(git.uncommitted);
  const changes = all > 0 || ticked > 0 || !!git.unstaged?.length;
  const regressed = diffChecks(checks, baseline).filter(d => d.regressed);
  const target = git.upstream ?? (git.branch ? `origin/${git.branch}` : null);
  const branch = gitBranchLine(git);
  // The core's suggestion names everything that changed; with files ticked, only those go in.
  const words = ticked ? commitWords(git.staged!) : suggest;
  const what = ticked ? filesText(ticked) : all === 1 ? '1 file' : `all ${filesText(all)}`;
  // The question is about what it names: with another branch, commit or set of files it is asked again.
  useEffect(() => setConfirm(null), [git.branch, git.commit, target, what]);
  const run = async (op: 'commit' | 'commit-push' | 'push') => {
    const ok = op === 'push' ? await gitPush(workspace) : await gitCommit(message.trim() || words, op === 'commit-push', ticked > 0, workspace);
    if (ok) { setMessage(now => (now === message ? '' : now)); setConfirm(null); }
  };
  const stop = <Button className="btn-sm" onClick={() => void gitCommitStop()}><Square size={11} aria-hidden="true" />Stop</Button>;
  return (
    <section aria-label="Git" className="flex flex-col gap-2 border-t border-line px-4 pt-2.5 pb-3.5 text-sm">
      <Tip label={branch.title}><p className="flex min-w-0 items-center gap-2 text-text-2">
        <GitBranch size={14} className="shrink-0 text-muted" aria-hidden="true" /><span className="min-w-0 truncate font-medium text-text">{branch.name}</span>
        {branch.state && <span className="shrink-0 text-xs text-muted">{branch.state}</span>}
      </p></Tip>
      {!!git.filters_off?.length && (
        <p className="text-xs text-muted [overflow-wrap:anywhere]">
          {git.filters_off.length === 1 ? "This repository's own Git filter does" : "This repository's own Git filters do"} not run here ({git.filters_off.slice(0, 3).join(', ')}{git.filters_off.length > 3 ? ` and ${git.filters_off.length - 3} more` : ''}), so files that use {git.filters_off.length === 1 ? 'it' : 'them'} may show as changed.
        </p>
      )}
      {regressed.length > 0 && <p className="text-bad">{regressed.length === 1 ? `The check ${regressed[0].name} fails since these changes.` : `${regressed.length} checks fail since these changes: ${regressed.map(r => r.name).join(', ')}.`}</p>}
      {confirm ? (
        <div className="ask rounded-xl border px-3.5 py-3">
          <p>{confirm === 'commit-push' ? `Commit ${what} and push` : 'Push'}{' '}<span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{git.branch}</span> to <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{target}</span>?</p>
          {slow && <p role="status" className="mt-1 text-xs text-muted">{SLOW}</p>}
          <div className="mt-2.5 flex gap-1.5">
            <Button variant="you" className="btn-sm" disabled={!!busy} onClick={() => void run(confirm)}>{busy === 'push' ? 'Pushing…' : busy === 'commit' ? 'Committing…' : 'Push'}</Button>
            {slow ? stop : <Button variant="ghost" className="btn-sm" disabled={!!busy} onClick={() => setConfirm(null)}>Cancel</Button>}
          </div>
        </div>
      ) : changes ? (
        <>
          <label htmlFor="commit-message" className="sr-only">Commit message</label>
          <textarea id="commit-message" rows={2} value={message} onChange={e => setMessage(e.target.value)} maxLength={4000} placeholder={words || 'Commit message'}
            className="resize-none rounded-lg border border-line-2 bg-surface px-3 py-2 text-text outline-none placeholder:text-muted focus:border-control" />
          <div className="flex flex-wrap items-center gap-1.5">
            {/* Commit is the main action; pushing reaches other people, so it is the quieter button and asks first. */}
            <Button variant="primary" className="btn-sm" disabled={!!busy || !(message.trim() || words)} onClick={() => void run('commit')}>{busy === 'commit' ? 'Committing…' : `Commit ${what}`}</Button>
            {slow ? stop : <Button className="btn-sm" disabled={!!busy || !(message.trim() || words) || !git.branch} onClick={() => setConfirm('commit-push')}>Commit and push…</Button>}
          </div>
          <p role={slow ? 'status' : undefined} className="text-xs text-muted">{slow ? SLOW : ticked ? 'Only what is ticked goes into the commit.' : 'Nothing is ticked, so everything goes in, new files too.'}</p>
        </>
      ) : unpushedOf(git) ? <Button className="btn-sm self-start" disabled={!!busy} onClick={() => setConfirm('push')}>{git.upstream ? `Push ${git.ahead} ${git.ahead === 1 ? 'commit' : 'commits'}…` : 'Push this branch…'}</Button> : null}
    </section>
  );
}
