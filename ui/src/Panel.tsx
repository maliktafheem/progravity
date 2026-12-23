// The activity panel on the right, always open: the project and its Git branch, the plan, subagents,
// the files this chat changed, and Git at the bottom. A clicked subagent, file or diff widens it into
// that view; so do a running command's output (from the strip above the message box) and a check result
// (from the reply that ran it). Commands and checks have no section here: each is a step in the thread.
import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import {
  ArrowLeft, AtSign, Bot, Check, ChevronRight, CircleAlert, CircleSlash, Clock, FileSearch2, FileText, Files, Folder, FolderOpen, FolderPlus, FolderTree, GitBranch,
  GitCommitHorizontal, ListOrdered, ListTodo, MessageSquareText, Minus, Pause, Plus, RefreshCw, Square, Trash2, Upload, X,
} from 'lucide-react';
import type { AgentInfo, AgentStatus, CheckResult, CheckState, CheckSummary, CommandSummary, ContextFolder, DirEntry, GitDiffScope, GitFile, GitScope, GitStatus, Message, ToolEvent } from './tauri';
import { ago, chatRoot, findChat, gitTrouble, COLUMNS, mediaLabel, PLAIN, slashes, STOPPED_BY_USER, heldText, changedFiles, checkView, cleanOutput, commandLine, commandFolder, commandLimit, commandState, diffLines, elapsed, extractHunkPatch, fileCount, filesText, outputParts, type CheckTone, type DiffComment, type DiffLine, fileSize, gitBranchLine, planState, forYou, ownComment } from './logic';
import { diffChecks } from './review';
import { waitText } from './beside';
import { PauseAction, usePause } from './QueuePause';
import {
  addComment, addContextFolder, editQueued, gitCommit, gitCommitStop, gitPush, gitStageFile, gitStageHunk, gitUnstageFile, gitUnstageHunk, listDir, loadChecks, loadGit, MAX_CONTEXT_FOLDERS, mentionInDraft, openAgent, openCheck, openCommand, openContextFolder, openDiff, openFile, openProjectFolder, openSettings, openWorktreeCreate, openWorktreeHandoff, removeContextFolder,
  removeComment, restoreRemoved, reviewChanges, selectChat, selectProject, showNotice, stopAgents, stopCommand, useApp,
  activeWorktreeChat,
} from './store';
import { GeminiTurn, PlanList, WrapToggle } from './Thread';
import { MoveButtons, useQueueMove } from './Input';
import { Button, IconButton, cx, onTabKeys, Safe, Tip, useKept } from './ui';
import { HarnessSection, HarnessView, IfDeveloper } from './HarnessViews';

const ACTIVE: AgentStatus[] = ['queued', 'running', 'stopping'];
const STATE: Record<AgentStatus, { word: string; tone: string }> = {
  queued: { word: 'Queued', tone: 'text-muted bg-fill' },
  running: { word: 'Running', tone: 'text-run bg-run/10' },
  stopping: { word: 'Stopping', tone: 'text-auto bg-auto/12' },
  done: { word: 'Done', tone: 'text-ok bg-ok/10' },
  failed: { word: 'Failed', tone: 'text-bad bg-bad/10' },
  cancelled: { word: 'Stopped', tone: 'text-muted bg-fill' },
  interrupted: { word: 'Interrupted', tone: 'text-bad bg-bad/10' },
};

function StateIcon({ s }: { s: AgentStatus }) {
  if (s === 'running' || s === 'stopping') return <span className="size-3 rounded-full border-2 border-run/25 border-t-run spin" aria-hidden="true" />;
  const Icon = s === 'done' ? Check : s === 'queued' ? Clock : s === 'cancelled' ? CircleSlash : CircleAlert;
  return <Icon size={14} className={s === 'done' ? 'text-ok' : s === 'queued' || s === 'cancelled' ? 'text-muted' : 'text-bad'} aria-hidden="true" />;
}

/** One line under a subagent: why it waits, what it did last, or how it ended. */
function agentLine(a: AgentInfo): string {
  if (a.status === 'queued') return a.waiting || 'Waiting for a free Gemini page';
  if (a.error && !ACTIVE.includes(a.status)) return forYou(a.error);
  const steps = `${a.steps} ${a.steps === 1 ? 'step' : 'steps'}`;
  const last = a.recent_steps?.at(-1);
  if (!ACTIVE.includes(a.status)) return `${STATE[a.status].word}, ${steps}`;
  return last ? `${steps}, now: ${last}` : steps;
}

/** A panel section. With nothing to list it is one line, "None yet", and says what it will hold on hover
 *  (and to screen readers), so empty sections do not repeat their explanation in every chat. */
function Section({ icon: Icon, title, count, action, empty, children }: { icon: typeof Bot; title: string; count?: string; action?: React.ReactNode; empty?: string | false; children?: React.ReactNode }) {
  return (
    <section className="border-t border-line px-4 pt-3 pb-3.5 first:border-t-0">
      <h2 className={cx('flex items-center gap-2 text-sm font-semibold', !empty && 'mb-1.5')}>
        <Icon size={14} className="text-muted" />{title}
        {count && <span className="text-xs font-normal text-muted tabular-nums">{count}</span>}
        {empty && <Tip label={empty}><span className="text-xs font-normal text-muted">None yet</span></Tip>}
        {action && <span className="ml-auto">{action}</span>}
      </h2>
      {/* Outside the heading, so heading navigation reads only "Plan, None yet". */}
      {empty ? <p className="sr-only">{empty}</p> : children}
    </section>
  );
}

const Quiet = ({ children }: { children: React.ReactNode }) => <p className="text-[13px] text-muted">{children}</p>;

function Agents() {
  const { agents, available } = useApp(useShallow(s => ({ agents: s.agents, available: !!s.core?.subagentsAvailable })));
  if (!agents.length && !available) return null;
  const active = agents.filter(a => ACTIVE.includes(a.status)).length;
  const done = agents.filter(a => a.status === 'done').length;
  const stopped = agents.length - active - done;
  const count = [active && `${active} active`, done && `${done} done`, stopped && `${stopped} incomplete`].filter(Boolean).join(', ');
  return (
    <Section icon={Bot} title="Subagents" count={count} empty={!agents.length && 'When Gemini hands part of the work to a subagent, it shows here. Click one to watch it.'}
      action={active > 1 ? <button type="button" onClick={() => void stopAgents(null)} className="text-xs font-normal text-text-2 hover:text-text">Stop all</button> : undefined}>
      {agents.length ? (
        <ul className="-mx-2 flex flex-col">
          {agents.map(a => (
            <li key={a.handle}>
              <button type="button" onClick={() => void openAgent(a.handle)}
                className="flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left hover:bg-raised">
                <span className="flex w-4 shrink-0 justify-center"><StateIcon s={a.status} /></span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm"><span className="font-medium">{a.handle}</span> <span className="text-text-2">{a.task}</span></span>
                  <span className="block truncate text-xs text-muted">{agentLine(a)}</span>
                </span>
                <ChevronRight size={13} className="shrink-0 text-muted" />
              </button>
            </li>
          ))}
        </ul>
      ) : null}
    </Section>
  );
}

