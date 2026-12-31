// The panel on the right: Overview (the plan, subagents, what changed, the pull request), Changes (Changes.tsx) and
// Files. A subagent, a whole file, a command's output or a check result opens in it, over the tab it came from.
// Commands and checks have no list here: each is a step in the conversation.
import { Fragment, lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ArrowLeft, ArrowUp, AtSign, ChevronRight, Clock, CornerDownRight, ExternalLink, FileText, Folder, FolderOpen, GitBranchPlus, PanelRight, Play, Plus, Search, Square, X } from 'lucide-react';
import type { AgentInfo, AgentStatus, CheckResult, CheckSummary, CommandSummary, ContextFolder, DirEntry, Message, ToolEvent } from './tauri';
import {
  resetTime, ago, changedFiles, chatDiff, chatRoot, checkView, cleanOutput, COLUMNS, commandFolder, commandLimit, commandLine, commandState, documentKind, elapsed, enterSends, fileCount, fileSize, filesText,
  findChat, forYou, waitText, mediaLabel, oneReply, outputParts, PLAIN, planState, STOPPED_BY_USER, threadGroups, threadState, type CheckTone,
} from './logic';
import { PauseAction, usePause } from './QueuePause';
import {
  activeWorktreeChat, addContextFolder, editQueued, findFiles, goOnAgent, listDir, loadChecks, loadGit, MAX_CONTEXT_FOLDERS, mentionInDraft, openAgent, openCheck, openCommand,
  openContextFolder, openFile, openOutside, openProjectFolder, openSettings, openWorktreeCreate, openWorktreeHandoff, pauseAgents, removeContextFolder, writeContextFolder, selectChat, selectProject,
  setChangesOf, setPanelOpen, setPanelTab, showDiff, showNotice, stopAgents, stopCommand, unwriteToAgent, useApp, wideView, writeToAgent, type PanelTab, worksIn,
} from './store';
import { BranchRow, Changes, CommentableDiff, GitTrouble, workspaceKey, type Workspace } from './Changes';
import { Bar } from './Chrome';
import { documentView } from './Document';
import { DocumentIcon } from './Looks';
import { Lined, PathName } from './Receipt';
import { CopyRow, goesOn, PullRows, ThreadIcon, ThreadRow, useAsking } from './Threads';
import { GeminiTurn, PlanList, WrapToggle } from './Thread';
import { MoveButtons, useQueueMove } from './Input';
import { Button, IconButton, IfDeveloper, cx, onTabKeys, Safe, StatusMark, Tip, type Status } from './ui';

const HarnessSection = lazy(() => import('./HarnessViews').then(m => ({ default: m.HarnessSection })));
const HarnessView = lazy(() => import('./HarnessViews').then(m => ({ default: m.HarnessView })));
const PullRequestSection = lazy(() => import('./PullRequest').then(m => ({ default: m.PullRequestSection })));

const ACTIVE: AgentStatus[] = ['queued', 'running', 'stopping'];

/** One section of a tab: what it is, how far it is, and what it holds. A section with nothing to show is not there. */
function Section({ title, count, action, children }: { title: string; count?: ReactNode; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="border-t border-line px-4 pt-3.5 pb-4 first:border-t-0">
      <h2 className="mb-1.5 flex min-h-6 items-center gap-2 text-sm font-semibold">
        <span className="min-w-0 flex-1 truncate">{title}</span>
        {count && <span className="shrink-0 text-xs font-normal text-muted tabular-nums">{count}</span>}
        {action}
      </h2>
      {children}
    </section>
  );
}

/** So many finished ones that the user has seen show at first, the newest. */
const SHOWN_DONE = 3;

function Agents() {
  const agents = useApp(s => s.agents);
  const asking = useAsking();
  const [all, setAll] = useState(false);
  if (!agents.length) return null;
  const groups = threadGroups(agents, asking);
  const active = agents.filter(a => ACTIVE.includes(a.status)).length;
  const paused = agents.some(a => a.paused);
  return (
    <Section title="Subagents"
      action={(active > 0 || paused) && (
        <span className="-mr-2 flex items-center">
          {paused ? <Button className="btn-sm" onClick={() => void pauseAgents(false)}><Play size={12} aria-hidden="true" />Continue</Button>
            : <Tip label="Each one finishes the step it is in, and other chats can work meanwhile. Continue takes them all up again."><Button variant="ghost" className="btn-sm" onClick={() => void pauseAgents(true)}>Pause</Button></Tip>}
          <Button variant="ghost" className="btn-sm" onClick={() => void stopAgents(null)}>{agents.length > 1 ? 'Stop all' : 'Stop'}</Button>
        </span>
      )}>
      {groups.map(g => {
        // What is done and seen makes way for the rest.
        const folded = g.title === 'Done' && !all && groups.length > 1 && g.agents.length > SHOWN_DONE;
        const id = `subagents-${g.title.replace(/ /g, '-').toLowerCase()}`;
        return (
          <div key={g.title} className="mt-1.5 first:mt-0">
            <h3 id={id} className={cx('text-xs font-medium', g.title === 'Needs you' ? 'text-accent' : 'text-muted')}>{g.title} <span className="font-normal tabular-nums">{g.agents.length}</span></h3>
            <ul aria-labelledby={id} className="-mx-4 flex flex-col">
              {(folded ? g.agents.slice(-SHOWN_DONE) : g.agents).map(a => <li key={a.handle}><ThreadRow a={a} asks={asking.includes(a.handle)} /></li>)}
            </ul>
            {folded && <button type="button" onClick={() => setAll(true)} className="btn btn-ghost btn-sm -ml-2.5">Show {g.agents.length - SHOWN_DONE} more</button>}
          </div>
        );
      })}
    </Section>
  );
}

