// Git status, staging, commit/push, pull requests, diffs, and project check results.
import { bridge, type GitDiffScope, type PullLink } from '../tauri';
import { PLAIN, pullKey, sendChoice } from '../logic';
import { activeWorktreeChat, err, get, NO_VIEW, panelShown, permOf, prefs, set, showNotice, type State } from './state';

// ---------- git (the activity panel) ----------
let gitRead = 0;
/** Reads the project's (or active chat worktree's) Git state: when the project opens, when a turn ends,
 *  after a commit or push, and when the window comes back to the front. Never polled. */
export async function loadGit() {
  const project = get().project;
  const chat = activeWorktreeChat();
  const read = ++gitRead;
  // A new chat without a project has no folder yet.
  if (!project || (project === PLAIN && !chat)) { set({ git: null, gitError: '', gitSuggest: '' }); return; }
  try {
    const git = await bridge.invoke('git_status', { project, ...(chat ? { chat } : {}) });
    if (read !== gitRead || get().project !== project || activeWorktreeChat() !== chat) return;
    const changes = git.repo && git.uncommitted.length > 0;
    set({ git, gitError: '', ...(!changes ? { gitSuggest: '' } : {}) });
    // Only ask the core for a suggested commit message when the Changes tab is open; CommitBox requests it on mount.
    if (changes && get().panelTab === 'changes') {
      const gitSuggest = await bridge.invoke('git_suggest_message', { project, ...(chat ? { chat } : {}) }).catch(() => '');
      if (read === gitRead && get().project === project && activeWorktreeChat() === chat) set({ gitSuggest });
    }
  } catch (e) {
    if (read === gitRead && get().project === project && activeWorktreeChat() === chat) set({ git: null, gitError: err(e) });
  }
}

/** Lazily fetches a suggested commit message when the Changes tab opens. */
export async function loadGitSuggest() {
  const { project, git } = get();
  const chat = activeWorktreeChat();
  if (!project || !git?.repo || !git.uncommitted.length) return;
  const read = gitRead;
  const gitSuggest = await bridge.invoke('git_suggest_message', { project, ...(chat ? { chat } : {}) }).catch(() => '');
  if (read === gitRead && get().project === project && activeWorktreeChat() === chat) set({ gitSuggest });
}

export type GitWorkspace = { project: string; chat?: string };

function workspaceMatchesCurrent(target?: GitWorkspace): { project: string; chat?: string } | null {
  const project = get().project;
  const chat = activeWorktreeChat();
  if (!project) return null;
  if (target && (target.project !== project || (target.chat ?? undefined) !== (chat ?? undefined))) {
    return null;
  }
  return { project, chat };
}

/** Commits staged changes (when `stagedOnly`) or every change with `message` (or the suggestion), then pushes when asked. */
export async function gitCommit(message: string, push: boolean, stagedOnly = false, target?: GitWorkspace): Promise<boolean> {
  const { gitBusy, gitSuggest, git } = get();
  const ws = workspaceMatchesCurrent(target);
  const text = message.trim() || gitSuggest;
  if (!ws || gitBusy || !text || (push && !git?.repo)) return false;
  const { project, chat } = ws;
  set({ gitBusy: 'commit' });
  try {
    const { sha } = await bridge.invoke('git_commit', { project, ...(chat ? { chat } : {}), message: text, ...(stagedOnly ? { stagedOnly: true } : {}) });
    if (push && git?.repo) {
      set({ gitBusy: 'push' });
      await bridge.invoke('git_push', { project, ...(chat ? { chat } : {}), shown: { branch: git.branch, commit: sha, upstream: git.upstream } });
    }
    return true;
  } catch (e) {
    // Stopped by the user: done as asked, not a failure.
    showNotice(err(e), err(e).startsWith('The commit was stopped'));
    return false;
  } finally {
    set({ gitBusy: '' });
    void loadGit();
  }
}

/** Ends the commit that runs, with its hooks. The commit then fails, and `gitCommit` says so. */
export async function gitCommitStop() {
  try { await bridge.invoke('git_commit_stop', {}); } catch (e) { showNotice(err(e)); }
}

async function runStageAction(path: string, work: (project: string, chat?: string) => Promise<unknown>, target?: GitWorkspace): Promise<boolean> {
  const { gitBusy } = get();
  const ws = workspaceMatchesCurrent(target);
  if (!ws || gitBusy) return false;
  const { project, chat } = ws;
  set({ gitBusy: 'stage' });
  try {
    await work(project, chat);
    const open = get().panelDiff;
    if (open && open.path === path && (open.scope === 'staged' || open.scope === 'unstaged') && get().project === project && activeWorktreeChat() === chat) {
      const read = ++diffRead;
      const refreshed = await bridge.invoke('git_diff', { project, ...(chat ? { chat } : {}), path, scope: open.scope }).catch(() => null);
      if (read === diffRead && get().panelDiff?.path === path && get().panelDiff?.scope === open.scope && get().project === project && activeWorktreeChat() === chat) {
        if (!refreshed || !refreshed.text) set({ panelDiff: null });
        else set({ panelDiff: { path, scope: open.scope, ...refreshed, workspace: { project, chat } } });
      }
    }
    return true;
  } catch (e) {
    showNotice(err(e));
    return false;
  } finally {
    set({ gitBusy: '' });
    void loadGit();
  }
}

