// App state and every call to the core. Components read from here and call the actions.
import { create } from 'zustand';
import { bridge, type PullLink, type PullStanding, type Aside, type PlanEdit, type FileShown, type Added, type BinBack, type Detached, type AgentInfo, type Ask, type Attachment, type OpenAsk, type BangEntry, type CoreSettings, type CheckResult, type CheckState, type CheckSummary, type Block, type ChatSummary, type CommandOutput, type QueueSnapshot, type RemovedFile, type CommandSummary, type Context, type Events, type Accounts, type FileScope, type LimitOffer, type GitDiffScope, type GitScope, type GitStatus, type GoalCheck, type HookRunEvent, type HooksStatus, type Input, type LocalBridgeStatus, type McpServerInfo, type ProjectConfigName, type McpServersStatus, type PermissionRulesSnapshot, type PromptInfo, type QuitWork, type RewindMode, type RewindResult, type RuleEffect, type RuleKind, type Schedule, type ScheduleInput, type StorageReport, type StartupState, type Message, type Modes, type Perm, type Project, type Pulls, type QuestionAnswer, type RelayInfo, type TerminalSnapshot, type Theme, type ToolEvent, type UndoFile, type UpdateStatus, type Usage, type WorktreeHandoff, type HarnessResult, type HarnessRun, type Exported, type FoundMessage, type ImportChoices, type Imported, type Wakes } from './tauri';
import { pullKey, styleName, afterLimit, appendDraft, bulkPlan, chatRoot, columnWidth, COMMAND_ASKS, type Column, fileSize, chatAtSlot, findChat, isNewChatPerm, type NewChatPerm, PLAIN, inputWaits, nextWaitingChat, ownComment, PERMS, plainText, searchWords, sendChoice, share, stepChat, stricter, waitingChats, withComments, type DiffComment, type ModeChoice } from './logic';
import { buildFixAllPrompt, buildFixPrompt, buildReviewPrompt, snapshotCheckBaseline, type ReviewFinding } from './review';
import { buildGoalContinuePrompt, buildGoalStartPrompt, clampGoalTurns, checkToRun, evaluateGoalTurn, hydrateGoals, waitForRunningCheck, type GoalRun } from './goal';
import { chooseContextFolder, chooseFiles, chooseFolder } from './Browse';
import { draftKey, putDraft, putKept, type Drafts, type Kept } from './drafts';
import { foldPaste, marksIn, unfold, usedPastes, type Pastes } from './pastes';
import { harnessTask } from './harness';
import { appendOutput, withEarly } from './terminal';
import { prefs } from './theme';

export { prefs };

/** An approval on screen. `why`: the reason being written for a denial (null while its field is shut). */
export type ShownAsk = Ask & { due?: number; why?: string | null };

/** A reply at work in a chat. */
export interface Turn { turn: number; turnPerm: Perm | null; live: Live }
/** The reply being written. Only events of this turn change it. */
export interface Live {
  blocks: Block[];
  status: string;
  tools: ToolEvent[];
  /** What Gemini thinks now, in one plain line. Gone when text or a step comes. */
  thought?: string | null;
  ask?: ShownAsk | null;
  note?: string;
  started: number;
  reconnecting?: boolean;
  /** When Gemini last did anything in this turn (text, a step, a card): the working line says when it goes quiet. */
  heard: number;
  /** The text between steps so far (provisional; null when the core cannot place it). Always set on a live
   *  reply, so a saved reply's segments never stand in for it. */
  segments: Message['segments'] | null;
  /** Gemini's usage limit was reached: continue on another account? `due`: when the core stops waiting. */
  offer?: (LimitOffer & { due: number; answered?: 'continue' | 'stop' }) | null;
}

/** New chats never start in Auto or Full access by themselves. */
export type NewChatMode = 'last' | NewChatPerm;
/** The panel's lists: what goes on in the chat, what changed, and the project's files. */
export type PanelTab = 'overview' | 'changes' | 'files';
export type SettingsSection = 'general' | 'accounts' | 'permissions' | 'instructions' | 'actions' | 'schedules' | 'connection' | 'storage' | 'about';

export interface State {
  projects: Project[];
  chats: ChatSummary[];
  conn: string;
  relay: string | null;
  relayNotice: RelayInfo['relayNotice'];
  tokenKept: boolean;
  signIn: boolean;
  /** Harness² shows only in developer mode (PROGRAVITY_DEVELOPER=1): it is the team's tool, not a user feature. */
  developer: boolean;
  project: string | null;
  chat: string | null;
  messages: Message[];
  /** The chat `messages` were read for: none while it is still being read. */
  messagesOf: string | null;
  /** How many older messages of the open chat are kept outside it (Earlier.tsx shows them). */
  earlier: number;
  /** How full the open chat's Gemini conversation is (null for a new chat or until read). */
  context: Context | null;
  /** A chat that Gemini works in, with its turn, mode and live text: the open one if it is at work, else any. */
  running: string | null;
  turn: number | null;
  /** The mode the running turn works in; each chat keeps the user's own choice (see `boxPerm`). */
  turnPerm: Perm | null;
  live: Live | null;
  /** The other chats at work, when several are at once (chat/apart.rs in the core). */
  others: Record<string, Turn>;
  /** Approvals of subagents whose own chat runs no reply now, by that chat, oldest first: one per subagent. */
  asks: Record<string, (ShownAsk & { turn: number })[]>;
  /** Steps that had waited (`waits`) and that the user allowed: each runs now, until its result is there. */
  allowed: string[];
  /** chat_send is waiting for the core; turn events are queued until it answers. */
  sending: boolean;
  switching: boolean;
  modes: Modes | null;
  /** Gemini's model list could not be read: the menu says so, and opening it reads the list again. */
  modesFailed: boolean;
  choice: ModeChoice;
  /** The mode picked for the new chat being written; none picked: `startPerm`. A saved chat has its own. */
  perm: Perm | null;
  /** The last of Plan, Ask first and Accept edits the user worked in: what "Last used" means for a new chat. */
  lastPerm: NewChatPerm;
  usage: Usage | null;
  notice: string;
  /** The notice is good news (an update installed, a change applied), not a problem. */
  noticeOk: boolean;
  /** Where it was raised: one from Settings shows there and goes when Settings closes. */
  noticeIn: State['view'];
  sendError?: boolean;
  draft: string;
  /** What was typed into a card or a page and not sent or saved yet (`useKept`): looking elsewhere, or a
   *  restart, loses nothing. */
  kept: Kept;
  /** Files for the next message, in order; `preview` is an object URL for an image's thumbnail. */
  attachments: (Attachment & { preview?: string })[];
  /** File selection or paste is still being registered for this draft. */
  attaching: number;
  /** Files are being dragged over the window. */
  dragging: boolean;
  /** Bumped when the thread should jump to its end (a chat opened, a message sent). */
  toBottom: number;
  /** The thread is scrolled away from its end (the composer then offers Jump to latest). */
  scrolledUp: boolean;
  /** How much of the thread's end the cards and notices above the message box cover, in CSS pixels. */
  /** Long pastes that stand as marks in the message box or a kept draft (pastes.ts). */
  pastes: Pastes;
  /** Comments on diff lines, each for the chat that was open; they go with that chat's next message. */
  comments: DiffComment[];
  /** Long lines in code, diffs, files and command output wrap instead of scrolling sideways. */
  wrap: boolean;
  view: 'chat' | 'settings';
  section: SettingsSection;
  /** The setting to show on that page, by its name; a new object each time it is asked for. */
  settingAt: { name: string } | null;
  theme: Theme;
  enterSends: boolean;
  newChatMode: NewChatMode;
  /** Saved core settings, and whether this run draws with the graphics card. */
  core: { settings: CoreSettings; gpuNow: boolean; subagentsAvailable?: boolean } | null;
  /** Non-empty when reading saved core settings failed (gates workspace until retried). */
  coreError: string;
  /** Why the last restart request was refused. */
  restartNote: string;
  /** Why the last subagent setting was not saved. */
  subagentNote: string;
  /** The stable-address setup in progress or its last result (never the token). */
  relayBusy: boolean;
  relayStatus: string;
  /** The app waits for the user on Cloudflare's page in their browser. */
  relaySigning: boolean;
  /** The open chat's subagents, oldest first. */
  agents: AgentInfo[];
  /** The subagent shown in the widened panel (its handle), and its own chat. */
  panelAgent: string | null;
  agentChat: { id: string; messages: Message[]; live: Live | null } | null;
  /** The side questions of each chat whose card is open, and the one it shows. */
  asides: Record<string, { list: Aside[]; at: number } | undefined>;
  /** Messages waiting across all chats, in the order they run, and why the queue is paused (queue_list). */
  queue: QueueSnapshot | null;
  /** Commands Gemini ran in the open chat, running ones first (command_list). */
  commands: CommandSummary[];
  /** Chats where Gemini can still go on by itself after background work, or whose result waits for the user. */
  wakes: Record<string, Wakes>;
  /** The command shown in the widened panel, with its kept output (null until read). */
  panelCommand: { id: number; output: CommandOutput | null } | null;
  /** The open chat's question or plan waiting for the user, and its queued and steering messages. */
  input: Input | null;
  /** Replies in the open chat whose file edits can be undone (chat_checkpoints). */
  checkpoints: string[];
  /** Files Undo or rewind deleted in the open chat whose copies are kept (30 days), newest first. */
  removed: RemovedFile[];
  /** The project's Git state (null until read, or when it could not be read: then `gitError`). */
  git: GitStatus | null;
  /** The open branch's pull request, once GitHub was asked; `github`: the user said that the app may ask. */
  pulls: Pulls | null; pullsError: string; github: boolean;
  /** How the pull requests on the subagents' cards stand, by `pullKey`. */
  standings: Record<string, PullStanding>;
  prBusy: '' | 'read' | 'branch' | 'open' | 'post' | 'collect' | 'watch';
  gitError: string;
  /** A commit message Git's changes suggest, shown until the user types one. */
  gitSuggest: string;
  gitBusy: '' | 'commit' | 'push' | 'stage';
  /** The diff in the wide panel: Git's (uncommitted, staged, unstaged, or against base), or one reply's own edits. */
  panelDiff: { path: string; scope: GitDiffScope | 'reply' | 'chat'; text: string; truncated: boolean; loading?: boolean; lossy?: boolean; workspace?: { project: string; chat?: string } } | null;
  /** A project file previewed in the widened panel (read-only). */
  panelFile: FileShown & { path: string; loading: boolean; line?: number; check?: string } | null;
  /** The open project's latest check result per action (null until read). */
  checks: CheckSummary[] | null;
  /** Saved check-state baselines per project for detecting newly failing checks during reviews. */
  checkBaselines: Record<string, Record<string, CheckState>>;
  /** A "Review my changes" bundle is being prepared or sent. */
  reviewBusy: boolean;
  /** One check result in the widened panel, with its saved output once read. */
  panelCheck: { id: string; result: CheckResult | null } | null;
  /** Files picked with @ for the draft; only those still written as @path in it are sent. */
  mentions: string[];
  /** Saved slash commands for the open project (null until read). */
  prompts: PromptInfo[] | null;
  /** The answer styles of the open project, the app's own among them. */
  styles: PromptInfo[] | null;
  /** The core's startup steps; the workspace opens when they are done or 2.5 s after start. */
  startup: StartupState | null;
  launched: boolean;
  /** This start began before the first-run steps were done: the workspace waits until Gemini is fully ready. */
  firstRun: boolean;
  /** Restarted after a stable-address setup in Settings: the workspace waits until Gemini is linked there. */
  relinking: boolean;
  /** Messages sent before Gemini was ready, each for its own chat: they go out by themselves once it is
   *  connected (`sendHeld`). */
  held: Outgoing[];
  /** The Google accounts Gemini can run on (null until read). */
  accounts: Accounts | null;
  /** An account being added ("add"), switched to or removed (its id). */
  accountBusy: string;
  /** Why the last account change failed. */
  accountNote: string;
  /** The open chat's next message starts a fresh Gemini conversation (/compact), with these notes. */
  compactNotes: string | null;
  /** The open chat's Gemini conversation is gone; its next message starts a new one. */
  detached: Detached | null;
  /** The open forked chat's pending reviewed handoff preamble (until its first message sends). */
  forkPreamble: string | null;
  /** Handoff preview / fork dialog state. */
  handoffDialog: { chat: string; mode: 'compact' | 'fork' } | null;
  /** Per-chat Git worktree create / handoff dialog state. */
  worktreeDialog: { mode: 'create'; project: string } | { mode: 'handoff'; chat: string } | null;
  worktreeBusy: boolean;
  /** Explicit /imagine or /video confirmation awaiting user sign-off after viewing quota. */
  pendingMediaGen: { kind: MediaKind; prompt: string; chat: string | null; project: string; rawDraft: string; files: Attachment[] } | null;
  /** Inline Goal mode setup card (null when closed). */
  goalSetup: { chat: string | null; project: string | null; objective: string; maxTurns?: number; requiredCheck?: string;
    /** The message the card was opened with: it leaves the message box once the goal has started. */
    from?: string } | null;
  /** Persisted receipt-backed Goal runs, keyed by chat ID. */
  goals: Record<string, GoalRun>;
  /** Chats whose old conversation Gemini is writing its handoff notes in, with that background turn
   *  (chat/snapshot.rs). One per chat; the main and the extra page can each run one. */
  snapshots: Record<string, number>;
  /** Archived chats (they leave the project lists; null until read). */
  archived: ChatSummary[] | null;
  /** The app's own update (update.rs); null until read. */
  update: UpdateStatus | null;
  /** Why the last update attempt failed, in words. */
  updateNote: string;
  /** The notes of the version now running, when it came as an update. */
  whatsNew: { version: string; notes: string } | null;
  /** The projects-and-chats sidebar is shown (Ctrl+B). */
  sidebar: boolean;
  /** The widths the user dragged the sidebar and the panel to (logic.ts `COLUMNS`). */
  widths: Record<Column, number>;
  /** In a compact window the sidebar folds away; this opens it over the chat (the saved choice stays). */
  navOpen: boolean;
  /** In a narrow window the panel folds away; this opens it over the chat. Opening a wide view
   *  (a subagent, a diff, a file, a command or a check) sets it, so the view shows. */
panelOpen: boolean;
  /** In a wide window: whether the user opened or closed the panel in a chat ('' is a new one). Without a word from them it
   *  opens when the chat has something to show there (logic.ts `panelHasWork`). */
  panelChoice: Record<string, boolean>;
  panelTab: PanelTab;
  changesOf: { scope: ChangesScope; reply: string | null };
  /** Text size as a page zoom, one of ZOOMS. */
  zoom: number;
  /** Find in chat (Ctrl+F): the words looked for, or null while the bar is closed. */
  find: string | null;
  /** Find in chat was opened from a search in the messages: the message it found, counted from the chat's first one,
   *  the start of the line it showed, and its words (logic.ts `searchWords`). Gone once the user types in the bar. */
  foundAt: { message: number; line: string; words: string[] } | null;
  /** The shortcut sheet (Ctrl+/) is open. */
  keys: boolean;
  /** Quit was chosen while this still runs: the question is on screen. */
  quitAsked: QuitWork | null;
  /** The command palette (Ctrl+K) is open. */
  palette: boolean;
  /** Work folds default to expanded across the thread (Ctrl+O). */
  expandedWork: boolean;
  /** Chats picked in the sidebar with Ctrl-click or Shift-click, for Move to project or Archive; `pickFrom`
   *  is the last one clicked, where a Shift-click range starts. */
  picked: string[];
  /** The start-up list of interrupted chats was hidden for this run (Keep paused hides it for good). */
  interruptedHidden: boolean;
  /** Settings -> Storage: sizes of the data folder's parts, read when the page opens. */
  storage: StorageReport | null;
  pickFrom: string | null;
  /** Transient undo toast for reversible actions (Archive, Queue remove). */
  undoToast: { id: number; text: string; actionLabel: string; undo: () => Promise<void> } | null;
  /** Whether the bottom integrated ConPTY terminal pane is open (Ctrl+`). */
  terminalOpen: boolean;
  /** Live or exited ConPTY terminal session state per project. */
  terminals: Record<string, (TerminalSnapshot & { error?: string }) | undefined>;
  /** Full checkpoint rewind dialog (chat id when open). */
  rewindDialog: string | null;
  /** The reply the dialog starts at; the last one otherwise. */
  rewindFrom: string | null;
  /** Inline `!` shell command outputs queued for the open chat's next prompt. */
  pendingBangs: BangEntry[];
  /** An inline `!` shell command is currently running. */
  bangBusy: boolean;
  /** Recent lifecycle hook runs per chat (latest 20). */
  hookRuns: Record<string, HookRunEvent[]>;
  /** Persistent global and open-project permission rules. */
  permissionRules: PermissionRulesSnapshot | null;
  /** Lifecycle hooks configuration snapshot. */
  hooksStatus: HooksStatus | null;
  /** Configured external local MCP servers snapshot. */
  mcpStatus: McpServersStatus | null;
  /** In-app scheduled automations. */
  schedules: Schedule[] | null;
  /** Owner-only local agent bridge status. */
  bridgeStatus: LocalBridgeStatus | null;
  /** The open project's Harness² runs, newest first. */
  harnessRuns: HarnessRun[];
  /** The "Tune the harness with this task" confirmation. */
  harnessDialog: { project: string; chat: string | null; task: string } | null;
  /** A finished run's result in the widened panel. */
  panelHarness: { run: string; result: HarnessResult | null; error: string } | null;
}

/** Text size (R9). Ctrl+= and Ctrl+- step through these; Ctrl+0 is 100 %. */
// Up to 200 %, which WCAG asks text to reach (1.4.4); with Windows at 200 % scale that is 400 %.
export const ZOOMS = [0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];
const savedZoom = prefs.get<number>('progravity.zoom', 1);
const savedPerm = prefs.get<unknown>('progravity.perm', null);
const savedTheme = prefs.get<Theme>('progravity.theme', 'system');
const savedNew = prefs.get<NewChatMode>('progravity.newChatMode', 'last');

export const useApp = create<State>(() => ({
  projects: [], chats: [], conn: '', relay: null, relayNotice: null, tokenKept: false, signIn: false, developer: false,
  project: prefs.get<string | null>('progravity.project', null), chat: prefs.get<string | null>('progravity.chat', null),
  messages: [], messagesOf: null, earlier: 0, context: null, running: null, turn: null, turnPerm: null, live: null, others: {}, asks: {}, allowed: [], sending: false, switching: false,
  modes: null, modesFailed: false, choice: prefs.get<ModeChoice>('progravity.mode', {}), perm: null, lastPerm: isNewChatPerm(savedPerm) ? savedPerm : 'ask',
  usage: null, notice: '', noticeOk: false, noticeIn: 'chat', draft: '', kept: prefs.get<Kept>('progravity.kept', {}), attachments: [], attaching: 0, dragging: false, toBottom: 0, scrolledUp: false, pastes: {}, comments: savedComments(), wrap: prefs.get('progravity.wrap', false),
  view: 'chat', section: 'general', settingAt: null,
  theme: ['system', 'light', 'dark'].includes(savedTheme) ? savedTheme : 'system',
  enterSends: prefs.get<boolean>('progravity.enterSends', true) !== false,
  newChatMode: isNewChatPerm(savedNew) ? savedNew : 'last',
  relayBusy: false, relayStatus: '', relaySigning: false, core: null, coreError: '', restartNote: '', subagentNote: '',
  agents: [], panelAgent: null, agentChat: null, asides: {}, queue: null, commands: [], wakes: {}, panelCommand: null, input: null, checkpoints: [], removed: [],
  pulls: null, pullsError: '', standings: {}, github: prefs.get<boolean>('progravity.github', false), prBusy: '',
  git: null, gitError: '', gitSuggest: '', gitBusy: '', panelDiff: null, panelFile: null, mentions: [], prompts: null, styles: null, checks: null,
  checkBaselines: prefs.get<Record<string, Record<string, CheckState>>>('progravity.checkBaselines', {}), reviewBusy: false, panelCheck: null,
  startup: null, launched: false, firstRun: false, relinking: prefs.get<boolean>('progravity.relinking', false), held: [],
  accounts: null, accountBusy: '', accountNote: '', compactNotes: null, detached: null, forkPreamble: null, handoffDialog: null, worktreeDialog: null, worktreeBusy: false, pendingMediaGen: null,
  goalSetup: null, goals: hydrateGoals(prefs.get<Record<string, GoalRun>>('progravity.goals', {})),
  snapshots: {}, archived: null,
  sidebar: prefs.get<boolean>('progravity.sidebar', true) !== false,
  widths: savedWidths(), panelOpen: false, panelTab: 'overview', changesOf: { scope: 'uncommitted', reply: null }, panelChoice: prefs.get<Record<string, boolean>>('progravity.panelChoice', {}), navOpen: false,
  zoom: ZOOMS.includes(savedZoom) ? savedZoom : 1, find: null, foundAt: null, keys: false, quitAsked: null,
  palette: false, expandedWork: prefs.get<boolean>('progravity.expandedWork', false) === true, undoToast: null, picked: [], pickFrom: null, interruptedHidden: false, storage: null,
  terminalOpen: false, terminals: {},
  rewindDialog: null, rewindFrom: null, pendingBangs: [], bangBusy: false, hookRuns: {},
  permissionRules: null, hooksStatus: null, mcpStatus: null, schedules: null, bridgeStatus: null,
  harnessRuns: [], harnessDialog: null, panelHarness: null,
  update: null, updateNote: '', whatsNew: prefs.get<{ version: string; notes: string } | null>('progravity.whatsNew', null),
}));

const get = useApp.getState;
const set = useApp.setState;
const err = (e: unknown) => String(e);

// Each chat keeps its own draft (drafts.ts): typed text is saved per chat and comes back with it.
let drafts = prefs.get<Drafts>('progravity.drafts', {});
let draftAt = draftKey(get().chat, get().project);
let draftSave = 0;
const saveDrafts = () => { clearTimeout(draftSave); draftSave = 0; prefs.set('progravity.drafts', drafts); prefs.set('progravity.kept', get().kept); };
const saveDraftsSoon = () => { clearTimeout(draftSave); draftSave = setTimeout(saveDrafts, 300) as unknown as number; };
export const kept = <T>(key: string): T | undefined => get().kept[key]?.value as T | undefined;
/** Keeps `value` under `key`; without one (sent, saved, dropped) the key goes. */
export function keep(key: string, value?: unknown) {
  if (value === undefined && !(key in get().kept)) return;
  set(s => ({ kept: putKept(s.kept, key, value) }));
  saveDraftsSoon();
}
set({ draft: drafts[draftAt]?.text ?? '', pastes: drafts[draftAt]?.pastes ?? {} });
const saveBox = (key: string, s: State) => putDraft(drafts, key, s.draft, Date.now(), usedPastes(s.pastes, [s.draft]));
useApp.subscribe((s, prev) => {
  if (s.comments !== prev.comments) prefs.set('progravity.comments', s.comments.slice(-200));
  const key = draftKey(s.chat, s.project);
  if (key !== draftAt) {
    drafts = saveBox(draftAt, prev);
    draftAt = key;
    // A draft set in the same update as the switch is meant for the chat it switches to.
    if (s.draft !== prev.draft) drafts = putDraft(drafts, key, s.draft);
    set({ draft: drafts[key]?.text ?? '', pastes: drafts[key]?.pastes ?? {} });
    saveDrafts();
  } else if (s.draft !== prev.draft) {
    drafts = saveBox(key, s);
    saveDraftsSoon();
  }
});
globalThis.addEventListener?.('beforeunload', saveDrafts);
/** After a send from (chat, project): clears that chat's draft when `sent` says it is what went out,
 *  wherever it is kept now, so a sent message never comes back as a draft after a switch. */