/** Messages waiting across all chats, in the order they go out; a click opens the chat. Hidden when empty. */
function UpNext() {
  const { queue, chat, projects, waits } = useApp(useShallow(s => ({ queue: s.queue, chat: s.chat, projects: s.projects, waits: waitText(s.queue, null) })));
  const here = useApp(s => s.project);
  const mover = useQueueMove(false);
  const paused = usePause();
  // Only this chat's messages wait: the list above the message box already shows them (and why the
  // queue is paused or held), so the panel stays quiet (2026-12-14).
  if (!queue?.items.length || queue.items.every(q => q.chat === chat)) return null;
  const n = queue.items.length;
  return (
    <Section title="Up next" count={`${n} ${n === 1 ? 'message' : 'messages'}`}>
      {waits && (
        <p data-held className="mb-1.5 flex items-start gap-2.5 text-sm text-text-2"><Clock size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />{waits}.</p>
      )}
      {paused && (
        <div className="mb-1.5 flex items-start gap-2.5 text-sm text-text-2">
          <StatusMark status="hold" className="mt-px" />
          <span className="min-w-0 flex-1">Paused. {paused.why}</span>
          <PauseAction pause={paused} />
        </div>
      )}
      <ol className="-mx-2 flex flex-col">
        {queue.items.map(q => {
          const other = q.project === here ? null : q.project === PLAIN ? 'Without a project' : projects.find(p => p.id === q.project)?.name;
          const files = q.attachment_names.length;
          // A first message titles its new chat: say "New chat" rather than repeat it.
          const title = !q.title || q.preview.startsWith(q.title.replace(/…$/, '')) ? 'New chat' : q.title;
          return (
            <li key={q.id} data-queue-id={q.id} onKeyDown={mover.onKeyDown(q)} className="group flex items-center">
              <button type="button" data-qf="row" aria-current={q.chat === chat ? 'true' : undefined} onClick={() => { selectProject(q.project); void selectChat(q.chat); }}
                className="flex min-w-0 flex-1 items-start gap-2.5 rounded-lg px-2 py-1.5 text-left hover:bg-fill">
                <span className="w-4 shrink-0 pt-px text-center text-xs text-muted tabular-nums">{q.position}</span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm">{q.preview || (files ? q.attachment_names.join(', ') : q.kind === 'media' ? 'Files Gemini asked to see' : 'Message')}</span>
                  <span className="block truncate text-xs text-muted">
                    {other && <>{other} / </>}{title}{queue.unclear?.includes(q.chat) && ', waits for you there'}{files > 0 && q.preview ? `, ${files} ${files === 1 ? 'file' : 'files'}` : ''}
                  </span>
                </span>
              </button>
              <span className="hidden shrink-0 group-focus-within:flex group-hover:flex">
                <MoveButtons k={q} mover={mover} className="icon-btn size-7" />
                <IconButton label="Remove from the queue" tipSide="left" data-qf="remove" className="size-7"
                  onClick={() => void editQueued(q.id, null, q.chat)}><X size={13} /></IconButton>
              </span>
            </li>
          );
        })}
      </ol>
      {mover.status}
    </Section>
  );
}

/** A clock that ticks once a second while `on`. */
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

const COMMAND_MARK = { run: 'work', ok: 'ok', bad: 'bad', muted: 'hold' } as const;

/** How long a command has run so far ("for 12s"), or ran ("in 3s" when it succeeded, else "after 3s"). */
function commandTime(c: CommandSummary, now: number): string {
  if (c.ended_at == null) return `for ${elapsed(now - c.started_at)}`;
  const ms = c.ended_at - c.started_at;
  return `${commandState(c).tone === 'ok' ? 'in' : 'after'} ${ms < 1000 ? 'under 1s' : elapsed(ms)}`;
}

const CHECK_MARK: Record<CheckTone, Status> = { ok: 'ok', bad: 'bad', muted: 'hold', stale: 'hold' };

/** The steps of the reply the open chat runs, null when it runs none. Not the text it writes, which
 *  changes many times a second: what lists its steps must not be drawn again for that. */
const useLiveTools = () => useApp(s => (s.running === s.chat && s.live ? s.live.tools : null));
const NO_TOOLS: ToolEvent[] = [];

function Plan() {
  const messages = useApp(s => s.messages);
  const live = useLiveTools();
  const state = planState(messages, live ?? NO_TOOLS, !!live);
  const goesOn = useApp(s => (s.chat && s.wakes[s.chat]?.limit ? s.queue?.held_until ?? 0 : null));
  const plan = state?.plan ?? null;
  const done = plan?.filter(p => p.status === 'completed').length ?? 0;
  if (!plan) return null;
  // The reply that wrote this plan has ended, well or not: nothing is running, so say where it stopped.
  const note = state?.earlier ? 'From an earlier reply.' : !state?.ended || done === plan.length ? ''
    : goesOn != null ? `Goes on by itself ${goesOn ? resetTime(goesOn) : 'when the usage limit resets'}.`
    : messages.findLast(m => m.role === 'gemini')?.error === STOPPED_BY_USER ? 'You stopped the reply before every step was done.' : 'The reply ended before Gemini ticked off every step.';
  return (
    <Section title="Plan" count={done === plan.length ? 'Done' : `${done} of ${plan.length}`}>
      {note && <p className="mb-1.5 text-xs text-muted">{note}</p>}
      <PlanList plan={plan} live={!!live && !state?.earlier} />
    </Section>
  );
}

/** So many changed files show in the overview; the rest is in Changes. */
const SHOWN_FILES = 6;