export const gitStageFile = (path: string, target?: GitWorkspace) => runStageAction(path, (project, chat) => bridge.invoke('git_stage_file', { project, ...(chat ? { chat } : {}), path }), target);
export const gitUnstageFile = (path: string, target?: GitWorkspace) => runStageAction(path, (project, chat) => bridge.invoke('git_unstage_file', { project, ...(chat ? { chat } : {}), path }), target);
export const gitStageHunk = (path: string, patch: string, target?: GitWorkspace) => runStageAction(path, (project, chat) => bridge.invoke('git_stage_hunk', { project, ...(chat ? { chat } : {}), path, patch }), target);
export const gitUnstageHunk = (path: string, patch: string, target?: GitWorkspace) => runStageAction(path, (project, chat) => bridge.invoke('git_unstage_hunk', { project, ...(chat ? { chat } : {}), path, patch }), target);

export async function gitPush(target?: GitWorkspace): Promise<boolean> {
  const { gitBusy, git } = get();
  const ws = workspaceMatchesCurrent(target);
  if (!ws || gitBusy || !git?.repo) return false;
  const { project, chat } = ws;
  set({ gitBusy: 'push' });
  const { branch, commit, upstream } = git;
  try { await bridge.invoke('git_push', { project, ...(chat ? { chat } : {}), shown: { branch, commit, upstream } }); return true; } catch (e) { showNotice(err(e)); return false; } finally { set({ gitBusy: '' }); void loadGit(); }
}

// ---------- pull requests ----------
let pullsRead = 0, pullsAt = 0, pullsBranch = '', pullsKey = '';
/** What GitHub knows is read again at most this often, unless the branch changed or the user asks. */
const PULLS_REST = 30_000;

/** Reads the open branch's pull request. Before the user pressed Show once, only whether there is a place to look. */
export async function loadPulls(again = false) {
  const { project, git, github } = get();
  const chat = activeWorktreeChat();
  if (!project || !git?.repo) { pullsRead++; pullsBranch = ''; set({ pulls: null, pullsError: '' }); return; }
  const branch = JSON.stringify([project, chat, git.branch]), key = JSON.stringify([git.upstream, git.ahead, git.head, github]);
  if (branch !== pullsBranch) set({ pulls: null, pullsError: '' });
  else if (!again && key === pullsKey && Date.now() - pullsAt < PULLS_REST) return;
  [pullsBranch, pullsKey, pullsAt] = [branch, key, Date.now()];
  const read = ++pullsRead;
  try {
    const pulls = await bridge.invoke('pr_status', { project, ...(chat ? { chat } : {}), look: github });
    if (read === pullsRead) set({ pulls, pullsError: '' });
  } catch (e) {
    // What was read before stays: a lost connection says nothing new about the pull request.
    if (read === pullsRead) set({ pullsError: err(e) });
  }
}

/** Several cards ask in the same moment, for the same ones: GitHub hears it once. */
const standingsAt = new Map<string, number>();
let standingsDue: PullLink[] = [];
export function loadStandings(links: PullLink[]) {
  const s = get(), over = (l: PullLink) => ['merged', 'closed'].includes(s.standings[pullKey(l)]?.state);
  const due = links.filter(l => !over(l) && Date.now() - (standingsAt.get(pullKey(l)) ?? 0) >= PULLS_REST);
  if (!s.github || !due.length) return;
  if (!standingsDue.length) setTimeout(async () => {
    const asked = standingsDue;
    standingsDue = [];
    // Without an answer the cards keep the number and the link.
    const found = await bridge.invoke('pr_states', { links: asked }).catch(() => []);
    if (found.length) set(s => ({ standings: { ...s.standings, ...Object.fromEntries(found.map(f => [pullKey(f), f])) } }));
  }, 50);
  for (const l of due) standingsAt.set(pullKey(l), Date.now());
  standingsDue.push(...due);
}

export function showPulls(on: boolean) {
  prefs.set('progravity.github', on);
  set({ github: on });
  return loadPulls(true);
}

/** One step on the pull request at a time. Returns whether it worked. */
export async function onPulls(busy: Exclude<State['prBusy'], ''>, target: GitWorkspace, work: (at: { project: string; chat?: string }) => Promise<unknown>): Promise<boolean> {
  const ws = workspaceMatchesCurrent(target);
  if (!ws || get().prBusy || get().gitBusy) return false;
  set({ prBusy: busy });
  try {
    await work({ project: ws.project, ...(ws.chat ? { chat: ws.chat } : {}) });
    return true;
  } catch (e) {
    showNotice(err(e));
    return false;
  } finally {
    set({ prBusy: '' });
  }
}