function clearDraftOf(chat: string | null, project: string | null, sent: (draft: string) => boolean): boolean {
  const key = draftKey(chat, project);
  if (key === draftAt) {
    if (!sent(get().draft)) return false;
    set({ draft: '', pastes: {} });
    return true;
  }
  if (!drafts[key] || !sent(drafts[key].text)) return false;
  drafts = putDraft(drafts, key, '');
  saveDrafts();
  return true;
}
/** A new chat got its id while its first message was on the way: what was typed since then goes with it. Call
 *  it just before the switch. */
function draftToChat(project: string, id: string) {
  if (draftAt !== draftKey(null, project)) return;
  drafts = putDraft(saveBox(draftKey(id, project), get()), draftAt, '');
  draftAt = draftKey(id, project);
  saveDrafts();
}
export const showNotice = (text: string, ok = false) => set({ notice: text, noticeOk: ok, noticeIn: get().view, sendError: false });
/** The chat comes back on screen: what Settings had to say was read there. */
const toChat = (s = get()): Partial<State> => ({ view: 'chat', ...(s.view === 'settings' && s.noticeIn === 'settings' ? { notice: '' } : {}) });

// A failed send belongs to the composer that submitted it. Keep global notices
// (storage errors, update results) when changing chats or retrying.
function sendFailed(e: unknown, chat: string | null, project: string | null) {
  if (get().chat !== chat || get().project !== project) {
    const title = findChat(get(), chat)?.title;
    showNotice(`Could not send in ${title ? `"${title}"` : 'the previous chat'}. ${err(e)}`);
  } else set({ notice: err(e), noticeOk: false, noticeIn: 'chat', sendError: true });
}

function clearSendError() {
  if (get().sendError) showNotice('');
}

// ---------- projects and chats ----------
// relay-info events seen so far. A state read started before one is older than it: the relay
// notice it holds must not overwrite the event's (seen live 2026-12-14: after an automatic relay
// update on a slow first start, "Relay update available" stayed until a restart).
let relayEvents = 0;
const relayFrom = (st: { relay: string | null; relayNotice: RelayInfo['relayNotice']; tokenKept: boolean; signIn?: boolean }, seen: number) =>
  relayEvents === seen ? { relay: st.relay, relayNotice: st.relayNotice, tokenKept: st.tokenKept, signIn: !!st.signIn } : {};

export async function refresh() {
  const relaySeen = relayEvents;
  const st = await bridge.invoke('state_get');
  let { project, chat } = get();
  if (project && !st.projects.some(p => p.id === project)) project = null;
  if (!project && st.projects.length) project = st.projects[0].id;
  // A chat that is gone (deleted, or its project removed) must not stay on screen.
  // Until the archived chats are read, a chat missing from the list may be an archived one: keep it.
  const archived = get().archived;
  const gone = chat != null && !st.chats.some(c => c.id === chat) && archived != null && !archived.some(c => c.id === chat);
  if (gone) chat = null;
  set({ projects: st.projects, chats: st.chats, conn: st.connection, ...relayFrom(st, relaySeen), developer: st.developer === true, project, chat, ...(gone ? { messages: [], messagesOf: null, context: null, perm: null } : {}) });
  // A reply that waits for an answer sends nothing by itself, so a reloaded window has to ask.
  if (st.running) void takeUpTurn(st.running.chat, st.running.turn);
}

/** A new chat in another project, from the start page: the words typed so far come along, unless some wait there already. */
export async function moveNewChat(project: string) {
  const { draft: text, pastes } = get(), from = draftKey(null, get().project);
  const opened = newChat(project);
  if (text.trim() && !get().draft.trim()) { drafts = putDraft(drafts, from, ''); set({ draft: text, pastes }); }
  await opened;
}
export function selectProject(id: string | null) {
  prefs.set('progravity.project', id);
  const changed = id !== get().project;
  if (changed) clearSendError();
  set({ project: id, ...(changed ? { git: null, gitError: '', gitSuggest: '', panelDiff: null, panelFile: null, mentions: [], prompts: null, styles: null, checks: null, panelCheck: null, harnessRuns: [], panelHarness: null } : {}) });
}

let messageRead = 0;
// A fast check can finish while chat_get is returning the reply that started it.
// Keep only changes since the newest read. Older reads already lose by messageRead.
const checkEvents = new Map<string, Events['chat-check']>();
function readMessages() {
  checkEvents.clear();
  return ++messageRead;
}
function checkedMessages(id: string, messages: Message[]) {
  if (!checkEvents.size) return messages;
  return messages.map(m => {
    const event = m.id ? checkEvents.get(m.id) : undefined;
    return event?.chat === id ? { ...m, auto_check: event.check ?? undefined } : m;
  });
}
// Bounded LRU cache of recently opened chats so switching back renders immediately (zero blank flash)
// while fresh state loads in the background.
interface CachedChat {
  messages: Message[];
  earlier: number;
  pendingBangs: BangEntry[];
  compactNotes: string | null;
  detached: Detached | null;
  forkPreamble: string | null;
  input: Input | null;
}
const CHAT_CACHE = new Map<string, CachedChat>();
const CHAT_CACHE_MAX = 15;
function cacheChat(id: string, entry: CachedChat) {
  CHAT_CACHE.delete(id);
  CHAT_CACHE.set(id, entry);
  if (CHAT_CACHE.size > CHAT_CACHE_MAX) {
    const oldest = CHAT_CACHE.keys().next().value;
    if (oldest !== undefined) CHAT_CACHE.delete(oldest);
  }
}
function dropChatCache(id: string | null | undefined) {
  if (id) CHAT_CACHE.delete(id);
}

let inputEvent = 0;
/** Reads a chat's messages and shows them in one step with `with_` (decided when they arrive), so the
 *  thread never shows a half state. */
async function loadMessages(id: string, with_: () => Partial<State> = () => ({})) {
  const read = readMessages();
  const inputAtStart = inputEvent, asksAtStart = askEvent, wakesAtStart = get().wakes;
  // Read at the same time, so the ring and the messages appear together.
  void loadContext(id);
  void loadCheckpoints(id);
  void loadRemoved(id);
  const chat = await bridge.invoke('chat_get', { id });
  if (inputAtStart === inputEvent) settleAsk(id, chat.input);
  if (chat.wakes && wakesAtStart === get().wakes) applyWakes(chat.wakes);
  loadAsks(id, (chat.asks ?? []).filter(a => a.detached), asksAtStart);
  const entry: CachedChat = {
    messages: checkedMessages(id, chat.messages),
    earlier: chat.recall_archived ?? 0,
    pendingBangs: chat.pending_bangs ?? [],
    compactNotes: chat.compact_notes ?? null,
    detached: chat.detached ?? null,
    forkPreamble: chat.fork_preamble ?? null,
    input: chat.input ?? null,
  };
  cacheChat(id, entry);
  if (read === messageRead && get().chat === id) {
    set({ messages: entry.messages, messagesOf: id, earlier: entry.earlier, pendingBangs: entry.pendingBangs, compactNotes: entry.compactNotes, detached: entry.detached, forkPreamble: entry.forkPreamble, ...(inputAtStart === inputEvent ? { input: entry.input } : {}), ...with_() });
  }
}

let askEvent = 0;
/** When each subagent turn's approval last changed. */
const askChanged = new Map<number, number>();
/** An approval as it is shown: with the time it ends at, and the denial reason already being written. */
const shownAsk = (ask: Ask, before?: ShownAsk | null): ShownAsk =>
  ({ ...ask, due: ask.left_ms != null ? Date.now() + ask.left_ms : undefined, why: before?.id === ask.id ? before.why : null });
const setAsks = (chat: string, change: (now: State['asks'][string]) => State['asks'][string]) => set(s => {
  const { [chat]: now = [], ...rest } = s.asks, next = change(now);
  return { asks: next.length ? { ...rest, [chat]: next } : rest };
});
/** What a read of the chat found open; an event since the read began is newer. */
function loadAsks(chat: string, found: OpenAsk[], since: number) {
  const newer = (turn: number) => (askChanged.get(turn) ?? 0) > since;
  if (!found.length && !get().asks[chat]) return;
  setAsks(chat, now => [
    ...found.filter(f => !newer(f.turn)).map(f => {
      const mine = now.find(a => a.turn === f.turn && a.id === f.ask.id);
      return mine ?? { ...shownAsk(f.ask), turn: f.turn };
    }),
    ...now.filter(a => newer(a.turn)),
  ]);
}

/** A request that is gone (answered, skipped, withdrawn) takes its half-written answer with it. */
function settleAsk(chat: string, input: Input | null | undefined) {
  const mine = kept<{ id: string }>(`ask:${chat}`);
  if (mine && mine.id !== input?.request?.id) keep(`ask:${chat}`);
}

/** Which replies of the open chat have file edits that can be undone. */
async function loadCheckpoints(id: string) {
  const replies = await bridge.invoke('chat_checkpoints', { chat: id }).catch(() => null);
  if (replies && get().chat === id) set({ checkpoints: replies });
}

/** Puts back the files a reply edited, or only those in `replace`, also when they changed since. Null when it failed. */
export async function undoEdits(reply: string, replace?: string[]): Promise<UndoFile[] | null> {
  const chat = get().chat;
  if (!chat) return null;
  try {
    const files = await bridge.invoke('chat_undo_edits', { chat, reply, ...(replace ? { replace } : {}) });
    if (files.some(f => f.status === 'removed')) void loadRemoved(chat);
    void loadGit();
    return files;
  } catch (e) { showNotice(err(e)); return null; }
}

/** The open chat's deleted files whose copies are kept. */
async function loadRemoved(id: string) {
  const files = await bridge.invoke('chat_removed_list', { chat: id }).catch(() => null);
  if (files && get().chat === id) set({ removed: files });
}

/** Puts a deleted file's kept copy back where it was. Null when it could not (the reason is shown). */
export async function restoreRemoved(id: string): Promise<string | null> {
  const chat = get().chat;
  if (!chat) return null;
  try {
    const path = await bridge.invoke('chat_restore_removed', { chat, id });
    void loadRemoved(chat);
    void loadGit();
    return path;
  } catch (e) { showNotice(err(e)); return null; }
}

/** Shows the conversation of an uncertain message on Gemini's page. False: Gemini's history was opened instead. */
export async function checkDelivery(reply: string): Promise<boolean | null> {
  const chat = get().chat;
  if (!chat) return null;
  try { return await bridge.invoke('chat_check_delivery', { chat, reply }); } catch (e) { showNotice(err(e)); return null; }
}

export async function markDelivered(reply: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('chat_mark_delivered', { chat, reply }); } catch (e) { showNotice(err(e)); }
}

let contextRead = 0;
/** Reads how full the chat's conversation is; only the newest read for the open chat is shown. */
async function loadContext(id: string) {
  const read = ++contextRead;
  const context = await bridge.invoke('chat_context', { id }).catch(() => null);
  if (read === contextRead && get().chat === id) set({ context });
}

/** Returns the active chat ID when it owns a Git worktree inside `project`, else undefined. */
/** The open chat when it works in a folder of its own (a worktree, or a chat without a project), so
 *  the files, Git and commands calls name it; undefined when the chat uses the project's folder. */
export function activeWorktreeChat(s = get(), project = s.project): string | undefined {
  if (!project || !s.chat) return undefined;
  const found = findChat(s, s.chat);
  return found && found.project === project && (found.worktree || found.project === PLAIN) ? found.id : undefined;
}

/** The chat that could not be opened last: Ctrl+Tab goes on from it. */
let unopened: string | null = null;
export async function selectChat(id: string | null) {
  clearSendError();
  const prev = get();
  const prevWt = activeWorktreeChat(prev);
  const nextChat = findChat(prev, id);
  const nextWt = nextChat && nextChat.project === prev.project && (nextChat.worktree || nextChat.project === PLAIN) ? nextChat.id : undefined;
  const workspaceChanged = prevWt !== nextWt;
  const cached = id ? CHAT_CACHE.get(id) : undefined;
  prefs.set('progravity.chat', id);
  set({
    chat: id,
    messages: cached ? cached.messages : [],
    messagesOf: cached ? id : null,
    earlier: cached ? cached.earlier : 0,
    pendingBangs: cached ? cached.pendingBangs : [],
    context: null,
    input: cached ? cached.input : null,
    checkpoints: [], removed: [],
    // A new chat starts in the mode for new chats. One just made keeps the mode picked for it until it is listed.
    ...(id && !nextChat ? {} : { perm: null }),
    compactNotes: cached ? cached.compactNotes : null,
    detached: cached ? cached.detached : null,
    forkPreamble: cached ? cached.forkPreamble : null,
    ...toChat(), agents: [], panelAgent: null, agentChat: null, commands: [], panelCommand: null, find: null, foundAt: null,
    // A reply's diff belongs to its chat; Git state, checks, diffs & files clear immediately when switching checkout workspace.
    ...(workspaceChanged || ['reply', 'chat'].includes(get().panelDiff?.scope ?? '') ? { panelDiff: null } : {}),
    ...(workspaceChanged ? { panelFile: null, git: null, gitError: '', gitSuggest: '', checks: null, panelCheck: null } : {}),
  });
  if (workspaceChanged) { void loadGit(); void loadChecks(); }
  if (id) { void loadAgents(id); void loadCommands(id); }
  unopened = null;
  if (id) {
    try { await loadMessages(id); } catch (e) { dropChatCache(id); if (get().chat === id) { set({ chat: null, messages: [], messagesOf: null }); unopened = id; showNotice(err(e)); } }
  }
  set(s => ({ toBottom: s.toBottom + 1 }));
}

export async function newChat(project?: string) {
  if (project) selectProject(project);
  await selectChat(null);
}

export async function addProject() {
  const path = await chooseFolder();
  if (!path) return;
  let p: Project | null;
  try { p = await bridge.invoke('project_add', { path }); } catch (e) { showNotice(String(e instanceof Error ? e.message : e)); return; }
  if (!p) return;
  await refresh();
  await openMain(p.id);
}

/** Open the project's main chat, which is made the first time. */
export async function openMain(id: string) {
  const p = get().projects.find(p => p.id === id);
  if (!p || p.plain) return;
  selectProject(id);
  if (p.main_chat && get().chats.some(c => c.id === p.main_chat && c.project === id)) return selectChat(p.main_chat);
  let main: ChatSummary;
  try { main = await bridge.invoke('project_main', { project: id }); } catch (e) { showNotice(err(e)); return selectChat(null); }
  await refresh();
  if (get().project === id) await selectChat(main.id);
}

/** Make a chat its project's main chat, or leave the project without one. */
export async function setMain(project: string, chat: string | null) {
  try { replaceProject(await bridge.invoke('project_main_set', { project, chat })); } catch (e) { showNotice(err(e)); }
}

/** Returns why it was not saved. */
export async function saveProjectGoal(project: string, goal: string): Promise<string | null> {
  try { replaceProject(await bridge.invoke('project_goal', { project, goal })); return null; } catch (e) { return err(e); }
}

/** The action that runs by itself after a reply that changed files, or none. False when it could not be set. */
export async function setAutoCheck(project: string, name: string | null, fingerprint?: string): Promise<boolean> {
  try { replaceProject(await bridge.invoke('project_auto_check', { project, name, fingerprint })); return true; } catch (e) { showNotice(err(e)); return false; }
}
/** Turning it on allows the project's language servers as they are now. */
export async function setTypeErrors(project: string, on: boolean): Promise<boolean> {
  try { replaceProject(await bridge.invoke('project_type_errors', { project, on })); return true; } catch (e) { showNotice(err(e)); return false; }
}
/** An action got another name, or is gone (null): the core keeps the project's automatic check in step. */
export function actionRenamed(project: string, from: string, to: string | null) {
  const p = get().projects.find(p => p.id === project);
  if (p?.auto_check === from) replaceProject({ ...p, auto_check: to ?? undefined });
}
/** The automatic check changed since the user allowed it: allow it as it is now, and run it for this reply. */
export async function allowCheck(reply: string, fingerprint: string) {
  const chat = get().chat;
  if (chat) await bridge.invoke('chat_check_allow', { chat, reply, fingerprint }).catch(e => showNotice(err(e)));
}

/** The user's answer to the note a reply offers for memory. Whether it was taken. */
export async function answerNote(reply: string, keep: boolean): Promise<boolean> {
  const chat = get().chat;
  if (!chat) return false;
  try { await bridge.invoke('memory_suggested', { chat, reply, keep }); }
  catch (e) { showNotice(err(e)); return false; }
  if (get().chat === chat) set(s => ({ messages: s.messages.map(m => (m.id === reply ? { ...m, note_answer: keep } : m)) }));
  return true;
}

export const MAX_CONTEXT_FOLDERS = 5;

function replaceProject(updated: Project) {
  set(s => ({ projects: s.projects.map(p => (p.id === updated.id ? updated : p)) }));
}

export async function addContextFolder(projectId = get().project, chosenPath?: string) {
  if (!projectId) return;
  const path = chosenPath ?? await chooseContextFolder();
  if (!path) return;
  try {
    const updated = await bridge.invoke('project_context_folder_add', { project: projectId, path });
    replaceProject(updated);
  } catch (e) {
    showNotice(err(e));
  }
}

export async function removeContextFolder(projectId: string, id: string) {
  try {
    const updated = await bridge.invoke('project_context_folder_remove', { project: projectId, id });
    replaceProject(updated);
  } catch (e) {
    showNotice(err(e));
  }
}

/** Lets Gemini change a folder beside the project, or takes that back. */
export async function writeContextFolder(projectId: string, id: string, write: boolean) {
  try {
    replaceProject(await bridge.invoke('project_context_folder_write', { project: projectId, id, write }));
  } catch (e) {
    showNotice(err(e));
  }
}

export async function openContextFolder(projectId: string, id: string) {
  try {
    await bridge.invoke('project_context_folder_open', { project: projectId, id });
  } catch (e) {
    showNotice(err(e));
  }
}

/** The open chat has no message yet (a new worktree's or a forked chat): it starts like a new chat. A first
 *  message that waits in the queue is one. */
export const chatIsEmpty = (s: State) => !!s.chat && s.messagesOf === s.chat && !s.messages.length && s.running !== s.chat && !s.input?.queue.length;

export async function removeProject(id: string) {
  const project = get().projects.find(p => p.id === id), wasOpen = get().project === id ? get().chat : null;
  let binned: string[];
  try { binned = await bridge.invoke('project_remove', { id }); } catch (e) { showNotice(err(e)); return; }
  const { chats, archived } = get();
  for (const chat of [...chats, ...(archived ?? [])]) {
    if (chat.project === id) dismissGoal(chat.id);
  }
  const own = new Set([...chats, ...(archived ?? [])].filter(c => c.project === id).map(c => c.id));
  forgetTyped(c => own.has(c));
  if (archived) set({ archived: archived.filter(c => c.project !== id) });
  if (get().project === id) selectProject(null);
  await refresh();
  if (!project) return;
  const n = binned.length;
  showUndoToast(`Removed ${project.name}${n ? ` and its ${n === 1 ? 'chat' : `${n} chats`}` : ''}`, async () => {
    // Nothing that was allowed there comes back by itself.
    const rules = project.permission_rules?.length ? `${project.name} is back. Its permission rules were removed with it, so Gemini asks again.` : '';
    if (n) { await bringBack(binned, wasOpen, rules); return; }
    try { await bridge.invoke('project_add', { path: project.path }); } catch (e) { showNotice(err(e)); return; }
    await refresh();
    if (rules) showNotice(rules, true);
  });
}

/** Chats back from the bin; `open` shows that one again. Null when none came back (the reason is shown). `also`: what
 *  else there is to say when they are back. */
export async function bringBack(ids: string[], open?: string | null, also = ''): Promise<BinBack | null> {
  let back: BinBack;
  try { back = await bridge.invoke('bin_restore', { ids }); } catch (e) { showNotice(err(e)); return null; }
  await loadArchived();
  await refresh();
  const chat = back.chats.find(c => c.id === open);
  if (chat) await jumpToChat(chat);
  const notes = [...back.notes, also].filter(Boolean).join(' ');
  if (back.failed) showNotice([back.failed, notes].filter(Boolean).join(' '));
  else if (notes) showNotice(notes, true);
  return back;
}

// ---------- export and import (Portable.tsx) ----------
/** One file with everything in `folder`. The window's own choices are kept here, so they go along. */
export const exportAll = (folder: string): Promise<Exported> => {
  const { theme, zoom, enterSends } = get();
  return bridge.invoke('export_save', { folder, look: { theme, zoom, enterSends } });
};
export async function importAll(path: string, choices: ImportChoices): Promise<Imported> {
  const done = await bridge.invoke('import_run', { path, choices });
  if (choices.settings) {
    // Out of a file: only what this window knows.
    const look = (done.look ?? {}) as Record<string, unknown>;
    if (look.theme === 'system' || look.theme === 'light' || look.theme === 'dark') setTheme(look.theme);
    if (typeof look.zoom === 'number') setZoom(look.zoom);
    if (typeof look.enterSends === 'boolean') setEnterSends(look.enterSends);
    await loadCoreSettings();
  }
  await loadArchived();
  await refresh();
  void loadStorage();
  return done;
}

let undoToastSeq = 0;
let undoToastTimer: ReturnType<typeof setTimeout> | null = null;
export function showUndoToast(text: string, undo: () => Promise<void>, actionLabel = 'Undo') {
  if (undoToastTimer) clearTimeout(undoToastTimer);
  const id = ++undoToastSeq;
  set({ undoToast: { id, text, actionLabel, undo } });
  undoToastTimer = setTimeout(() => {
    if (get().undoToast?.id === id) set({ undoToast: null });
    undoToastTimer = null;
  }, 8000);
}
export function dismissUndoToast() {
  if (undoToastTimer) { clearTimeout(undoToastTimer); undoToastTimer = null; }
  set({ undoToast: null });
}
export async function runUndoToast() {
  const toast = get().undoToast;
  if (!toast) return;
  dismissUndoToast();
  await toast.undo();
}