/** What this chat changed, and how the branch stands. Everything else about it is in the Changes tab. */
function ChangesSection({ workspace }: { workspace: Workspace }) {
  const { messages, git, wt, running, plain } = useApp(useShallow(s => {
    const c = findChat(s, s.chat);
    return { messages: s.messages, git: s.git?.repo ? s.git : null, wt: c && c.project === s.project ? c.worktree ?? null : null, running: worksIn(s, c?.id), plain: s.project === PLAIN };
  }));
  const live = useLiveTools() ?? NO_TOOLS;
  const files = useMemo(() => changedFiles(messages, live), [messages, live]);
  if (!files.length && !git) return null;
  const total = files.reduce((a, f) => ({ add: a.add + f.add, del: a.del + f.del }), { add: 0, del: 0 });
  const shown = files.length > SHOWN_FILES + 1 ? files.slice(0, SHOWN_FILES) : files;
  return (
    <Section title={files.length ? 'Changed in this chat' : 'Git'} count={files.length ? <span className="flex items-center gap-2">{filesText(files.length)}{files.length > 1 && <Lined add={total.add} del={total.del} />}</span> : undefined}>
      {files.length > 0 && (
        <ul aria-label="Changed files" className="-mx-2 mb-1.5 flex flex-col">
          {shown.map(f => (
            <li key={f.path}>
              <Tip label={f.path}>
                <button type="button" className="flex h-[30px] w-full min-w-0 items-center gap-2.5 rounded-lg px-2 text-left text-sm hover:bg-fill"
                  onClick={() => (f.image || f.made || f.fresh ? void openFile(f.path) : showDiff('chat', f.path, chatDiff(messages, f.path)))}>
                  <DocumentIcon path={f.path} className="shrink-0 text-muted" />
                  <PathName path={f.path} className="flex-1" />
                  {f.image || f.made ? <span className="shrink-0 text-xs text-muted">{f.image ? mediaLabel(f.path) : documentKind(f.path)?.word}</span> : <Lined add={f.add} del={f.del} />}
                </button>
              </Tip>
            </li>
          ))}
          {shown.length < files.length && <li><Button variant="ghost" className="btn-sm" onClick={() => setChangesOf('chat', undefined, true)}>Show all {files.length}</Button></li>}
        </ul>
      )}
      {git && <BranchRow git={git} extra={!wt && !plain && <IconButton label="New chat in a copy of the project (worktree)" tipSide="left" className="size-7" onClick={() => openWorktreeCreate(workspace.project)}><GitBranchPlus size={14} aria-hidden="true" /></IconButton>} />}
      {wt && workspace.chat && (
        <div className="mt-2.5 flex items-start gap-2.5 text-sm text-text-2">
          <GitBranchPlus size={14} className="mt-1.5 shrink-0 text-muted" aria-hidden="true" />
          <span className="min-w-0 flex-1 py-1">This chat works in its own copy of the project, so your files stay as they are.</span>
          <Button className="btn-sm shrink-0" disabled={running} onClick={() => openWorktreeHandoff(workspace.chat!)}>Bring it back…</Button>
        </div>
      )}
    </Section>
  );
}

// How the lists stood in each workspace, for this run: a look at a file or at Settings takes them off the
// screen, and coming back finds the same open folders and place.
const scrolled = new Map<string, number>();
/** The open folders by path ('' is the whole list), each with what was last read in it. */
type OpenFolders = Map<string, { entries: DirEntry[]; truncated: boolean } | null>;
const openFolders = new Map<string, OpenFolders>();
const foldersOf = (place: string) => { let m = openFolders.get(place); if (!m) openFolders.set(place, m = new Map()); return m; };

/** One folder level, read each time it is opened (what was read last shows meanwhile). */
function Dir({ path, depth, folders }: { path: string; depth: number; folders: OpenFolders }) {
  const [entries, setEntries] = useState<DirEntry[] | null>(() => folders.get(path)?.entries ?? null);
  const [truncated, setTruncated] = useState(() => folders.get(path)?.truncated ?? false);
  useEffect(() => {
    let stale = false;
    listDir(path).then(r => { if (!stale) { folders.set(path, r); setEntries(r.entries); setTruncated(r.truncated); } }, e => { if (!stale) { setEntries([]); showNotice(String(e)); } });
    return () => { stale = true; };
  }, [path, folders]);
  if (!entries) return <p className="py-1 text-xs text-muted" style={{ paddingLeft: depth * 16 + 40 }}>Reading</p>;
  return (
    <ul>
      {entries.map(e => <Entry key={e.name} e={e} path={path ? `${path}/${e.name}` : e.name} depth={depth} folders={folders} />)}
      {truncated && <li className="py-1 text-xs text-muted" style={{ paddingLeft: depth * 16 + 40 }}>More files are not listed</li>}
      {!entries.length && <li className="py-1 text-xs text-muted" style={{ paddingLeft: depth * 16 + 40 }}>Empty</li>}
    </ul>
  );
}

function Entry({ e, path, depth, folders }: { e: DirEntry; path: string; depth: number; folders: OpenFolders }) {
  const [open, setOpen] = useState(() => folders.has(path));
  const toggle = () => { if (open) folders.delete(path); else folders.set(path, null); setOpen(!open); };
  const row = cx('flex h-[30px] w-full items-center gap-2 pr-4 text-left text-sm hover:bg-fill', e.dimmed && 'text-muted');
  const pad = { paddingLeft: depth * 16 + 16 };
  if (e.dir) {
    return (
      <li>
        <Tip label={e.dimmed ? `${path} (ignored by Git)` : path}><button type="button" aria-expanded={open} onClick={toggle} className={row} style={pad}>
          <ChevronRight size={14} className={cx('shrink-0 text-muted transition-transform', open && 'rotate-90')} />
          <Folder size={14} className="shrink-0 text-muted" />
          <span className="min-w-0 truncate">{e.name}</span>
        </button></Tip>
        {open && <Dir path={path} depth={depth + 1} folders={folders} />}
      </li>
    );
  }
  return (
    <li className="group flex items-center">
      <Tip label={e.dimmed ? `${path} (ignored by Git)` : path}><button type="button" onClick={() => void openFile(path)} className={row} style={{ paddingLeft: depth * 16 + 38 }}>
        <FileText size={14} className="shrink-0 text-muted" />
        <span className="min-w-0 truncate">{e.name}</span>
        <span className="ml-auto shrink-0 pl-2 text-xs text-muted tabular-nums group-focus-within:hidden group-hover:hidden">{fileSize(e.size)}</span>
      </button></Tip>
      <Tip label={"Mention in the message (Gemini gets the path)"}><button type="button" aria-label={`Mention ${path}`} onClick={() => mentionInDraft(path)}
        className="icon-btn mr-2 -ml-9 hidden size-7 group-focus-within:flex group-hover:flex"><AtSign size={13} /></button></Tip>
    </li>
  );
}

