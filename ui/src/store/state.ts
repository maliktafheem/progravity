// Core Zustand store, state types, and layout/panel/view helpers.
import { create } from 'zustand';
import { bridge, type Goal, type Standing, type PullStanding, type Aside, type FileShown, type AgentInfo, type Ask, type Attachment, type BangEntry, type CoreSettings, type CheckResult, type CheckState, type CheckSummary, type Block, type ChatSummary, type CommandOutput, type QueueSnapshot, type RemovedFile, type CommandSummary, type Context, type Accounts, type LimitOffer, type GitDiffScope, type GitScope, type GitStatus, type HookRunEvent, type HooksStatus, type Input, type LocalBridgeStatus, type McpServersStatus, type PermissionRulesSnapshot, type PromptInfo, type QuitWork, type Schedule, type StorageReport, type StartupState, type Message, type Modes, type Perm, type Project, type Pulls, type RelayInfo, type TerminalSnapshot, type Theme, type ToolEvent, type UpdateStatus, type Usage, type HarnessResult, type HarnessRun, type Wakes, type Detached } from '../tauri';
import { columnWidth, type Column, findChat, isNewChatPerm, type NewChatPerm, PLAIN, type DiffComment, type ModeChoice } from '../logic';
import { type Kept } from '../drafts';
import { unfold, type Pastes } from '../pastes';
import { prefs } from '../theme';

export { prefs };

/** What a /imagine, /video, /music or /deepresearch command asks for. */
export type MediaKind = 'image' | 'video' | 'music' | 'research';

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

/** Comments not sent yet, as they were when the app closed. */
function savedComments(): DiffComment[] {
  const saved = prefs.get<DiffComment[]>('progravity.comments', []);
  return Array.isArray(saved) ? saved : [];
}

function savedWidths(): Record<Column, number> {
  const w = prefs.get<Partial<Record<Column, unknown>>>('progravity.widths', {});
  return { sidebar: columnWidth('sidebar', w.sidebar), panel: columnWidth('panel', w.panel), view: columnWidth('view', w.view) };
}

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
  relayNotes: RelayInfo['relayNotes'] | null;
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
  /** Where each chat stands that is not at rest. */
  stands: Record<string, Standing>;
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
  goalSetup: { chat: string | null; project: string | null; objective: string; most?: number; check?: string;
    /** The message the card was opened with: it leaves the message box once the goal has started. */
    from?: string } | null;
  /** The goals of the chats that were opened, or whose goal changed. */
  goals: Record<string, Goal>;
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
  /** By chat: what could get in the way of its long command. */
  longRun: Record<string, string>;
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
  /** When the user last looked at them (ms). */
  schedulesSeen: number;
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
  projects: [], chats: [], conn: '', relay: null, relayNotice: null, tokenKept: false, signIn: false, relayNotes: null, developer: false,
  project: prefs.get<string | null>('progravity.project', null), chat: prefs.get<string | null>('progravity.chat', null),
  messages: [], messagesOf: null, earlier: 0, context: null, running: null, turn: null, turnPerm: null, live: null, others: {}, asks: {}, allowed: [], sending: false, switching: false,
  modes: null, modesFailed: false, choice: prefs.get<ModeChoice>('progravity.mode', {}), perm: null, lastPerm: isNewChatPerm(savedPerm) ? savedPerm : 'ask',
  usage: null, notice: '', noticeOk: false, noticeIn: 'chat', draft: '', kept: prefs.get<Kept>('progravity.kept', {}), attachments: [], attaching: 0, dragging: false, toBottom: 0, scrolledUp: false, pastes: {}, comments: savedComments(), wrap: prefs.get('progravity.wrap', false),
  view: 'chat', section: 'general', settingAt: null,
  theme: ['system', 'light', 'dark'].includes(savedTheme) ? savedTheme : 'system',
  enterSends: prefs.get<boolean>('progravity.enterSends', true) !== false,
  newChatMode: isNewChatPerm(savedNew) ? savedNew : 'last',
  relayBusy: false, relayStatus: '', relaySigning: false, core: null, coreError: '', restartNote: '', subagentNote: '',
  agents: [], panelAgent: null, agentChat: null, asides: {}, queue: null, stands: {}, commands: [], wakes: {}, panelCommand: null, input: null, checkpoints: [], removed: [],
  pulls: null, pullsError: '', standings: {}, github: prefs.get<boolean>('progravity.github', false), prBusy: '',
  git: null, gitError: '', gitSuggest: '', gitBusy: '', panelDiff: null, panelFile: null, mentions: [], prompts: null, styles: null, checks: null,
  checkBaselines: prefs.get<Record<string, Record<string, CheckState>>>('progravity.checkBaselines', {}), reviewBusy: false, panelCheck: null,
  startup: null, launched: false, firstRun: false, relinking: prefs.get<boolean>('progravity.relinking', false), held: [],
  accounts: null, accountBusy: '', accountNote: '', compactNotes: null, detached: null, forkPreamble: null, handoffDialog: null, worktreeDialog: null, worktreeBusy: false, pendingMediaGen: null,
  goalSetup: null, goals: {},
  snapshots: {}, archived: null,
  sidebar: prefs.get<boolean>('progravity.sidebar', true) !== false,
  widths: savedWidths(), panelOpen: false, panelTab: 'overview', changesOf: { scope: 'uncommitted', reply: null }, panelChoice: prefs.get<Record<string, boolean>>('progravity.panelChoice', {}), navOpen: false,
  zoom: ZOOMS.includes(savedZoom) ? savedZoom : 1, find: null, foundAt: null, keys: false, quitAsked: null, longRun: {},
  palette: false, expandedWork: prefs.get<boolean>('progravity.expandedWork', false) === true, undoToast: null, picked: [], pickFrom: null, interruptedHidden: false, storage: null,
  terminalOpen: false, terminals: {},
  rewindDialog: null, rewindFrom: null, pendingBangs: [], bangBusy: false, hookRuns: {},
  permissionRules: null, hooksStatus: null, mcpStatus: null, schedules: null, schedulesSeen: prefs.get('progravity.schedulesSeen', 0), bridgeStatus: null,
  harnessRuns: [], harnessDialog: null, panelHarness: null,
  update: null, updateNote: '', whatsNew: prefs.get<{ version: string; notes: string } | null>('progravity.whatsNew', null),
}));