/** Rename, pin, archive or move a chat; the core emits `chat-organized` and the lists are read again. */
export async function organizeChat(change: { rename: string } | { pinned: boolean } | { archived: boolean } | { project: string }, id: string) {
  const title = findChat(get(), id)?.title || 'chat';
  try {
    if ('rename' in change) await bridge.invoke('chat_rename', { id, title: change.rename });
    else if ('pinned' in change) await bridge.invoke('chat_pin', { id, pinned: change.pinned });
    else if ('archived' in change) {
      await bridge.invoke('chat_archive', { id, archived: change.archived });
      if (change.archived) {
        showUndoToast(`Archived "${title}"`, () => organizeChat({ archived: false }, id));
      }
    } else await bridge.invoke('chat_move', { id, project: change.project });
  } catch (e) { showNotice(err(e)); }
}
/** Archive (or restore) or move every picked chat, with one Undo for an archive. The picks clear after. */
export async function organizePicked(to: 'archive' | 'move', project?: string) {
  const { chats, archived, picked } = get();
  const plan = bulkPlan([...chats, ...(archived ?? [])], picked, workingChats(get()), to, project);
  set({ picked: [], pickFrom: null });
  let done: string[] = [];
  for (const id of plan.ids) {
    try {
      if (to === 'move') await bridge.invoke('chat_move', { id, project: project! });
      else await bridge.invoke('chat_archive', { id, archived: !plan.restore });
      done = [...done, id];
    } catch (e) { showNotice(err(e)); break; }
  }
  const n = (k: number) => (k === 1 ? '1 chat' : `${k} chats`);
  if (to === 'archive' && !plan.restore && done.length) {
    showUndoToast(`Archived ${n(done.length)}`, async () => {
      for (const id of done) await bridge.invoke('chat_archive', { id, archived: false }).catch(e => showNotice(err(e)));
    });
  }
  if (to === 'move' && plan.left) showNotice(`${n(plan.left)} stayed: a chat Gemini is working in or one in a worktree cannot move.`);
}
/** Hide the start-up list of interrupted chats until the next start; the chats stay as they are. */
export function hideInterrupted() { set({ interruptedHidden: true }); }
/** Keep Paused: the core stops listing these replies, now and at the next start. */
export async function keepPaused(ids: string[]) {
  if (!ids.length) return;
  set(s => ({ chats: s.chats.map(c => (ids.includes(c.id) ? { ...c, interrupted: false } : c)) }));
  try { await bridge.invoke('chat_keep_paused', { ids }); } catch (e) { showNotice(err(e)); }
  void refresh();
}
/** Open an interrupted chat (in its project) before Resume asks Gemini to go on. True when it opened. The
 *  chat stays on the list until that message was accepted. */
export async function openInterrupted(id: string): Promise<boolean> {
  const c = get().chats.find(x => x.id === id);
  if (!c) return false;
  if (c.project !== get().project) selectProject(c.project);
  if (get().chat !== id) await selectChat(id);
  return get().chat === id;
}
export function clearPicked() { if (get().picked.length) set({ picked: [], pickFrom: null }); }
export async function loadArchived() {
  const all = await bridge.invoke('chat_search', { query: '' }).catch(() => []);
  set({ archived: all.filter(c => c.archived) });
}

let lists: Promise<void> | null = null, listsAgain = false;
/** Reads both lists of chats. Many changes at once (sixty chats archived together) share one read, and one more for
 *  what changed while it ran. */
function readLists(): Promise<void> {
  listsAgain = true;
  // Archived first, so refresh keeps an archived chat that is open on screen.
  return lists ??= (async () => {
    try { while (listsAgain) { listsAgain = false; await loadArchived(); await refresh(); } } finally { lists = null; }
  })();
}

/** Deleted chats take their comments, half-written answers and held messages with them. */
function forgetTyped(gone: (chat: string) => boolean) {
  if (get().held.some(h => h.chat && gone(h.chat))) set(s => ({ held: s.held.filter(h => !h.chat || !gone(h.chat)) }));
  if (get().comments.some(c => c.chat && gone(c.chat))) set(s => ({ comments: s.comments.filter(c => !c.chat || !gone(c.chat)) }));
  for (const key of Object.keys(get().kept)) if (key.startsWith('ask:') && gone(key.slice(4))) keep(key);
}

export async function deleteChat(id: string) {
  const chat = findChat(get(), id), title = chat?.title || 'Untitled chat', wasOpen = get().chat === id;
  try { await bridge.invoke('chat_delete', { id }); } catch (e) { showNotice(err(e)); return; }
  dropChatCache(id);
  dismissGoal(id);
  forgetTyped(c => c === id);
  const { archived } = get();
  if (archived) set({ archived: archived.filter(c => c.id !== id) });
  if (get().chat === id) await selectChat(null);
  await refresh();
  // One that could not be read is only taken off the list: the bin has nothing to bring back.
  if (!chat?.unread_file) showUndoToast(`Deleted "${title}"`, async () => { await bringBack([id], wasOpen ? id : null); });
}

/** A deep research card's buttons (research.rs): start the plan, change it in the user's words, or
 *  cancel it (before or while it runs). The step updates by itself as the research goes on. */
export async function researchStart(reply: string, id: string) {
  const chat = get().chat;
  if (chat) try { await bridge.invoke('research_start', { chat, reply, id }); } catch (e) { showNotice(err(e)); }
}
export async function researchChange(reply: string, id: string, text: string): Promise<boolean> {
  const chat = get().chat;
  if (!chat) return false;
  try { await bridge.invoke('research_change', { chat, reply, id, text }); return true; } catch (e) { showNotice(err(e)); return false; }
}
export async function researchCancel(reply: string, id: string) {
  const chat = get().chat;
  if (chat) try { await bridge.invoke('research_cancel', { chat, reply, id }); } catch (e) { showNotice(err(e)); }
}

/** Open the chat that waits for an answer, so the card can be reached. */
export async function goToRunning() {
  const s = get();
  const goal = waitingChats([], s.running, s.live, {}, s.others).find(id => id !== s.chat) ?? s.running;
  if (goal && s.chat !== goal) {
    const c = findChat(s, goal);
    if (c) selectProject(c.project);
    await selectChat(goal);
  }
}

/** The chats that Gemini works in now. */
export const workingChats = (s: State) => [...(s.running ? [s.running] : []), ...Object.keys(s.others)];
/** Whether Gemini works in this chat. */
export const worksIn = (s: State, chat: string | null | undefined) => chat != null && (s.running === chat || chat in s.others);
const freshTurn = (turn: number, turnPerm: Perm | null): Turn => ({ turn, turnPerm, live: { blocks: [], status: 'Sending', tools: [], segments: null, started: Date.now(), heard: Date.now() } });
const shown = ([running, t]: [string, Turn]) => ({ running, ...t });
/** Its reply is one the window follows from now on. */
function turnStarts(s: State, chat: string, t: Turn): Partial<State> {
  if (s.running != null && s.running !== chat && s.chat !== chat) return { others: { ...s.others, [chat]: t } };
  const { [chat]: _, ...others } = s.others;
  if (s.running != null && s.running !== chat && s.turn != null && s.live) others[s.running] = { turn: s.turn, turnPerm: s.turnPerm, live: s.live };
  return { ...shown([chat, t]), others };
}
function turnEnds(s: State, chat: string, turn: number): Partial<State> {
  if (s.others[chat]?.turn === turn) { const { [chat]: _, ...others } = s.others; return { others }; }
  if (s.running !== chat || s.turn !== turn) return {};
  const [next, ...rest] = Object.entries(s.others);
  return next ? { ...shown(next), others: Object.fromEntries(rest) } : { running: null, turn: null, turnPerm: null, live: null };
}
// The chat that opens is the one in `running` when Gemini works in it.
useApp.subscribe((s, before) => { if (s.chat !== before.chat && s.chat && s.others[s.chat]) set(turnStarts(s, s.chat, s.others[s.chat])); });

// ---------- sending ----------
let queued: (() => void)[] | null = null;

let typedAt = -Infinity;
export function setDraft(text: string) {
  set({ draft: text });
  // Gemini gets ready for the message meanwhile. The core knows whether there is anything to do.
  if (!text.trim() || text.trimStart().startsWith('!') || get().conn !== 'connected' || performance.now() - typedAt < 60_000) return;
  typedAt = performance.now();
  const { mode, level } = get().choice;
  bridge.invoke('chat_typing', { mode, level }).catch(() => {}); // sending does the same and says what is wrong
}
/** What the message box says, with every folded paste in full. */
const whole = (text: string) => unfold(text, get().pastes);
/** Folds a long paste: the mark that goes into the message box for it. */
export function takePaste(text: string): string {
  const { pastes, mark } = foldPaste(usedPastes(get().pastes, [get().draft]), text.replace(/\r\n?/g, '\n'));
  set({ pastes });
  return mark;
}
/** Puts a folded paste into the message box in full, or takes it out. */
export function openPaste(n: number, into: boolean) {
  const { draft, pastes } = get(), m = marksIn(draft, pastes).find(m => m.n === n);
  if (m) setDraft(draft.slice(0, m.from) + (into ? pastes[n] : '') + draft.slice(m.to));
}

let nextComment = Math.max(0, ...get().comments.map(c => c.id)) + 1;
/** Comments not sent yet, as they were when the app closed. */
function savedComments(): DiffComment[] {
  const saved = prefs.get<DiffComment[]>('progravity.comments', []);
  return Array.isArray(saved) ? saved : [];
}
export function addComment(c: Omit<DiffComment, 'id' | 'project' | 'chat'>) {
  set(s => ({ comments: [...s.comments, { ...c, id: nextComment++, project: s.project, chat: s.chat }] }));
}
export function removeComment(id: number) { set(s => ({ comments: s.comments.filter(c => c.id !== id) })); }
/** The open chat's comments, which its next message carries. */
const ownComments = (s: State) => s.comments.filter(c => ownComment(c, s));
const dropComments = (sent: DiffComment[]) => set(s => ({ comments: s.comments.filter(c => !sent.includes(c)) }));

export function toggleWrap() { const wrap = !get().wrap; prefs.set('progravity.wrap', wrap); set({ wrap }); }

export function cancelMediaGen() { set({ pendingMediaGen: null }); }

/** What a /imagine, /video, /music or /deepresearch command asks for. */
export type MediaKind = 'image' | 'video' | 'music' | 'research';
const mediaKind = (command: string): MediaKind => {
  const c = command.toLowerCase();
  return c === 'video' ? 'video' : c === 'music' ? 'music' : c === 'deepresearch' ? 'research' : 'image';
};
/** The app's commands that confirm first: generation, and Deep research (research.rs). */
const MEDIA_COMMAND = /^\/(imagine|video|music|deepresearch)(?:\s+([\s\S]*))?$/i;
const askFor = (command: string) => command.toLowerCase() === 'deepresearch'
  ? 'Say what to research after /deepresearch.' : `Describe what you want to generate after /${command.toLowerCase()}.`;

export async function confirmMediaGen() {
  const req = get().pendingMediaGen;
  if (!req) return;
  const s = get();
  if (s.sending || s.switching) return;
  // The card belongs to the chat it was asked in, and sends with that chat's mode and model.
  if (req.chat !== s.chat || req.project !== s.project) return;
  if (s.conn !== 'connected') {
    showNotice('Gemini is not connected yet.');
    return;
  }
  clearSendError();
  set({ pendingMediaGen: null, sending: true });
  // An image goes through generate_image and a video through generate_video, as Codex's image tool
  // works inside a turn: Gemini saves it into the project when the work needs it, and carries on.
  const explicit = `${COMMAND_ASKS[req.kind][1]}${req.prompt}`;
  const { mode, level } = sendChoice(s.modes, s.choice);
  const pending: (() => void)[] = (queued = []);
  try {
    const result = await bridge.invoke('chat_send', {
      chat: req.chat,
      project: req.project,
      text: explicit,
      confirmedMedia: req.kind === 'research' ? undefined : req.kind,
      mode,
      level,
      permission: boxPerm(s),
      // Attached files go along, as with any message: a reference picture, or a paper to research.
      files: req.files.map(a => a.id),
    });
    clearDraftOf(req.chat, req.project, d => d.trim() === req.rawDraft);
    if ('queued' in result) {
      clearSentAttachments(req.files);
      if (req.chat !== result.chat && get().chat === req.chat && get().project === req.project) { if (!req.chat) draftToChat(req.project, result.chat); void selectChat(result.chat); }
      queued = null;
      set({ sending: false });
      for (const event of pending) event();
      void refresh();
    } else {
      await showStarted(result.chat, result.turn, req.chat, req.project, req.files, pending, boxPerm(s), true);
    }
  } catch (e) {
    sendFailed(e, req.chat, req.project);
  } finally {
    if (queued === pending) { queued = null; set({ sending: false }); }
  }
}

// ---------- goal mode ----------
const goalEvaluating = new Set<string>();
const goalGeneration = new Map<string, number>();

function bumpGoalGen(chatId: string): number {
  const next = (goalGeneration.get(chatId) ?? 0) + 1;
  goalGeneration.set(chatId, next);
  return next;
}

function goalWorkspacePath(projectId: string, chatId: string | null): string | null {
  const s = get();
  const found = findChat(s, chatId);
  // A worktree's checkout, a chat without a project's own folder, or the project folder.
  return chatRoot(s.projects.find(p => p.id === projectId), found?.project === projectId ? found : undefined);
}

function cancelQueuedGoalPrompt(chatId: string, queueId: string | null | undefined) {
  if (!chatId || !queueId) return;
  void bridge.invoke('chat_queue_edit', { chat: chatId, id: queueId, text: null }).catch(() => {});
}

function persistGoals(goals: Record<string, GoalRun>) {
  prefs.set('progravity.goals', goals);
  set({ goals });
}

export function openGoalSetup(objective = '') {
  set({ goalSetup: { chat: get().chat, project: get().project, objective, ...(objective && get().draft.trim() === objective ? { from: objective } : {}) }, palette: false });
}

/** The open chat's card: it shows, and starts its goal, only in the chat it was opened in. */
export const goalCard = (s: State) => (s.goalSetup && sameBox(s.goalSetup, s) ? s.goalSetup : null);

/** The card's fields as they are filled in: they stay while the card is off the screen. */
export function editGoalSetup(change: Partial<NonNullable<State['goalSetup']>>) {
  set(s => ({ goalSetup: s.goalSetup && { ...s.goalSetup, ...change } }));
}

export function cancelGoalSetup() {
  set({ goalSetup: null });
}

export function pauseGoal(chatId: string, reason = 'Paused by you.') {
  const cur = get().goals[chatId];
  if (!cur || cur.status !== 'active') return;
  bumpGoalGen(chatId);
  const queueId = cur.pendingQueueId;
  persistGoals({
    ...get().goals,
    [chatId]: {
      ...cur,
      status: 'paused',
      pauseReason: reason,
      pendingQueueId: null,
      waitingPrompt: null,
      activeTurn: null,
      expectedReplyId: null,
      updatedAt: Date.now(),
    },
  });
  cancelQueuedGoalPrompt(chatId, queueId);
}

export function dismissGoal(chatId: string) {
  const cur = get().goals[chatId];
  if (!cur) return;
  bumpGoalGen(chatId);
  const queueId = cur.pendingQueueId;
  const { [chatId]: _, ...rest } = get().goals;
  persistGoals(rest);
  cancelQueuedGoalPrompt(chatId, queueId);
}

/** `next`: the goal's next step, which the app sends by itself. It waits for the chat's working subagents, or a
 *  goal could use up its turns while they work. */
async function dispatchGoalTurn(goal: GoalRun, nextTurnsUsed: number, promptText: string, next = false): Promise<string | null> {
  const s = get();
  if (s.sending || s.switching) {
    if (goal.chat) pauseGoal(goal.chat, 'Another message was being sent, so this paused. Press Continue to go on.');
    else showNotice('Another send is in progress. Try starting the goal again.');
    return null;
  }
  if (s.conn !== 'connected') {
    if (goal.chat) pauseGoal(goal.chat, 'Gemini is not connected. Press Continue once it is.');
    else showNotice('Gemini is not connected yet.');
    return null;
  }
  const originalChat = goal.chat || null;
  const genAtStart = originalChat ? (goalGeneration.get(originalChat) ?? 0) : 0;
  const mode = goal.modelMode ?? null;
  const level = goal.modelLevel ?? null;
  // The mode the goal began in, unless the user has made the chat stricter since.
  const perm = originalChat ? stricter(goal.perm, permOf(get(), originalChat)) : goal.perm;
  const pending: (() => void)[] = (queued = []);
  const dispatchedAt = Date.now();
  set({ sending: true });
  try {
    const result = await bridge.invoke('chat_send', {
      chat: originalChat,
      project: goal.project,
      text: promptText,
      mode,
      level,
      permission: perm,
      files: [],
      ...(next ? { afterAgents: true } : {}),
    });
    const chatId = result.chat;
    // Reject stale acknowledgments if the user paused, dismissed, or replaced this goal while in flight.
    const superseded = originalChat != null && (
      (goalGeneration.get(originalChat) ?? 0) !== genAtStart
      || (get().goals[originalChat] && get().goals[originalChat]!.id !== goal.id)
      || (get().goals[originalChat]?.status !== 'active' && originalChat === chatId && goal.turnsUsed > 0)
    );
    if (superseded) {
      if ('queued' in result) {
        cancelQueuedGoalPrompt(chatId, result.queued);
        queued = null;
        set({ sending: false });
        for (const event of pending) event();
      } else {
        await showStarted(chatId, result.turn, originalChat, goal.project, [], pending, perm);
      }
      return null;
    }
    const savedGoal: GoalRun = {
      ...goal,
      chat: chatId,
      status: 'active',
      turnsUsed: nextTurnsUsed,
      pauseReason: null,
      pendingQueueId: 'queued' in result ? result.queued : null,
      activeTurn: 'queued' in result ? null : result.turn,
      expectedReplyId: 'queued' in result ? null : result.reply,
      activeTurnStartedAt: 'queued' in result ? null : dispatchedAt,
      updatedAt: Date.now(),
    };
    persistGoals({ ...get().goals, [chatId]: savedGoal });
    if ('queued' in result) {
      if (originalChat !== chatId && get().chat === originalChat && get().project === goal.project) void selectChat(chatId);
      queued = null;
      set({ sending: false });
      for (const event of pending) event();
      void refresh();
    } else {
      await showStarted(chatId, result.turn, originalChat, goal.project, [], pending, perm);
    }
    return chatId;
  } catch (e) {
    showNotice(err(e));
    if (goal.chat) pauseGoal(goal.chat, `Could not send the next message: ${err(e)}`);
    return null;
  } finally {
    if (queued === pending) { queued = null; set({ sending: false }); }
  }
}

/** `reviewed`: the required check's action as the form showed it. Without one, Gemini runs the check. */
export async function startGoal(spec: { objective: string; maxTurns: number; requiredCheck: string | null; reviewed?: string }) {
  const s = get();
  const objective = spec.objective.trim();
  if (!objective || !s.project) return;
  if (s.conn !== 'connected') { showNotice('Gemini is not connected yet.'); return; }
  if (s.running && s.running === s.chat) { showNotice('Start a goal once Gemini has finished this reply.'); return; }
  if (s.sending || s.switching) { showNotice('Another send is in progress. Try starting the goal again.'); return; }
  const maxTurns = clampGoalTurns(spec.maxTurns);
  // Picking the check for this goal allows the action that the form showed, and no other.
  const appChecks = !!spec.requiredCheck && !!spec.reviewed;
  if (appChecks) {
    try { await bridge.invoke('goal_check_allow', { project: s.project, chat: s.chat, name: spec.requiredCheck!, fingerprint: spec.reviewed! }); }
    catch (e) { showNotice(err(e)); return; }
  }
  if (get().chat !== s.chat || get().project !== s.project || get().sending) return;
  const now = Date.now();
  const { mode, level } = sendChoice(s.modes, s.choice);
  // A new goal replaces this chat's earlier one (finished or paused), or its reply would look superseded.
  // The earlier one is only set aside until the first message is accepted.
  const { chat } = s;
  const earlier = chat ? s.goals[chat] : undefined;
  if (chat) {
    bumpGoalGen(chat);
    const { [chat]: _, ...rest } = s.goals;
    if (earlier) persistGoals(rest);
  }
  const draftGoal: GoalRun = {
    id: `goal-${now}`,
    chat: s.chat ?? '',
    project: s.project,
    objective,
    maxTurns,
    requiredCheck: spec.requiredCheck || null,
    appChecks,
    perm: boxPerm(s),
    modelMode: mode ?? null,
    modelLevel: level ?? null,
    workspace: goalWorkspacePath(s.project, s.chat),
    pendingQueueId: null,
    activeTurn: null,
    expectedReplyId: null,
    activeTurnStartedAt: null,
    status: 'active',
    turnsUsed: 0,
    startedAt: now,
    updatedAt: now,
    pauseReason: null,
    completionSummary: null,
    history: [],
  };
  const from = goalCard(s)?.from;
  if (await dispatchGoalTurn(draftGoal, 1, buildGoalStartPrompt(draftGoal))) {
    if (chat) cancelQueuedGoalPrompt(chat, earlier?.pendingQueueId);
    if (from) clearDraftOf(chat, s.project, d => d.trim() === from);
    set({ goalSetup: null });
  } else if (chat && earlier && !get().goals[chat]) persistGoals({ ...get().goals, [chat]: earlier });
}

export async function resumeGoal(chatId: string) {
  const cur = get().goals[chatId];
  if (!cur || cur.status === 'completed') return;
  if (cur.turnsUsed >= cur.maxTurns) {
    persistGoals({ ...get().goals, [chatId]: { ...cur, status: 'budget_reached', pauseReason: `Used all its turns (${cur.turnsUsed} of ${cur.maxTurns}).`, updatedAt: Date.now() } });
    return;
  }
  bumpGoalGen(chatId);
  const nextTurn = cur.turnsUsed + 1;
  const resumed: GoalRun = {
    ...cur,
    status: 'active',
    pauseReason: null,
    workspace: cur.workspace ?? goalWorkspacePath(cur.project, chatId),
    updatedAt: Date.now(),
  };
  persistGoals({ ...get().goals, [chatId]: resumed });
  const lastNote = cur.history.at(-1)?.evidence ?? '';
  const prompt = buildGoalContinuePrompt(resumed, nextTurn, lastNote, null);
  await dispatchGoalTurn(resumed, nextTurn, prompt);
}

export async function extendAndResumeGoal(chatId: string, extraTurns = 3) {
  const cur = get().goals[chatId];
  if (!cur) return;
  const maxTurns = clampGoalTurns(cur.maxTurns + extraTurns);
  const nextTurn = cur.turnsUsed + 1;
  if (nextTurn > maxTurns) {
    showNotice('A goal can have 20 replies at most.');
    return;
  }
  bumpGoalGen(chatId);
  const extended: GoalRun = {
    ...cur,
    maxTurns,
    status: 'active',
    pauseReason: null,
    workspace: cur.workspace ?? goalWorkspacePath(cur.project, chatId),
    updatedAt: Date.now(),
  };
  persistGoals({ ...get().goals, [chatId]: extended });
  const lastNote = cur.history.at(-1)?.evidence ?? '';
  const prompt = buildGoalContinuePrompt(extended, nextTurn, lastNote, null);
  await dispatchGoalTurn(extended, nextTurn, prompt);
}