/** The project's (or the chat's own copy's) files: found by name, or read one folder at a time when opened. */
function FilesTab({ workspace }: { workspace: Workspace }) {
  const place = workspaceKey(workspace);
  const p = useApp(s => s.projects.find(x => x.id === s.project));
  const path = useApp(s => chatRoot(p, findChat(s, s.chat)));
  const [query, setQuery] = useState('');
  const [found, setFound] = useState<string[] | null>(null);
  const q = query.trim();
  useEffect(() => {
    if (!q) return setFound(null);
    let stale = false;
    const id = setTimeout(() => void findFiles(q).then(r => { if (!stale) setFound(r); }), 90);
    return () => { stale = true; clearTimeout(id); };
  }, [q]);
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (list.current) list.current.scrollTop = scrolled.get(place) ?? 0; }, [place]);
  // A new chat without a project has no folder until its first message.
  if (!p || (p.plain && !workspace.chat)) return <Nothing icon={<Folder size={18} />} title="No files yet">A chat without a project gets a folder of its own with its first message. Files it makes stay there.</Nothing>;
  return (
    <>
      <div className="flex items-center gap-2 border-b border-line py-1.5 pr-2 pl-4">
        <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
        <input type="search" value={query} onChange={e => setQuery(e.target.value)} aria-label="Find a file" placeholder="Find a file" spellCheck={false}
          className="h-[30px] min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted" />
        <IconButton label={`Show in File Explorer${path ? `: ${path}` : ''}`} tipSide="left" onClick={() => void openProjectFolder(p.id, workspace.chat)}><FolderOpen size={15} /></IconButton>
      </div>
      <div ref={list} data-panel-lists onScroll={e => scrolled.set(place, e.currentTarget.scrollTop)} className="min-h-0 flex-1 overflow-y-auto overscroll-contain relative">
        <div className="py-1.5">
          {!q || !found ? <Dir key={place} path="" depth={0} folders={foldersOf(place)} /> : !found.length ? <p role="status" className="px-4 py-2 text-sm text-muted">No file is called that.</p> : (
            <ul aria-label="Files found">
              {found.map(f => <li key={f}><button type="button" onClick={() => void openFile(f)} className="flex h-[30px] w-full items-center gap-2.5 px-4 text-left text-sm hover:bg-fill"><FileText size={14} className="shrink-0 text-muted" /><PathName path={f} className="flex-1" /></button></li>)}
            </ul>
          )}
        </div>
        <Safe what="other folders"><OtherFolders /></Safe>
      </div>
    </>
  );
}

/** A tab with nothing in it yet: what it will hold. */
const Nothing = ({ icon, title, children, className }: { icon: ReactNode; title: string; children: ReactNode; className?: string }) => (
  <div className={cx('m-auto flex max-w-[280px] flex-col items-center gap-1 px-4 py-10 text-center text-sm text-muted', className)}>
    <span className="mb-1.5 text-muted" aria-hidden="true">{icon}</span><p className="font-medium text-text">{title}</p><p>{children}</p>
  </div>
);

const EMPTY_CONTEXT_FOLDERS: ContextFolder[] = [];