export const createBranch = (name: string, target: GitWorkspace) => onPulls('branch', target, async at => {
  await bridge.invoke('git_branch_create', { ...at, name });
  await loadGit();
});

/** Pushes the branch and opens the pull request. */
export const openPull = (pull: { title: string; body: string; base: string; draft: boolean; approved: { repo: string; into: string; public: boolean; branch: string; head: string } }, target: GitWorkspace) => onPulls('open', target, async at => {
  // The push may have gone through although GitHub then refused.
  try { await bridge.invoke('pr_open', { ...at, ...pull }); } finally { void loadGit().then(() => loadPulls(true)); }
});

export const postComment = (repo: string, number: number, text: string, answers: number | undefined, target: GitWorkspace) => onPulls('post', target, async at => {
  await bridge.invoke('pr_comment', { ...at, repo, number, text, ...(answers ? { answers } : {}) });
  void loadPulls(true);
});


/** Gemini fixes failing checks of the pull request in the open chat, until all pass. */
export const watchPull = (repo: string, number: number, on: boolean, target: GitWorkspace) => onPulls('watch', target, async at => {
  const s = get();
  if (!s.chat) return;
  await bridge.invoke('pr_watch', { project: at.project, chat: s.chat, repo, number, on, ...sendChoice(s.modes, s.choice), permission: permOf(s, s.chat) });
  await loadPulls(true);
});

let diffRead = 0;
/** What a reply or this chat did to a file, from the saved steps, in the panel's Changes. */
export function showDiff(scope: 'reply' | 'chat', path: string, text: string, reply: string | null = get().changesOf.reply) {
  diffRead++;
  set({ ...NO_VIEW, panelTab: 'changes', changesOf: { scope, reply }, panelDiff: { path, scope, text, truncated: false }, ...panelShown() });
}

export async function openDiff(path: string | null, scope: GitDiffScope = 'uncommitted') {
  const project = get().project;
  const read = ++diffRead;
  if (!path || !project) { set({ panelDiff: null }); return; }
  const chat = activeWorktreeChat();
  const workspace = { project, chat };
  set({ ...NO_VIEW, panelTab: 'changes', changesOf: { ...get().changesOf, scope: scope === 'base' ? 'base' : 'uncommitted' }, panelDiff: { path, scope, text: '', truncated: false, loading: true, workspace }, ...panelShown() });
  try {
    const d = await bridge.invoke('git_diff', { project, ...(chat ? { chat } : {}), path, scope });
    const open = get().panelDiff;
    if (read === diffRead && open?.path === path && open.scope === scope && get().project === project && activeWorktreeChat() === chat) {
      set({ panelDiff: { path, scope, ...d, workspace } });
    }
  } catch (e) {
    if (read === diffRead && get().panelDiff?.path === path) set({ panelDiff: null });
    showNotice(err(e));
  }
}

// ---------- check results ----------
let checksRead = 0;
/** The open project's check results. Reading also compares them with the project now (the core marks
 *  a result out of date when files changed), so this runs on open, on focus and on the core's event. */
export async function loadChecks() {
  const project = get().project;
  const chat = activeWorktreeChat();
  const read = ++checksRead;
  if (!project) return;
  try {
    const checks = await bridge.invoke('checks_list', { project, ...(chat ? { chat } : {}) });
    if (read === checksRead && get().project === project && activeWorktreeChat() === chat) set({ checks });
  } catch { if (read === checksRead && get().project === project && activeWorktreeChat() === chat) set({ checks: [] }); }
  const open = get().panelCheck;
  if (open && read === checksRead && get().project === project && activeWorktreeChat() === chat) void loadCheck(open.id);
}

let checkRead = 0;
async function loadCheck(id: string) {
  const project = get().project;
  const read = ++checkRead;
  if (!project) return;
  const current = () => read === checkRead && get().panelCheck?.id === id && get().project === project;
  try {
    const result = await bridge.invoke('check_get', { project, id });
    if (current()) set({ panelCheck: { id, result } });
  } catch (e) {
    // Evicted, or its action was deleted.
    if (current()) { set({ panelCheck: null }); showNotice(err(e)); }
  }
}

/** Shows one check result and its saved output in the widened panel (null closes it). */
export async function openCheck(id: string | null) {
  if (!id) { set({ panelCheck: null }); return; }
  set({ panelAgent: null, agentChat: null, panelDiff: null, panelFile: null, panelCommand: null, panelCheck: { id, result: null }, panelHarness: null, ...panelShown() });
  await loadCheck(id);
}