async function onGoalTurnFinished(chatId: string, finishedTurn: number) {
  const initial = get().goals[chatId];
  if (!initial || initial.status !== 'active' || goalEvaluating.has(chatId)) return;
  // Ignore unrelated turns finishing ahead of a queued goal prompt or from another turn number.
  if (initial.pendingQueueId) return;
  if (initial.waitingPrompt) return goalAfterWork(chatId);
  if (initial.activeTurn != null && initial.activeTurn !== finishedTurn) return;
  const runId = initial.id;
  const expectedReplyId = initial.expectedReplyId ?? null;
  goalEvaluating.add(chatId);
  try {
    const saved = await bridge.invoke('chat_get', { id: chatId }).catch(() => null);
    const latest = get().goals[chatId];
    if (!latest || latest.id !== runId || latest.status !== 'active') return;
    if ((latest.expectedReplyId ?? null) !== expectedReplyId) return;
    const reply = saved
      ? (expectedReplyId
        ? saved.messages.find(m => m.role === 'gemini' && m.id === expectedReplyId) ?? null
        : [...saved.messages].reverse().find(m => m.role === 'gemini') ?? null)
      : null;
    if (reply?.id && latest.history.some(h => h.replyId === reply.id)) return;
    const goalChatSummary = findChat(get(), chatId);
    const goalWtChat = goalChatSummary && goalChatSummary.project === latest.project && (goalChatSummary.worktree || goalChatSummary.project === PLAIN) ? goalChatSummary.id : undefined;
    // The required check is still running: wait for it here (bounded) instead of deciding now,
    // which would send Gemini a whole extra turn just to wait for the result.
    if (latest.requiredCheck) {
      const name = latest.requiredCheck;
      const scope = { project: latest.project, ...(goalWtChat ? { chat: goalWtChat } : {}) };
      const stillActive = () => { const g = get().goals[chatId]; return !!g && g.id === runId && g.status === 'active'; };
      const waited = await waitForRunningCheck(
        () => bridge.invoke('checks_running', scope).then(r => r.includes(name), () => false),
        stillActive,
      );
      if (!waited) return;
    }
    const readChecks = () => (latest.requiredCheck
      ? bridge.invoke('checks_list', { project: latest.project, ...(goalWtChat ? { chat: goalWtChat } : {}) }).catch(() => [] as CheckSummary[])
      : Promise.resolve([] as CheckSummary[]));
    let checks = await readChecks();
    // Gemini says that it is done, and the check has not passed for these files: the app runs it, not another reply.
    let ran: GoalCheck | null = null;
    if (reply?.id && checkToRun(latest, reply, saved?.input ?? null, checks)) {
      ran = await bridge.invoke('chat_goal_check', { chat: chatId, reply: reply.id, name: latest.requiredCheck! }).catch(() => null);
      if (ran) checks = await readChecks();
    }
    const cur = get().goals[chatId];
    if (!cur || cur.id !== runId || cur.status !== 'active') return;
    if ((cur.expectedReplyId ?? null) !== expectedReplyId) return;
    const decision = evaluateGoalTurn(cur, reply, saved?.input ?? null, checks, Date.now(), !!saved?.wakes?.limit, ran);
    const history = [...cur.history, decision.record];
    if (decision.action === 'complete') {
      persistGoals({
        ...get().goals,
        [chatId]: {
          ...cur,
          status: 'completed',
          completionSummary: decision.summary,
          pauseReason: null,
          pendingQueueId: null,
          activeTurn: null,
          expectedReplyId: null,
          history,
          updatedAt: Date.now(),
        },
      });
    } else if (decision.action === 'pause') {
      persistGoals({
        ...get().goals,
        [chatId]: {
          ...cur,
          status: 'paused',
          pauseReason: decision.reason,
          pendingQueueId: null,
          activeTurn: null,
          expectedReplyId: null,
          history,
          updatedAt: Date.now(),
        },
      });
    } else if (decision.action === 'budget_reached') {
      persistGoals({
        ...get().goals,
        [chatId]: {
          ...cur,
          status: 'budget_reached',
          pauseReason: decision.reason,
          pendingQueueId: null,
          activeTurn: null,
          expectedReplyId: null,
          history,
          updatedAt: Date.now(),
        },
      });
    } else {
      const updatedGoal: GoalRun = {
        ...cur,
        ...(decision.again ? { turnsUsed: Math.max(0, cur.turnsUsed - 1) } : {}),
        history,
        pauseReason: null,
        pendingQueueId: null,
        waitingPrompt: decision.nextPrompt,
        activeTurn: null,
        expectedReplyId: null,
        updatedAt: Date.now(),
      };
      persistGoals({ ...get().goals, [chatId]: updatedGoal });
    }
  } finally {
    goalEvaluating.delete(chatId);
  }
  await goalAfterWork(chatId);
}

/** The newest reply that background work started. */
let woke: { chat: string; turn: number; reply: string } | null = null;

/** That reply is the next turn of a goal whose step waited for the work. */
function goalTakesWake() {
  const goal = woke && get().goals[woke.chat];
  if (!woke || goal?.status !== 'active' || !goal.waitingPrompt || goalEvaluating.has(woke.chat)) return;
  persistGoals({ ...get().goals, [woke.chat]: {
    ...goal, waitingPrompt: null, turnsUsed: goal.turnsUsed + 1, activeTurn: woke.turn, expectedReplyId: woke.reply,
    activeTurnStartedAt: Date.now(), updatedAt: Date.now(),
  } });
}

/** Sends a goal's next step, unless background work of the chat can still start a reply there: then that one is
 *  the next step, and this asks again when none can come. */
async function goalAfterWork(chatId: string) {
  const waits = () => { const g = get().goals[chatId]; return g?.status === 'active' && g.waitingPrompt && !goalEvaluating.has(chatId) ? g : null; };
  const goal = waits();
  if (!goal) return;
  const saved = await bridge.invoke('chat_get', { id: chatId }).catch(() => null);
  const now = waits();
  if (!now || now.id !== goal.id) return;
  if (get().running === chatId) { if (woke?.chat === chatId && woke.turn === get().turn) goalTakesWake(); return; }
  if (saved?.wakes?.pending) return;
  const next: GoalRun = { ...now, waitingPrompt: null };
  persistGoals({ ...get().goals, [chatId]: next });
  await dispatchGoalTurn(next, now.turnsUsed + 1, now.waitingPrompt!, true);
}

/** A message on its way: written in the message box of its chat (`draft`), or one the app words itself. */
export interface Outgoing {
  chat: string | null;
  project: string;
  text: string;
  draft: boolean;
  pastes?: Pastes;
  perm: Perm;
  /** Ids of its attached files. */
  files: string[];
  /** Its picked files still written as @path go along, as paths (Gemini reads them itself). */
  mentions: string[];
  /** A saved command ("/review the parser") goes as its expanded text. */
  command: { name: string; args: string } | null;
}

export async function send() {
  const s = get();
  if (s.sending) return;
  if (s.running && s.running === s.chat) {
    if (s.chat && s.goals[s.chat]?.status === 'active') pauseGoal(s.chat, 'Paused because you stopped the reply.');
    if (s.turn !== null) void bridge.invoke('chat_stop', { turn: s.turn });
    return;
  }
  if (s.switching || s.attaching) return;
  const text = s.draft.trim();
  const compact = /^\/compact(?:\s+([\s\S]*))?$/.exec(text);
  if (compact) return void compactChat(whole(compact[1] ?? '').trim() || null);
  if (text.startsWith('!')) {
    return bangFromDraft(text);
  }
  if (/^\/rewind$/i.test(text)) {
    openRewindDialog();
    set({ draft: '' });
    return;
  }
  if (isAsideCommand(text)) return asideCommand(text);
  if (isStyleCommand(text)) { set({ draft: '' }); return styleCommand(text); }
  const goalCmd = /^\/goal(?:\s+([\s\S]*))?$/i.exec(text);
  if (goalCmd) {
    openGoalSetup(whole((goalCmd[1] ?? '').trim()));
    set({ draft: '' });
    return;
  }
  const media = MEDIA_COMMAND.exec(text);
  if (media) {
    if (!s.project) return;
    const kind = mediaKind(media[1]);
    const prompt = whole((media[2] ?? '').trim());
    if (!prompt) {
      showNotice(askFor(media[1]));
      return;
    }
    set({ pendingMediaGen: { kind, prompt, chat: s.chat, project: s.project, rawDraft: text, files: s.attachments } });
    // Deep research needs no card here: its plan comes back as a card to start or change (research.rs).
    if (kind === 'research') void confirmMediaGen();
    return;
  }
  if ((!text && !s.attachments.length && !ownComments(s).length) || !s.project) return;
  const message: Outgoing = {
    chat: s.chat, project: s.project, text, draft: true, pastes: usedPastes(s.pastes, [text]), perm: boxPerm(s), files: s.attachments.map(a => a.id),
    mentions: s.mentions.filter(p => text.includes('@' + p)),
    command: savedCommand(s, text),
  };
  // Not connected yet: "Send when ready" holds the message and sends it once Gemini is connected.
  if (s.conn === 'connected') await sendMessage(message);
  else hold(message);
}

/** The saved command `text` calls, with what follows its name. */
function savedCommand(s: State, text: string): Outgoing['command'] {
  const slash = /^\/([a-z0-9-]{1,32})(?:\s+([\s\S]*))?$/.exec(text);
  return slash && s.prompts?.some(p => p.name === slash[1]) ? { name: slash[1], args: slash[2] ?? '' } : null;
}

async function sendMessage(m: Outgoing) {
  const { chat: originalChat, project, text } = m;
  const { mode, level } = sendChoice(get().modes, get().choice);
  const pending: (() => void)[] = (queued = []);
  const files = get().attachments.filter(a => m.files.includes(a.id));
  const notes = m.draft ? get().comments.filter(c => ownComment(c, m)) : [];
  clearSendError();
  if (m.draft) usedPerm(m.perm);
  set({ sending: true });
  try {
    const expand = (value: string) => m.draft && m.pastes ? unfold(value, m.pastes) : value;
    const body = m.command ? await bridge.invoke('prompts_expand', { ...m.command, args: expand(m.command.args), project }) : expand(text);
    const result = await bridge.invoke('chat_send', { chat: originalChat, project, text: withComments(body, notes), mode, level, permission: m.perm, files: files.map(a => a.id), ...(m.mentions.length ? { mentions: m.mentions } : {}) });
    if (m.draft && clearDraftOf(originalChat, project, d => d.trim() === text)) set(s => ({ mentions: s.mentions.filter(p => !m.mentions.includes(p)) }));
    dropComments(notes);
    // A new message takes an interrupted chat up again.
    set(s => (s.chats.some(c => c.id === result.chat && c.interrupted) ? { chats: s.chats.map(c => (c.id === result.chat ? { ...c, interrupted: false } : c)) } : {}));
    if ('queued' in result) {
      clearSentAttachments(files);
      if (originalChat !== result.chat && get().chat === originalChat && get().project === project) { if (!originalChat) draftToChat(project, result.chat); void selectChat(result.chat); }
      queued = null;
      set({ sending: false });
      for (const event of pending) event();
      void refresh();
    } else {
      await showStarted(result.chat, result.turn, originalChat, project, files, pending, m.perm, m.draft);
    }
  } catch (e) {
    sendFailed(e, originalChat, project);
  } finally {
    // Only a send that failed before the core answered still owns the queue and the flag. After
    // that answer both were released, and a newer send may hold them by now.
    if (queued === pending) { queued = null; set({ sending: false }); }
  }
}

const sameBox = (a: { chat: string | null; project: string | null }, b: { chat: string | null; project: string | null }) => a.chat === b.chat && a.project === b.project;

/** Waits for Gemini: each message for the chat it was written in, the newest one per chat. */
function hold(m: Outgoing) { set(s => ({ held: [...s.held.filter(h => !sameBox(h, m) || h.draft !== m.draft), m] })); }

/** Whether the open chat's own message waits for Gemini. */
export const holdsDraft = (s: State) => s.held.some(h => h.draft && sameBox(h, s));

export function cancelHeld() { set({ held: [] }); }

const canSendHeld = (s: State) => s.held.length > 0 && s.conn === 'connected' && !s.sending && !s.switching && !s.attaching;
/** Gemini is connected: held messages go out one after the other, each to its own chat, and a written one
 *  only as it was when it was held. One edited since then is not sent in its place; the user is told. */
function sendHeld() {
  const s = get();
  if (!canSendHeld(s)) return;
  const [m, ...held] = s.held;
  set({ held });
  // The user may have made its chat stricter since.
  if (!m.draft) return void sendMessage(m.chat ? { ...m, perm: stricter(m.perm, permOf(s, m.chat)) } : m);
  const here = sameBox(m, s);
  const draft = here ? s.draft : drafts[draftKey(m.chat, m.project)]?.text ?? '';
  const others = held.flatMap(h => h.files);
  // In the open chat the message box is as the user sees it: its files and its mode now.
  const files = here ? s.attachments.map(a => a.id).filter(id => !others.includes(id)) : m.files;
  const pastes = here ? s.pastes : drafts[draftKey(m.chat, m.project)]?.pastes ?? {};
  if (draft.trim() !== m.text || unfold(m.text, pastes) !== unfold(m.text, m.pastes ?? {}) || !files.every(id => s.attachments.some(a => a.id === id))) {
    showNotice('Gemini is ready. Your held message was not sent, because it changed. Send it again when ready.');
    return;
  }
  void sendMessage({ ...m, files, perm: here ? boxPerm(s) : m.chat ? permOf(s, m.chat) : m.perm });
}
// Whatever makes the next one possible (connected, the one before accepted, a file attached) sends it.
useApp.subscribe((s, prev) => { if (canSendHeld(s) && (s.held !== prev.held || !canSendHeld(prev))) queueMicrotask(sendHeld); });

/** Resume on an interrupted chat: the request to go on is a message of its own, so a draft there stays. */
export function resumeChat(id: string) {
  const c = get().chats.find(x => x.id === id);
  if (c) hold({ chat: id, project: c.project, text: CONTINUE, draft: false, perm: permOf(get(), id), files: [], mentions: [], command: null });
}
export const CONTINUE = 'Continue where you stopped.';

function clearSentAttachments(files: Attachment[]) {
  const ids = new Set(files.map(a => a.id));
  const current = get().attachments;
  current.forEach(a => { if (ids.has(a.id) && a.preview) URL.revokeObjectURL(a.preview); });
  set({ attachments: current.filter(a => !ids.has(a.id)) });
}

/** A turn the core just started for a message (sent or sent again) in mode `perm`: show it with its saved messages.
 *  `typed`: the message came from the message box, so what stands there now belongs to its chat. */
async function showStarted(id: string, turn: number, originalChat: string | null, project: string, files: Attachment[], pending: (() => void)[], perm: Perm | null, typed = false) {
  clearSentAttachments(files);
  // Read the saved chat first, so the new messages and the live reply appear together (the
  // previous reply never shows as the live one). Turn events keep waiting in the queue meanwhile.
  // Only when this chat is on screen: the read counter is shared, so a read for a chat the user
  // left would cancel the read of the chat they opened, leaving its thread empty.
  const showing = (get().chat === originalChat && get().project === project) || get().chat === id;
  const read = showing ? readMessages() : -1;
  const inputAtStart = inputEvent;
  const saved = showing ? await bridge.invoke('chat_get', { id }).catch(() => null) : null;
  const follow = get().chat === originalChat && get().project === project;
  const fresh = saved && read === messageRead && (follow || get().chat === id);
  if (follow && typed && !originalChat) draftToChat(project, id);
  set({
    ...turnStarts({ ...get(), ...(follow ? { chat: id } : {}) }, id, freshTurn(turn, perm)),
    ...(follow ? { chat: id } : {}), ...(fresh ? { messages: checkedMessages(id, saved.messages), messagesOf: id, earlier: saved.recall_archived ?? 0, pendingBangs: saved.pending_bangs ?? [], compactNotes: saved.compact_notes ?? null, detached: saved.detached ?? null, forkPreamble: saved.fork_preamble ?? null, ...(inputAtStart === inputEvent ? { input: saved.input ?? null } : {}) } : {}),
  });
  if (follow) prefs.set('progravity.chat', id);
  queued = null;
  set({ sending: false });
  for (const event of pending) event();
  if (originalChat !== id) await refresh();
  if (get().chat === id) set({ perm: null }); // the chat is listed with its own mode now
  if (!fresh && get().chat === id) await loadMessages(id);
  if (get().chat === id) set(s => ({ toBottom: s.toBottom + 1 }));
}

/** Sends an uncertain message again (the user confirmed: Gemini may run its tools twice). The
 *  original's files must be attached again (`files`: how many); the model is the one Gemini showed
 *  then, else the one picked now. */
export async function resendMessage(reply: string, files: number) {
  const s = get();
  const chat = s.chat, project = s.project;
  if (!chat || !project || s.sending || (s.queue?.holds ? worksIn(s, chat) : s.running) || s.switching || s.attaching) return;
  if (s.conn !== 'connected') return showNotice('Gemini is not connected yet.');
  const attached = files ? s.attachments : [];
  if (attached.length !== files) return showNotice('Attach the original files before resending this message.');
  const { mode, level } = sendChoice(s.modes, s.choice);
  const pending: (() => void)[] = (queued = []);
  clearSendError();
  set({ sending: true });
  try {
    const { chat: id, turn } = await bridge.invoke('chat_resend', { chat, reply, confirmed: true, files: attached.map(a => a.id), ...(mode ? { model: { mode, level } } : {}) });
    // The core sends it again in the mode it had then.
    await showStarted(id, turn, chat, project, attached, pending, s.messages.find(m => m.id === reply)?.receipt?.mode ?? null);
  } catch (e) {
    sendFailed(e, chat, project);
  } finally {
    if (queued === pending) { queued = null; set({ sending: false }); }
  }
}

/** /compact [notes]: the chat's next message starts a fresh Gemini conversation with a summary of this one. */
export async function compactChat(notes: string | null, chatId = get().chat, failed: (why: string) => void = showNotice): Promise<boolean> {
  if (!chatId) { failed('This works in a chat that already has messages.'); return false; }
  try {
    await bridge.invoke('chat_compact', { chat: chatId, notes });
    clearDraftOf(chatId, null, d => d.trim().startsWith('/compact'));
    if (get().chat === chatId) set({ compactNotes: notes ?? '' });
    return true;
  } catch (e) { failed(err(e)); return false; }
}

export function openHandoffDialog(chat: string, mode: 'compact' | 'fork') {
  set({ handoffDialog: { chat, mode }, palette: false });
}
export function closeHandoffDialog() { set({ handoffDialog: null }); }

export function openRewindDialog(chatId = get().chat, reply: string | null = null) {
  if (!chatId) { showNotice('Open a chat that has replies first.'); return; }
  set({ rewindDialog: chatId, rewindFrom: reply, palette: false });
}
export function closeRewindDialog() { set({ rewindDialog: null }); }

export async function runRewind(
  chat: string, reply: string, inclusive: boolean, mode: RewindMode, force = false,
): Promise<RewindResult> {
  const result = await bridge.invoke('chat_rewind', { chat, reply, inclusive, mode, force });
  if (result.applied) {
    if (mode === 'fork' && result.new_chat) {
      await refresh();
      await jumpToChat(result.new_chat);
    } else if (get().chat === chat) {
      await loadMessages(chat);
      void loadGit();
      void loadChecks();
      void loadQueue();
    }
  }
  return result;
}

export async function runBangCommand(command: string, clearDraft = false) {
  const s = get();
  if (!s.project) { showNotice('Add a project folder first.'); return; }
  if (s.bangBusy) return;
  const project = s.project;
  const targetChat = s.chat;
  set({ bangBusy: true });
  try {
    const res = await bridge.invoke('chat_bang_run', { ...(targetChat ? { chat: targetChat } : {}), project, command });
    if (clearDraft) clearDraftOf(targetChat, project, d => d === s.draft);
    if (res.chat !== targetChat) {
      // Its new chat opens, unless the user went on elsewhere meanwhile.
      const here = get().chat === targetChat && get().project === project;
      if (here) draftToChat(project, res.chat);
      await refresh();
      if (here) await selectChat(res.chat);
    } else if (get().chat === res.chat) {
      // Beside a reply the messages stay as they are.
      if (res.entry.later) set(st => ({ pendingBangs: [...st.pendingBangs, res.entry] }));
      else await loadMessages(res.chat);
      set(st => ({ toBottom: st.toBottom + 1 }));
    }
  } catch (e) {
    showNotice(err(e));
  } finally {
    set({ bangBusy: false });
  }
}

/** Runs what the message box holds after its `!`. */
function bangFromDraft(text: string) {
  const cmd = text.slice(1).trim();
  if (!cmd) return showNotice('Type a shell command after ! to run it in this workspace.');
  if (marksIn(cmd, get().pastes).length) return showNotice('Unfold the pasted text to review the command before running it.');
  void runBangCommand(cmd, true);
}

/** Gemini has read the user's message, and the output of their commands that went with it (chat/interaction.rs `record_tool`). */
const bangsTold = (bangs: BangEntry[]) => bangs.flatMap(b => (!b.included ? [b] : b.later ? [{ ...b, included: false, told: true }] : []));

export async function toggleBangEntry(id: string, included: boolean) {
  const chat = get().chat;
  if (!chat) return;
  try {
    const pendingBangs = await bridge.invoke('chat_bang_toggle', { chat, id, included });
    if (get().chat === chat) set({ pendingBangs });
  } catch (e) {
    showNotice(err(e));
  }
}

export async function loadPermissionRules(project = get().project ?? undefined) {
  try {
    const permissionRules = await bridge.invoke('permission_rules_list', project ? { project } : {});
    set({ permissionRules });
  } catch (e) {
    showNotice(err(e));
  }
}