/** Folders outside the project: Gemini reads them, and changes those the user opens for that. */
function OtherFolders() {
  const { projectId, folders } = useApp(useShallow(s => {
    const p = s.projects.find(x => x.id === s.project);
    // They belong to a project; chats without one have none.
    return { projectId: p && !p.plain ? p.id : null, folders: p?.context_folders ?? EMPTY_CONTEXT_FOLDERS };
  }));
  if (!projectId) return null;
  return (
    <section className="border-t border-line px-4 pt-3.5 pb-4">
      <h2 className="mb-1.5 flex min-h-6 items-center gap-2 text-sm font-semibold">
        <span className="min-w-0 flex-1">Other folders</span>
        {folders.length < MAX_CONTEXT_FOLDERS && <Button variant="ghost" className="btn-sm -mr-2" onClick={() => void addContextFolder(projectId)}><Plus size={13} aria-hidden="true" />Add</Button>}
      </h2>
      {!folders.length ? <p className="text-sm text-muted">Shared code or documents outside this project. Gemini only reads them, until you allow changes.</p> : (
        <ul className="-mx-2 flex flex-col">
          {folders.map(f => (
            <li key={f.id} className="group flex h-8 items-center gap-2.5 rounded-lg pr-0.5 pl-2 text-sm hover:bg-fill">
              <Folder size={14} className="shrink-0 text-muted" aria-hidden="true" />
              <Tip label={f.path}><span className="min-w-0 flex-1 truncate">{f.name}</span></Tip>
              <IconButton label={`Open ${f.name} in File Explorer`} tipSide="left" className="size-7 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100"
                onClick={() => void openContextFolder(projectId, f.id)}><FolderOpen size={13} aria-hidden="true" /></IconButton>
              <IconButton label={`Remove ${f.name}`} tipSide="left" className="size-7 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100 hover:text-bad"
                onClick={() => void removeContextFolder(projectId, f.id)}><X size={13} aria-hidden="true" /></IconButton>
              <Tip label={f.write ? 'Gemini may change files and run commands here, and asks as it does in the project. Click for read only.' : 'Gemini only reads here. Click to let it change files and run commands too.'}>
                <button type="button" aria-pressed={!!f.write} aria-label={`Gemini may change ${f.name}`} onClick={() => void writeContextFolder(projectId, f.id, !f.write)}
                  className={cx('shrink-0 rounded-md px-1.5 py-0.5 text-xs hover:underline', f.write ? 'font-medium text-text' : 'text-muted')}>{f.write ? 'May change' : 'Read only'}</button>
              </Tip>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** The bar of what is open over a tab, with the way back to it. */
function ViewBar({ onBack, back = 'Back', children }: { onBack: () => void; back?: string; children: ReactNode }) {
  return (
    <div className="flex min-h-11 items-center gap-2 border-b border-line py-1.5 pr-2.5 pl-2 text-sm">
      <IconButton data-back label={back} tipSide="bottom" onClick={onBack}><ArrowLeft size={16} /></IconButton>
      {children}
    </div>
  );
}

/** A project file, read-only, in the widened panel. */
function FileView({ f }: { f: NonNullable<ReturnType<typeof useApp.getState>['panelFile']> }) {
  // Opened at a line (from a check's output): that line is marked and scrolled into view.
  const at = !!f.line && !f.loading && f.line <= f.text.split('\n').length;
  // A line asked for is a line of the text. Otherwise the file shows as what it is, with its text at hand.
  const [source, setSource] = useState(false);
  const view = f.loading || f.line ? null : documentView(f.path, f);
  const shown = source ? null : view;
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ViewBar back={f.check ? 'Back to the check' : 'Back'} onBack={() => void (f.check ? openCheck(f.check) : openFile(null))}>
        <Tip label={f.path}><span className="flex min-w-0 flex-1"><PathName path={f.path} /></span></Tip>
        {at && <span className="shrink-0 text-xs text-muted tabular-nums">line {f.line}</span>}
        {!f.loading && <span className="shrink-0 text-xs text-muted tabular-nums">{fileSize(f.size)}</span>}
        {view && f.text && <Button className="btn-sm shrink-0" aria-pressed={source} onClick={() => setSource(v => !v)}>{source ? 'Formatted' : 'Source'}</Button>}
        <span className="flex shrink-0 items-center">
          {!shown && <WrapToggle className="size-[30px]" />}
          <IconButton label="Mention it in your message" tipSide="bottom" onClick={() => mentionInDraft(f.path)}><AtSign size={15} /></IconButton>
          {!f.loading && <IconButton label="Show in its folder" tipSide="bottom" onClick={() => void openOutside(f.path, true)}><FolderOpen size={15} /></IconButton>}
          {f.opens && <IconButton label="Open in its own program" tipSide="left" onClick={() => void openOutside(f.path)}><ExternalLink size={15} /></IconButton>}
        </span>
      </ViewBar>
      <div className="min-h-0 flex-1 overflow-auto">
        {f.loading ? <p className="px-4 py-3 text-sm text-muted">Reading</p> : shown ?? (
          <>
            {f.line && !at && <p className="px-4 pt-3 text-xs text-muted">{f.truncated ? `Line ${f.line} is past the part shown.` : `The file has no line ${f.line} now.`}</p>}
            {f.text ? <CommentableDiff file path={f.path} text={f.text} line={at ? f.line : undefined} /> : <p className="px-4 py-3 text-sm text-muted">This file is empty.</p>}
            {f.truncated && <p className="px-4 pb-3 text-xs text-muted">Only the first 256 KB is shown.</p>}
          </>
        )}
      </div>
    </div>
  );
}

/** One command in the widened panel: what ran where, how it stands, and the output the app kept. */
function CommandView({ c }: { c: CommandSummary }) {
  const { output, project } = useApp(useShallow(s => ({ output: s.panelCommand?.output ?? null, project: chatRoot(s.projects.find(p => p.id === s.project), findChat(s, s.chat)) ?? undefined })));
  const now = useNow(c.ended_at == null);
  const st = commandState(c);
  const folder = commandFolder(c.folder, project);
  const limit = commandLimit(c);
  const text = output ? cleanOutput(output.output) : '';
  const box = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  // Follow new output while the view is scrolled to its end.
  useEffect(() => { if (atEnd.current && box.current) box.current.scrollTop = box.current.scrollHeight; }, [text]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ViewBar onBack={() => void openCommand(null)}>
        <StatusMark status={COMMAND_MARK[st.tone]} />
        <span className="min-w-0 flex-1 truncate"><span className="font-medium">{st.word}</span> <span className="text-xs text-muted tabular-nums">{commandTime(c, now)}</span></span>
        {c.ended_at == null && !c.stopped && <Button className="btn-sm shrink-0" onClick={() => void stopCommand(c.id)}><Square size={11} fill="currentColor" />Stop</Button>}
      </ViewBar>
      <div className="border-b border-line px-4 py-2.5">
        <p className="max-h-32 overflow-y-auto font-mono text-[12.5px] leading-snug break-all whitespace-pre-wrap">{c.command}</p>
        {folder && <Tip label={c.folder}><p className="mt-1 truncate text-xs text-muted">in <span className="font-mono">{folder}</span></p></Tip>}
        {limit && <p className="mt-1 text-xs text-muted">{limit}</p>}
      </div>
      <div ref={box} onScroll={e => { const el = e.currentTarget; atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24; }}
        className="min-h-0 flex-1 overflow-auto">
        {!output ? <p className="px-4 py-3 text-sm text-muted">Reading the output</p> : (
          <>
            {output.dropped_bytes > 0 && <p className="px-4 pt-3 text-xs text-muted">The first {fileSize(output.dropped_bytes)} of output are not kept.</p>}
            {text.trim() ? <pre className="px-4 py-3 font-mono text-[12.5px] leading-[1.55] whitespace-pre-wrap break-words text-text">{text}</pre>
              : <p className="px-4 py-3 text-sm text-muted">{c.ended_at == null ? 'No output yet.' : 'This command printed nothing.'}</p>}
          </>
        )}
      </div>
    </div>
  );
}

/** What a check tested, in words. */
function testedText(r: CheckResult): string {
  const w = r.tested.workspace;
  if (w.kind === 'git') return w.head ? `Tested at commit ${w.head.slice(0, 7)} with the files as they were then.` : 'Tested before the first commit, with the files as they were then.';
  if (w.kind === 'no_git') return 'This project has no Git, so only changes made through the app mark it out of date.';
  return 'The project state could not be recorded, so this result counts as out of date.';
}

/** One check result in the widened panel: what ran, how it ended, what it tested, and its saved output,
 *  where a file and line opens that file there. */
function CheckView({ c, result }: { c: CheckSummary; result: CheckResult | null }) {
  const v = checkView(c);
  const now = useNow(false);
  const ms = c.ended_at != null ? c.ended_at - c.started_at : null;
  const text = result ? cleanOutput(result.output_tail) : '';
  const lines = useMemo(() => text.split('\n'), [text]);
  const root = useApp(s => chatRoot(s.projects.find(p => p.id === s.project), findChat(s, s.chat)) ?? undefined);
  const where = commandFolder(c.folder, root);
  // Relative output paths start in the action's folder (a folder outside the project links none);
  // absolute ones link when they are inside the project.
  const folder = where == null ? '.' : /^([a-z]:|[\\/])/i.test(where) ? null : where.replace(/\\/g, '/');
  // The core counts bytes; a string's length counts UTF-16 units.
  const tailBytes = useMemo(() => new TextEncoder().encode(result?.output_tail ?? '').length, [result]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ViewBar onBack={() => void openCheck(null)}>
        <StatusMark status={CHECK_MARK[v.tone]} />
        <span className="min-w-0 flex-1 truncate">
          <span className="font-medium">{c.name}</span> <span className="text-text-2">{v.word.toLowerCase()}</span>
          <span className="text-xs text-muted tabular-nums"> {v.detail && `${v.detail}, `}{ago(c.ended_at ?? c.started_at, now)}{ms != null && `, took ${ms < 1000 ? 'under 1s' : elapsed(ms)}`}</span>
        </span>
        <Button variant="ghost" className="btn-sm shrink-0" onClick={() => openSettings('actions')}>Edit actions</Button>
      </ViewBar>
      <div className="flex flex-col gap-1 border-b border-line px-4 py-2.5">
        <p className="font-mono text-[12.5px] leading-snug [overflow-wrap:anywhere]">{commandLine(c.program, c.args)}</p>
        <p className="text-xs text-muted">in {where == null ? 'the project folder' : <span className="font-mono">{where}</span>}</p>
        {result && <p className={cx('text-xs', c.state === 'stale' ? 'text-text-2' : 'text-muted')}>{c.state === 'stale' ? 'Files changed after it ran, so it no longer shows the project as it is. ' : ''}{testedText(result)}</p>}
        {result?.error && <p className="text-xs text-bad">{result.error}</p>}
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        {!result ? <p className="px-4 py-3 text-sm text-muted">Reading the result</p> : (
          <>
            {c.output_bytes > tailBytes && <p className="px-4 pt-3 text-xs text-muted">Only the last {fileSize(tailBytes)} of {fileSize(c.output_bytes)} of output are kept.</p>}
            {text.trim() ? (
              <pre className="px-4 py-3 font-mono text-[12.5px] leading-[1.55] whitespace-pre-wrap break-words text-text">
                {lines.map((l, i) => (
                  <span key={i}>
                    {outputParts(l, folder, root).map((part, j) => part.path
                      ? <button key={j} type="button" onClick={() => void openFile(part.path!, part.line, c.id)} className="text-left text-accent underline decoration-accent/40 underline-offset-2 hover:decoration-accent">{part.text}</button>
                      : part.text)}
                    {i < lines.length - 1 && '\n'}
                  </span>
                ))}
              </pre>
            ) : <p className="px-4 py-3 text-sm text-muted">It printed nothing.</p>}
          </>
        )}
      </div>
    </div>
  );
}

/** One subagent as its own small chat: its task, state, steps and answer, live while it runs. */
function AgentView({ a }: { a: AgentInfo }) {
  const agentChat = useApp(s => s.agentChat);
  const msgs = agentChat?.messages ?? [];
  const live = agentChat?.live ?? null;
  // Its task and each message of the user, with everything it did after that. The app's own messages in between are left out.
  const parts: { text: string; replies: Message[] }[] = [];
  for (const m of msgs) {
    if (m.role === 'gemini') parts.at(-1)?.replies.push(m);
    else if (!parts.length || m.said) parts.push({ text: m.text ?? '', replies: [] });
  }
  if (!parts.length) parts.push({ text: a.task, replies: [] });
  const last = parts.at(-1)!;
  // While it runs, the last saved reply (if any) carries on live; before any is saved, a live one stands alone.
  if (live) {
    const saved = last.replies.pop();
    last.replies.push(saved ? { ...saved, ...live, tools: [...(saved.tools ?? []), ...live.tools], blocks: live.blocks.length ? live.blocks : saved.blocks } : { role: 'gemini', ...live });
  }
  // The replies to one message are one to the user. Between two of them, the task is not at its end either.
  const more = !live && ACTIVE.includes(a.status);
  const turns = parts.map(p => oneReply(p.replies, p === last && !!live, p === last && more));
  const st = threadState(a, useAsking().includes(a.handle));
  const again = goesOn(a);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ViewBar onBack={() => void openAgent(null)}>
        <ThreadIcon tone={st.tone} />
        <span className="min-w-0 flex-1">
          <Tip label={`${a.name || a.task} (${a.handle})`}><h2 className="truncate text-sm font-semibold">{a.name || a.task}</h2></Tip>
          <span className="block truncate text-xs text-muted">{st.word}{a.model && `, ${a.model}`}</span>
        </span>
        {ACTIVE.includes(a.status) && a.status !== 'stopping' && <Button className="btn-sm shrink-0" onClick={() => void stopAgents(a.handle)}><Square size={11} fill="currentColor" />Stop</Button>}
        {again && <Button className="btn-sm shrink-0" onClick={() => void goOnAgent(a.handle)}><Play size={12} aria-hidden="true" />Continue</Button>}
      </ViewBar>
      <CopyRow key={`copy:${a.handle}`} a={a} />
      <PullRows a={a} />
      <div className="min-h-0 flex-1 overflow-y-auto px-5 pt-4 pb-6">
        {parts.map((p, i) => (
          <Fragment key={i}>
            {i === 0 ? <p className="mb-6 text-base whitespace-pre-wrap text-text-2"><span className="block text-xs text-muted">The task it was given</span>{p.text}</p>
              : <p data-said className="mt-6 mb-5 ml-auto w-fit max-w-[90%] rounded-[14px] rounded-br-[4px] bg-raised px-3 py-2 text-base break-words whitespace-pre-wrap">{p.text}</p>}
            {turns[i] && <GeminiTurn key={agentChat?.id} m={turns[i]!} live={p === last && !!live} subagent progress={p === last && more} />}
          </Fragment>
        ))}
        {a.status === 'queued' && <p className="flex items-center gap-2.5 text-sm text-text-2"><StatusMark status="hold" />{forYou(a.waiting || 'Waiting for a free Gemini page')}</p>}
        {!turns.some(Boolean) && a.result && <p className="text-sm whitespace-pre-wrap">{a.result}</p>}
        {a.error && !ACTIVE.includes(a.status) && <p className="mt-2 flex items-start gap-2.5 text-sm"><StatusMark status="bad" className="mt-px" />{forYou(a.error)}</p>}
      </div>
      <WriteToAgent key={`write:${a.handle}`} a={a} />
    </div>
  );
}

/** What was written to a subagent and not sent, by chat and handle, for as long as the window is open. */
const written = new Map<string, string>();

/** The user's own message to the subagent on show. What it has not read yet can be taken back. */
function WriteToAgent({ a }: { a: AgentInfo }) {
  const { chat, enterOn } = useApp(useShallow(s => ({ chat: s.chat, enterOn: s.enterSends })));
  const place = `${chat}/${a.handle}`;
  const [text, setText] = useState(() => written.get(place) ?? '');
  const box = useRef<HTMLTextAreaElement>(null);
  const write = (t: string) => { setText(t); if (t) written.set(place, t); else written.delete(place); };
  useLayoutEffect(() => {
    const el = box.current;
    if (el) { el.style.height = 'auto'; el.style.height = `${Math.min(el.scrollHeight, 160)}px`; }
  }, [text]);
  const send = async () => { const t = text; if (t.trim() && await writeToAgent(a.handle, t) && written.get(place) === t) write(''); };
  const hint = a.paused ? 'It reads this when you press Continue' : a.status === 'running' ? 'It reads this with its next step' : a.status === 'queued' ? 'It starts with this too' : 'It goes on with this';
  return (
    <div className="shrink-0 border-t border-line px-4 py-3">
      {!!a.said?.length && (
        <ul aria-label="Not read yet" className="mb-2 flex flex-col gap-1">
          {a.said.map(s => (
            <li key={s.id} className="flex items-center gap-2 text-sm">
              <CornerDownRight size={13} className="shrink-0 text-muted" aria-hidden="true" />
              <Tip label={s.text}><span className="min-w-0 flex-1 truncate text-text">{s.text}</span></Tip>
              <span className="shrink-0 text-xs text-muted">Not read yet</span>
              <IconButton label="Take it back" className="size-7" onClick={() => void unwriteToAgent(a.handle, s.id)}><X size={13} /></IconButton>
            </li>
          ))}
        </ul>
      )}
      <form className="flex items-end gap-1.5" onSubmit={e => { e.preventDefault(); void send(); }}>
        <label htmlFor="to-agent" className="sr-only">Message to this subagent</label>
        <textarea id="to-agent" ref={box} rows={1} value={text} maxLength={20_000} disabled={a.status === 'stopping'} onChange={e => write(e.target.value)}
          onKeyDown={e => { if (e.key === 'Enter' && !e.nativeEvent.isComposing && enterSends({ ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey }, enterOn)) { e.preventDefault(); void send(); } }}
          placeholder={a.status === 'stopping' ? 'It is stopping' : `Write to it. ${hint}`}
          className="min-h-8 min-w-0 flex-1 resize-none rounded-lg border border-line-2 bg-surface px-2.5 py-[5px] text-sm leading-5 text-text outline-none placeholder:text-muted focus:border-accent disabled:opacity-60" />
        <IconButton type="submit" label={`Send. ${hint}`} disabled={!text.trim() || a.status === 'stopping'}><ArrowUp size={15} /></IconButton>
      </form>
    </div>
  );
}

function Overview({ workspace }: { workspace: Workspace }) {
  const git = useApp(s => s.git);
  const chat = useApp(s => s.chat);
  const place = workspaceKey(workspace), key = `overview:${place}:${chat}`;
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (list.current) list.current.scrollTop = scrolled.get(key) ?? 0; }, [key]);
  return (
    <div ref={list} data-panel-lists onScroll={e => scrolled.set(key, e.currentTarget.scrollTop)} className="flex min-h-0 flex-1 flex-col overflow-y-auto overscroll-contain relative">
      {/* Each section is there only while it has something to show; without any, the line below says what comes here. */}
      <div className="peer">
        <Safe what="queue"><UpNext /></Safe>
        <IfDeveloper><Safe what="harness run"><Suspense fallback={null}><HarnessSection /></Suspense></Safe></IfDeveloper>
        <Safe what="plan"><Plan /></Safe>
        <Safe what="subagents list"><Agents /></Safe>
        <Safe what="list of changes"><ChangesSection workspace={workspace} /></Safe>
        <GitTrouble className="border-t border-line px-4 py-3.5 first:border-t-0" />
        {git?.repo && <Safe key={`pr:${place}`} what="pull request"><Suspense fallback={null}><PullRequestSection git={git} workspace={workspace} /></Suspense></Safe>}
      </div>
      <Nothing className="hidden peer-empty:flex" icon={<StatusMark status="todo" size={20} />} title="Nothing here yet">Gemini's plan, its subagents and the files it changes show here while it works.</Nothing>
    </div>
  );
}

const TABS: { value: PanelTab; label: string }[] = [{ value: 'overview', label: 'Overview' }, { value: 'changes', label: 'Changes' }, { value: 'files', label: 'Files' }];

/** The panel's tabs, in the window's title bar. */
function Tabs({ over }: { over: boolean }) {
  const tab = useApp(s => s.panelTab);
  const { messages, git } = useApp(useShallow(s => ({ messages: s.messages, git: s.git?.repo ? s.git : null })));
  const live = useLiveTools() ?? NO_TOOLS;
  const changed = useMemo(() => (git ? fileCount(git.uncommitted) : changedFiles(messages, live).length), [git, messages, live]);
  return (
    <Bar last className="border-b border-line pl-2">
      <div role="tablist" aria-label="Panel" className="flex min-w-0 items-center gap-0.5" onKeyDown={e => onTabKeys(e, TABS.findIndex(t => t.value === tab), TABS.length, i => setPanelTab(TABS[i].value))}>
        {TABS.map(t => (
          <button key={t.value} type="button" role="tab" aria-selected={tab === t.value} tabIndex={tab === t.value ? 0 : -1} onClick={() => { if (tab !== t.value || over) setPanelTab(t.value); }}
            className={cx('flex h-[30px] items-center gap-1.5 rounded-[7px] px-2.5 text-sm font-medium transition-colors max-[439px]:px-2', tab === t.value ? 'bg-nav text-text' : 'text-text-2 hover:bg-fill hover:text-text')}>
            {t.label}{t.value === 'changes' && changed > 0 && <span className="text-xs font-normal text-muted tabular-nums max-[439px]:hidden">{changed > 999 ? '999+' : changed}</span>}
          </button>
        ))}
      </div>
      {/* Over the chat it covers the button that opened it (App.tsx NARROW_QUERY). */}
      <IconButton label="Hide the panel" tipSide="bottom" onClick={() => setPanelOpen(false)} className="ml-auto min-[1000px]:hidden"><PanelRight size={16} aria-hidden="true" /></IconButton>
    </Bar>
  );
}

export function Panel() {
  const { project, worktreeChat, agent, file, command, check, checkResult, harness } = useApp(useShallow(s => {
    return {
      // A worktree chat and a chat without a project each have their own folder, and Git in it.
      project: s.project, worktreeChat: activeWorktreeChat(s),
      agent: s.agents.find(a => a.handle === s.panelAgent) ?? null, file: s.panelFile,
      command: s.panelCommand ? s.commands.find(x => x.id === s.panelCommand!.id) ?? null : null,
      check: s.panelCheck ? s.checks?.find(x => x.id === s.panelCheck!.id) ?? s.panelCheck.result ?? null : null,
      checkResult: s.panelCheck?.result ?? null,
      harness: s.panelHarness?.run ?? null,
    };
  }));
  // Git is read when the project opens and again when the window comes back to the front.
  useEffect(() => {
    void loadGit();
    void loadChecks();
    // Coming back also re-reads the checks: the core marks one out of date if files changed meanwhile.
    // Restoring the window fires both focus and visibilitychange; `away` makes that one refresh.
    let away = false;
    const leave = () => { away = true; };
    const back = () => {
      if (document.visibilityState === 'hidden') { away = true; return; }
      if (!away) return;
      away = false;
      void loadGit();
      void loadChecks();
    };
    window.addEventListener('blur', leave);
    window.addEventListener('focus', back);
    document.addEventListener('visibilitychange', back);
    return () => { window.removeEventListener('blur', leave); window.removeEventListener('focus', back); document.removeEventListener('visibilitychange', back); };
  }, [project]);
  // Opening a view moves focus to its Back button (a diff: to its file), and going back keeps focus in the panel,
  // so keyboard and screen-reader users land where the content changed.
  const view = useApp(s => s.panelFile ? `file:${s.panelFile.path}` : s.panelAgent ? `agent:${s.panelAgent}`
    : s.panelCommand ? `command:${s.panelCommand.id}` : s.panelCheck ? `check:${s.panelCheck.id}` : s.panelHarness ? `harness:${s.panelHarness.run}` : s.panelDiff ? `diff:${s.panelDiff.scope}:${s.panelDiff.path}` : '');
  const aside = useRef<HTMLElement>(null);
  const shown = useRef(view);
  useEffect(() => {
    if (shown.current === view) return;
    const opened = !!view;
    shown.current = view;
    requestAnimationFrame(() => {
      const el = aside.current;
      if (!el || (!opened && !el.contains(document.activeElement) && document.activeElement !== document.body)) return;
      (opened ? el.querySelector<HTMLElement>('[data-back], [data-diff="open"]') : el)?.focus({ preventScroll: true });
    });
  }, [view]);
  const tab = useApp(s => s.panelTab);
  const widths = useApp(s => s.widths);
  const wide = useApp(wideView) ? 'view' : 'panel';
  if (!project) return null;
  const workspace = { project, chat: worktreeChat }, over = !!(file || agent || command || check || harness);
  return (
    <aside ref={aside} data-region="panel" data-wide={wide === 'view' || undefined} tabIndex={-1} aria-label="Panel" style={{ width: widths[wide], minWidth: COLUMNS[wide].min }}
      className="flex max-w-[calc(100vw-3rem)] flex-col overflow-hidden border-l border-line bg-panel outline-none">
      <Safe what="tabs"><Tabs over={over} /></Safe>
      {over ? (
        <Safe key={view} what="view">
          {file ? <FileView f={file} /> : agent ? <AgentView a={agent} /> : command ? <CommandView c={command} /> : check ? <CheckView c={check} result={checkResult} /> : <Suspense fallback={null}><HarnessView /></Suspense>}
        </Safe>
      ) : (
        <Safe key={tab} what="panel">{tab === 'changes' ? <Changes workspace={workspace} /> : tab === 'files' ? <FilesTab key={workspaceKey(workspace)} workspace={workspace} /> : <Overview workspace={workspace} />}</Safe>
      )}
    </aside>
  );
}