const get = useApp.getState;
const set = useApp.setState;
const err = (e: unknown) => String(e);

export { get, set, err };

/** What a chat is called when it is named somewhere else: a main chat goes by its project's name. */
export function chatPlace(s: State, id: string): string {
  const c = findChat(s, id), p = s.projects.find(p => p.id === c?.project);
  return (p?.main_chat === id ? p.name : c?.title) || 'Untitled chat';
}
/** Copies `text`; a refusal shows, and the answer says whether it worked. */
export const copyText = (text: string) => navigator.clipboard.writeText(text).then(() => true, () => { showNotice('Could not copy.'); return false; });
export const showNotice = (text: string, ok = false) => set({ notice: text, noticeOk: ok, noticeIn: get().view, sendError: false });
/** The chat comes back on screen: what Settings had to say was read there. */
export const toChat = (s = get()): Partial<State> => ({ view: 'chat', ...(s.view === 'settings' && s.noticeIn === 'settings' ? { notice: '' } : {}) });

/** What the message box says, with every folded paste in full. */
export const whole = (text: string) => unfold(text, get().pastes);

/** The open chat when it works in a folder of its own (a worktree, or a chat without a project), so
 *  the files, Git and commands calls name it; undefined when the chat uses the project's folder. */
export function activeWorktreeChat(s = get(), project = s.project): string | undefined {
  if (!project || !s.chat) return undefined;
  const found = findChat(s, s.chat);
  return found && found.project === project && (found.worktree || found.project === PLAIN) ? found.id : undefined;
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

export function toggleSidebar() {
  if (window.matchMedia?.(COMPACT_QUERY).matches) { set({ navOpen: !get().navOpen }); return; }
  const sidebar = !get().sidebar;
  prefs.set('progravity.sidebar', sidebar);
  set({ sidebar });
}
/** So many chats keep whether their panel is open: the newest choices. */
const PANEL_CHOICES = 200;
export function panelShown(open = true) {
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
export const NO_VIEW = { panelAgent: null, agentChat: null, panelDiff: null, panelFile: null, panelCommand: null, panelCheck: null, panelHarness: null };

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


export function showGemini() {
  bridge.invoke('gemini_set_visible', { visible: true }).catch(() => bridge.invoke('gemini_open', { visible: true }));
}

/** The button beside a connection problem (`connView`). */
export const helpConnection = (action: string) => (action === 'Open Settings' ? openSettings('connection') : showGemini());

export const openLink = (url: string) => void bridge.invoke('open_link', { url }).catch(e => showNotice(err(e)));

export async function refreshUsage() {
  const usage = await bridge.invoke('usage_get').catch(() => null);
  if (usage) set({ usage });
}