export async function addPermissionRule(
  scope: FileScope, effect: RuleEffect, kind: RuleKind, pattern: string, project = get().project ?? undefined,
): Promise<string | null> {
  try {
    const permissionRules = await bridge.invoke('permission_rule_add', {
      scope, ...(project ? { project } : {}), effect, kind, pattern,
    });
    set({ permissionRules });
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function removePermissionRule(
  scope: FileScope, id: string, project = get().project ?? undefined,
): Promise<string | null> {
  try {
    const permissionRules = await bridge.invoke('permission_rule_remove', {
      scope, ...(project ? { project } : {}), id,
    });
    set({ permissionRules });
    return null;
  } catch (e) {
    return err(e);
  }
}

/** Auto asks about this program again the next time Gemini starts it in this project. */
export async function forgetProgram(project: string, program: string): Promise<string | null> {
  try {
    set({ permissionRules: await bridge.invoke('permission_program_forget', { project, program }) });
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function loadHooksStatus(project = get().project ?? undefined) {
  try {
    const hooksStatus = await bridge.invoke('hooks_status', project ? { project } : {});
    set({ hooksStatus });
  } catch (e) {
    showNotice(err(e));
  }
}

/** Approve the exact project file text the owner reviewed (`sha256`), or withdraw the approval (`null`). */
export async function trustProjectConfig(project: string, name: ProjectConfigName, sha256: string | null) {
  try {
    await bridge.invoke('project_config_trust', { project, name, sha256 });
  } catch (e) {
    showNotice(err(e));
  }
  await (name === 'hooks.json' ? loadHooksStatus(project) : loadMcpServers(project));
}

export async function loadMcpServers(project = get().project ?? undefined) {
  try {
    const mcpStatus = await bridge.invoke('mcp_servers_list', project ? { project } : {});
    set({ mcpStatus });
  } catch (e) {
    showNotice(err(e));
  }
}

export async function refreshMcpServer(name: string, project = get().project ?? undefined): Promise<McpServerInfo | null> {
  try {
    const info = await bridge.invoke('mcp_server_refresh', { ...(project ? { project } : {}), name });
    set(s => s.mcpStatus ? {
      mcpStatus: {
        ...s.mcpStatus,
        servers: s.mcpStatus.servers.map(item => (item.name === info.name ? info : item)),
      },
    } : {});
    return info;
  } catch (e) {
    showNotice(err(e));
    return null;
  }
}

export async function loadSchedules(project?: string) {
  try {
    const schedules = await bridge.invoke('schedules_list', project ? { project } : {});
    set({ schedules });
  } catch (e) {
    showNotice(err(e));
  }
}

export async function saveSchedule(input: ScheduleInput): Promise<string | null> {
  try {
    await bridge.invoke('schedule_upsert', { input });
    await loadSchedules();
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function deleteSchedule(id: string): Promise<string | null> {
  try {
    await bridge.invoke('schedule_delete', { id });
    await loadSchedules();
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function toggleSchedule(id: string, enabled: boolean): Promise<string | null> {
  try {
    await bridge.invoke('schedule_toggle', { id, enabled });
    await loadSchedules();
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function runScheduleNow(id: string): Promise<string | null> {
  try {
    await bridge.invoke('schedule_run_now', { id });
    await loadSchedules();
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function loadLocalBridge() {
  try {
    const bridgeStatus = await bridge.invoke('local_bridge_status', {});
    set({ bridgeStatus });
  } catch { /* non-Windows or unavailable */ }
}

export async function setLocalBridge(enabled: boolean, allowFullAccess?: boolean): Promise<string | null> {
  try {
    const bridgeStatus = await bridge.invoke('local_bridge_set', {
      enabled, ...(allowFullAccess !== undefined ? { allowFullAccess } : {}),
    });
    set({ bridgeStatus });
    return null;
  } catch (e) {
    return err(e);
  }
}

/** Fork a chat into a brand-new chat with a reviewed handoff summary, then open it immediately. */
export async function forkChat(chat: string, preamble: string, title: string | null): Promise<string | null> {
  try {
    const created = await bridge.invoke('chat_fork', { chat, preamble, title });
    await refresh();
    await jumpToChat(created);
    return null;
  } catch (e) {
    return err(e);
  }
}

// ---------- attachments ----------
/** Gemini's limit per message (attach.rs). */
export const MAX_FILES = 10;
/** A pasted file is read into memory; larger ones go through + or a drop, which read from disk. */
const MAX_PASTE = 100_000_000;
const MAX_PREVIEW = 25_000_000;
const TOO_MANY = `Gemini takes up to ${MAX_FILES} files per message.`;
// Unlike the draft text (kept per chat), attachments stay when another chat opens. Send waits while files are
// still being registered, so a message never leaves without a file the user just added.
async function stage(action: () => Promise<void>) {
  set(s => ({ attaching: s.attaching + 1 }));
  try { await action(); }
  catch (e) { showNotice(err(e)); }
  finally { set(s => ({ attaching: s.attaching - 1 })); }
}

async function preview(id: string) {
  try {
    const url = URL.createObjectURL(new Blob([await bridge.invoke('attach_read', { id })]));
    if (get().attachments.some(a => a.id === id)) set(s => ({ attachments: s.attachments.map(a => a.id === id ? { ...a, preview: url } : a) }));
    else URL.revokeObjectURL(url);
  } catch { /* shown as a file instead */ }
}

/** Add what the core registered, up to the limit; the rest is let go again. */
function added(r: Added, pasted?: File) {
  const keep = r.files.slice(0, Math.max(0, MAX_FILES - get().attachments.length));
  r.files.slice(keep.length).forEach(a => void bridge.invoke('attach_remove', { id: a.id }));
  const notes = [...r.refused, ...(keep.length < r.files.length ? [TOO_MANY] : [])];
  if (notes.length) showNotice(notes.join(' '));
  set(s => ({ attachments: [...s.attachments, ...keep.map(a =>
    pasted && a.image && a.size <= MAX_PREVIEW ? { ...a, preview: URL.createObjectURL(pasted) } : a)] }));
  if (!pasted) void (async () => {
    for (const a of keep) {
      if (a.image && a.size <= MAX_PREVIEW && get().attachments.some(item => item.id === a.id)) await preview(a.id);
    }
  })();
}

export async function pickFiles() {
  const paths = await chooseFiles();
  if (paths.length) await stage(async () => added(await bridge.invoke('attach_pick', { paths })));
}

export async function addPaths(paths: string[]) {
  await stage(async () => added(await bridge.invoke('attach_add', { paths })));
}

/** Pasted files (a screenshot, or files copied in Explorer), one after another. */
export async function pasteFiles(files: File[]) {
  await stage(async () => {
    for (const f of files) {
      if (get().attachments.length >= MAX_FILES) { showNotice(TOO_MANY); break; }
      if (f.size > MAX_PASTE) { showNotice(`${f.name} exceeds the 100 MB paste limit. Videos up to 2 GB can be attached with + or dropped.`); continue; }
      try {
        const a = await bridge.paste(f.name || 'pasted.png', await f.arrayBuffer());
        added({ files: [a], refused: [] }, f);
      } catch (e) { showNotice(err(e)); }
    }
  });
}

export function removeAttachment(id: string) {
  const a = get().attachments.find(a => a.id === id);
  if (a?.preview) URL.revokeObjectURL(a.preview);
  set(s => ({ attachments: s.attachments.filter(a => a.id !== id) }));
  void bridge.invoke('attach_remove', { id });
}

/** The reason being written for a denial: kept with the call it answers, also while another chat is open. */
export function writeWhy(id: Ask['id'], why: string | null) {
  set(s => (s.live?.ask?.id === id ? { live: { ...s.live, ask: { ...s.live.ask, why } } } : {}));
  const chat = Object.keys(get().asks).find(c => get().asks[c].some(a => a.id === id));
  if (chat) setAsks(chat, now => now.map(a => (a.id === id ? { ...a, why } : a)));
}

/** The user's answer to an approval. A denial can carry a one-line reason for Gemini; the core
 *  refuses a reason with an account name or an absolute path (it would go to Google). `remember` on an
 *  allowed run_action grants that exact action for later runs. The error, if any. */
export async function approve(id: Ask['id'], allow: boolean, reason?: string, remember?: boolean): Promise<string | null> {
  const waits = allow && [get().live?.ask, ...Object.values(get().asks).flat()].find(a => a?.id === id)?.waits;
  if (waits) set(s => ({ allowed: [...s.allowed, waits] }));
  try { await bridge.invoke('chat_approve', { id, allow, ...(reason ? { reason } : {}), ...(remember ? { remember } : {}) }); return null; }
  catch (e) { return err(e); }
}

// ---------- questions, plans, queue and steer ----------
// The open request and the queue change only through the core's chat-input event, never here,
// so the screen always shows what the core saved.

/** Answers Gemini's question; the result says how it travels ("card" now, "queued" as the next message). */
export async function answerQuestion(requestId: string, answers: QuestionAnswer[]): Promise<string | null> {
  const chat = get().chat;
  if (!chat) return null;
  try { return (await bridge.invoke('chat_answer', { chat, requestId, answers })).delivery; } catch (e) { showNotice(err(e)); return null; }
}

/** Approves the plan in `permission` (Ask first or Auto), or keeps planning (null) with optional feedback. */
export async function decidePlan(requestId: string, permission: Perm | null, feedback: string | null, steps?: PlanEdit[]): Promise<string | null> {
  const chat = get().chat;
  if (!chat) return null;
  try {
    const { delivery } = await bridge.invoke('chat_plan_decide', { chat, requestId, permission, feedback, ...(steps ? { steps } : {}) });
    // The turn that planned has ended: the approval goes out as the next message, and the mode picked with
    // it is the user's choice for this chat. While that turn still runs, `chat-permission` says when it counts.
    if (permission && delivery === 'queued') choosePerm(chat, permission);
    return delivery;
  } catch (e) { showNotice(err(e)); return null; }
}

/** Starts the proposed subagents at these places of the list, or none of them. */
export async function decideAgents(requestId: string, keep: number[] | null) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('chat_agents_decide', { chat, requestId, keep }); } catch (e) { showNotice(err(e)); }
}

/** A step Gemini handed the user (the app never runs it): done or skipped goes back as the tool's answer. */
export async function decideStep(requestId: string, decision: 'done' | 'skip') {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('chat_step_decide', { chat, requestId, decision }); } catch (e) { showNotice(err(e)); }
}

export async function dismissRequest(requestId: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('chat_request_dismiss', { chat, requestId }); } catch (e) { showNotice(err(e)); }
}

let sendingDuringTurn = false;

/** A message typed while Gemini works: steered into its next tool result, or queued for when the turn ends. */
export async function sendWhileRunning(how: 'steer' | 'queue') {
  const s = get();
  const text = s.draft.trim();
  const notes = ownComments(s);
  // Only into the open chat's own turn: the turn belongs to the running chat, which may be another.
  if (sendingDuringTurn || (!text && !notes.length) || !s.chat || s.turn == null || s.running !== s.chat) return;
  // /compact is the app's own command: it applies to the next message, never goes to Gemini as text.
  const compact = /^\/compact(?:\s+([\s\S]*))?$/.exec(text);
  if (compact) return void compactChat(whole(compact[1] ?? '').trim() || null);
  // /imagine, /video, /music and /deepresearch confirm first, then wait in the queue like any message sent during a turn.
  const media = MEDIA_COMMAND.exec(text);
  if (media) {
    const prompt = whole((media[2] ?? '').trim());
    if (!s.project) return;
    if (!prompt) { showNotice(askFor(media[1])); return; }
    set({ pendingMediaGen: { kind: mediaKind(media[1]), prompt, chat: s.chat, project: s.project, rawDraft: text, files: s.attachments } });
    if (mediaKind(media[1]) === 'research') void confirmMediaGen();
    return;
  }
  if (isAsideCommand(text)) return asideCommand(text);
  if (isStyleCommand(text)) { set({ draft: '' }); return styleCommand(text); }
  if (/^\/goal(?:\s|$)/i.test(text)) {
    showNotice('Start a goal once Gemini has finished this reply.');
    return;
  }
  if (/^\/rewind$/i.test(text)) {
    showNotice('You can go back to an earlier point once Gemini has finished this reply.');
    return;
  }
  // A command after ! is the user's own: it runs now, and is never handed to Gemini as text.
  if (text.startsWith('!')) return bangFromDraft(text);
  if (s.attaching || s.attachments.length) { showNotice('Files go with a new message: send them when Gemini has finished.'); return; }
  sendingDuringTurn = true;
  try {
    const command = savedCommand(s, text);
    const body = command && s.project ? await bridge.invoke('prompts_expand', { ...command, args: whole(command.args), project: s.project }) : whole(text);
    await bridge.invoke(how === 'steer' ? 'chat_steer' : 'chat_queue', { turn: s.turn, text: withComments(body, notes) });
    clearDraftOf(s.chat, s.project, d => d === s.draft);
    dropComments(notes);
  } catch (e) { showNotice(err(e)); }
  finally { sendingDuringTurn = false; }
}

/** Changes a queued message's text, or removes it (null). Removing an exact attachment-free queued
 *  text item from the open chat offers Undo (never restoring truncated previews or dropped attachments). */
/** The reply that the usage limit cut off does not go on by itself. */
export function cancelAfterLimit() {
  const s = get(), q = s.input?.queue.find(afterLimit);
  if (!s.chat || !q) return;
  if (s.goals[s.chat]?.status === 'active') pauseGoal(s.chat, 'Paused at the usage limit. Press Continue when you want to go on.');
  void editQueued(q.id, null);
}

export async function editQueued(id: string, text: string | null, chat = get().chat) {
  if (!chat) return;
  if (text != null && /^\/(imagine|video|music|deepresearch)(?:\s|$)/i.test(text.trim())) {
    showNotice('Image, video and music generation and Deep research need confirmation in the composer.');
    return;
  }
  let removed: { kind: 'message' | 'steer'; text: string; chat: string } | null = null;
  if (text === null) {
    const s = get();
    if (s.chat === chat) {
      const local = [...(s.input?.queue ?? []), ...(s.input?.steering ?? [])].find(q => q.id === id);
      const hasFiles = !!(local?.attachment_names?.length || local?.files?.length);
      if (local && !hasFiles && (local.kind === 'message' || local.kind === 'steer') && local.text.trim()) {
        removed = { kind: local.kind, text: local.text, chat };
      }
    }
  }
  try {
    await bridge.invoke('chat_queue_edit', { chat, id, text });
    if (removed) {
      const saved = removed;
      const inRunning = get().running === saved.chat && get().turn != null;
      showUndoToast('Removed queued message', async () => {
        const s = get();
        if (s.running === saved.chat && s.turn != null) {
          try {
            await bridge.invoke(saved.kind === 'steer' ? 'chat_steer' : 'chat_queue', { turn: s.turn, text: saved.text });
            return;
          } catch { /* fall back to composer draft below */ }
        }
        const target = findChat(s, saved.chat);
        if (target) { selectProject(target.project); await selectChat(target.id); }
        const cur = get().draft.trim();
        setDraft(cur ? `${cur}\n\n${saved.text}` : saved.text);
        if (typeof document !== 'undefined') document.getElementById('prompt')?.focus();
      }, inRunning ? 'Undo' : 'Restore to draft');
    }
  } catch (e) { showNotice(err(e)); }
}

/** The chat's waiting messages in a row become one, so that one reply answers them all. */
export const joinQueued = (chat: string) => bridge.invoke('chat_queue_join', { chat }).catch(e => showNotice(err(e)));

/** Move a queued message to just before `before` (any chat) or to the end; a refusal shows as a notice. */
export async function moveQueued(chat: string, id: string, before: { chat: string; id: string } | null): Promise<boolean> {
  try { await bridge.invoke('chat_queue_move', { chat, id, before }); return true; } catch (e) { showNotice(err(e)); return false; }
}

let queueRead = 0;
/** Reads the queue across all chats; only the newest read is shown. */
export async function loadQueue() {
  const read = ++queueRead;
  const queue = await bridge.invoke('queue_list').catch(() => null);
  if (queue && read === queueRead) set({ queue });
}

/** A queued message goes into the running turn instead of waiting for its end. */
export async function steerQueued(queuedId: string) {
  const { chat, running, turn } = get();
  if (!chat || running !== chat || turn == null) return;
  try { await bridge.invoke('chat_steer', { turn, queuedId }); } catch (e) { showNotice(err(e)); }
}

/** The files Gemini asked to see go to the composer instead, for the user to write a message with them. */
export async function takeMedia(id: string) {
  const chat = get().chat;
  if (!chat) return;
  await stage(async () => added(await bridge.invoke('chat_media_take', { chat, id })));
}

/** Resumes the queue across all chats. */
export async function resumeQueue() {
  try { await bridge.invoke('chat_queue_resume', {}); } catch (e) { showNotice(err(e)); }
}

/** The mode a new chat starts in, as chosen in Settings. */
export const startPerm = (s: State): Perm => (s.newChatMode === 'last' ? s.lastPerm : s.newChatMode);
/** The mode the user chose for a chat, or for the new chat being written (none named). */
export function permOf(s: State, id: string | null): Perm {
  const chat = findChat(s, id);
  return (chat ? chat.permission : s.perm) ?? startPerm(s);
}
/** The mode shown at the message box and used for what is sent from it: the running reply's own while that
 *  reply works in the open chat, else the chat's. */
export const boxPerm = (s: State): Perm => (s.running !== null && s.running === s.chat && s.turnPerm) || permOf(s, s.chat);

function usedPerm(perm: Perm) {
  if (!isNewChatPerm(perm)) return;
  prefs.set('progravity.perm', perm);
  set({ lastPerm: perm });
}
/** The user chose `perm` for `chat` (none: the new chat being written). The core keeps it with a saved chat. */
function choosePerm(chat: string | null, perm: Perm) {
  usedPerm(perm);
  const own = (list: ChatSummary[]) => list.map(c => (c.id === chat ? { ...c, permission: perm } : c));
  set(s => (findChat(s, chat) ? { chats: own(s.chats), archived: s.archived && own(s.archived) }
    // The new chat, or one so new that it is not listed yet. A message held for it goes in the mode its box shows.
    : chat === s.chat ? { perm, held: s.held.map(h => (sameBox(h, s) ? { ...h, perm } : h)) } : {}));
}

// During the open chat's turn the backend switches first (tied to that turn), so the mode shown is always
// the mode in force. Held calls are checked again under the new mode (Plan refuses them, Full access
// allows them); a command already running keeps running. A reply in another chat keeps its own mode.
export async function setPerm(perm: Perm) {
  const s = get();
  if (s.sending || s.switching || perm === boxPerm(s)) return;
  const turn = s.running === s.chat ? s.turn : null;
  if (turn == null) return keepPerm(s.chat, perm);
  set({ switching: true });
  try {
    try {
      await bridge.invoke('chat_set_permission', { turn, permission: perm });
    } catch (e) {
      if (err(e) !== 'That reply has already finished.') { showNotice(err(e)); return; }
      return await keepPerm(s.chat, perm);
    }
    if (get().turn === turn) {
      const note = perm === 'plan' ? 'Plan mode is on for the rest of this reply. A command that is already running keeps running.'
        : `${PERMS[perm].label} is on for the rest of this reply.`;
      set(now => ({ turnPerm: perm, live: now.live && { ...now.live, note } }));
    }
    choosePerm(s.chat, perm);
  } finally {
    set({ switching: false });
  }
}

/** Shows the choice at once and saves it with its chat; one that could not be saved goes back. */
async function keepPerm(chat: string | null, perm: Perm) {
  choosePerm(chat, perm);
  if (!chat) return;
  try { await bridge.invoke('chat_choose_permission', { chat, permission: perm }); } catch (e) {
    showNotice(err(e));
    await refresh();
  }
}

// ---------- models ----------
/** Reads tried again by themselves, 3 s apart. */
const MODE_RETRIES = 5;
/** Reads Gemini's model list when there is none yet. A list that cannot be read, or comes back empty, says
 *  nothing about the models: the saved choice and the list shown so far stay. `again` reads it also when there is one. */
export async function loadModes(attempt = 0, again = false) {
  const s = get();
  if (s.conn !== 'connected' || s.running || (s.modes && !again)) return;
  const account = s.accounts?.activeId;
  try {
    const modes = await bridge.invoke('models_get');
    if (!modes?.modes?.length) throw 'The model list was empty.';
    // A menu read for the account before a switch must not fill the new account's menu or judge its choice.
    if (get().accounts?.activeId !== account) return;
    // Forget a saved model this account no longer offers (a stale level is ignored when shown).
    // Not while a model is at its usage limit: Gemini then hides that model's name.
    const choice = get().choice;
    const stale = !!choice.mode && !modes.modes.some(m => m.label === choice.mode || m.limited);
    set({ modes, modesFailed: false, choice: stale ? {} : choice });
    // Forgotten on disk too, so it cannot come back by itself if Gemini offers it again later.
    if (stale) prefs.set('progravity.mode', {});
  } catch {
    // Right after connecting the engine may still be leaving Gemini's settings page.
    if (attempt < MODE_RETRIES) setTimeout(() => void loadModes(attempt + 1, again), 3000);
    else if (get().accounts?.activeId === account) set({ modesFailed: true });
  }
}
/** The model menu opened: one read, now, when there is no list, the last read failed, or a model was at its
 *  usage limit (it may have reset since). */
export function modelMenuOpened() {
  const { modes, modesFailed, running } = get();
  if (running) return; // read when the reply ends
  if (modes && !modesFailed && !modes.modes.some(m => m.limited)) return;
  set({ modesFailed: false });
  void loadModes(MODE_RETRIES, true);
}

export function pick(part: keyof ModeChoice, label: string) {
  const choice = { ...get().choice, [part]: label };
  prefs.set('progravity.mode', choice);
  set({ choice });
}

// ---------- settings ----------
export function setTheme(theme: Theme) { prefs.set('progravity.theme', theme); set({ theme }); }
export function setEnterSends(on: boolean) { prefs.set('progravity.enterSends', on); set({ enterSends: on }); }
export function setNewChatMode(m: NewChatMode) { prefs.set('progravity.newChatMode', m); set({ newChatMode: m }); }
export async function loadCoreSettings() {
  set({ coreError: '' });
  try {
    const core = await bridge.invoke('settings_get');
    set(s => ({ core, coreError: '', firstRun: s.firstRun || (s.core == null && (!core.settings.privacyAccepted || core.settings.connectionChosen === false)) }));
  } catch (e) {
    set({ coreError: err(e) || 'Could not load Progravity settings.' });
  }
}
let settingsSave: Promise<unknown> = Promise.resolve();
/** Saves a change to the settings, one save after the other: each holds every change made so far, so two
 *  quick switches both count. A switch moves at once and goes back when it could not be saved; with
 *  `late` the change shows only once it is saved. The error, if any. */
async function writeSettings(patch: Partial<CoreSettings>, late = false): Promise<string | null> {
  const before = get().core?.settings;
  if (!before) return null;
  const put = (change: Partial<CoreSettings>) => set(s => ({ core: s.core && { ...s.core, settings: { ...s.core.settings, ...change } } }));
  if (!late) put(patch);
  const save = settingsSave.then(() => bridge.invoke('settings_set', { settings: { ...get().core!.settings, ...patch } }));
  settingsSave = save.catch(() => {});
  try {
    await save;
    if (late) put(patch);
    return null;
  } catch (e) {
    // Not what was changed again meanwhile.
    const now = get().core?.settings;
    const back = (Object.keys(patch) as (keyof CoreSettings)[]).filter(k => !late && now?.[k] === patch[k]);
    put(Object.fromEntries(back.map(k => [k, before[k]])));
    return err(e);
  }
}
export async function setHardwareAcceleration(on: boolean) { set({ restartNote: await writeSettings({ hardwareAcceleration: on }) ?? '' }); }
export async function setSubagents(n: number) { set({ subagentNote: await writeSettings({ subagents: n }) ?? '' }); }
async function saveCore(patch: Partial<CoreSettings>) {
  const failed = await writeSettings(patch);
  if (failed) showNotice(failed);
}
export const setAutoSwitchAccount = (on: boolean) => saveCore({ autoSwitchAccount: on });
export type NotificationChoices = NonNullable<CoreSettings['notifications']>;
export const NOTIFY_DEFAULT: NotificationChoices = { replies: 'background', approvals: true, questions: true };
export const setNotifications = (change: Partial<NotificationChoices>) =>
  saveCore({ notifications: { ...(get().core?.settings.notifications ?? NOTIFY_DEFAULT), ...change } });
export const setKeepAwake = (on: boolean) => saveCore({ keepAwake: on });
export const setAwakeAfter = (minutes: number | null) => saveCore({ awakeAfter: minutes });
export const setCompactAt = (n: number | null) => saveCore({ compactAt: n });
export const setCompactSnapshot = (on: boolean) => saveCore({ compactSnapshot: on });
export const setNotebooks = (on: boolean) => saveCore({ notebooks: on });
export const setWakeChats = (on: boolean) => saveCore({ wakeChats: on });
export const setGoOnAfterLimit = (on: boolean) => saveCore({ goOnAfterLimit: on });
export const setOwnCopies = (on: boolean) => saveCore({ ownCopies: on });
export const setLookInChats = (on: boolean) => saveCore({ lookInChats: on });
export const setSuggestNotes = (on: boolean) => saveCore({ suggestNotes: on });
export const setUpdateCheck = (on: boolean) => saveCore({ updateCheck: on });
export const setCloseToTray = (on: boolean) => saveCore({ closeToTray: on });
export const acceptPrivacy = () => writeSettings({ privacyAccepted: true }, true);
/** First run, step 2 done: a stable address set up, or the quick tunnel chosen for now (Skip). */
export const markConnectionChosen = () => writeSettings({ connectionChosen: true }, true);
export async function openDataFolder() {
  try { await bridge.invoke('data_folder_open', {}); } catch (e) { showNotice(err(e)); }
}

// ---------- Settings -> Storage (storage.rs) ----------
export async function loadStorage() {
  try { set({ storage: await bridge.invoke('storage_report', {}) }); } catch (e) { showNotice(err(e)); }
}
/** Remove leftovers: what nothing can use any more. Says how much it freed. */
export async function cleanStorage() {
  try {
    const freed = await bridge.invoke('storage_clean', {});
    showNotice(freed > 0 ? `Freed ${fileSize(freed)}.` : 'There was nothing left over to remove.', true);
  } catch (e) { showNotice(err(e)); }
  await loadStorage();
}
/** Clear undo history: earlier file edits can no longer be undone. Waits for running replies (the core says so). */
export async function clearUndoHistory() {
  try {
    const n = await bridge.invoke('checkpoints_clear', {});
    showNotice(n ? `Cleared the undo history of ${n} ${n === 1 ? 'reply' : 'replies'}.` : 'The undo history was already empty.', true);
  } catch (e) { showNotice(err(e)); }
  await loadStorage();
}

// ---------- App updates (update.rs) ----------
const UPDATE_FAILED: Record<string, string> = {
  check_timeout: 'GitHub took too long to respond. Wait a moment and try again. You can keep using Progravity.',
  download_timeout: 'The installer download timed out. Try again when the connection is stable.',
  offline: 'Could not reach the update server. Check the connection and try again.',
  signature: 'The update failed its signature check, so it was not installed.',
  busy: 'Wait until Gemini, commands and queued messages have finished, then update.',
  installer: 'Windows could not start the installer. Try again.',
  save: 'Progravity could not save your chats, so it did not update. Try again.',
  restart: 'Progravity could not prepare the restart. Try again.',
  no_update: 'Check for updates again first.',
  not_found: 'GitHub did not return the release information. Try again later.',
};
export const updateFailure = (reason: string) => UPDATE_FAILED[reason] ?? 'Something went wrong. Try again later.';
function applyUpdate(update: UpdateStatus) {
  set({ update });
  if (update.state !== 'available') return;
  // Kept until that version runs, so its notes can be shown after the restart.
  prefs.set('progravity.pendingNotes', { version: update.version, notes: update.notes ?? '' });
  // Said once for each version. The button in the title bar stays. A problem on screen is not covered.
  if (prefs.get('progravity.toldUpdate', '') === update.version || (get().notice && !get().noticeOk)) return;
  prefs.set('progravity.toldUpdate', update.version);
  showNotice(`Progravity ${update.version} is out. Press Update at the top to install it.`, true);
}
/** After an update: show its notes once, and keep them in About until the next one. */
async function noteUpdated() {
  const version = await bridge.version().catch(() => '');
  const pending = prefs.get<{ version: string; notes: string } | null>('progravity.pendingNotes', null);
  if (!version) return;
  if (pending?.version !== version) {
    // Another version runs now (installed by hand): the kept notes are not its own.
    if (get().whatsNew && get().whatsNew?.version !== version) { prefs.set('progravity.whatsNew', null); set({ whatsNew: null }); }
    return;
  }
  prefs.set('progravity.pendingNotes', null);
  prefs.set('progravity.whatsNew', pending);
  set({ whatsNew: pending });
  showNotice(`Progravity updated to ${version}.${pending.notes ? " What's new is in Settings, About." : ''}`, true);
}
export async function checkUpdate() {
  set({ updateNote: '' });
  try { applyUpdate(await bridge.invoke('update_check')); } catch (e) {
    // "busy": a check or download already runs, and its status arrives as an event.
    if (String(e) !== 'busy') set({ updateNote: updateFailure(String(e)) });
  }
}
export async function installUpdate() {
  set({ updateNote: '' });
  try { await bridge.invoke('update_install'); } catch (e) { set({ updateNote: updateFailure(String(e)) }); }
}
export const stopSnapshot = (turn: number) => void bridge.invoke('chat_stop', { turn }).catch(e => showNotice(err(e)));

// ---------- Google accounts ----------
export async function loadAccounts() {
  const accounts = await bridge.invoke('accounts_get').catch(() => null);
  if (accounts) applyAccounts(accounts);
}
function applyAccounts(accounts: Accounts) {
  const before = get().accounts?.activeId;
  // Another account: its own usage and model list, read again once it is connected.
  const changed = before != null && before !== accounts.activeId;
  const active = accounts.accounts.find(a => a.id === accounts.activeId);
  set({ accounts, ...(changed ? { usage: active?.usage ?? null, modes: null, modesFailed: false } : {}) });
}
async function changeAccount(busy: string, call: () => Promise<Accounts>) {
  if (get().accountBusy) return;
  set({ accountBusy: busy, accountNote: '' });
  try { applyAccounts(await call()); } catch (e) { set({ accountNote: err(e) }); } finally { set({ accountBusy: '' }); }
}
export const addAccount = () => changeAccount('add', () => bridge.invoke('account_add'));
export const switchAccount = (id: string) => changeAccount(id, () => bridge.invoke('account_switch', { id }));
export const removeAccount = (id: string) => changeAccount(id, () => bridge.invoke('account_remove', { id }));
/** The answer to "continue on another account?" at a usage limit. */
export function answerLimit(accept: boolean) {
  const offer = get().live?.offer;
  if (!offer || offer.answered) return;
  set(s => ({ live: s.live && { ...s.live, offer: { ...offer, answered: accept ? 'continue' : 'stop' } } }));
  bridge.invoke('account_limit_reply', { turn: offer.turn, accept }).catch(e => showNotice(err(e)));
}

/** A clicked notification: its chat, in its project, out of Settings. */
async function openChatFromNotice(chat: string) {
  // At start-up the lists may not be read yet.
  if (!findChat(get(), chat)) { await loadArchived(); await refresh(); }
  const c = findChat(get(), chat);
  if (!c) return;
  closeSettings();
  selectProject(c.project);
  await selectChat(chat);
}
/** Quit anyway, or keep running. The question stays while the app closes. */
export async function answerQuit(quit: boolean) {
  if (!quit) set({ quitAsked: null });
  try { await bridge.invoke('quit_answer', { quit }); } catch (e) { set({ quitAsked: null }); showNotice(err(e)); }
}
export async function restartApp() {
  set({ restartNote: '' });
  await bridge.invoke('app_restart').catch(e => set({ restartNote: err(e) }));
}
// Find in chat belongs to the open chat: Settings and another chat close it.
export function openSettings(section?: SettingsSection, setting?: string) { set(s => ({ view: 'settings', section: section ?? s.section, settingAt: setting ? { name: setting } : null, find: null, palette: false })); }
export function closeSettings() { set(toChat()); }
export function setPalette(palette: boolean) { set({ palette }); }
export function toggleExpandedWork() {
  const expandedWork = !get().expandedWork;
  prefs.set('progravity.expandedWork', expandedWork);
  set({ expandedWork });
}
export function toggleTerminal() {
  set(s => ({ terminalOpen: !s.terminalOpen }));
}
export function openWorktreeCreate(project?: string) {
  const target = project ?? get().project;
  if (!target) { showNotice('Add a project folder first.'); return; }
  set({ worktreeDialog: { mode: 'create', project: target }, palette: false });
}
export function openWorktreeHandoff(chat: string) {
  set({ worktreeDialog: { mode: 'handoff', chat }, palette: false });
}
export function closeWorktreeDialog() {
  if (!get().worktreeBusy) set({ worktreeDialog: null });
}
export async function createWorktreeChat(project: string, branch?: string, title?: string): Promise<{ chat?: ChatSummary; error?: string }> {
  if (get().worktreeBusy) return { error: 'Another worktree operation is already running.' };
  set({ worktreeBusy: true });
  try {
    const cleanBranch = branch?.trim() || undefined;
    const cleanTitle = title?.trim() || undefined;
    const created = await bridge.invoke('git_worktree_create', {
      project,
      ...(cleanBranch ? { branch: cleanBranch } : {}),
      ...(cleanTitle ? { title: cleanTitle } : {}),
    });
    set({ worktreeDialog: null });
    await refresh();
    selectProject(created.project);
    await selectChat(created.id);
    if (typeof document !== 'undefined') requestAnimationFrame(() => document.getElementById('prompt')?.focus());
    return { chat: created };
  } catch (e) {
    return { error: err(e) };
  } finally {
    set({ worktreeBusy: false });
  }
}
export async function handoffWorktree(chat: string, mode: 'apply' | 'merge', remove: boolean): Promise<{ result?: WorktreeHandoff; error?: string }> {
  if (get().worktreeBusy) return { error: 'Another worktree operation is already running.' };
  set({ worktreeBusy: true });
  try {
    const result = await bridge.invoke('git_worktree_handoff', { chat, mode, remove });
    set({ worktreeDialog: null });
    showNotice(result.summary, true);
    await refresh();
    void loadGit();
    return { result };
  } catch (e) {
    return { error: err(e) };
  } finally {
    set({ worktreeBusy: false });
  }
}
export async function removeWorktree(chat: string, force = false): Promise<{ ok: boolean; error?: string }> {
  if (get().worktreeBusy) return { ok: false, error: 'Another worktree operation is already running.' };
  set({ worktreeBusy: true });
  try {
    await bridge.invoke('git_worktree_remove', { chat, force });
    set({ worktreeDialog: null });
    showNotice(force ? 'Removed the worktree and its branch.' : 'Removed the worktree.', true);
    await refresh();
    void loadGit();
    return { ok: true };
  } catch (e) {
    return { ok: false, error: err(e) };
  } finally {
    set({ worktreeBusy: false });
  }
}

const terminalOpenSeq = new Map<string, number>();
const terminalOpenQueue = new Map<string, Promise<void>>();
/** What sessions printed (and how they ended) while their opening was still under way, by session id: the
 *  shell can be quicker than the core's answer. Kept only until that answer is in. */
const terminalEarly = new Map<number, { data: string; exit?: { code: number | null } }>();
const early = (id: number) => { let e = terminalEarly.get(id); if (!e) terminalEarly.set(id, e = { data: '' }); return e; };

export async function openTerminal(project: string, cols: number, rows: number, restart = false, chat?: string) {
  const targetChat = chat ?? null;
  const seq = (terminalOpenSeq.get(project) ?? 0) + 1;
  terminalOpenSeq.set(project, seq);
  // Immediately drop any cached session from a different workspace so keystrokes never target the old worktree.
  const cached = get().terminals[project];
  if (cached && ((cached.chat ?? null) !== targetChat || restart)) {
    set(s => {
      const { [project]: _, ...rest } = s.terminals;
      return { terminals: rest };
    });
  }
  const prev = terminalOpenQueue.get(project);
  const execute = async () => {
    if (prev) await prev.catch(() => {});
    if (terminalOpenSeq.get(project) !== seq) return;
    try {
      const snap = await bridge.invoke('terminal_open', { project, ...(chat ? { chat } : {}), cols, rows, restart });
      if (terminalOpenSeq.get(project) !== seq) return;
      if (get().project !== project || (activeWorktreeChat() ?? null) !== targetChat) return;
      const { data, exit } = terminalEarly.get(snap.id) ?? { data: '' };
      set(s => ({ terminals: { ...s.terminals, [project]: { ...snap, chat: snap.chat ?? targetChat,
        ...(data ? { buffer: withEarly(snap.buffer, data) } : {}), ...(exit ? { running: false, exit_code: exit.code } : {}) } } }));
    } catch (e) {
      if (terminalOpenSeq.get(project) !== seq) return;
      set(s => ({
        terminals: {
          ...s.terminals,
          [project]: { id: 0, project, chat: targetChat, running: false, buffer: '', dropped_bytes: 0, exit_code: null, error: err(e) },
        },
      }));
    }
  };
  const run = execute().finally(() => {
    if (terminalOpenQueue.get(project) === run) terminalOpenQueue.delete(project);
    if (!terminalOpenQueue.size) terminalEarly.clear();
  });
  terminalOpenQueue.set(project, run);
  await run;
}
// Concurrent WebView IPC requests can arrive out of order. Keep each shell's input in key order.
const terminalWrites = new Map<number, Promise<void>>();
export function writeTerminal(project: string, id: number, data: string) {
  const send = async () => {
    try { await bridge.invoke('terminal_write', { project, id, data }); } catch (e) { showNotice(err(e)); }
  };
  const current = terminalWrites.get(id)?.then(send) ?? send();
  terminalWrites.set(id, current);
  return current.finally(() => { if (terminalWrites.get(id) === current) terminalWrites.delete(id); });
}
export async function resizeTerminal(project: string, id: number, cols: number, rows: number) {
  try { await bridge.invoke('terminal_resize', { project, id, cols, rows }); } catch { /* ignore transient resize races */ }
}
export async function clearTerminal(project: string, id: number) {
  try {
    await bridge.invoke('terminal_clear', { project, id });
    set(s => {
      const cur = s.terminals[project];
      if (!cur || cur.id !== id) return {};
      return { terminals: { ...s.terminals, [project]: { ...cur, buffer: '', dropped_bytes: 0 } } };
    });
  } catch (e) { showNotice(err(e)); }
}
/** The core's answer to "is a command running" (from the shell's job), or null when it cannot tell. */
export async function terminalBusy(project: string, id: number): Promise<boolean | null> {
  try { return await bridge.invoke('terminal_busy', { project, id }); } catch { return null; }
}
export async function closeTerminal(project: string, id: number) {
  // A failed close keeps the session shown, and a late close never removes a newer session.
  try { await bridge.invoke('terminal_close', { project, id }); } catch (e) { showNotice(err(e)); return; }
  set(s => {
    if (s.terminals[project]?.id !== id) return {};
    const { [project]: _, ...rest } = s.terminals;
    return { terminals: rest };
  });
}
export async function jumpToChat(c: Pick<ChatSummary, 'id' | 'project'>) {
  closeSettings();
  selectProject(c.project);
  await selectChat(c.id);
}
/** Opens a chat at a message that a search for `query` found, with the words marked and find in chat open. */
export async function openFound({ chat, message, excerpt }: FoundMessage, query: string) {
  const there = () => get().chat === chat.id && get().messagesOf === chat.id;
  if (there()) closeSettings(); else await jumpToChat(chat);
  // Gone in the meantime (its notice says so), or the user went on to another chat.
  if (!there()) return;
  // In a narrow window the sidebar and the panel lie over the chat.
  const line = plainText(excerpt.map(([text]) => text).join('')).replace(/^…/, '').slice(0, 60).trim();
  set({ find: query.trim(), foundAt: { message, line, words: searchWords(query) }, navOpen: false, ...(window.matchMedia?.(NARROW_QUERY).matches ? { panelOpen: false } : {}) });
  requestAnimationFrame(() => document.getElementById('find')?.focus());
}
/** Switches to a project and opens its newest active chat (or a new chat if none), never mixing projects. */
export async function switchProject(projectId: string) {
  closeSettings();
  selectProject(projectId);
  const newest = get().chats
    .filter(c => c.project === projectId && !c.archived)
    .sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned) || b.updated - a.updated)[0];
  await selectChat(newest ? newest.id : null);
}
export async function cycleChat(delta: 1 | -1) {
  const target = stepChat(get().chats, get().chat ?? unopened, delta);
  if (target) await jumpToChat(target);
}
export async function jumpToChatSlot(slot: number) {
  const target = chatAtSlot(get().chats, slot);
  if (target) await jumpToChat(target);
}
export async function jumpToNextWaiting() {
  const s = get();
  const ids = waitingChats(s.chats, s.running, s.live, s.asks, s.others);
  const nextId = nextWaitingChat(ids, s.chat);
  if (!nextId) { showNotice('No chats are waiting for you.', true); return; }
  const target = s.chats.find(c => c.id === nextId);
  if (target) await jumpToChat(target);
}
export function toggleSidebar() {
  if (window.matchMedia?.(COMPACT_QUERY).matches) { set({ navOpen: !get().navOpen }); return; }
  const sidebar = !get().sidebar;
  prefs.set('progravity.sidebar', sidebar);
  set({ sidebar });
}
/** So many chats keep whether their panel is open: the newest choices. */
const PANEL_CHOICES = 200;
function panelShown(open = true) {
  const id = get().chat ?? '', { [id]: _, ...rest } = get().panelChoice;
  // A new chat starts without a choice: this one is for the page on screen only.
  const panelChoice = Object.fromEntries([...Object.entries(rest).slice(1 - PANEL_CHOICES), [id, open]]);
  prefs.set('progravity.panelChoice', Object.fromEntries(Object.entries(panelChoice).filter(([k]) => k)));
  return { panelOpen: open, panelChoice };
}
export const setPanelOpen = (open: boolean) => set(panelShown(open));
/** The panel takes its wide width: for the changes, a file, a subagent, a command, a check or a harness run. */
export const wideView = (s: Pick<ReturnType<typeof useApp.getState>, 'panelFile' | 'panelAgent' | 'panelCommand' | 'panelCheck' | 'panelHarness' | 'panelTab'>) =>
  s.panelTab === 'changes' || !!(s.panelFile || s.panelAgent || s.panelCommand || s.panelCheck || s.panelHarness);
/** Which changes the panel lists: one reply's (`reply`), this chat's, what is not committed, or against the base. */
export type ChangesScope = 'reply' | 'chat' | GitScope;
/** `show` opens the panel's Changes on it. */
export function setChangesOf(scope: ChangesScope, reply: string | null = get().changesOf.reply, show = false) {
  set({ changesOf: { scope, reply } });
  if (show) setPanelTab('changes');
}
/** Review under a reply: its own changes, in the panel. */
export const reviewReply = (m: Message) => setChangesOf('reply', m.id ?? null, true);
/** Shows one of the panel's lists, closing the file, diff or subagent that lay over them. */
export const setPanelTab = (panelTab: PanelTab) => set({ panelTab, ...NO_VIEW, ...panelShown() });
/** No file, diff, subagent, command, check or harness run open in the panel. */
const NO_VIEW = { panelAgent: null, agentChat: null, panelDiff: null, panelFile: null, panelCommand: null, panelCheck: null, panelHarness: null };
function savedWidths(): Record<Column, number> {
  const w = prefs.get<Partial<Record<Column, unknown>>>('progravity.widths', {});
  return { sidebar: columnWidth('sidebar', w.sidebar), panel: columnWidth('panel', w.panel), view: columnWidth('view', w.view) };
}
/** A column's new width, kept for the next start. */
export function setWidth(c: Column, w: number) {
  const widths = { ...get().widths, [c]: columnWidth(c, w) };
  prefs.set('progravity.widths', widths);
  set({ widths });
}
export const setNavOpen = (navOpen: boolean) => set({ navOpen });
/** Below this width the sidebar folds away and opens over the chat, as the panel does below 1000 px. */
export const COMPACT_QUERY = '(max-width: 719px)';
/** A window in which the panel lies over the chat. */
export const NARROW_QUERY = '(max-width: 999px)';
export function setZoom(zoom: number) {
  if (!ZOOMS.includes(zoom)) return;
  prefs.set('progravity.zoom', zoom);
  set({ zoom });
}
export function stepZoom(step: -1 | 0 | 1) {
  const i = ZOOMS.indexOf(get().zoom);
  setZoom(step === 0 ? 1 : ZOOMS[Math.min(ZOOMS.length - 1, Math.max(0, i + step))]);
}

/** Sets up the stable address with a pasted token, which the core keeps encrypted for updates of the relay. */
const SETTING_UP = 'Setting up the relay on your Cloudflare account';
export const setupRelay = (token: string) => setUpRelay(SETTING_UP, () => bridge.invoke('relay_setup', { token }));
/** The same with a sign-in in the user's browser. Nothing of it is kept. */
export const signInCloudflare = () => setUpRelay('Allow Progravity on the Cloudflare page that opened in your browser.', () => {
  set({ relaySigning: true });
  return bridge.invoke('relay_sign_in', {});
});
export const cancelCloudflare = () => void bridge.invoke('relay_sign_in_cancel', {}).catch(() => {});

/** Progress and the result live here, so they survive leaving the Settings section while it runs. */
async function setUpRelay(status: string, setUp: () => Promise<void>): Promise<void> {
  if (get().relayBusy) return;
  set({ relayBusy: true, relayStatus: status });
  try {
    await setUp();
    set({ relayStatus: 'Cloudflare is ready. Progravity will connect your subagents in the background after sign-in.' });
    if (get().core?.settings.connectionChosen === false) await markConnectionChosen().then(e => { if (e) set({ relayStatus: e }); });
    else {
      // Set up later, from Settings: restart, so Gemini is linked at the new address on a clean start
      // and nothing is sent before.
      prefs.set('progravity.relinking', true);
      set({ relayStatus: 'Restarting Progravity to link Gemini at the stable address.' });
      await bridge.invoke('app_restart').catch(e => {
        prefs.set('progravity.relinking', false);
        set({ relayStatus: `${err(e)} Restart Progravity yourself to link Gemini at the stable address.` });
      });
    }
  } catch (e) {
    set({ relayStatus: err(e) });
  } finally {
    set({ relayBusy: false, relaySigning: false });
  }
}

/** Drops the kept Cloudflare token; the next relay update then needs Set up again. */
export async function forgetRelayToken() {
  try { await bridge.invoke('relay_forget_token', {}); set({ relayStatus: 'Progravity no longer keeps a Cloudflare token. Delete it in Cloudflare too if you no longer need it.' }); }
  catch (e) { set({ relayStatus: err(e) }); }
}

export function showGemini() {
  bridge.invoke('gemini_set_visible', { visible: true }).catch(() => bridge.invoke('gemini_open', { visible: true }));
}

/** The button beside a connection problem (`connView`). */
export const helpConnection = (action: string) => (action === 'Open Settings' ? openSettings('connection') : showGemini());

export const openLink = (url: string) => void bridge.invoke('open_link', { url });

export async function refreshUsage() {
  const usage = await bridge.invoke('usage_get').catch(() => null);
  if (usage) set({ usage });
}

// ---------- subagents ----------
// started 0: the panel opened mid-run and does not know when the subagent began, so no clock is shown.
const freshLive = (): Live => ({ blocks: [], status: '', tools: [], segments: null, started: 0, heard: 0 });
const agentTurn = (chat: string) => get().agentChat?.id === chat;

export async function loadAgents(chat: string) {
  try {
    const agents = await bridge.invoke('agents_list', { chat });
    if (get().chat === chat) set({ agents });
  } catch { /* no subagents in this build */ }
}

async function loadAgentChat(id: string) {
  try {
    const c = await bridge.invoke('chat_get', { id });
    if (get().agentChat?.id === id) set({ agentChat: { id, messages: c.messages, live: null } });
  } catch (e) { showNotice(err(e)); }
}

// ---------- commands ----------
let commandsRead = 0;
/** Reads the open chat's commands; only the newest read is shown. */
export async function loadCommands(chat: string) {
  const read = ++commandsRead;
  const commands = await bridge.invoke('command_list', { chat }).catch(() => null);
  if (commands && read === commandsRead && get().chat === chat) set({ commands });
}

let outputRead = 0;
async function loadCommandOutput(chat: string, id: number) {
  const read = ++outputRead;
  try {
    const output = await bridge.invoke('command_output', { chat, id });
    if (read === outputRead && get().chat === chat && get().panelCommand?.id === id) set({ panelCommand: { id, output } });
  } catch (e) {
    // The command left the list (only the newest finished ones are kept).
    if (read === outputRead && get().panelCommand?.id === id) { set({ panelCommand: null }); showNotice(err(e)); }
  }
}

/** Shows one command and its output in the widened panel (null closes it). */
export async function openCommand(id: number | null) {
  const chat = get().chat;
  if (id == null || !chat) { set({ panelCommand: null }); return; }
  set({ panelAgent: null, agentChat: null, panelDiff: null, panelFile: null, panelCheck: null, panelCommand: { id, output: null }, panelHarness: null, ...panelShown() });
  await loadCommandOutput(chat, id);
}

export async function stopCommand(id: number) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('command_stop', { chat, id }); } catch (e) { showNotice(err(e)); }
  void loadCommands(chat);
}

function applyWakes(w: Wakes) {
  const { [w.chat]: _, ...rest } = get().wakes;
  set({ wakes: w.pending || w.held ? { ...rest, [w.chat]: w } : rest });
}

export async function endWatch(id: number) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('command_watch_end', { chat, id }); } catch (e) { showNotice(err(e)); }
  void loadCommands(chat);
}

/** Continue on a background result that waits. */
export async function letGeminiGoOn(chat: string) {
  try { await bridge.invoke('chat_wake_go', { chat }); } catch (e) { showNotice(err(e)); }
}

/** Show one subagent in the widened panel (null closes it). Its reply streams there while it runs. */
export async function openAgent(handle: string | null) {
  const a = handle ? get().agents.find(x => x.handle === handle) : null;
  set({ panelDiff: null, panelFile: null, panelCommand: null, panelCheck: null, panelHarness: null, panelAgent: handle, agentChat: a?.chat ? { id: a.chat, messages: [], live: null } : null, ...(handle && panelShown()) });
  if (a) lookedAt(a);
  if (a?.chat) {
    await followAgent(a);
  }
}

async function followAgent(a: AgentInfo) {
  await loadAgentChat(a.chat!);
  // Still working: show it live from now on (its finished steps are already saved in its chat).
  if (['running', 'stopping'].includes(a.status) && get().agentChat?.id === a.chat) set(s => ({ agentChat: { ...s.agentChat!, live: s.agentChat!.live ?? freshLive() } }));
}

/** Its answer has been opened, so the panel lists it under Done. */
function lookedAt(a: AgentInfo) {
  const chat = get().chat;
  if (chat && a.status === 'done' && !a.looked) void bridge.invoke('agents_looked', { chat, handle: a.handle }).catch(() => {}); // it stays under Ready to look at
}

/** Pause the chat's subagents after the step each is in, or let them all go on. */
export async function pauseAgents(paused: boolean) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_pause', { chat, paused }); } catch (e) { showNotice(err(e)); }
}

export async function stopAgents(handle: string | null) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_cancel', { chat, handle }); } catch (e) { showNotice(err(e)); }
}