/** Messages waiting across all chats, in the order they go out; a click opens the chat. Hidden when empty. */
function UpNext() {
  const { queue, chat, projects, waits } = useApp(useShallow(s => ({ queue: s.queue, chat: s.chat, projects: s.projects, waits: s.running ? null : waitText(s.queue, null) })));
  const here = useApp(s => s.project);
  const mover = useQueueMove(false);
  const paused = usePause();
  // Only this chat's messages wait: the list above the message box already shows them (and why the
  // queue is paused or held), so the panel stays quiet (2026-12-14).
  if (!queue?.items.length || queue.items.every(q => q.chat === chat)) return null;
  const n = queue.items.length;
  return (
    <Section icon={ListOrdered} title="Up next" count={`${n} ${n === 1 ? 'message' : 'messages'}`}>
      {(queue.held_until || waits) && !queue.paused && (
        <div data-held className="mb-1.5 flex items-start gap-2 rounded-lg border border-auto/30 bg-auto/[0.06] px-2.5 py-2 text-[13px]">
          <Clock size={13} className="mt-0.5 shrink-0 text-auto" aria-hidden="true" />
          <span className="min-w-0 flex-1 text-text-2">{queue.held_until ? heldText(queue.held_until) : waits}.</span>
        </div>
      )}
      {paused && (
        <div className="mb-1.5 flex items-start gap-2 rounded-lg border border-auto/30 bg-auto/[0.06] px-2.5 py-2 text-[13px]">
          <Pause size={13} className="mt-0.5 shrink-0 text-auto" />
          <span className="min-w-0 flex-1 text-text-2">Paused. {paused.why}</span>
          <PauseAction pause={paused} />
        </div>
      )}
      <ol className="-mx-2 flex flex-col">
        {queue.items.map(q => {
          const other = q.project !== here ? projects.find(p => p.id === q.project)?.name : null;
          const files = q.attachment_names.length;
          // A first message titles its new chat: say "New chat" rather than repeat it.
          const title = !q.title || q.preview.startsWith(q.title.replace(/…$/, '')) ? 'New chat' : q.title;
          return (
            <li key={q.id} data-queue-id={q.id} onKeyDown={mover.onKeyDown(q)} className="group flex items-center">
              <button type="button" data-qf="row" aria-current={q.chat === chat ? 'true' : undefined} onClick={() => { selectProject(q.project); void selectChat(q.chat); }}
                className="flex min-w-0 flex-1 items-start gap-2.5 rounded-lg px-2 py-1.5 text-left hover:bg-raised">
                <span className="w-4 shrink-0 pt-px text-center text-xs text-muted tabular-nums">{q.position}</span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm">{q.preview || (files ? q.attachment_names.join(', ') : q.kind === 'media' ? 'Files Gemini asked to see' : 'Message')}</span>
                  <span className="block truncate text-xs text-muted">
                    {other && <>{other} / </>}{title}{files > 0 && q.preview ? `, ${files} ${files === 1 ? 'file' : 'files'}` : ''}
                  </span>
                </span>
              </button>
              <span className="hidden shrink-0 group-focus-within:flex group-hover:flex">
                <MoveButtons k={q} mover={mover} className="inline-flex size-7 items-center justify-center rounded-md text-muted transition-colors hover:bg-raised hover:text-text disabled:opacity-40 disabled:hover:bg-transparent" />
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

const COMMAND_TONE = { run: 'text-run bg-run/10', ok: 'text-ok bg-ok/10', bad: 'text-bad bg-bad/10', muted: 'text-muted bg-fill' } as const;

/** How long a command has run so far ("for 12s"), or ran ("in 3s" when it succeeded, else "after 3s"). */
function commandTime(c: CommandSummary, now: number): string {
  if (c.ended_at == null) return `for ${elapsed(now - c.started_at)}`;
  const ms = c.ended_at - c.started_at;
  return `${commandState(c).tone === 'ok' ? 'in' : 'after'} ${ms < 1000 ? 'under 1s' : elapsed(ms)}`;
}

const CHECK_TONE: Record<CheckTone, string> = { ok: 'text-ok bg-ok/10', bad: 'text-bad bg-bad/10', muted: 'text-muted bg-fill', stale: 'text-auto bg-auto/12' };

/** The steps of the reply the open chat runs, null when it runs none. Not the text it writes, which
 *  changes many times a second: what lists its steps must not be drawn again for that. */
const useLiveTools = () => useApp(s => (s.running === s.chat && s.live ? s.live.tools : null));
const NO_TOOLS: ToolEvent[] = [];

function Plan() {
  const messages = useApp(s => s.messages);
  const live = useLiveTools();
  const state = planState(messages, live ?? NO_TOOLS, !!live);
  const plan = state?.plan ?? null;
  const done = plan?.filter(p => p.status === 'completed').length ?? 0;
  return (
    <Section icon={ListTodo} title="Plan" count={plan ? `${done} of ${plan.length}` : undefined} empty={!plan && 'For a longer task Gemini writes its plan here and ticks off each step.'}>
      {state?.earlier && <p className="mb-1.5 text-xs text-muted">From an earlier reply</p>}
      {/* The reply that wrote this plan has ended, well or not: nothing is running, so say where it stopped. */}
      {state?.ended && plan && <p className="mb-1.5 text-xs text-muted">{done === plan.length ? 'Done'
        : messages.findLast(m => m.role === 'gemini')?.error === STOPPED_BY_USER ? 'You stopped the reply before every step was done'
        : 'The reply ended before Gemini ticked off every step'}</p>}
      {plan && <div className={cx(state?.earlier && 'opacity-70')}><PlanList plan={plan} live={!!live && !state?.earlier} /></div>}
    </Section>
  );
}

function Changed() {
  const { messages, removed, busy } = useApp(useShallow(s => ({ messages: s.messages, removed: s.removed, busy: !!s.running || s.sending })));
  const live = useLiveTools() ?? NO_TOOLS;
  const files = useMemo(() => changedFiles(messages, live), [messages, live]);
  const [restoring, setRestoring] = useState<string | null>(null);
  const putBack = async (id: string) => { setRestoring(id); try { await restoreRemoved(id); } finally { setRestoring(null); } };
  return (
    <Section icon={Files} title="Changed in this chat" count={files.length ? `${files.length} ${files.length === 1 ? 'file' : 'files'}` : undefined} empty={!files.length && !removed.length && 'Files Gemini creates or edits in this chat are listed here.'}>
      {files.length ? (
        <ul className="flex flex-col gap-0.5">
          {files.map(f => (
            <Tip key={f.path} label={f.path}><li className="flex h-7 items-center gap-2.5 text-sm">
              <FileText size={14} className="shrink-0 text-muted" />
              <span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px]" dir="rtl"><bdi>{f.path}</bdi></span>
              {f.image ? <span className="shrink-0 text-xs text-muted">{mediaLabel(f.path)}</span>
                : (f.add > 0 || f.del > 0) && <span className="shrink-0 text-xs tabular-nums"><span className="text-ok">+{f.add}</span> <span className="text-bad">−{f.del}</span></span>}
            </li></Tip>
          ))}
        </ul>
      ) : null}
      {/* Files Undo or rewind deleted (Gemini had created them): their copies stay 30 days. */}
      {removed.length > 0 && (
        <div className={cx(files.length > 0 && 'mt-2 border-t border-line pt-2')}>
          <p className="mb-0.5 text-xs text-muted">Deleted by Undo or rewind, copies kept 30 days</p>
          <ul className="flex flex-col gap-0.5">
            {removed.map(r => (
              <li key={r.id} className="flex h-7 items-center gap-2.5 text-sm">
                <Trash2 size={14} className="shrink-0 text-muted" aria-hidden="true" />
                <Tip label={`${slashes(r.path)}, deleted ${ago(r.removed_at, Date.now())}`}>
                  <span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px] text-text-2" dir="rtl"><bdi>{slashes(r.path)}</bdi></span>
                </Tip>
                <Button variant="ghost" className="h-6 shrink-0 px-2 text-xs" disabled={busy || restoring !== null} aria-label={`Put back ${slashes(r.path)}`}
                  onClick={() => void putBack(r.id)}>{restoring === r.id ? 'Putting back…' : 'Put back'}</Button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </Section>
  );
}

function ProjectHead() {
  const { p, git, chatId, wt, running } = useApp(useShallow(s => {
    const c = findChat(s, s.chat);
    const wt = c && c.project === s.project ? (c.worktree ?? null) : null;
    const p = s.projects.find(x => x.id === s.project);
    return {
      p,
      git: s.git,
      // A worktree or a chat without a project works in a folder of the chat's own.
      chatId: (wt || p?.plain) && c && c.project === s.project ? c.id : undefined,
      wt,
      running: !!c && s.running === c.id,
    };
  }));
  if (!p) return null;
  if (p.plain) {
    return (
      <div className="flex items-start gap-2 border-b border-line px-4 py-3">
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-semibold">No project</p>
          <p className="text-xs text-muted">Files this chat makes stay in a folder of its own. Move the chat to a project to work on its files.</p>
        </div>
        {chatId && (
          <IconButton label="Open the chat's folder in File Explorer" tipSide="left" onClick={() => void openProjectFolder(p.id, chatId)}>
            <FolderOpen size={15} />
          </IconButton>
        )}
      </div>
    );
  }
  const branch = git?.repo ? gitBranchLine(git) : null;
  const shownPath = wt ? wt.path : p.path;
  // The folder it sits in: the name is on the line above, and the full path is the tooltip.
  const parent = shownPath.replace(/[\\/][^\\/]+[\\/]?$/, '') || shownPath;
  return (
    <div className="flex flex-col gap-2 border-b border-line px-4 py-3">
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-semibold">{p.name}</p>
          <Tip label={shownPath}><p className="truncate text-left text-xs text-muted" dir="rtl"><bdi>in {parent}</bdi></p></Tip>
          {branch && (
            <Tip label={branch.title}><div className="mt-1.5 flex min-w-0 items-center gap-1.5 text-xs text-muted">
              <span className="inline-flex min-w-0 items-center gap-1 rounded-md border border-line bg-fill/80 px-1.5 py-0.5 font-mono text-[11.5px] text-text-2">
                <GitBranch size={11.5} className="shrink-0 text-muted" aria-hidden="true" />
                <span className="truncate">{branch.name}</span>
              </span>
              {branch.state && <span className="shrink-0 text-[11.5px]">{branch.state}</span>}
            </div></Tip>
          )}
        </div>
        <span className="flex shrink-0 items-center gap-0.5">
          {git?.repo && !wt && (
            <IconButton label="New worktree chat" tipSide="left" onClick={() => openWorktreeCreate(p.id)}>
              <GitBranch size={14} aria-hidden="true" />
            </IconButton>
          )}
          <IconButton label={wt ? 'Open worktree in File Explorer' : 'Open in File Explorer'} tipSide="left" onClick={() => void openProjectFolder(p.id, chatId)}>
            <FolderOpen size={15} />
          </IconButton>
        </span>
      </div>
      {wt && chatId && (
        <div className="flex items-center gap-2 rounded-lg border border-accent/30 bg-accent/[0.06] px-2.5 py-1.5 text-xs">
          <GitBranch size={12} className="shrink-0 text-accent" aria-hidden="true" />
          <span className="min-w-0 flex-1 truncate text-text-2">
            Isolated worktree <span className="font-mono text-text">{wt.branch}</span>
          </span>
          <button
            type="button"
            disabled={running}
            onClick={() => openWorktreeHandoff(chatId)}
            className="shrink-0 rounded px-1.5 py-0.5 font-medium text-accent hover:bg-accent/15 disabled:opacity-40"
          >
            Hand off
          </button>
        </div>
      )}
    </div>
  );
}

const STATUS_TONE: Record<string, string> = { M: 'text-auto', A: 'text-ok', '?': 'text-ok', D: 'text-bad', R: 'text-plan' };
const STATUS_WORD: Record<string, string> = { M: 'Modified', A: 'Added', '?': 'New, not tracked yet', D: 'Deleted', R: 'Renamed', C: 'Copied', T: 'Type changed', U: 'Conflict' };

const EMPTY_FILES: GitFile[] = [];

function GitFiles({ files, scope, busy, onToggleStage }: {
  files: GitFile[];
  scope: GitDiffScope;
  busy?: boolean;
  onToggleStage?: (path: string) => void;
}) {
  const isStaged = scope === 'staged';
  return (
    <ul className="-mx-2 flex max-h-44 flex-col overflow-y-auto">
      {files.map(f => (
        // Many new files under one folder are one line: there is no single file to open or stage.
        f.files != null ? (
          <li key={f.path}>
            <Tip label={`New folder, not tracked yet: ${f.path}`}><div tabIndex={0} className="flex h-7 items-center gap-2 rounded-md px-2 text-sm">
              <span className={cx('w-3 shrink-0 text-center font-mono text-[11px] font-semibold', STATUS_TONE['?'])}>U</span>
              <span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px]" dir="rtl"><bdi>{f.path}</bdi></span>
              <span className="shrink-0 text-xs text-muted tabular-nums">{filesText(f.files)}</span>
            </div></Tip>
          </li>
        ) : <li key={f.path} className="group flex items-center">
          <Tip label={`${STATUS_WORD[f.status] ?? f.status}: ${f.path}`}><button type="button" onClick={() => void openDiff(f.path, scope)}
            className="flex h-7 min-w-0 flex-1 items-center gap-2 rounded-md px-2 text-left text-sm hover:bg-raised">
            <span className={cx('w-3 shrink-0 text-center font-mono text-[11px] font-semibold', STATUS_TONE[f.status] ?? 'text-muted')}>{f.status === '?' ? 'U' : f.status}</span>
            <span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px]" dir="rtl"><bdi>{f.path}</bdi></span>
            {f.binary ? <span className="shrink-0 text-xs text-muted">binary</span>
              : (f.added > 0 || f.removed > 0) && <span className="shrink-0 text-xs tabular-nums"><span className="text-ok">+{f.added}</span> <span className="text-bad">−{f.removed}</span></span>}
          </button></Tip>
          {onToggleStage && (
            <Tip label={isStaged ? 'Unstage file' : 'Stage file'} side="left">
              <button type="button" disabled={busy} aria-label={`${isStaged ? 'Unstage' : 'Stage'} ${f.path}`}
                onClick={() => onToggleStage(f.path)}
                className="mr-1 flex size-6 shrink-0 items-center justify-center rounded text-muted opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100 hover:bg-fill hover:text-text focus-visible:opacity-100 disabled:pointer-events-none">
                {isStaged ? <Minus size={12} /> : <Plus size={12} />}
              </button>
            </Tip>
          )}
        </li>
      ))}
    </ul>
  );
}

const SLOW = 'Still committing. Hooks or signing can take a while.';

const sum = (files: GitFile[]) => files.reduce((a, f) => ({ add: a.add + f.added, del: a.del + f.removed }), { add: 0, del: 0 });

const EMPTY_CHECKS: CheckSummary[] = [];
const EMPTY_BASELINE: Record<string, CheckState> = {};

// How the lists stood in each workspace, for this run: a look at a file or at Settings takes them off the
// screen, and coming back finds the same tab, open folders and place.
const workspaceKey = (project: string, chat?: string) => `${project}:${chat ?? ''}`;
const gitTab = new Map<string, GitScope>();
const scrolled = new Map<string, number>();
/** The open folders by path ('' is the whole list), each with what was last read in it. */
type OpenFolders = Map<string, { entries: DirEntry[]; truncated: boolean } | null>;
const openFolders = new Map<string, OpenFolders>();
const foldersOf = (place: string) => { let m = openFolders.get(place); if (!m) openFolders.set(place, m = new Map()); return m; };

/** Git at the bottom of the panel: staged/unstaged changes (or the branch against main), a message,
 *  Commit and Commit and push. Pushing always asks first, naming where it goes. */
function GitFoot({ git, workspace }: { git: Extract<GitStatus, { repo: true }>; workspace: { project: string; chat?: string } }) {
  const { busy, suggest, reviewBusy, conn, checks, baseline } = useApp(useShallow(s => ({
    busy: s.gitBusy, suggest: s.gitSuggest, reviewBusy: s.reviewBusy, conn: s.conn,
    checks: s.checks ?? EMPTY_CHECKS, baseline: (s.project ? s.checkBaselines[s.project] : undefined) ?? EMPTY_BASELINE,
  })));
  const place = workspaceKey(workspace.project, workspace.chat);
  const [scope, showScope] = useState<GitScope>(() => gitTab.get(place) ?? 'uncommitted');
  const setScope = (s: GitScope) => { gitTab.set(place, s); showScope(s); };
  const [message, setMessage] = useKept(`commit:${place}`, '');
  const [confirm, setConfirm] = useState<null | 'commit-push' | 'push'>(null);
  // A commit that is not done at once runs hooks (tests, a formatter) or waits to be signed: it can be stopped.
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (busy !== 'commit') return setSlow(false);
    const id = setTimeout(() => setSlow(true), 1000);
    return () => clearTimeout(id);
  }, [busy]);
  const files = scope === 'base' && git.vs_base ? git.vs_base.files : git.uncommitted;
  const staged = git.staged ?? EMPTY_FILES;
  const unstaged = git.unstaged ?? EMPTY_FILES;
  const stagedOnly = staged.length > 0;
  const totals = sum(files);
  const changes = git.uncommitted.length > 0 || staged.length > 0 || unstaged.length > 0;
  const regressed = diffChecks(checks, baseline).filter(d => d.regressed);
  const target = git.upstream ?? (git.branch ? `origin/${git.branch}` : null);
  // Something committed that the remote does not have yet: ahead of its upstream, or no upstream at all.
  const unpushed = !!git.branch && (git.upstream ? git.ahead > 0 : !!git.base && git.branch !== git.base);
  const run = async (push: boolean) => {
    const ok = changes ? await gitCommit(message, push, stagedOnly, workspace) : await gitPush(workspace);
    if (ok) { setMessage(now => (now === message ? '' : now)); setConfirm(null); }
  };
  const tab = (s: GitScope, label: string) => (
    <button type="button" role="tab" aria-selected={scope === s} tabIndex={scope === s ? 0 : -1} onClick={() => setScope(s)}
      className={cx('rounded-md px-2 py-0.5 text-xs whitespace-nowrap', scope === s ? 'bg-raised font-medium text-text' : 'text-muted hover:text-text')}>{label}</button>
  );
  return (
    <section aria-label="Git" className="flex flex-col gap-2.5 border-t border-line bg-fill/25 px-4 pt-3 pb-3.5">
      <div className="flex items-center gap-2 text-sm font-semibold">
        <GitCommitHorizontal size={14} className="text-muted" />
        {git.vs_base && git.base ? (
          <span role="tablist" aria-label="Changes shown" className="flex gap-0.5"
            onKeyDown={e => onTabKeys(e, scope === 'base' ? 1 : 0, 2, i => setScope(i ? 'base' : 'uncommitted'))}>{tab('uncommitted', 'Uncommitted')}{tab('base', `vs ${git.base}`)}</span>
        ) : 'Uncommitted'}
        <span className="ml-auto flex items-center gap-1.5 text-xs font-normal tabular-nums">
          {files.length > 0 && <Tip label={filesText(fileCount(files))}><span><span className="text-ok">+{totals.add}</span> <span className="text-bad">−{totals.del}</span></span></Tip>}
          <IconButton label="Read Git again" tipSide="left" className="size-6" onClick={() => void loadGit()}><RefreshCw size={12} /></IconButton>
        </span>
      </div>
      {scope === 'base' ? (
        files.length ? <GitFiles files={files} scope="base" />
          : <p className="text-[13px] text-muted">Nothing differs from {git.base}.</p>
      ) : (staged.length > 0 || unstaged.length > 0) ? (
        <div className="flex flex-col gap-2">
          {staged.length > 0 && (
            <div className="flex flex-col gap-0.5">
              <div className="flex items-center gap-1.5 text-xs font-medium text-ok">
                <span>Staged</span>
                <span className="text-muted tabular-nums">{staged.length}</span>
              </div>
              <GitFiles files={staged} scope="staged" busy={!!busy} onToggleStage={p => void gitUnstageFile(p, workspace)} />
            </div>
          )}
          {unstaged.length > 0 && (
            <div className="flex flex-col gap-0.5">
              <div className="flex items-center gap-1.5 text-xs font-medium text-muted">
                <span>Unstaged</span>
                <span className="tabular-nums">{fileCount(unstaged).toLocaleString('en-US')}</span>
              </div>
              <GitFiles files={unstaged} scope="unstaged" busy={!!busy} onToggleStage={p => void gitStageFile(p, workspace)} />
            </div>
          )}
        </div>
      ) : (
        <p className="text-[13px] text-muted">Nothing to commit.</p>
      )}
      {!!git.filters_off?.length && (
        <p className="text-[11.5px] leading-snug text-muted [overflow-wrap:anywhere]">
          {git.filters_off.length === 1 ? "This repository's own Git filter does" : "This repository's own Git filters do"} not run here ({git.filters_off.slice(0, 3).join(', ')}{git.filters_off.length > 3 ? ` and ${git.filters_off.length - 3} more` : ''}), so files that use {git.filters_off.length === 1 ? 'it' : 'them'} may show as changed.
        </p>
      )}
      {files.length > 0 && (
        <div className="flex flex-col gap-1">
          <Button className="h-8" disabled={reviewBusy || conn !== 'connected'} onClick={() => void reviewChanges(scope)}>
            <FileSearch2 size={13} aria-hidden="true" />{reviewBusy ? 'Preparing review…' : 'Review my changes'}
          </Button>
          {regressed.length > 0 && (
            <p className="text-[11.5px] leading-snug text-bad">
              {regressed.length === 1 ? `Check failing: ${regressed[0].name}` : `${regressed.length} checks failing: ${regressed.map(r => r.name).join(', ')}`}
            </p>
          )}
        </div>
      )}
      {confirm ? (
        <div className="flex flex-col gap-2 rounded-lg border border-auto/35 bg-auto/[0.06] px-3 py-2.5 text-[13px]">
          <p className="text-text-2">
            {confirm === 'commit-push'
              ? (stagedOnly
                ? `Commit ${staged.length} staged ${staged.length === 1 ? 'file' : 'files'} and push`
                : fileCount(git.uncommitted) === 1 ? 'Commit the changed file and push' : `Commit all ${filesText(fileCount(git.uncommitted))} and push`)
              : 'Push'}
            {' '}<span className="font-mono text-text">{git.branch}</span> to <span className="font-mono text-text">{target}</span>?
          </p>
          {slow && <p role="status" className="text-xs text-muted">{SLOW}</p>}
          <div className="flex gap-2">
            <Button variant="primary" className="h-7 flex-1" disabled={!!busy} onClick={() => void run(true)}>{busy === 'push' ? 'Pushing…' : busy === 'commit' ? 'Committing…' : 'Push'}</Button>
            {slow ? <Button className="h-7 flex-1" onClick={() => void gitCommitStop()}><Square size={11} aria-hidden="true" />Stop</Button>
              : <Button className="h-7 flex-1" disabled={!!busy} onClick={() => setConfirm(null)}>Cancel</Button>}
          </div>
        </div>
      ) : changes ? (
        <>
          <label htmlFor="commit-message" className="sr-only">Commit message</label>
          <textarea id="commit-message" rows={2} value={message} onChange={e => setMessage(e.target.value)} maxLength={4000}
            placeholder={suggest || 'Commit message…'}
            className="resize-none rounded-lg border border-line-2/80 bg-surface px-2.5 py-2 text-[13px] leading-snug outline-none transition-colors placeholder:text-muted focus:border-accent/55" />
          <div className="flex gap-1.5">
            {/* Commit is the main action; pushing reaches other people, so it is the quieter button and asks first. */}
            <Button variant="primary" className="h-8 min-w-0 flex-1 px-2 text-[13px]" disabled={!!busy || !(message.trim() || suggest)} onClick={() => void run(false)}>
              <GitCommitHorizontal size={13} className="shrink-0" />{busy === 'commit' ? 'Committing…' : stagedOnly ? `Commit (${staged.length})` : 'Commit'}
            </Button>
            {slow ? <Button className="h-8 shrink-0 px-2.5 text-[13px]" onClick={() => void gitCommitStop()}><Square size={11} aria-hidden="true" />Stop</Button> : (
              <Button variant="ghost" className="h-8 shrink-0 px-2.5 text-[13px]" disabled={!!busy || !(message.trim() || suggest) || !git.branch} onClick={() => setConfirm('commit-push')}>
                <Upload size={13} className="shrink-0" />Commit &amp; push
              </Button>
            )}
          </div>
          <p role={slow ? 'status' : undefined} className="text-[11.5px] leading-snug text-muted">
            {slow ? SLOW : stagedOnly ? 'Only staged changes will be committed.' : `Nothing staged yet, so Commit includes ${fileCount(unstaged) > 1 ? `all ${filesText(fileCount(unstaged))}` : 'every changed file'}, new ones too.`}
          </p>
        </>
      ) : unpushed ? (
        <Button className="h-8" disabled={!!busy} onClick={() => setConfirm('push')}><Upload size={13} />{git.upstream ? `Push ${git.ahead} ${git.ahead === 1 ? 'commit' : 'commits'}` : 'Push this branch'}</Button>
      ) : null}
    </section>
  );
}

/** One folder level, read each time it is opened (what was read last shows meanwhile). */
function Dir({ path, depth, folders }: { path: string; depth: number; folders: OpenFolders }) {
  const [entries, setEntries] = useState<DirEntry[] | null>(() => folders.get(path)?.entries ?? null);
  const [truncated, setTruncated] = useState(() => folders.get(path)?.truncated ?? false);
  useEffect(() => {
    let stale = false;
    listDir(path).then(r => { if (!stale) { folders.set(path, r); setEntries(r.entries); setTruncated(r.truncated); } }, e => { if (!stale) { setEntries([]); showNotice(String(e)); } });
    return () => { stale = true; };
  }, [path, folders]);
  if (!entries) return <p className="py-1 text-xs text-muted" style={{ paddingLeft: depth * 14 + 8 }}>Reading</p>;
  return (
    <ul>
      {entries.map(e => <Entry key={e.name} e={e} path={path ? `${path}/${e.name}` : e.name} depth={depth} folders={folders} />)}
      {truncated && <li className="py-1 text-xs text-muted" style={{ paddingLeft: depth * 14 + 8 }}>More files are not listed</li>}
      {!entries.length && <li className="py-1 text-xs text-muted" style={{ paddingLeft: depth * 14 + 8 }}>Empty</li>}
    </ul>
  );
}

function Entry({ e, path, depth, folders }: { e: DirEntry; path: string; depth: number; folders: OpenFolders }) {
  const [open, setOpen] = useState(() => folders.has(path));
  const toggle = () => { if (open) folders.delete(path); else folders.set(path, null); setOpen(!open); };
  const row = cx('flex h-7 w-full items-center gap-1.5 rounded-md pr-2 text-left text-[13px] hover:bg-raised', e.dimmed && 'opacity-55');
  const pad = { paddingLeft: depth * 14 + 4 };
  if (e.dir) {
    return (
      <li>
        <Tip label={e.dimmed ? `${path} (ignored by Git)` : path}><button type="button" aria-expanded={open} onClick={toggle} className={row} style={pad}>
          <ChevronRight size={12} className={cx('shrink-0 text-muted transition-transform', open && 'rotate-90')} />
          <Folder size={14} className="shrink-0 text-muted" />
          <span className="min-w-0 truncate">{e.name}</span>
        </button></Tip>
        {open && <Dir path={path} depth={depth + 1} folders={folders} />}
      </li>
    );
  }
  return (
    <li className="group flex items-center">
      <Tip label={e.dimmed ? `${path} (ignored by Git)` : path}><button type="button" onClick={() => void openFile(path)} className={row} style={{ paddingLeft: depth * 14 + 22 }}>
        <FileText size={14} className="shrink-0 text-muted" />
        <span className="min-w-0 truncate">{e.name}</span>
        <span className="ml-auto shrink-0 pl-2 text-[11px] text-muted tabular-nums group-focus-within:hidden group-hover:hidden">{fileSize(e.size)}</span>
      </button></Tip>
      <Tip label={"Mention in the message (Gemini gets the path)"}><button type="button" aria-label={`Mention ${path}`} onClick={() => mentionInDraft(path)}
        className="-ml-7 hidden size-6 shrink-0 items-center justify-center rounded text-muted group-focus-within:flex group-hover:flex hover:bg-fill hover:text-text"><AtSign size={12} /></button></Tip>
    </li>
  );
}

/** The project's (or active worktree's) files, read one folder at a time and only when opened. */
function FilesSection() {
  const place = useApp(s => workspaceKey(s.project ?? '', activeWorktreeChat(s)));
  const folders = foldersOf(place);
  const [open, setOpen] = useState(() => folders.has(''));
  const toggle = () => { if (open) folders.delete(''); else folders.set('', null); setOpen(!open); };
  // A new chat without a project has no folder until its first message.
  const none = useApp(s => s.project === PLAIN && !s.chat);
  if (none) return null;
  return (
    <section className="border-t border-line px-4 pt-3 pb-3.5">
      <h2 className="flex items-center gap-2 text-sm font-semibold">
        <button type="button" aria-expanded={open} onClick={toggle} className="-ml-1 flex flex-1 items-center gap-2 rounded px-1 text-left hover:text-text">
          <FolderTree size={14} className="text-muted" />Files
          <ChevronRight size={13} className={cx('ml-auto text-muted transition-transform', open && 'rotate-90')} />
        </button>
      </h2>
      {open && <div className="-mx-2 mt-1.5"><Dir key={place} path="" depth={0} folders={folders} /></div>}
    </section>
  );
}

/** Git at the foot of the panel when it could not be read: why, and another try. Without this line the
 *  project would look as if it had no Git. */
function GitTrouble() {
  const error = useApp(s => (s.project === PLAIN ? '' : s.gitError));
  if (!error) return null;
  return (
    <section aria-label="Git" className="flex items-start gap-2 border-t border-line bg-fill/25 px-4 py-3 text-[13px] text-text-2">
      <GitCommitHorizontal size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />
      <p role="status" className="line-clamp-4 min-w-0 flex-1 [overflow-wrap:anywhere]">{gitTrouble(error)}</p>
      <Button variant="ghost" className="-my-1 h-7 shrink-0 px-2 text-xs" onClick={() => void loadGit()}>Try again</Button>
    </section>
  );
}

const EMPTY_CONTEXT_FOLDERS: ContextFolder[] = [];

/** Owner-attached read-only reference folders for monorepo/shared-code exploration. */
function ContextFoldersSection() {
  const { projectId, folders } = useApp(useShallow(s => {
    const p = s.projects.find(x => x.id === s.project);
    // Context folders belong to a project; chats without one have none.
    return { projectId: p && !p.plain ? p.id : null, folders: p?.context_folders ?? EMPTY_CONTEXT_FOLDERS };
  }));
  if (!projectId) return null;
  const canAdd = folders.length < MAX_CONTEXT_FOLDERS;
  return (
    <Section
      icon={FolderPlus}
      title="Context folders"
      count={folders.length ? `${folders.length} of ${MAX_CONTEXT_FOLDERS}` : undefined}
      empty={!folders.length && 'Attach up to 5 extra folders so Gemini can read shared code or docs without writing to them.'}
      action={canAdd ? (
        <button
          type="button"
          onClick={() => void addContextFolder(projectId)}
          className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-xs font-normal text-text-2 hover:bg-fill hover:text-text"
        >
          <Plus size={12} aria-hidden="true" />Add
        </button>
      ) : undefined}
    >
      {folders.length > 0 && (
        <ul className="-mx-2 flex flex-col">
          {folders.map(f => (
            <li key={f.id} className="group flex items-center gap-1 rounded-lg px-2 py-1 hover:bg-raised">
              <Folder size={13} className="shrink-0 text-muted" aria-hidden="true" />
              <Tip label={f.path}>
                <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-text">{f.name}</span>
              </Tip>
              <span className="shrink-0 rounded bg-fill px-1.5 py-px text-[10.5px] text-muted">Read-only</span>
              <IconButton
                label={`Open ${f.name} in File Explorer`}
                tipSide="left"
                className="size-6 shrink-0 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100"
                onClick={() => void openContextFolder(projectId, f.id)}
              >
                <FolderOpen size={12} aria-hidden="true" />
              </IconButton>
              <IconButton
                label={`Remove ${f.name}`}
                tipSide="left"
                className="size-6 shrink-0 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100 hover:text-bad"
                onClick={() => void removeContextFolder(projectId, f.id)}
              >
                <X size={12} aria-hidden="true" />
              </IconButton>
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

/** A project file, read-only, in the widened panel. */
function FileView({ f }: { f: NonNullable<ReturnType<typeof useApp.getState>['panelFile']> }) {
  const wrap = useApp(s => s.wrap);
  // Opened at a line (from a check's output): that line is marked and scrolled into view.
  const at = useMemo(() => {
    if (!f.line || f.loading) return null;
    const lines = f.text.split('\n');
    if (f.line > lines.length) return null;
    return { before: lines.slice(0, f.line - 1).map(l => `${l}\n`).join(''), line: lines[f.line - 1], after: lines.slice(f.line).map(l => `\n${l}`).join('').replace(/^\n/, '') };
  }, [f.text, f.line, f.loading]);
  const target = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => { target.current?.scrollIntoView({ block: 'center' }); }, [at]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5">
        <IconButton label={f.check ? 'Back to the check' : 'Back to the panel'} tipSide="bottom" onClick={() => void (f.check ? openCheck(f.check) : openFile(null))}><ArrowLeft size={15} /></IconButton>
        <Tip label={f.path}><span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px]" dir="rtl"><bdi>{f.path}</bdi></span></Tip>
        {at && <span className="shrink-0 text-xs text-muted tabular-nums">line {f.line}</span>}
        {!f.loading && <span className="shrink-0 text-xs text-muted tabular-nums">{fileSize(f.size)}</span>}
        <WrapToggle className="size-7" />
        <Button className="h-7 shrink-0" onClick={() => mentionInDraft(f.path)}><AtSign size={12} />Mention</Button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        {f.loading ? <p className="px-4 py-3 text-[13px] text-muted">Reading</p> : (
          <>
            {f.line && !at && <p className="px-4 pt-3 text-xs text-muted">{f.truncated ? `Line ${f.line} is past the part shown.` : `The file has no line ${f.line} now.`}</p>}
            <pre className={cx('px-4 py-3 font-mono text-[12.5px] leading-[1.55] text-text', wrap ? 'whitespace-pre-wrap [overflow-wrap:anywhere]' : 'w-max min-w-full whitespace-pre')}>
              {at ? <>{at.before}<span ref={target} className="-mx-4 block bg-auto/15 px-4">{at.line || ' '}</span>{at.after}</> : f.text}
            </pre>
            {f.truncated && <p className="px-4 pb-3 text-xs text-muted">Only the first 256 KB is shown.</p>}
          </>
        )}
      </div>
    </div>
  );
}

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
 *  comments gather above the composer and go with the chat's next message. */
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
    <div ref={box} className={cx('mono-block max-h-none py-2', wrap && 'wrap')} role="group" aria-label={`Diff of ${path}`} aria-describedby="diff-keys"
      onKeyDown={onKeyDown} onFocus={e => { const i = Number((e.target as HTMLElement).dataset.line ?? NaN); if (!Number.isNaN(i)) rove(i); }}>
      <span id="diff-keys" className="sr-only">Up and Down arrows move between lines; Enter adds a comment.</span>
      {lines.map((l, i) => {
        const n = lineNumber(l);
        const hunkPatch = l.hunk != null ? hunkPatches.get(l.hunk) : undefined;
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
      <div className={cx('group/line flex', wrap ? 'min-w-0' : 'min-w-max', l.kind)}>
        <span className="w-9 shrink-0 pr-1.5 text-right text-muted tabular-nums select-none">{n ?? ''}</span>
        {n != null ? (
          // A "+" drawn as text, not an icon: thousands of lines must stay cheap to render.
          <button id={`cl-${i}`} data-line={i} type="button" tabIndex={-1} aria-label={`Comment on ${name}`} aria-describedby={`ct-${i}`}
            onClick={() => onOpen(i)}
            className="mx-0.5 flex size-[18px] shrink-0 items-center justify-center self-center rounded bg-accent pb-px font-sans text-sm leading-none font-semibold text-on-primary opacity-0 select-none group-hover/line:opacity-100 focus-visible:opacity-100">
            +
          </button>
        ) : <span className="mx-0.5 w-[18px] shrink-0" />}
        <span id={`ct-${i}`} className={cx('pr-3', wrap ? 'min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]' : 'whitespace-pre')}>{l.text || ' '}</span>
        {hunkAction && hunkPatch && (
          <button type="button" disabled={hunkAction.disabled} onClick={() => hunkAction.onApply(hunkPatch)}
            className="mr-2 ml-auto shrink-0 self-center rounded border border-line-2 bg-surface px-2 py-0.5 font-sans text-[11px] font-medium text-text hover:bg-raised disabled:opacity-50">
            {hunkAction.label}
          </button>
        )}
      </div>
      {notes.map(c => (
        <div key={c.id} className="my-1 mr-3 ml-12 flex items-start gap-2 rounded-lg border border-line bg-surface px-2.5 py-1.5 font-sans text-[13px] whitespace-normal text-text">
          <MessageSquareText size={13} className="mt-0.5 shrink-0 text-muted" />
          <span className="min-w-0 flex-1 break-words">{c.text}</span>
          <IconButton label="Remove this comment" className="size-6" onClick={() => { removeComment(c.id); focusDiffLine(i); }}><X size={12} /></IconButton>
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
    <form className="my-1 mr-3 ml-12 flex flex-col gap-2 rounded-lg border border-line bg-surface p-2 font-sans whitespace-normal"
      onSubmit={e => { e.preventDefault(); save(); }}>
      <label htmlFor={id} className="sr-only">Comment on {name}</label>
      <textarea id={id} autoFocus rows={2} value={note} onChange={e => setNote(e.target.value)} maxLength={2000}
        onKeyDown={e => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onClose(); }
          else if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); save(); }
        }}
        placeholder="What should Gemini change here?"
        className="resize-none rounded-md border border-line bg-surface px-2 py-1.5 text-[13px] text-text outline-none focus:border-accent" />
      <div className="flex items-center justify-end gap-2">
        <span className="mr-auto text-xs text-muted">Goes with your next message</span>
        <Button variant="ghost" className="h-7" onClick={onClose}>Cancel</Button>
        <Button type="submit" variant="primary" className="h-7" disabled={!note.trim()}>Add comment</Button>
      </div>
    </form>
  );
}

/** One file's diff, in the widened panel. */
function DiffView({ d }: { d: NonNullable<ReturnType<typeof useApp.getState>['panelDiff']> }) {
  const busy = useApp(s => !!s.gitBusy);
  const stageable = d.scope === 'staged' || d.scope === 'unstaged';
  const scopeLabel = d.scope === 'base' ? 'Against the base branch'
    : d.scope === 'reply' ? 'In this reply'
    : d.scope === 'staged' ? 'Staged'
    : d.scope === 'unstaged' ? 'Unstaged'
    : 'Not committed';
  const hunkAction = useMemo<HunkAction | undefined>(() => {
    // A patch made from a text that is not exactly the file's would not fit it.
    if (!stageable || d.truncated || d.lossy) return undefined;
    return {
      label: d.scope === 'staged' ? 'Unstage hunk' : 'Stage hunk',
      disabled: busy,
      onApply: patch => void (d.scope === 'staged' ? gitUnstageHunk(d.path, patch, d.workspace) : gitStageHunk(d.path, patch, d.workspace)),
    };
  }, [stageable, d.truncated, d.lossy, d.scope, d.path, d.workspace, busy]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5">
        <IconButton label="Back to the panel" tipSide="bottom" onClick={() => void openDiff(null)}><ArrowLeft size={15} /></IconButton>
        <Tip label={d.path}><span className="min-w-0 flex-1 truncate text-left font-mono text-[12.5px]" dir="rtl"><bdi>{d.path}</bdi></span></Tip>
        <span className="shrink-0 text-xs text-muted">{scopeLabel}</span>
        {stageable && (
          <Button className="h-7 shrink-0" disabled={busy}
            onClick={() => void (d.scope === 'staged' ? gitUnstageFile(d.path, d.workspace) : gitStageFile(d.path, d.workspace))}>
            {d.scope === 'staged' ? <><Minus size={12} />Unstage file</> : <><Plus size={12} />Stage file</>}
          </Button>
        )}
        <WrapToggle className="size-7" />
      </div>
      <div className="min-h-0 flex-1 overflow-auto px-3 py-3">
        {d.lossy && d.text && <p className="mb-2 px-1 text-xs text-muted">This file is not UTF-8 text, so some characters may look wrong here{stageable ? `, and it can only be ${d.scope === 'staged' ? 'unstaged' : 'staged'} whole` : ''}.</p>}
        {d.text ? <CommentableDiff path={d.path} text={d.text} hunkAction={hunkAction} />
          : <p className="px-1 text-[13px] text-muted">{d.truncated ? 'This diff is too large to show.' : d.scope === 'reply' ? 'This reply saved no diff for this file.' : 'Reading the diff'}</p>}
        {d.truncated && d.text && <p className="mt-2 px-1 text-xs text-muted">Only the first 512 KB of this diff is shown.</p>}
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
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5">
        <IconButton label="Back to the panel" tipSide="bottom" onClick={() => void openCommand(null)}><ArrowLeft size={15} /></IconButton>
        <span className={cx('rounded-full px-2 py-px text-xs font-medium whitespace-nowrap', COMMAND_TONE[st.tone])}>{st.word}</span>
        <span className="min-w-0 flex-1 truncate text-xs text-muted tabular-nums">{commandTime(c, now)}</span>
        {c.ended_at == null && !c.stopped && <Button className="h-7 shrink-0" onClick={() => void stopCommand(c.id)}><Square size={12} />Stop</Button>}
      </div>
      <div className="border-b border-line px-4 py-2.5">
        <p className="max-h-32 overflow-y-auto font-mono text-[12.5px] leading-snug break-all whitespace-pre-wrap">{c.command}</p>
        {folder && <Tip label={c.folder}><p className="mt-1 truncate text-xs text-muted">in <span className="font-mono">{folder}</span></p></Tip>}
        {limit && <p className="mt-1 text-xs text-muted">{limit}</p>}
      </div>
      <div ref={box} onScroll={e => { const el = e.currentTarget; atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24; }}
        className="min-h-0 flex-1 overflow-auto">
        {!output ? <p className="px-4 py-3 text-[13px] text-muted">Reading the output</p> : (
          <>
            {output.dropped_bytes > 0 && <p className="px-4 pt-3 text-xs text-muted">The first {fileSize(output.dropped_bytes)} of output are not kept.</p>}
            {text.trim() ? <pre className="px-4 py-3 font-mono text-[12.5px] leading-[1.55] whitespace-pre-wrap break-words text-text">{text}</pre>
              : <p className="px-4 py-3 text-[13px] text-muted">{c.ended_at == null ? 'No output yet.' : 'This command printed nothing.'}</p>}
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
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5">
        <IconButton label="Back to the panel" tipSide="bottom" onClick={() => void openCheck(null)}><ArrowLeft size={15} /></IconButton>
        <span className="font-mono text-sm font-medium">{c.name}</span>
        <span className={cx('rounded-full px-2 py-px text-xs font-medium whitespace-nowrap', CHECK_TONE[v.tone])}>{v.word}</span>
        <span className="min-w-0 flex-1 truncate text-xs text-muted tabular-nums">
          {v.detail && `${v.detail}, `}{ago(c.ended_at ?? c.started_at, now)}{ms != null && `, took ${ms < 1000 ? 'under 1s' : elapsed(ms)}`}
        </span>
        <Button variant="ghost" className="h-7 shrink-0 text-xs" onClick={() => openSettings('actions')}>Edit actions</Button>
      </div>
      <div className="flex flex-col gap-1 border-b border-line px-4 py-2.5">
        <p className="font-mono text-[12.5px] leading-snug [overflow-wrap:anywhere]">{commandLine(c.program, c.args)}</p>
        <p className="text-xs text-muted">in {where == null ? 'the project folder' : <span className="font-mono">{where}</span>}</p>
        {result && <p className={cx('text-xs', c.state === 'stale' ? 'text-auto' : 'text-muted')}>{c.state === 'stale' ? 'Files changed after it ran, so it no longer shows the project as it is. ' : ''}{testedText(result)}</p>}
        {result?.error && <p className="text-xs text-bad">{result.error}</p>}
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        {!result ? <p className="px-4 py-3 text-[13px] text-muted">Reading the result</p> : (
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
            ) : <p className="px-4 py-3 text-[13px] text-muted">It printed nothing.</p>}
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
  const brief = msgs.find(m => m.role === 'user')?.text ?? a.task;
  const replies = msgs.filter(m => m.role === 'gemini');
  // While it runs, the last saved reply (if any) carries on live; before any is saved, a live one stands alone.
  const turns: { m: Message; live: boolean }[] = replies.map((m, i) => {
    const isLive = !!live && i === replies.length - 1 && msgs.at(-1)?.role === 'gemini';
    return { m: isLive ? { ...m, ...live, tools: [...(m.tools ?? []), ...live.tools], blocks: live.blocks.length ? live.blocks : m.blocks } : m, live: isLive };
  });
  if (live && msgs.at(-1)?.role !== 'gemini') turns.push({ m: { role: 'gemini', ...live }, live: true });
  const st = STATE[a.status];
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5">
        <IconButton label="Back to the panel" tipSide="bottom" onClick={() => void openAgent(null)}><ArrowLeft size={15} /></IconButton>
        <span className="font-semibold">{a.handle}</span>
        <span className={cx('rounded-full px-2 py-px text-xs font-medium', st.tone)}>{st.word}</span>
        {a.model && <span className="truncate text-xs text-muted">{a.model}</span>}
        {ACTIVE.includes(a.status) && a.status !== 'stopping' && (
          <Button className="ml-auto h-7" onClick={() => void stopAgents(a.handle)}><Square size={12} />Stop</Button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-5 pt-4 pb-6">
        <p className="mb-5 rounded-xl bg-raised px-3.5 py-2.5 text-[13px] leading-relaxed whitespace-pre-wrap text-text-2">{brief}</p>
        {a.status === 'queued' && <Quiet>{agentLine(a)}</Quiet>}
        {turns.map((t, i) => <GeminiTurn key={`${agentChat?.id}:${i}`} m={t.m} live={t.live} subagent />)}
        {!turns.length && a.result && <p className="text-sm whitespace-pre-wrap">{a.result}</p>}
        {a.error && !ACTIVE.includes(a.status) && <p className="mt-2 rounded-xl border border-bad/30 bg-bad/8 px-3.5 py-2.5 text-sm text-bad">{forYou(a.error)}</p>}
      </div>
    </div>
  );
}

export function Panel() {
  const { project, worktreeChat, agent, diff, file, git, command, check, checkResult, harness } = useApp(useShallow(s => {
    return {
      // A worktree chat and a chat without a project each have their own folder, and Git in it.
      project: s.project, worktreeChat: activeWorktreeChat(s),
      agent: s.agents.find(a => a.handle === s.panelAgent) ?? null, diff: s.panelDiff, file: s.panelFile, git: s.git,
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
  // Opening a wide view moves focus to its Back button, and going back keeps focus in the panel,
  // so keyboard and screen-reader users land where the content changed.
  const view = useApp(s => s.panelFile ? `file:${s.panelFile.path}` : s.panelDiff ? `diff:${s.panelDiff.scope}:${s.panelDiff.path}` : s.panelAgent ? `agent:${s.panelAgent}`
    : s.panelCommand ? `command:${s.panelCommand.id}` : s.panelCheck ? `check:${s.panelCheck.id}` : s.panelHarness ? `harness:${s.panelHarness.run}` : '');
  const aside = useRef<HTMLElement>(null);
  const shown = useRef(view);
  useEffect(() => {
    if (shown.current === view) return;
    const opened = !!view;
    shown.current = view;
    requestAnimationFrame(() => {
      const el = aside.current;
      if (!el || (!opened && !el.contains(document.activeElement) && document.activeElement !== document.body)) return;
      (opened ? el.querySelector<HTMLElement>('[aria-label="Back to the panel"]') : el)?.focus();
    });
  }, [view]);
  const hasChat = useApp(s => !!s.chat);
  const widths = useApp(s => s.widths);
  const wide = !!(agent || diff || file || command || check || harness);
  const place = workspaceKey(project ?? '', worktreeChat);
  const lists = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (!wide && lists.current) lists.current.scrollTop = scrolled.get(place) ?? 0; }, [wide]); // eslint-disable-line react-hooks/exhaustive-deps -- only on coming back
  if (!project) return null;
  return (
    <aside ref={aside} data-region="panel" data-wide={wide || undefined} tabIndex={-1} aria-label="Activity" style={{ width: widths[wide ? 'view' : 'panel'], minWidth: COLUMNS[wide ? 'view' : 'panel'].min }}
      className="panel-surface mr-2 mb-2 flex flex-col overflow-hidden rounded-[14px] outline-none max-w-[calc(100vw-3rem)]">
      {file || diff || agent || command || check || harness ? (
        <Safe key={view} what="view">
          {file ? <FileView f={file} /> : diff ? <DiffView d={diff} /> : agent ? <AgentView a={agent} /> : command ? <CommandView c={command} /> : check ? <CheckView c={check} result={checkResult} /> : <HarnessView />}
        </Safe>
      ) : (
        <>
          <Safe what="project header"><ProjectHead /></Safe>
          <div ref={lists} data-panel-lists onScroll={e => scrolled.set(place, e.currentTarget.scrollTop)} className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
            <Safe what="queue"><UpNext /></Safe>
            <IfDeveloper><Safe what="harness run"><HarnessSection /></Safe></IfDeveloper>
            {/* A new chat has no plan and no changes yet: those sections come with the chat. */}
            {hasChat && <Safe what="plan"><Plan /></Safe>}
            <Safe what="subagents list"><Agents /></Safe>
            {hasChat && <Safe what="list of changes"><Changed /></Safe>}
            <Safe what="file list"><FilesSection /></Safe>
            <Safe what="context folders"><ContextFoldersSection /></Safe>
          </div>
          <Safe key={place} what="Git section">{git?.repo ? <GitFoot git={git} workspace={{ project, chat: worktreeChat }} /> : <GitTrouble />}</Safe>
        </>
      )}
    </aside>
  );
}