/** Writes to a subagent. False when it did not go out. */
export async function writeToAgent(handle: string, text: string): Promise<boolean> {
  const chat = get().chat;
  if (!chat || !text.trim()) return false;
  try { await bridge.invoke('agents_write', { chat, handle, text }); return true; } catch (e) { showNotice(err(e)); return false; }
}
export async function unwriteToAgent(handle: string, id: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_unwrite', { chat, handle, id }); } catch (e) { showNotice(err(e)); }
}

/** Lets an interrupted or failed subagent go on. Only a click does this. */
export async function goOnAgent(handle: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_go_on', { chat, handle }); } catch (e) { showNotice(err(e)); }
}

/** What a subagent changed in its own copy comes into the project, where the user can undo it. */
export async function bringCopyBack(handle: string) {
  const chat = get().chat;
  if (!chat) return;
  try {
    if (await bridge.invoke('agents_bring_back', { chat, handle })) showNotice('Its changes clash with the project, so the subagent goes on and settles that first.');
  } catch (e) { showNotice(err(e)); }
}
/** The same for the open chat, which worked in a copy because another chat worked in the folder. */
export async function chatCopyBack(chat: string) {
  try {
    if (await bridge.invoke('chat_copy_back', { chat })) showNotice('Its changes clash with the project, so Gemini goes on and settles that first.');
  } catch (e) { showNotice(err(e)); }
}
export async function dropChatCopy(chat: string) {
  try { await bridge.invoke('chat_copy_drop', { chat }); } catch (e) { showNotice(err(e)); }
}
/** Deletes the copy with the changes in it. */
export async function dropCopy(handle: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_drop_copy', { chat, handle }); } catch (e) { showNotice(err(e)); }
}

export async function openProjectFolder(id: string, chat?: string) {
  try { await bridge.invoke('project_open', { id, ...(chat ? { chat } : {}) }); } catch (e) { showNotice(err(e)); }
}

// ---------- project files, @ mentions and slash commands ----------
/** Files whose path matches `query` (best first), for the @ picker. */
export async function findFiles(query: string): Promise<string[]> {
  const project = get().project;
  if (!project) return [];
  const chat = activeWorktreeChat();
  try { return (await bridge.invoke('files_find', { project, ...(chat ? { chat } : {}), query, limit: 12 })).paths; } catch { return []; }
}

export async function listDir(dir: string) {
  const project = get().project;
  if (!project) return { entries: [], truncated: false };
  const chat = activeWorktreeChat();
  return bridge.invoke('files_list', { project, ...(chat ? { chat } : {}), ...(dir ? { dir } : {}) });
}

export function addMention(path: string) {
  set(s => ({ mentions: s.mentions.includes(path) ? s.mentions : [...s.mentions, path] }));
}

/** Puts @path into the draft (with a space after it) and remembers the path for the send. */
export function mentionInDraft(path: string) {
  addMention(path);
  set(s => ({ draft: `${s.draft}${s.draft && !/\s$/.test(s.draft) ? ' ' : ''}@${path} ` }));
  document.getElementById('prompt')?.focus();
}

/** How Gemini answers in the open chat, or in the new one being written. */
export const styleOf = (s: State) => (findChat(s, s.chat) ? findChat(s, s.chat)!.style : s.core?.settings.answerStyle) ?? null;

export async function loadStyles() {
  const project = get().project;
  try {
    const styles = await bridge.invoke('styles_list', project ? { project } : {});
    if (get().project === project) set({ styles });
  } catch (e) { showNotice(err(e)); }
}

/** From its next message on. On the start page it counts for new chats, as the model does. */
export async function setStyle(style: string | null) {
  const s = get();
  const chat = findChat(s, s.chat)?.id ?? null;
  try {
    await bridge.invoke('chat_style', { chat, style });
    // A saved chat comes back by itself.
    if (!chat) set(s => ({ core: s.core && { ...s.core, settings: { ...s.core.settings, answerStyle: style } } }));
  } catch (e) { showNotice(err(e)); }
}

/** Told at once: what follows a send that waits is no longer guarded. */
const isStyleCommand = (text: string) => /^\/style(?:\s|$)/i.test(text) && !get().prompts?.some(p => p.name === 'style');

/** `/style short` picks a style, and `/style normal` none. */
async function styleCommand(text: string) {
  const named = text.trim().split(/\s+/)[1]?.toLowerCase();
  await loadStyles();
  const styles = get().styles ?? [];
  if (named === 'normal' || styles.some(p => p.name === named)) {
    await setStyle(named === 'normal' ? null : named!);
    showNotice(named === 'normal' ? 'Gemini answers without a style from the next message on.' : `Gemini answers in the style ${styleName(named!)} from the next message on.`, true);
  } else {
    showNotice(`Type /style and one of these: normal, ${styles.map(p => p.name).join(', ')}.`);
  }
}

/** `/btw` as Claude Code has it, `/side` as Codex does. */
export function isAsideCommand(text: string) {
  const name = /^\s*\/(btw|side)(?:\s|$)/i.exec(text)?.[1].toLowerCase();
  return !!name && !get().prompts?.some(p => p.name === name);
}

/** What stands after the command is asked at once; the command alone opens the card. */
async function asideCommand(text: string) {
  const question = whole(text.trim().replace(/^\/\w+/, '').trim());
  if (!get().chat) return showNotice('A side question is about a chat that has begun. Here you can just send it.');
  if (!question) return openAside();
  const chat = get().chat, draft = get().draft;
  set({ draft: '' });
  if (!await askAside(question) && get().chat === chat && !get().draft) set({ draft });
}

const putAside = (chat: string, aside: Aside, open: boolean) => set(s => {
  const shown = s.asides[chat];
  if (!shown && !open) return {};
  const list = shown?.list ?? [], known = list.findIndex(a => a.id === aside.id);
  // An answer may come before the question is confirmed.
  const next = known < 0 ? [...list, aside].slice(-20) : open ? list : list.map(a => (a.id === aside.id ? aside : a));
  return { asides: { ...s.asides, [chat]: { list: next, at: open ? next.length - 1 : Math.min(shown!.at, next.length - 1) } } };
});

/** Shows the chat's side questions, with the cursor where the next one is written. */
export async function openAside() {
  const chat = get().chat;
  if (!chat) return;
  try {
    const list = await bridge.invoke('aside_list', { chat });
    set(s => ({ asides: { ...s.asides, [chat]: { list, at: Math.max(0, list.length - 1) } }, ...(isAsideCommand(s.draft) ? { draft: '' } : {}) }));
    requestAnimationFrame(() => document.getElementById('aside')?.focus());
  } catch (e) { showNotice(err(e)); }
}
export function closeAside(chat: string) { set(s => ({ asides: { ...s.asides, [chat]: undefined } })); }
export function showAside(chat: string, at: number) { set(s => (s.asides[chat]?.list[at] ? { asides: { ...s.asides, [chat]: { ...s.asides[chat]!, at } } } : {})); }
export async function stopAside(chat: string, id: number) { try { await bridge.invoke('aside_stop', { chat, id }); } catch (e) { showNotice(err(e)); } }

/** Asked with the model the chat is on. False when it did not go out: the words stay where they were written. */
export async function askAside(question: string): Promise<boolean> {
  const s = get(), chat = s.chat;
  if (!chat || !question.trim()) return false;
  try {
    if (!s.asides[chat]) {
      const list = await bridge.invoke('aside_list', { chat });
      set(s => (s.asides[chat] ? {} : { asides: { ...s.asides, [chat]: { list, at: 0 } } }));
    }
    putAside(chat, await bridge.invoke('aside_ask', { chat, question, ...sendChoice(s.modes, s.choice) }), true);
    return true;
  } catch (e) {
    if (!get().asides[chat]?.list.length) closeAside(chat);
    showNotice(err(e));
    return false;
  }
}

export async function loadPrompts() {
  const project = get().project;
  try {
    const prompts = await bridge.invoke('prompts_list', project ? { project } : {});
    if (get().project === project) set({ prompts });
  } catch { if (get().project === project) set({ prompts: [] }); }
}

/** Shows a project file read-only in the widened panel (null closes it), at `line` when given. Opened
 *  from a check result (`check`), going back returns to that result. */
export async function openFile(path: string | null, line?: number, check?: string) {
  const project = get().project;
  if (!path || !project) { set({ panelFile: null }); return; }
  const chat = activeWorktreeChat();
  const opening = { path, text: '', truncated: false, size: 0, kind: 'text' as const, opens: false, loading: true, line, check };
  // A diff stays where it is, so going back from the whole file finds it.
  set({ panelAgent: null, agentChat: null, panelCommand: null, panelCheck: null, panelFile: opening, panelHarness: null, ...panelShown() });
  try {
    const f = await bridge.invoke('files_read', { project, ...(chat ? { chat } : {}), path });
    if (get().panelFile === opening) set({ panelFile: { ...opening, ...f, loading: false } });
  } catch (e) {
    if (get().panelFile === opening) { if (check) void openCheck(check); else set({ panelFile: null }); }
    showNotice(err(e));
  }
}

/** The open project's file as the core takes it: a worktree chat reads its own folder. */
function fileOf(path: string) {
  const chat = activeWorktreeChat();
  return { project: get().project ?? '', ...(chat ? { chat } : {}), path };
}

/** A project picture, or one page of a PDF. */
export async function readPicture(path: string, page?: number): Promise<Blob> {
  if (page != null) return new Blob([await bridge.invoke('files_page', { ...fileOf(path), page })], { type: 'image/jpeg' });
  const kind = path.split('.').pop()!.toLowerCase();
  const type = { svg: 'svg+xml', jpg: 'jpeg', ico: 'x-icon' }[kind] ?? kind;
  return new Blob([await bridge.invoke('files_image', fileOf(path))], { type: `image/${type}` });
}

/** Opens a project file in its own program, or shows it in its folder. */
export async function openOutside(path: string, folder = false) {
  try { await bridge.invoke('files_open', { ...fileOf(path), folder }); } catch (e) { showNotice(err(e)); }
}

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

type GitWorkspace = { project: string; chat?: string };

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
async function onPulls(busy: Exclude<State['prBusy'], ''>, target: GitWorkspace, work: (at: { project: string; chat?: string }) => Promise<unknown>): Promise<boolean> {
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

/** Gives Gemini what failed, or those comments, and asks it to fix that. */
export const fixPull = (repo: string, number: number, comments: number[], target: GitWorkspace) => onPulls('collect', target, async at => {
  const s = get();
  const [chat, perm] = [s.chat, boxPerm(s)];
  const res = await bridge.invoke('pr_collect', { ...at, ...(chat ? { seenIn: chat } : {}), repo, number, comments });
  if (res.chat !== chat) { await refresh(); if (get().chat === chat) await selectChat(res.chat); }
  else if (get().chat === chat) await loadMessages(res.chat);
  const text = !comments.length ? `Checks fail on pull request #${number}. Find out why, fix it here, and run the same check if you can. Leave commit and push to me.`
    : `Look at ${comments.length === 1 ? 'this comment' : 'these comments'} on pull request #${number}. Fix what is right about ${comments.length === 1 ? 'it' : 'them'}, and tell me where you disagree. Leave commit, push and the answer to me.`;
  hold({ chat: res.chat, project: at.project, text, draft: false, perm, files: [], mentions: [], command: null });
  set(st => ({ toBottom: st.toBottom + 1 }));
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

/** Starts a read-only ("plan" mode) review turn over the project's (or worktree's) frozen diff and latest check results. */
export async function reviewChanges(scope: GitScope = 'uncommitted') {
  const s = get();
  if (!s.project || s.reviewBusy || s.sending || s.switching) return;
  if (s.conn !== 'connected') { showNotice('Gemini is not connected yet.'); return; }
  const project = s.project;
  const originalChat = s.chat;
  const worktreeChat = activeWorktreeChat(s, project);
  const pending: (() => void)[] = (queued = []);
  set({ reviewBusy: true, sending: true });
  try {
    const [bundle, checks] = await Promise.all([
      bridge.invoke('git_review_bundle', { project, ...(worktreeChat ? { chat: worktreeChat } : {}), scope }),
      bridge.invoke('checks_list', { project, ...(worktreeChat ? { chat: worktreeChat } : {}) }).catch(() => [] as CheckSummary[]),
    ]);
    const baselines = get().checkBaselines;
    const prevBaseline = baselines[project] ?? {};
    const text = buildReviewPrompt(bundle, checks, prevBaseline);
    const { mode, level } = sendChoice(get().modes, get().choice);
    // Worktree reviews stay in the worktree chat so Gemini reads that checkout's files and "Fix this one" stays in the worktree.
    const result = await bridge.invoke('chat_send', {
      chat: worktreeChat ?? null,
      project,
      text,
      mode,
      level,
      permission: 'plan',
      files: [],
    });
    // Only the review reads in Plan: a chat it began goes on in the mode it would have started in.
    if (!findChat(s, worktreeChat)?.permission) {
      void bridge.invoke('chat_choose_permission', { chat: result.chat, permission: worktreeChat ? permOf(s, worktreeChat) : startPerm(get()) }).catch(() => {});
    }
    // Advance baseline only after chat_send accepts the review prompt.
    if (checks.length > 0) {
      const nextBaselines = { ...get().checkBaselines, [project]: snapshotCheckBaseline(checks) };
      prefs.set('progravity.checkBaselines', nextBaselines);
      set({ checkBaselines: nextBaselines });
    }
    const stillHere = get().project === project && get().chat === originalChat;
    if (stillHere) closeSettings();
    if ('queued' in result) {
      queued = null;
      set({ sending: false });
      for (const event of pending) event();
      void refresh();
      if (stillHere) void selectChat(result.chat);
    } else {
      await showStarted(result.chat, result.turn, originalChat, project, [], pending, 'plan');
    }
  } catch (e) {
    showNotice(err(e));
  } finally {
    set({ reviewBusy: false });
    if (queued === pending) { queued = null; set({ sending: false }); }
  }
}

/** Prepares a focused single-finding fix prompt in the composer (leaving Plan mode for Ask first if needed). */
export const fixFinding = (finding: ReviewFinding) => fixFindings([finding]);
/** The same for several findings at once. */
export async function fixFindings(findings: ReviewFinding[]) {
  // A reply working in this chat keeps its mode.
  if (boxPerm(get()) === 'plan' && get().running !== get().chat) {
    await setPerm('ask');
  }
  // After what is already typed, and once however often it is pressed.
  const { draft } = get(), fix = findings.length === 1 ? buildFixPrompt(findings[0]) : buildFixAllPrompt(findings);
  if (!draft.includes(fix.trim())) setDraft(appendDraft(draft, fix));
  if (typeof document !== 'undefined') {
    const box = document.getElementById('prompt') as HTMLTextAreaElement | null;
    box?.focus();
    requestAnimationFrame(() => box?.setSelectionRange(box.value.length, box.value.length));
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

// ---------- events from the core ----------
type OfTurn = { chat: string; turn: number };
const liveOf = (s: State, p: OfTurn): Live | null => (s.running === p.chat && s.turn === p.turn ? s.live : s.others[p.chat]?.turn === p.turn ? s.others[p.chat].live : null);
const activeTurn = (p: OfTurn) => liveOf(get(), p) != null;
/** Changes the reply of `p` where the window follows it. */
function withTurn(s: State, p: OfTurn, change: (t: Turn) => Partial<Turn>): Partial<State> {
  const live = liveOf(s, p);
  if (!live) return {};
  if (s.running === p.chat) return change({ turn: p.turn, turnPerm: s.turnPerm, live });
  const now = s.others[p.chat];
  return { others: { ...s.others, [p.chat]: { ...now, ...change(now) } } };
}
const withLive = (s: State, p: OfTurn, change: (live: Live) => Partial<Live>) => withTurn(s, p, t => ({ live: { ...t.live, ...change(t.live) } }));

/** The turns this window has shown: a late event of one that ended does not bring it back. */
const shownTurns = new Set<number>();
useApp.subscribe(s => { if (s.turn != null) shownTurns.add(s.turn); for (const t of Object.values(s.others)) shownTurns.add(t.turn); });
/** A reply that runs in the core and that this window does not know: the window was reloaded, or rebuilt after a
 *  crash. It takes the reply up as saved so far, so it shows as running and can be stopped again. */
async function takeUpTurn(chat: string, turn: number) {
  // `queued`: a message is on its way, and this may be its own turn.
  if (queued || worksIn(get(), chat) || shownTurns.has(turn) || !get().chats.some(c => c.id === chat)) return;
  shownTurns.add(turn);
  const pending: (() => void)[] = (queued = []);
  const saved = await bridge.invoke('chat_get', { id: chat }).catch(() => null);
  const reply = saved?.messages.at(-1), ask = saved?.asks?.find(a => a.turn === turn && !a.detached)?.ask;
  if (reply?.role === 'gemini' && !reply.done && !worksIn(get(), chat)) {
    set(s => ({
      ...turnStarts(s, chat, { turn, turnPerm: reply.receipt?.mode ?? null,
        live: { blocks: Array.isArray(reply.blocks) ? reply.blocks : [], status: 'Working', tools: reply.tools ?? [], segments: reply.segments ?? null, started: reply.time ?? 0, heard: Date.now(),
          ask: ask ? shownAsk(ask) : null } }),
      ...(s.chat === chat ? { messages: saved!.messages, messagesOf: chat } : {}),
    }));
  }
  if (queued === pending) queued = null;
  for (const event of pending) event();
}

// The core can emit a turn event before chat_send returns its id.
function onTurn<K extends 'chat' | 'context' | 'chat-approval' | 'chat-tool' | 'chat-started' | 'chat-permission' | 'chat-input' | 'chat-wake'>(name: K, handle: (p: Events[K]) => void) {
  bridge.listen(name, payload => {
    const apply = () => handle(payload);
    if (queued) queued.push(apply); else apply();
  });
}

let launchTimer: ReturnType<typeof setTimeout> | null = null;
function applyStartup(startup: StartupState) {
  set({ startup });
  // A first run opens the workspace only once everything is ready, never on the timer.
  if (startup.ready && get().firstRun) set({ firstRun: false });
  if (startup.ready && get().relinking) { prefs.set('progravity.relinking', false); set({ relinking: false }); }
  if (get().launched) return;
  if (startup.ready) { set({ launched: true }); return; }
  launchTimer ??= setTimeout(() => set({ launched: true }), Math.max(0, startup.started_ms + 2500 - Date.now()));
}

export function listenToCore() {
  bridge.listen('startup', applyStartup);
  bridge.listen('quit-asked', quitAsked => set({ quitAsked }));
  // Subscribe first, then collect a chat a notification asked for while the UI was loading.
  void Promise.resolve(bridge.listen('open-chat', ({ chat }) => void openChatFromNotice(chat)))
    .then(() => bridge.invoke('take_open_chat')).then(c => { if (c) void openChatFromNotice(c); }, () => {});
  void bridge.listen('relay-signed-in', () => set({ relaySigning: false, relayStatus: SETTING_UP }));
  // Subscribe first, then read: an update finished between an earlier read and the subscription
  // would otherwise never reach the UI.
  void Promise.resolve(bridge.listen('relay-info', info => { relayEvents++; set(info); })).then(() => {
    const seen = relayEvents;
    return bridge.invoke('state_get').then(st => set(relayFrom(st, seen)));
  }).catch(() => {});
  bridge.listen('update-status', applyUpdate);
  // An event that came first is newer than this read.
  bridge.invoke('update_status').then(u => { if (!get().update) applyUpdate(u); }, () => {});
  void noteUpdated();
  // Every status but running is final; a final one for an older turn leaves a newer run alone.
  bridge.listen('compact-snapshot', ({ chat, turn, status }) => set(s => {
    if (status === 'running') return { snapshots: { ...s.snapshots, [chat]: turn } };
    if (s.snapshots[chat] !== turn) return {};
    const { [chat]: _, ...rest } = s.snapshots;
    return { snapshots: rest };
  }));
  // An older core (or the design mock) has no startup steps: open the workspace at once.
  bridge.invoke('startup_get').then(s => (s ? applyStartup(s) : set({ launched: true })), () => set({ launched: true }));
  bridge.listen('connection', conn => {
    set({ conn });
    if (conn === 'connected' && !get().modes) void loadModes();
  });
  // Leading-edge + trailing rAF coalescing for rapid streaming `chat` chunks: the first chunk in a
  // chat.rs already coalesces live stream frames to ~30 Hz before emitting over IPC.
  onTurn('chat', async p => {
    if (agentTurn(p.chat)) {
      if (p.done) void loadAgentChat(p.chat);
      else set(s => {
        const live = s.agentChat!.live ?? freshLive();
        const next = p.reconnecting != null ? { ...live, reconnecting: p.reconnecting }
          : { ...live, blocks: share(live.blocks, p.blocks ?? []), status: p.status || '', segments: share(live.segments, p.segments ?? null), thought: p.thought ?? null };
        return { agentChat: { ...s.agentChat!, live: next } };
      });
      return;
    }
    if (!activeTurn(p)) {
      if (!p.done) await takeUpTurn(p.chat, p.turn);
      return;
    }
    if (p.done) {
      dropChatCache(p.chat);
      // The saved reply replaces the live one in one step, so the reply never flashes empty
      // ("interrupted") in between. No new turn can start meanwhile: Send stops while one runs.
      if (get().chat === p.chat) {
        // A queued message may already have started the next turn: only this turn's end clears it.
        try { await loadMessages(p.chat, () => turnEnds(get(), p.chat, p.turn)); } catch (e) { if (get().chat === p.chat) showNotice(err(e)); }
      }
      set(s => turnEnds(s, p.chat, p.turn));
      void refresh();
      void loadGit();
      // A model-list read skipped during the reply (the engine was busy) is made now.
      if (!get().modes) void loadModes();
      void onGoalTurnFinished(p.chat, p.turn);
      return;
    }
    // Transport changes never clear partial text or count as new reply content.
    set(s => withLive(s, p, live => (p.reconnecting != null ? { reconnecting: p.reconnecting }
      : { blocks: share(live.blocks, p.blocks ?? []), status: p.status || live.status, segments: share(live.segments, p.segments ?? null), thought: p.thought ?? null, heard: p.status === 'Thinking' && live.status === 'Thinking' ? live.heard : Date.now() })));
  });
  onTurn('chat-approval', p => {
    if (p.detached) {
      askChanged.set(p.turn, ++askEvent);
      setAsks(p.chat, now => {
        const before = now.find(a => a.turn === p.turn), rest = now.filter(a => a !== before);
        // Gemini's call ended while the user was at it: a reason being written goes along.
        const live = (get().running === p.chat ? get().live : get().others[p.chat]?.live)?.ask;
        return p.ask ? [...rest, { ...shownAsk(p.ask, before ?? live), turn: p.turn }] : rest;
      });
      if (p.ask) set(s => (s.chat === p.chat ? { toBottom: s.toBottom + 1 } : {}));
      return;
    }
    if (!activeTurn(p)) return;
    const { ask } = p;
    set(s => ({ ...withLive(s, p, live => ({ ask: ask && shownAsk(ask, live.ask), heard: Date.now() })), toBottom: s.chat === p.chat && ask ? s.toBottom + 1 : s.toBottom }));
  });
  onTurn('chat-tool', async p => {
    if (agentTurn(p.chat)) {
      set(s => { const live = s.agentChat!.live ?? freshLive(); return { agentChat: { ...s.agentChat!, live: { ...live, tools: [...live.tools, p.tool], segments: p.segments ?? live.segments, thought: null } } }; });
    } else if (activeTurn(p)) {
      // The split as of this step: the line before it folds now, not when Gemini next writes.
      set(s => ({ ...withLive(s, p, live => ({ tools: [...live.tools, p.tool], segments: share(live.segments, p.segments ?? live.segments), thought: null, heard: Date.now() })),
        ...(p.tool.steered?.length && s.chat === p.chat ? { pendingBangs: bangsTold(s.pendingBangs) } : {}) }));
    } else if (get().chat === p.chat) {
      try { await loadMessages(p.chat); } catch (e) { if (get().chat === p.chat) showNotice(err(e)); }
    }
  });
  bridge.listen('usage', usage => set({ usage }));
  bridge.listen('accounts', applyAccounts);
  bridge.listen('chat-organized', summary => {
    const prevWt = activeWorktreeChat();
    // The open chat moved to another project: the view goes with it.
    const moved = summary?.id === get().chat && !!summary.project && summary.project !== get().project;
    if (moved) selectProject(summary.project);
    // Apply in-place updates immediately when the chat is already in the active list and stays unarchived.
    const existing = summary?.id ? get().chats.find(c => c.id === summary.id) : undefined;
    if (existing && !summary.archived && !existing.archived) {
      set(s => ({ chats: s.chats.map(c => (c.id === summary.id ? { ...c, ...summary } : c)) }));
      if (summary.id === get().chat && (moved || activeWorktreeChat() !== prevWt)) void loadGit();
      return;
    }
    void readLists().then(() => {
      if (summary?.id === get().chat && (moved || activeWorktreeChat() !== prevWt)) void loadGit();
    });
  });
  bridge.listen('account-limit', offer => {
    if (!activeTurn(offer)) return;
    set(s => ({ ...withLive(s, offer, () => ({ offer: { ...offer, due: Date.now() + 120_000 } })), toBottom: s.chat === offer.chat ? s.toBottom + 1 : s.toBottom }));
  });
  bridge.listen('account-continued', p => {
    set(s => withLive(s, p, () => ({ offer: null, note: p.note, heard: Date.now() })));
  });
  bridge.listen('agent', ({ parent, agent }) => {
    if (get().chat !== parent) return;
    const before = get().agents.find(a => a.handle === agent.handle);
    set(s => {
      const i = s.agents.findIndex(a => a.handle === agent.handle);
      // The event omits the subagent's chat; keep the one already known.
      const agents = i < 0 ? [...s.agents, agent] : s.agents.map((a, j) => (j === i ? { ...a, ...agent, waiting: agent.waiting, paused: agent.paused, looked: agent.looked, error: agent.error, said: agent.said, copy: agent.copy, chat: agent.chat ?? a.chat } : a));
      return { agents };
    });
    // A subagent shown in the panel that just started has a chat now: read it.
    if (get().panelAgent !== agent.handle) return;
    const now = get().agents.find(a => a.handle === agent.handle)!;
    if (!now.chat) return void loadAgents(parent).then(() => openAgent(agent.handle));
    lookedAt(agent);
    // It goes on in a new turn: read what that starts with.
    if (now.status === 'running' && before?.status !== 'running') void followAgent(now);
  });
  // The thread says so from the list itself (Thread.tsx `AgentsLeft`): read it again, so none is missed.
  bridge.listen('chat-agents-left', p => { if (get().chat === p.chat) void loadAgents(p.chat); });
  // Only files (a drag with paths) outline the composer; without a project there is no composer.
  bridge.onDragDrop(e => {
    const composerVisible = get().view === 'chat' && !!get().project;
    if (e.type === 'enter') set({ dragging: e.paths.length > 0 && composerVisible });
    else if (e.type === 'leave') set({ dragging: false });
    else if (e.type === 'drop') {
      set({ dragging: false });
      if (e.paths.length && composerVisible) void addPaths(e.paths);
    }
  });
  // Subscribe first, then read what went wrong with a file while the app started.
  void Promise.resolve(bridge.listen('store-error', text => showNotice(text)))
    .then(() => bridge.invoke('store_notices')).then(early => { if (early?.length) showNotice(early.join(' ')); }, () => {});
  bridge.listen('check-result', p => { if (p.project === get().project) void loadChecks(); });
  // Held while a send waits, like the turn events: a new chat's first count can come before its id.
  onTurn('context', p => { if (get().chat === p.chat) void loadContext(p.chat); });
  // A send attempt changed or the user settled an uncertain delivery: show the saved state.
  for (const name of ['chat-receipt', 'chat-delivery'] as const) {
    bridge.listen(name, p => { if (get().chat === p.chat && get().running !== p.chat) void loadMessages(p.chat).catch(() => {}); });
  }
  onTurn('chat-input', p => {
    const waiting = inputWaits(p.input) || !!get().wakes[p.chat]?.held;
    if (get().chats.some(c => c.id === p.chat && !!c.waiting !== waiting)) set(s => ({ chats: s.chats.map(c => (c.id === p.chat ? { ...c, waiting } : c)) }));
    settleAsk(p.chat, p.input);
    if (get().chat !== p.chat) return;
    inputEvent++;
    set({ input: p.input });
  });
  // Subscribed before the first read, so no change falls between them.
  void Promise.resolve(bridge.listen('queue-changed', () => void loadQueue())).then(loadQueue);
  // A goal waits for its queued turn: without that message it would say Running for good.
  bridge.listen('chat-withdrawn', p => {
    const goal = get().goals[p.chat];
    if (goal?.pendingQueueId !== p.id) return;
    persistGoals({ ...get().goals, [p.chat]: { ...goal, pendingQueueId: null } });
    pauseGoal(p.chat, 'Paused because its next message was removed from the queue.');
  });
  // The list changes when a command starts or ends; the output shown in the panel follows its output.
  bridge.listen('command-update', p => {
    if (get().chat !== p.chat) return;
    if (p.kind !== 'output') void loadCommands(p.chat);
    if (p.kind !== 'started' && get().panelCommand?.id === p.id) void loadCommandOutput(p.chat, p.id);
  });
  onTurn('chat-wake', w => {
    const held = get().wakes[w.chat]?.held ?? null;
    applyWakes(w);
    // The sidebar marks a chat whose result waits.
    if (held !== w.held) void refresh();
    if (!w.pending) void goalAfterWork(w.chat);
  });
  bridge.listen('pr-changed', chat => { if (findChat(get(), chat)?.project === get().project) void loadPulls(true); });
  bridge.listen('terminal-output', p => {
    set(s => {
      const cur = s.terminals[p.project];
      if (!cur || cur.id !== p.id) {
        if (terminalOpenQueue.has(p.project)) { const e = early(p.id); e.data = appendOutput(e.data, p.data); }
        return {};
      }
      return { terminals: { ...s.terminals, [p.project]: { ...cur, buffer: appendOutput(cur.buffer, p.data) } } };
    });
  });
  bridge.listen('terminal-exit', p => {
    set(s => {
      const cur = s.terminals[p.project];
      if (!cur || cur.id !== p.id) {
        if (terminalOpenQueue.has(p.project)) early(p.id).exit = { code: p.exit_code };
        return {};
      }
      return { terminals: { ...s.terminals, [p.project]: { ...cur, running: false, exit_code: p.exit_code } } };
    });
  });
  // A queued message (or an answer given after its turn) started its own turn: show it like a sent one.
  onTurn('chat-started', async p => {
    const goal = get().goals[p.chat];
    if (goal && goal.status === 'active' && goal.pendingQueueId && goal.pendingQueueId === p.id) {
      persistGoals({
        ...get().goals,
        [p.chat]: {
          ...goal,
          pendingQueueId: null,
          activeTurn: p.turn,
          expectedReplyId: p.reply,
          activeTurnStartedAt: Date.now(),
          updatedAt: Date.now(),
        },
      });
    }
    if (p.wake) { woke = p; goalTakesWake(); }
    set(s => turnStarts(s, p.chat, freshTurn(p.turn, p.permission)));
    if (get().chat === p.chat) {
      try { await loadMessages(p.chat); } catch (e) { showNotice(err(e)); }
      set(s => ({ toBottom: s.toBottom + 1 }));
    }
    void refresh();
  });
  // An approved plan switched the running turn's mode: the user's choice in that chat, not in another one.
  onTurn('chat-permission', p => {
    if (!activeTurn(p)) return;
    set(s => withTurn(s, p, () => ({ turnPerm: p.permission })));
    choosePerm(p.chat, p.permission);
  });
  bridge.listen('permission-rules-changed', () => {
    if (get().permissionRules) void loadPermissionRules();
  });
  bridge.listen('chat-made', p => {
    dropChatCache(p.chat);
    const add = (messages: Message[]) => messages.map(m => m.id === p.reply ? { ...m, made: p.files } : m);
    if (get().agentChat?.id === p.chat) set(s => ({ agentChat: { ...s.agentChat!, messages: add(s.agentChat!.messages) } }));
    if (get().chat === p.chat) set(s => ({ messages: add(s.messages) }));
  });
  bridge.listen('chat-check', p => {
    dropChatCache(p.chat);
    if (get().chat !== p.chat) return;
    checkEvents.set(p.reply, p);
    set(s => ({ messages: s.messages.map(m => (m.id === p.reply ? { ...m, auto_check: p.check ?? undefined } : m)) }));
  });
  bridge.listen('aside', p => putAside(p.chat, p.aside, false));
  bridge.listen('chat-undone', p => {
    dropChatCache(p.chat);
    const mark = (messages: Message[]) => messages.map(m => (m.id && (m.undone || p.replies[m.id]) ? { ...m, undone: p.replies[m.id] } : m));
    if (get().agentChat?.id === p.chat) set(s => ({ agentChat: { ...s.agentChat!, messages: mark(s.agentChat!.messages) } }));
    if (get().chat === p.chat) set(s => ({ messages: mark(s.messages) }));
  });
  bridge.listen('chat-tool-updated', p => {
    dropChatCache(p.chat);
    const id = p.tool.research?.id;
    // A list of subagents the user decided about (agents/proposal.rs) goes by its request.
    const list = p.tool.name === 'propose_agents' ? p.tool.requestId : undefined;
    const swap = (tools: ToolEvent[]) => tools.map(t => (id ? t.research?.id === id : list ? t.requestId === list : !!p.waited && t.waits === p.waited) ? p.tool : t);
    // A subagent's step that waited (chat/late.rs): its own chat may be the one that is open beside the thread.
    if (get().agentChat?.id === p.chat) set(s => ({ agentChat: { ...s.agentChat!, messages: s.agentChat!.messages.map(m => m.id === p.reply && m.tools ? { ...m, tools: swap(m.tools) } : m) } }));
    if ((!id && !p.waited && !list) || get().chat !== p.chat) return;
    set(s => ({
      messages: s.messages.map(m => m.id === p.reply && m.tools ? { ...m, tools: swap(m.tools) } : m),
      live: s.live && { ...s.live, tools: swap(s.live.tools) },
    }));
    // The saved report can be undone with its reply, and Git sees a new file.
    if (p.tool.saved || (p.waited && p.tool.ok)) { void loadCheckpoints(p.chat); void loadGit(); }
  });
  bridge.listen('chat-rewound', p => {
    dropChatCache(p.chat);
    if (get().chat === p.chat) {
      void loadMessages(p.chat);
      void loadGit();
      void loadChecks();
    }
  });
  bridge.listen('hook-run', ev => {
    set(s => {
      const prev = s.hookRuns[ev.chat] ?? [];
      const next = [...prev, ev].slice(-20);
      return { hookRuns: { ...s.hookRuns, [ev.chat]: next } };
    });
  });
  bridge.listen('schedules-changed', () => {
    if (get().schedules) void loadSchedules();
  });
  bridge.listen('local-bridge-changed', bridgeStatus => set({ bridgeStatus }));
  bridge.listen('harness-run', applyHarnessRun);
}

export async function start() {
  listenToCore();
  // Cancel any unclaimed queued prompts left behind by goals that were paused on restart.
  const goals = get().goals;
  let cleaned = false;
  const nextGoals = { ...goals };
  for (const [chatId, run] of Object.entries(goals)) {
    if (run.status === 'paused' && run.pendingQueueId) {
      cancelQueuedGoalPrompt(chatId, run.pendingQueueId);
      nextGoals[chatId] = { ...run, pendingQueueId: null };
      cleaned = true;
    }
  }
  if (cleaned) persistGoals(nextGoals);
  void refreshUsage();
  void loadCoreSettings();
  void loadAccounts();
  // Prune a saved chat ID that disappeared from both active and archived lists without an extra state_get.
  void loadArchived().then(() => {
    const s = get();
    if (s.chat && !s.chats.some(c => c.id === s.chat) && s.archived && !s.archived.some(c => c.id === s.chat)) {
      dropChatCache(s.chat);
      set({ chat: null, messages: [], messagesOf: null, context: null, perm: null });
    }
  });
  await refresh();
  // Starting on a new chat applies the mode for new chats too.
  await selectChat(get().chat);
  if (get().conn === 'connected') void loadModes();
}


// Harness² runs (H4): start one from a chat's task, follow it in the panel, review its result.

/** A run the core reports: replace it in the list (newest first), and in an open result. */
function applyHarnessRun(run: HarnessRun) {
  set(s => {
    if (run.project !== s.project) return {};
    const rest = s.harnessRuns.filter(r => r.id !== run.id);
    const harnessRuns = [run, ...rest].sort((a, b) => b.created_at - a.created_at);
    const panelHarness = s.panelHarness?.run === run.id && s.panelHarness.result
      ? { ...s.panelHarness, result: { ...s.panelHarness.result, run } } : s.panelHarness;
    return { harnessRuns, panelHarness };
  });
}

export async function loadHarnessRuns(project = get().project) {
  if (!project || project === PLAIN) return;
  try {
    const runs = await bridge.invoke('harness_run_list', { project });
    if (get().project === project) set({ harnessRuns: [...runs].sort((a, b) => b.created_at - a.created_at) });
  } catch (e) {
    if (get().project === project) showNotice(err(e));
  }
}

/** Opens the start confirmation with the chat's last message of yours as the task. */
export async function openHarnessStart(chatId = get().chat, project = get().project) {
  if (!project || project === PLAIN) return;
  let task = '';
  if (chatId) {
    const messages = chatId === get().chat ? get().messages : (await bridge.invoke('chat_get', { id: chatId }).catch(() => null))?.messages ?? [];
    task = harnessTask(messages);
  }
  set({ harnessDialog: { project, chat: chatId, task: task || whole(get().draft.trim()) }, palette: false });
}
export function closeHarnessStart() { set({ harnessDialog: null }); }

/** Starts a run; returns why it could not start. */
export async function startHarnessRun(task: string): Promise<string | null> {
  const d = get().harnessDialog;
  if (!d) return null;
  try {
    const run = await bridge.invoke('harness_run_start', { project: d.project, chat: d.chat, task });
    set({ harnessDialog: null });
    applyHarnessRun(run);
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function controlHarnessRun(run: string, action: 'pause' | 'resume' | 'stop') {
  try {
    applyHarnessRun(await bridge.invoke(`harness_run_${action}`, { run }));
  } catch (e) {
    showNotice(err(e));
  }
}

/** Shows a finished run's result in the widened panel (null closes it); the same run is read again in place. */
export async function openHarnessResult(run: string | null) {
  if (!run) { set({ panelHarness: null }); return; }
  if (get().panelHarness?.run !== run) {
    set({ panelHarness: { run, result: null, error: '' }, panelDiff: null, panelFile: null, panelAgent: null, panelCommand: null, panelCheck: null, ...panelShown() });
  }
  try {
    const result = await bridge.invoke('harness_run_result', { run });
    if (get().panelHarness?.run === run) set({ panelHarness: { run, result, error: '' } });
  } catch (e) {
    if (get().panelHarness?.run === run) set({ panelHarness: { run, result: null, error: err(e) } });
  }
}

/** The owner's decisions on a finished run. Each returns why it failed, or null. */
export async function decideHarnessAttempt(run: string, apply: boolean): Promise<string | null> {
  try {
    if (apply) {
      const files = await bridge.invoke('harness_apply_attempt', { run });
      showNotice(`Applied the attempt to ${files.length} ${files.length === 1 ? 'file' : 'files'}.`, true);
      void loadGit();
    } else {
      await bridge.invoke('harness_discard_attempt', { run });
    }
    await openHarnessResult(run);
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function adoptHarnessFile(run: string, path: string): Promise<string | null> {
  try {
    applyHarnessRun(await bridge.invoke('harness_adopt_file', { run, path }));
    await openHarnessResult(run);
    return null;
  } catch (e) {
    return err(e);
  }
}

export const setHarnessLimits = (window: number, weekly: number) => saveCore({ harnessWindow: window, harnessWeekly: weekly });
export const setHarnessModel = (model: string, level: string) => saveCore({ harnessModel: model, harnessLevel: level });
