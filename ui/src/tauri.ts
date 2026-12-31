// The only module that talks to the Rust core. Tauri's API comes from the global
// `window.__TAURI__` (withGlobalTauri), so no JavaScript package has to match the crate's version.

/** What Gemini may do in a turn (the core enforces it). */
export type Perm = 'plan' | 'ask' | 'accept_edits' | 'auto' | 'full_access';
/** Core permission modes, including Accept edits for the new composer controls. */
export type TurnPermission = Perm;
export type Theme = 'system' | 'light' | 'dark';
export type UndoFile = { path: string } & (
  | { status: 'restored' | 'unchanged' | 'conflict' | 'error'; error?: string; kept?: never }
  | { status: 'removed'; kept: string; error?: never }
);
export interface RemovedFile { id: string; chat: string; reply: string; path: string; size: number; sha256: string; removed_at: number }
export interface SendAttempt {
  at_ms: number;
  mode: TurnPermission;
  model: { mode: string; level: string | null } | null;
  connector: 'unchecked' | 'missing' | 'verified';
  prompt_sha256: string;
  attachment_sha256: string[];
  conversation_path: string | null;
  evidence: 'not_sent' | 'pending' | 'clicked' | 'rejected' | 'dropped' | 'reply' | 'tool';
  tools_before: number;
}
export type Delivery = 'not_sent' | 'pending' | 'delivered' | 'uncertain' | 'marked_delivered' | 'resent';
export interface TurnReceipt {
  mode: TurnPermission;
  input_sha256: string;
  attempts: SendAttempt[];
  delivery: Delivery;
  resend_of?: string;
  resent_as?: string;
}

/** `write`: Gemini may change files and run commands there too. */
export interface ContextFolder { id: string; name: string; path: string; write?: boolean }
export type RuleEffect = 'allow' | 'deny';
export type RuleKind = 'command' | 'web_fetch' | 'tool' | 'mcp';
export interface PermissionRule { id: string; effect: RuleEffect; kind: RuleKind; pattern: string }
/** `programs`: what Auto asked about once in this project and the user allowed. */
export interface PermissionRulesSnapshot { global: PermissionRule[]; project: PermissionRule[]; programs: string[] }
export interface SuggestedRule { kind: RuleKind; pattern: string }
export type RewindMode = 'code_only' | 'conversation_only' | 'both' | 'fork';
export interface RewindTurn {
  index: number;
  user_preview: string;
  reply_id: string;
  time: number | null;
  checkpoint_files: string[];
  /** Files whose earlier text is not kept, so going back cannot change them. */
  unrestorable?: string[];
  /** The whole folder as it was before the reply's first command is kept (git/restore.rs). */
  restore_point?: boolean;
  has_checkpoint: boolean;
}
export interface RewindPreview { turns: RewindTurn[]; running: boolean }
export interface RewindResult {
  ok: boolean;
  applied: boolean;
  files: UndoFile[];
  rolled_back_replies: number;
  new_chat: ChatSummary | null;
  message: string | null;
}
export interface HookView { matcher: string | null; command_label: string; timeout_ms: number }
/** When a hook runs: the keys of hooks.json. */
export type HookMoment = 'SessionStart' | 'UserPromptSubmit' | 'PreToolUse' | 'PostToolUse' | 'PostToolUseFailure' | 'Stop' | 'SubagentStart' | 'SubagentStop' | 'Notification';
export type HooksConfigView = Record<HookMoment, HookView[]>;
/** A project's own .agents/hooks.json or .agents/mcp.json: it runs only after the owner approves its exact text. */
export interface ConfigReview { state: 'absent' | 'off' | 'approved' | 'new' | 'changed'; sha256?: string; text?: string }
export type ProjectConfigName = 'hooks.json' | 'mcp.json';
export interface HooksStatus {
  global_path: string;
  project_path: string | null;
  project_enabled: boolean;
  project_trust: ConfigReview;
  global: HooksConfigView;
  project: HooksConfigView;
  errors: string[];
}
export interface HookRunEvent {
  chat: string;
  event: HookMoment;
  tool: string | null;
  command_label: string;
  status: 'ok' | 'error' | 'blocked' | 'timeout';
  duration_ms: number;
  output_preview: string;
}
export interface BangEntry {
  id: string;
  command: string;
  exit_code: number | null;
  output: string;
  truncated: boolean;
  duration_ms: number;
  time: number;
  included: boolean;
  /** Text taken over from this page, in place of a command's output. */
  page?: string;
  /** It ran beside a reply: it is no message yet, and gets its place right before the user's next one. */
  later?: boolean;
  /** Gemini got it with a message the user sent into that reply. */
  told?: boolean;
}
export interface BangRunResult { chat: string; entry: BangEntry }
export interface BangBlock {
  id: string;
  exit_code: number | null;
  output: string;
  truncated: boolean;
  duration_ms: number;
  page?: string | null;
}
export interface McpServerInfo {
  name: string;
  source: 'global' | 'project';
  enabled: boolean;
  running: boolean;
  tools: string[];
  error: string | null;
}
export interface McpServersStatus {
  global_path: string;
  project_path: string | null;
  project_enabled: boolean;
  project_trust: ConfigReview;
  servers: McpServerInfo[];
  errors: string[];
}
export type ScheduleCadence =
  | { type: 'interval'; minutes: number }
  | { type: 'daily'; hour: number; minute: number }
  | { type: 'weekly'; weekday: number; hour: number; minute: number };
export interface ScheduleRun { at: number; chat: string | null; harness_run?: string; status: string; error: string | null }
/** turn: a message in the schedule's chat; harness: a Harness² run on the prompt as its task. */
export type ScheduleKind = 'turn' | 'harness';
export interface ScheduleInput {
  id?: string;
  project: string;
  name: string;
  prompt: string;
  kind?: ScheduleKind;
  permission: TurnPermission;
  cadence: ScheduleCadence;
  enabled: boolean;
}
export interface Schedule extends ScheduleInput {
  id: string;
  last_run_at: number | null;
  next_run_at: number | null;
  last_chat: string | null;
  last_status: string | null;
  history: ScheduleRun[];
}
export interface LocalBridgeStatus {
  enabled: boolean;
  allow_full_access: boolean;
  running: boolean;
  pipe_name: string;
  connected_clients: number;
  /** Commands and tools in another app's chats are approved in this window all the same. */
  ask_here: boolean;
  /** The full path of progravity-cli, when it is there. */
  program: string | null;
}
/** `plain`: the built-in home of chats without a project (store.rs PLAIN); each of its chats works
 *  in a folder of its own, `<path>\<chat id>`. The sidebar lists its chats as Chats. */
export interface Project { id: string; name: string; path: string; instructions_enabled?: boolean; context_folders?: ContextFolder[]; permission_rules?: PermissionRule[]; plain?: boolean;
  /** The chat where the user opens the project, and what they want to reach in it (main_chat.rs). It may be archived or deleted. */
  main_chat?: string; goal?: string;
  /** The action that runs by itself after a reply that changed files (chat/autocheck.rs). */
  auto_check?: string;
  /** Gemini hears of type errors right after an edit. */
  type_errors?: object }
/** `problem`: why the saved combination does not work now. */
export interface AskShortcut { on: boolean; shortcut: string; problem: string | null }
/** A step of a plan as the user left it: other words, crossed out (`out`), or with a note. */
export interface PlanEdit { text: string; out?: boolean; note?: string }
/** The automatic check that ran after a reply. `id`: its saved result. `fix`: Gemini goes on with the failure, for the nth time in a row. */
/** What the user wants a chat to go on to by itself (chat/goal.rs). `used` of `most` replies ended. `why`: why it rests, or
 *  what showed that it is met. `claim`: Gemini says it is met, and that is still to be looked at. `steps`: what each reply said. */
export interface Goal { objective: string; most: number; used: number; check: string | null; state: 'active' | 'paused' | 'met' | 'spent'; why: string; claim: boolean; steps: { reply: string; said: string }[] }
/** A language of the project and the server that looks for its type errors. `changed`: the project's own server is another
 *  file than the one the user allowed. `get`: what a missing one needs. */
export interface LanguageServer { name: string; state: 'found' | 'missing' | 'changed'; program: string | null; get: string }
export interface AutoCheck { fingerprint?: string; name: string; state: 'running' | 'passed' | 'failed' | 'stopped' | 'refused'; id?: string; why?: string; fix?: number }
export interface ChatWorktree { root: string; path: string; branch: string; base: string }
export interface WorktreeHandoff { mode: 'apply' | 'merge'; branch: string; removed: boolean; summary: string }
/** `waiting`: a question, plan or step in it waits for the user. */
export type StoragePartId = 'chats' | 'bin' | 'browser' | 'undo' | 'checks' | 'looks' | 'attachments' | 'worktrees' | 'harness' | 'other';
/** Settings -> Storage (storage.rs): bytes by part of the data folder; `leftovers` is what Remove leftovers frees. */
export interface ManagedFolder {
  kind: "copies" | "worktrees";
  project: string;
  chat: string | null;
  path: string;
  bytes: number;
  changed: boolean | null;
}
export interface StorageReport { folders?: ManagedFolder[]; total: number; parts: { id: StoragePartId; bytes: number; files: number }[]; leftovers: number; partial: boolean }
/** A chat in the bin (chat/bin.rs), kept until `goes_at`. `project`: null for a chat without one.
 *  `subagent`: a subagent's chat on its own. */
export interface BinEntry { id: string; title: string; project: string | null; deleted_at: number; goes_at: number; messages: number; subagents: number; bytes: number; subagent: boolean }
/** Chats back from the bin. `notes`: what is different now; `failed`: why the rest stayed there. */
export interface BinBack { chats: ChatSummary[]; notes: string[]; failed: string | null }
/** An export that was written. `notes`: what could not be read and is missing in it. */
export interface Exported { path: string; bytes: number; chats: number; notes: string[] }
/** Where a project of an export can work here: a project here has its folder; the folder is here; it is not, so the
 *  project says so; or no project can have it, so its chats go under Chats. */
export interface ImportProject { id: string; name: string; path: string; folder: 'here' | 'found' | 'missing' | 'none'; chats: number }
/** What an export holds, compared with what is here (portable.rs). `new`: chats to add; `same`: already here. */
export interface ImportCheck { app: string; at: number; new: number; same: number; projects: ImportProject[]; settings: boolean; schedules: number; instructions: boolean; memory: boolean }
/** `folders`: by the project's id in the file, a folder to use instead of its own. */
export interface ImportChoices { folders: Record<string, string>; settings: boolean; schedules: boolean; instructions: boolean }
/** `look`: the window's own choices out of the file, when settings were asked for. `notes`: what came out differently. */
export interface Imported { chats: number; same: number; projects: number; schedules: number; look: unknown; notes: string[] }
/** Why a chat has no Gemini conversation to go on in: it came back from the bin, or out of an export. */
export type Detached = 'bin' | 'import';
export interface ChatSummary { id: string; project: string; title: string; updated: number; account_id?: string; pinned?: boolean; archived?: boolean; waiting?: boolean; unread?: boolean; worktree?: ChatWorktree | null; interrupted?: boolean;
  /** It works in a copy of the project because another chat works in the folder, or its changes are still there (chat/apart.rs).
   *  `settles`: the files that clash with the project. `why`: what kept its changes from coming back. */
  copy?: { settles: string[]; why: string | null };
  /** The mode the user chose for this chat; none before its first message. */
  permission?: Perm;
  /** How Gemini answers here: the name of a style, or none. */
  style?: string;
  /** The other app that works in this chat: its last message came from there. */
  app?: string;
  /** The chat's file could not be read: why, and where it is. It is listed and cannot be opened. */
  unread_file?: string }
/** A chat whose messages match a search, with its newest match. `message`: its place, counted from the chat's first
 *  message. `excerpt`: one line of it, in pieces, and whether each is a match. `words`: those of the words that this
 *  message has, when no message of the chat has them all and the others stand elsewhere in the chat. */
export interface FoundMessage { chat: ChatSummary; message: number; time: number; excerpt: [string, boolean][]; words?: string }
/** `hits`: the newest first, those with `words` after the others. `more`: some older messages are not read yet; the same search again goes on with them. */
export interface FoundMessages { hits: FoundMessage[]; more: boolean }
export type CommandStopReason = 'user' | 'tool' | 'turn' | 'timeout' | 'turn_end_limit' | 'total_limit';
export interface CommandSummary {
  id: number; command: string; folder: string; started_at: number; ended_at: number | null;
  exit_code: number | null; stopped: boolean; output_bytes: number;
  expires_at: number | null; stop_reason: CommandStopReason | null;
  /** The reply does not wait for it: its end lets Gemini go on. */
  background?: boolean;
  /** Gemini hears of the lines that match, until `until`: plain text in quotes, or an expression between slashes. */
  watch?: { text: string; until: number } | null;
  last_line?: string;
}
export interface CommandOutput { output: string; dropped_bytes: number }
export interface TerminalSnapshot {
  id: number;
  project: string;
  chat?: string | null;
  running: boolean;
  buffer: string;
  dropped_bytes: number;
  exit_code: number | null;
}
/** MathML as data: [tag, attributes, ...children]. The app rebuilds it from an allowlist, never as markup. */
export type MathNode = [string, Record<string, string>, ...(MathNode | string)[]];
/** `m`: the formula (then `s` is its LaTeX source). */
/** `cite`: a citation mark, no text: the numbers of the reply's `sources` that back the words before it. */
/** `del`: struck through; `br`: a line break (`s` is "\n"). */
export interface Inline { s: string; b?: boolean; i?: boolean; del?: boolean; br?: boolean; code?: boolean; href?: string; m?: MathNode; cite?: number[] }
/** A highlight.js token of a code block: its text and kind ("keyword", "string", …). */
export interface Token { s: string; k?: string }
export type Block =
  | { t: 'p'; c: Inline[] }
  /** A quote of one paragraph has `c`; a longer one has its `blocks` (and an empty `c`). */
  | { t: 'quote'; c: Inline[]; blocks?: Block[] }
  | { t: 'h'; l: number; c: Inline[] }
  /** `start`: the first number of an ordered list that goes on after something between its items. */
  | { t: 'ul' | 'ol'; items: Inline[][]; subs?: (Block[] | null)[]; start?: number }
  | { t: 'math'; s: string; m: MathNode }
  | { t: 'hr' }
  /** `rows`: each cell's text; `cells`: the same with formatting, when any cell has some; `align` per column. */
  | { t: 'table'; rows: string[][]; cells?: Inline[][][]; align?: ('left' | 'center' | 'right' | null)[] }
  | { t: 'code'; lang?: string; s: string; tok?: Token[] }
  | { t: 'img'; id: string; alt?: string }
  /** Next messages that Gemini suggests, as its own page shows them on buttons: what the button says, and the message. */
  | { t: 'next'; message: string; items: { label: string; query: string }[] };
/** One sheet of a table: its cells as they read in Excel (files/office.rs). */
export interface SheetShown { name: string; rows: string[][]; more: boolean; formulas: boolean; drawings: boolean }
/** A project file for the panel (files/show.rs). `text`, `rich` from Markdown and `table` from a separated file have `text`. */
export interface FileShown {
  text: string;
  truncated: boolean;
  size: number;
  kind: 'text' | 'rich' | 'table' | 'image' | 'pdf' | 'other';
  /** It can open in its own program. */
  opens: boolean;
  blocks?: Block[];
  sheets?: SheetShown[];
  pages?: number;
  note?: string;
}
export interface PlanStep { step: string; status: 'pending' | 'in_progress' | 'completed' }
export interface ToolEvent {
  name: string;
  args?: Record<string, unknown> & { plan?: PlanStep[] };
  ok: boolean;
  denialReason?: string;
  /** It waits for the user after Gemini's call ended: the approval with the same `waits` answers it. Without one,
   *  the app closed or the reply was stopped before an answer, and it never ran. */
  waits?: string;
  /** The question it answered, or the list of subagents it proposed. */
  requestId?: string;
  summary?: string;
  detail?: string;
  ms?: number;
  /** When it ended, and how long it took is `ms`. Older chats have none. */
  time?: number;
  /** A command's name in the chat's outputs: a later write_stdin with the same one read how it ended. */
  recall_output?: string;
  /** run_action: its saved result. */
  check?: string;
  /** The type errors that an edit brought, as Gemini read them (type_errors.rs). */
  type_errors?: string;
  /** A look's previews ("<chat>/<id>"): what Gemini saw, for the trace (look_image). */
  images?: string[] | null;
  /** Messages the user typed while Gemini worked, delivered with this step's result (chat/interaction.rs). */
  steered?: { id?: string; text: string }[] | null;
  /** A write_file that made a new file (server.rs), so the trace says "Created". */
  created?: boolean;
  /** An edit_file call that changed several files: what it did to each (logic.ts `perFile`). */
  files?: { path: string; summary?: string; detail?: string; created?: boolean }[];
  /** save_image, generate_image and deep_research: the project file the image or report went to. */
  saved?: string;
  /** A call that a script made (script.rs): the `run` of its run_script step, which comes after it. */
  script?: string;
  /** run_script: the script it started or waited for. */
  run?: string;
  /** deep_research: its plan and background job, which update this step as it goes (research.rs). */
  research?: Research;
}
/** A deep research's stage, saved on its step: the plan waits for Start, Change or Cancel on its card. */
export interface Research {
  id: string;
  state: 'planning' | 'plan' | 'changing' | 'starting' | 'running' | 'done' | 'failed' | 'cancelled';
  /** Gemini's research plan, as its page shows it. */
  plan?: string;
  /** How long Gemini expects it to take ("Ready in a few mins"). */
  eta?: string;
  /** What the research was told: the question Gemini wrote, with this chat's context. */
  question?: string;
  /** Project files it reads as sources. */
  files?: string[];
  /** The changes the user asked for, in order. */
  changes?: string[];
  /** Why the last change or start did not happen (the plan still waits). */
  error?: string | null;
  sources?: number;
}
/** A file the user attached: picked, dropped or pasted. The core keeps its path. */
export interface Attachment { id: string; name: string; size: number; image: boolean }
/** What a sent message keeps of its attachments. */
export interface FileRecord { name: string; size: number; image?: boolean }
export interface Added { files: Attachment[]; refused: string[] }
/** What background work told (chat/wake.rs): the line for the thread, and the output behind it. */
export interface WakeNews { text: string; output?: string; /** The usage limit cut the reply off that this goes on with. */ limit?: boolean; /** The reply before it left its plan open, and this goes on with that. */ plan?: boolean; /** Gemini broke the reply before it off, and this goes on with it. */ cut?: boolean }
/** `pending`: Gemini still goes on by itself in this chat. `held`: why its news waits for the user: `row` wakes
 *  went out in a row, the last reply failed, or another account is active.
 *  `limit`: it goes on with a reply that the usage limit cut off, once that has reset. `plan`: it goes on with the last reply's task, whose plan is open or which Gemini broke off. */
export interface Wakes { chat: string; pending: boolean; held: 'row' | 'failed' | 'account' | 'paused' | null; row: number; limit?: boolean; plan?: boolean;
  /** Gemini set itself a next look at its task. */
  look?: { at: number; reason: string } | null }
export type DragDrop = { type: 'enter' | 'drop'; paths: string[] } | { type: 'over' } | { type: 'leave' };
export interface Message {
  id?: string;
  time?: number;
  /** On a reply: when its turn ended (`time` is when it was sent); none on older replies. */
  done?: number;
  role: 'user' | 'gemini' | 'bang';
  text?: string;
  files?: FileRecord[];
  mentions?: string[];
  instructions?: { name: string; bytes: number }[];
  blocks?: Block[] | BangBlock;
  /** On a reply: documents that appeared or changed while it worked and that no step names. */
  made?: string[];
  auto_check?: AutoCheck;
  /** On a reply that offered a note for memory: whether the user kept it. */
  note_answer?: boolean;
  /** On a reply: its file edits that Undo took back, each path with the reply whose Undo did it. */
  undone?: Record<string, string>;
  /** On a reply that worked in a copy of the project: what became of its changes. */
  apart?: AgentCopy;
  tools?: ToolEvent[];
  error?: string;
  /** The app closed while Gemini wrote this reply: `blocks` is its text up to then, not the whole answer. */
  partial?: boolean;
  mode?: string;
  receipt?: TurnReceipt;
  /** On a user message that started a fresh Gemini conversation (chat/handoff.rs). */
  handoff?: Handoff;
  /** On a user message the app sent by itself, for background work: `text` is what Gemini read. */
  wake?: WakeNews[];
  /** In a subagent's chat: the user's own words to it. Its task and the app's messages are not. */
  said?: boolean;
  /** On a reply that continued on another Google account at a usage limit. */
  account_note?: string;
  /** On a reply: what its message told Gemini had changed since it last looked (chat/noticed.rs). */
  noticed?: { name: string; how: 'changed' | 'undone' | 'gone' | 'context' }[];
  /** Gemini applied one of the Google account's own skills (Customize › Skills) in this reply. */
  skills?: boolean;
  /** The web pages the answer cites from Gemini's own Google Search, numbered from 1 by `cite` marks (protocol.rs `web_findings`). */
  sources?: WebSource[];
  /** The pages Gemini's own Google Search found for this reply, and how many searches it ran. */
  searched?: WebSource[];
  searches?: number;
  /** A reply's text between its steps: the work fold in order, and the answer after the last step (reply_trace.rs). */
  segments?: { work: ({ blocks: Block[] } | { tool: number })[]; answer: Block[] } | null;
}
/** `quote`: the words on the page that back the answer (cited pages only). */
export interface WebSource { url: string; title: string; site: string; quote?: string }
/** `tokens`: the old conversation's upper estimate; `previous`: its Gemini path; `preamble`: what the new one got. */
export interface Handoff { tokens: number; previous: string | null; preamble_tokens: number; reason: 'auto' | 'compact' | 'account' | 'fork' | 'rewind'; preamble: string; snapshot?: string; recovered?: boolean; detached?: Detached }
export interface HandoffPreview { tokens: number; preamble: string; preamble_tokens: number; has_snapshot: boolean }
export type CompactSnapshotStatus = 'running' | 'saved' | 'timed_out' | 'stopped' | 'unavailable';
/** A Google account Gemini runs on. Its name and email are read from Gemini's page and stay on this computer. */
export interface Account {
  id: string; label: string; googleName: string | null; googleEmail: string | null;
  createdAt: number; lastUsedAt: number; usage: Usage | null; linked: boolean;
}
export interface Accounts { activeId: string; accounts: Account[] }
/** Gemini's usage limit was reached: continue the turn on `to`. `automatic`: it already switches (Settings). */
export interface LimitOffer { chat: string; turn: number; fromId: string; fromLabel: string; toId: string; toLabel: string; reset: string; automatic: boolean; leftMs?: number }
/** How full a chat's Gemini conversation is: an upper estimate (tokens.rs). `unseen`: the part of
 *  `tokens` reserved for what Gemini holds that the app cannot see. `estimated`: some turns were
 *  saved before counting existed. */
export interface Context { tokens: number; window: number; unseen: number; estimated: boolean }
/** `compact_notes`: set by /compact until the next message starts the fresh conversation. */
export interface Aside { id: number; question: string; state: 'asking' | 'answered' | 'failed' | 'stopped'; blocks: Block[]; model: string | null; error: string | null }

/** `recall_archived`: how many older messages left the chat at its limit (`chat_earlier` reads them). */
export interface Chat extends ChatSummary { messages: Message[]; recall_archived?: number;
  /** The model and level its last message went with, wherever it was sent from. */
  turn_choice?: { mode?: string | null; level?: string | null } | null; input?: Input; compact_notes?: string | null; fork_preamble?: string | null; detached?: Detached | null; pending_bangs?: BangEntry[]; asks?: OpenAsk[]; wakes?: Wakes; aim?: Goal; offer?: LimitOffer | null }

/** What a queued item runs with: the turn's model, level and mode when it was queued. */
export interface RunConfig { mode?: string | null; level?: string | null; permission: TurnPermission | null }
/** A message waiting for the turn to end ("message"), for the next tool result ("steer"), an answer given after its turn ended,
 *  or project files Gemini asked to see ("media", `files` relative to the project), sent with the next message. */
export interface Queued { id: string; text: string; kind: 'message' | 'steer' | 'answer' | 'media'; config: RunConfig; files?: string[]; attachment_names?: string[];
  account?: string;
  /** Generation or research that the user confirmed. */
  confirmed_media?: unknown;
  /** The app's own message about background work: it can only be removed. */
  background?: { wake?: WakeNews[] } }
export interface QueueItem {
  id: string; chat: string; title: string; project: string; kind: Queued['kind'];
  preview: string; position: number; config: RunConfig; attachment_names: string[];
  /** The app's own message about background work. */
  wake?: boolean;
}
/** `held`: Gemini's usage limit holds the queue, until `held_until` (ms) once that is known; the messages go then, in order.
 *  `unclear`: the chats with a message that may have reached Gemini or not. Each holds only itself, until the user decides.
 *  `holds`: what holds up the next message of a chat, by chat. */
export interface QueueSnapshot { items: QueueItem[]; paused: string | null; unclear?: string[]; held: boolean; held_until?: number | null; holds: Record<string, string> }
/** Where a chat stands, as the core says it for every place that shows it (chat/standing.rs); a chat at rest has none.
 *  `why`: one line. `until`: when it goes on by itself (ms). */
export interface Standing { is: 'you' | 'failed' | 'paused' | 'works' | 'waits'; why: string; until?: number }
export interface StandingChat extends Standing { chat: string; title: string }
export type SendResult = { chat: string; turn: number; reply: string } | { chat: string; queued: string };
export interface QuestionChoice { label: string; description?: string | null }
export interface Question { header: string; question: string; options: QuestionChoice[]; multiSelect?: boolean }
export interface ManualStep { command: string; workdir: string; expected_files: string[] }
type RequestInfo = { id: string; reply: string; config: RunConfig; staged?: unknown | null };
/** Gemini's question or plan, held at its card until the user decides (no time limit). `staged`: decided, not delivered yet. */
export type InputRequest = RequestInfo & ({ kind: 'question'; questions: Question[]; /** Without an answer, the recommended choices count from then on (epoch ms). */ away_at?: number } | { kind: 'plan'; plan: string } | { kind: 'agents'; agents: PlannedAgent[] });
/** One subagent Gemini proposes. `after`: the places in the list of those that are done before it (agents/proposal.rs). */
export interface PlannedAgent { name: string; brief: string; after?: number[]; agent?: string; model?: string; level?: string; reads_only?: boolean }
export type StepRequest = RequestInfo & { kind: 'step'; step: ManualStep; folder: string };
export interface Input {
  queue: Queued[]; steering: Queued[]; paused: string | null; request: InputRequest | null;
  step_request?: StepRequest | null;
}
/** The answer to one question: chosen option indices and an optional own answer ("Other"). */
export interface QuestionAnswer { options: number[]; other?: string }
/** Something Gemini waits for: a call our server holds ("call", with a deadline) or Gemini's own card. */
export interface Ask {
  id: number;
  kind: 'call' | 'card';
  tool: string;
  args: (Record<string, unknown> & Partial<ActionApproval>) | null;
  left_ms?: number;
  /** Gemini gives up on the call soon, but the question stays and its answer still counts (chat/late.rs). */
  stays?: boolean;
  /** Gemini's call is over: the app runs the step itself once it is allowed. The name of the step it belongs to. */
  waits?: string;
  title?: string;
  /** A subagent's question, shown in its parent's reply: the subagent's handle ("agent-2"). */
  worker?: string;
  /** In Auto: the programs this command would start for the first time in the project. Allow remembers them. */
  new_programs?: string[];
  /** Safe project-scoped allow rule suggested for one-click "Always allow". */
  suggest_rule?: SuggestedRule | null;
}
/** An approval that is open when a chat is read: the one its running reply shows, or (`detached`) a subagent's
 *  while its parent `chat` runs no reply of its own; `turn` is the subagent's then. */
export interface OpenAsk { chat: string; turn: number; ask: Ask; detached?: boolean }
export interface ActionDefinition {
  name: string;
  program: string;
  args: string[];
  folder: string;
  timeout_ms?: number | null;
}
export interface ResolvedAction {
  definition: ActionDefinition;
  program_path: string;
  launch_args: string[];
}
export interface ProjectAction extends ResolvedAction {
  fingerprint?: string;
  grant_state: 'ungranted' | 'granted' | 'changed' | 'unavailable';
  changes: string[];
}
/** The args of a held run_action call. Render these locally only. */
export interface ActionApproval {
  action: ResolvedAction;
  changes: string[];
}
/** harness.rs: one Harness² run (Propose, Probe, Compose, a blind pick, a lesson). */
export type HarnessLabel = 'base' | 'inv' | 'dom' | 'final';
export type HarnessStage =
  | { kind: 'base' | 'probe' | 'compose' | 'final' | 'select' | 'reflect' | 'done' | 'stopped' }
  | { kind: 'propose'; reason?: string }
  | { kind: 'paused'; reason: string; resume_at: number | null }
  | { kind: 'failed'; error: string };
export interface HarnessAttempt { chat: string | null; same_as: HarnessLabel | null; delivered: boolean; error: string | null }
export interface HarnessFileChange { path: string; status: 'added' | 'changed' | 'removed' }
export type HarnessEditOutcome =
  | { kind: 'changed'; changes: HarnessFileChange[] }
  | { kind: 'keep_base' }
  | { kind: 'invalid'; problems: string[] }
  | { kind: 'failed'; error: string };
export interface HarnessEdit { chat: string | null; outcome: HarnessEditOutcome; notes: string }
export interface HarnessExperience { cue: string; lesson: string; evidence: string; confidence: string }
export interface HarnessRecord {
  attempts: Partial<Record<HarnessLabel, HarnessAttempt>>;
  edits: Partial<Record<HarnessLabel, HarnessEdit>>;
  pool: { id: string; labels: string[] }[];
  selection: { choice: HarnessLabel; why: string; harness: HarnessLabel; chat: string | null } | null;
  reflection: { edits: string; experience: HarnessExperience | null; error: string | null } | null;
  adopted: string[];
  attempt: 'applied' | 'discarded' | null;
}
export interface HarnessRun {
  id: string;
  project: string;
  task: string;
  stage: HarnessStage;
  in_flight: boolean;
  chats: string[];
  excluded_paths: string[];
  created_at: number;
  resume?: HarnessStage | null;
  jobs?: Record<string, unknown>;
  record?: HarnessRecord;
  /** The model and level the run's chats use, fixed when it started. */
  model?: { model: string; level: string } | null;
  /** Gemini's usage readings (percent) before and after each of the run's prompts. */
  usage?: { at: number; current: number; weekly: number }[];
  /** Why the step's prompt has not started yet (no free page, a page still connecting); live only, never saved. */
  waiting?: string | null;
}
export interface HarnessFileView { path: string; status: 'added' | 'changed' | 'removed'; before: string | null; after: string | null; adopted: boolean }
/** `attempt_diff` is part 1 of `attempt_parts` (512 KiB each, cut at line ends); `harness_attempt_part` reads the rest. */
export interface HarnessResult { run: HarnessRun; attempt_diff: string; attempt_parts: number; reply: string; files: HarnessFileView[]; notes: string }
export interface HarnessLibrary { experience: string; index: string }
export type CheckState = 'passed' | 'failed' | 'stopped' | 'stale';
export type CheckStopReason = 'exited' | 'timeout' | 'stopped' | 'failed_to_start';
export interface CheckSummary {
  id: string;
  name: string;
  program: string;
  args: string[];
  folder: string;
  chat?: string | null;
  workspace?: string | null;
  started_at: number;
  ended_at: number | null;
  exit_code: number | null;
  stop_reason: CheckStopReason;
  state: CheckState;
  output_bytes: number;
  /** Git vouched for the tested files; a listed pass still matches the files on disk. */
  git?: boolean;
}
export interface CheckResult extends CheckSummary {
  tested: {
    action_fingerprint: string;
    workspace: { kind: 'git'; head: string | null; fingerprint: string } | { kind: 'no_git' } | { kind: 'unavailable' };
  };
  output_tail: string;
  error: string | null;
}
/** A subagent as the core describes it (agents.rs `describe`). */
export type AgentStatus = 'queued' | 'running' | 'stopping' | 'done' | 'failed' | 'cancelled' | 'interrupted';
export interface AgentInfo {
  handle: string;
  status: AgentStatus;
  /** What the user knows it by, a few words from Gemini; `task` is the first line of its brief. */
  name?: string;
  task: string;
  /** How long its work took, once it ended. */
  ms?: number;
  steps: number;
  model?: string;
  recent_steps?: string[];
  waiting?: string;
  error?: string;
  result?: string;
  /** Its own chat, once it started. */
  chat?: string | null;
  /** The user paused it: a running one stops after the step it is in. */
  paused?: boolean;
  /** The user has opened its answer. */
  looked?: boolean;
  /** What the user wrote to it and it has not read yet. */
  said?: { id: string; text: string }[];
  /** The pull requests it worked on, as its own commands named them. */
  pulls?: PullLink[];
  copy?: AgentCopy;
}
/** The copy of the project a subagent works in while others change files too (agents/copy.rs). `works`: it is in it now,
 *  and `settles` names the files where its changes clash with the project's. `back`: its changes are in the project.
 *  `kept`: it ended and they are not. `shared`: there could be no copy. */
export type AgentCopy =
  | { state: 'works'; settles: string[] }
  | { state: 'back'; files: string[]; left: string[]; /** The branch with the commits a chat made on none. */ commits?: string }
  | { state: 'branch'; branch: string }
  | { state: 'kept'; why: string | null }
  | { state: 'shared'; why: string };
export interface UsagePart { used: number; resets?: string | null }
export interface Usage { current?: UsagePart; weekly?: UsagePart; stale?: boolean }
export interface Choice { label: string; hint?: string; on?: boolean }
/** `limited`: Gemini's "Limit resets …" text for a model at its usage limit (greyed out, name hidden). */
export interface Modes { modes: (Choice & { levels: Choice[]; limited?: string })[] }
/** A changed file as Git reports it: M, A, D, R (path "old -> new"), ? (untracked) and so on. */
export interface GitFile {
  path: string; status: string; added: number; removed: number; binary: boolean;
  /** A folder of many untracked files on one line (`path` ends in "/"): how many. It has no diff and is not staged. */
  files?: number;
}
export type GitScope = 'uncommitted' | 'base';
export type GitDiffScope = GitScope | 'staged' | 'unstaged';
export interface ReviewBundle {
  scope: GitScope;
  branch: string | null;
  base: string | null;
  files: GitFile[];
  diff: string;
  truncated: boolean;
  skipped_hidden: number;
}
export type GitStatus = { repo: false } | {
  repo: true;
  /** null when HEAD is detached; then `head` is its short commit. */
  branch: string | null;
  head?: string;
  /** The whole id of the commit that is checked out. */
  commit?: string;
  upstream?: string;
  ahead: number;
  behind: number;
  /** The branch it is compared with (main or master), if there is one. */
  base: string | null;
  uncommitted: GitFile[];
  staged: GitFile[];
  unstaged: GitFile[];
  vs_base?: { files: GitFile[]; added: number; removed: number };
  /** Filters from the repository's own Git settings: they do not run for the app's reads. */
  filters_off?: string[];
};
export type PrCheckState = 'running' | 'passed' | 'failed' | 'cancelled' | 'skipped';
export interface PullLink { repo: string; number: number }
/** How a linked pull request stands (git/prs/links.rs). `checks`: as a whole, null without any. */
export interface PullStanding extends PullLink { title: string; state: PullRequest['state']; checks: PrCheckState | null; conflicts: boolean }
export interface PrCheck { name: string; state: PrCheckState; url: string | null }
export interface PrComment {
  id: number;
  /** On a line of a file, a review's own words, or under the pull request. */
  kind: 'line' | 'review' | 'talk';
  author: string;
  /** The author works on the repository. */
  member: boolean;
  mine: boolean;
  text: string;
  cut: boolean;
  path: string | null;
  line: number | null;
  at: string;
  /** The comment it answers. */
  answers: number | null;
  /** Its conversation is settled; null when GitHub did not say. */
  resolved: boolean | null;
}
/** "Fix failing checks": `looking` while checks run, `told` once Gemini has what failed; the rest is over. */
export interface PrWatch { /** The chat that fixes them. */ chat: string; on: boolean; phase: 'looking' | 'told' | 'passed' | 'closed' | 'late'; trouble: string | null }
export interface PullRequest {
  number: number;
  title: string;
  url: string;
  state: 'open' | 'draft' | 'merged' | 'closed';
  base: string;
  /** null while GitHub works it out. */
  conflicts: boolean | null;
  /** This computer's branch against the pull request's newest commit. */
  here: 'same' | 'ahead' | 'other';
  checks: PrCheck[];
  comments: PrComment[];
  more_comments: boolean;
  approved: string[];
  changes_asked: string[];
  watch: PrWatch | null;
}
/** `commits`: null when this computer does not have the branch it goes into. */
export interface PrOffer { title: string; body: string; commits: number | null }
/** The open branch's pull request, through GitHub's own `gh` (git/prs.rs). */
export type Pulls = { state: 'none' } | { state: 'no_tool' } | { state: 'signed_out' } | { state: 'off'; repo: string } | { state: 'no_access'; repo: string } | {
  state: 'ready';
  repo: string;
  public: boolean;
  /** Where a pull request goes: the repository this one was copied from, if it was. */
  into: string;
  base: string;
  branch: string | null;
  head: string | null;
  pr: PullRequest | null;
  offer: PrOffer | null;
};
/** One level of a project folder: folders first; `dimmed` when Git ignores it. */
export interface DirEntry { name: string; dir: boolean; size: number; dimmed: boolean }
/** A saved slash command ("builtin" ones ship with the app and have no file). */
export interface PromptInfo { name: string; description?: string | null; 'argument-hint'?: string | null; scope: 'global' | 'project' | 'builtin'; path?: string | null; /** Of a style of the user's own. */ text?: string }
export type FileScope = 'global' | 'project';
/** An instructions or memory file with the version of its text (a hash), which its save names. */
export interface TextFile { text: string; path: string; version: string }
export const FILE_CHANGED = 'This file changed after it was opened.';
/** What the app sends Gemini from the agent files right now, and what it could not read. */
export interface AgentFilesStatus {
  project_enabled: boolean | null;
  files: { scope: string; path: string; bytes: number; included: boolean; partly?: boolean }[];
  counts: { skills: number; commands: number; agents: number; rules: number };
  errors: { scope: string; name: string; reason: string }[];
}
/** `signIn`: the app can offer a sign-in with Cloudflare in place of a token (relay/signin.rs). */
export interface RelayInfo { relay: string | null; relayNotice: 'rename' | 'update' | null; tokenKept: boolean; signIn?: boolean; relayNotes?: RelayNotes }
/** `elsewhere`: Progravity on another computer took the account's tools. `nameTaken`: a Worker of the user's own has a name
 *  that more chats at once need. `allowance`: percent of Cloudflare's free day used, once that is worth a word. */
export interface RelayNotes { elsewhere: boolean; nameTaken: boolean; allowance: number | null }
/** `developer`: started with PROGRAVITY_DEVELOPER=1; only then Harness², the team's own tool, shows. */
/** `running`: the user's replies that run now, for a window loaded in the middle of them. */
export interface AppState extends RelayInfo { projects: Project[]; chats: ChatSummary[]; connection: string; developer: boolean; stands?: Record<string, Standing>; running?: { chat: string; turn: number }[] }
export type StartupStepId = 'connection' | 'engine' | 'signin' | 'tools' | 'models';
export type StartupReason =
  | 'sign_in_required'
  | 'robot_check'
  | 'engine_open_failed'
  | 'engine_wake_failed'
  | 'engine_recovery_failed'
  | 'gemini_page_stalled'
  | 'network_unavailable'
  | 'gemini_server_error'
  | 'account_mismatch'
  | 'custom_apps_unavailable'
  | 'custom_app_refused'
  | 'custom_app_link_failed'
  | 'cloudflared_missing'
  | 'cloudflared_start_failed'
  | 'tunnel_unavailable'
  | 'tunnel_closed'
  | 'tunnel_rate_limited'
  | 'tunnel_no_network'
  | 'relay_unavailable'
  | 'relay_refused'
  | 'relay_outdated'
  | 'relay_token_refused'
  | 'relay_update_failed'
  | 'relay_allowance'
  | 'relay_name_taken'
  | 'local_server_failed'
  | 'connection_stopped'
  | 'models_unavailable'
  | 'gemini_setup_needed'
  | 'saved_state_locked'
  | 'saved_state_corrupt'
  | 'saved_state_restore_failed'
  | 'saved_state_too_large'
  | 'saved_state_unavailable'
  | 'data_folder_unavailable'
  | 'previous_browser_running'
  | 'main_window_failed'
  | 'main_window_recovery_failed';
export type StartupAction = 'sign_in' | 'robot_check' | 'show_gemini' | 'setup' | 'retry' | 'restart';
type StartupIssue<A extends StartupAction = StartupAction> = { reason: StartupReason; action: A; detail: string };
export type StartupStep = { id: StartupStepId; detail?: string } & (
  | { status: 'waiting' | 'running' | 'done'; action?: never; reason?: never }
  | ({ status: 'failed' } & StartupIssue<'show_gemini' | 'retry' | 'restart'>)
  | ({ status: 'needs_user' } & StartupIssue<'sign_in' | 'robot_check' | 'setup'>)
);
export interface StartupState {
  steps: StartupStep[];
  ready: boolean;
  started_ms: number;
  /** `file`: the damaged file the user may start without (never the chats). */
  fatal?: { title: string; file?: 'settings.json' | 'connection.json' | 'schedules.json' } & StartupIssue<'restart'>;
}

/** What a quit would end: how many chats Gemini works in, and whether a command runs (quit.rs). */
/** `commands`: one that ends with the app runs. `terminal`: one of the user's own. `waiting`: chats that go on by
 *  themselves later, after the usage limit `until` it resets. `runners`: commands that can go on without the app. */
export interface QuitWork { chats: number; commands: boolean; terminal?: boolean; waiting?: string[]; until?: number | null; runners?: string[] }

/** Local plain text for the user to review before copying. */
export type DiagnosticReport = string;

/** What a long task did since the user's last message (chat/report.rs). `lines`: text with `code` spans. */
export interface RunReport { took: string; lines: string[] }
export interface Commands {
  state_get: [{}, AppState];
  /** Notices about saved data from before the UI subscribed to `store-error` (given once). */
  store_notices: [{}, string[]];
  startup_get: [{}, StartupState];
  startup_quit: [{}, void];
  diagnostic_report: [{}, DiagnosticReport];
  startup_restart: [{}, void];
  startup_without_file: [{}, void];
  /** The answer to `quit-asked`: quit anyway, or keep running (a later Quit asks again). */
  /** `leaveRunning`: the commands that can go on without the app do. */
  quit_answer: [{ quit: boolean; leaveRunning?: boolean }, void];
  startup_retry: [{ step: StartupStepId }, void];
  chat_get: [{ id: string }, Chat];
  /** Up to 50 older messages, to read only: the ones before message `before`, none before `after`. `at`: the place of
   *  each in the chat, counted from its first message. */
  chat_earlier: [{ chat: string; before?: number; after?: number }, { messages: Message[]; from: number; at?: number[] }];
  /** Side questions about a chat (chat/aside.rs), oldest first. The answer comes in `aside` events. */
  aside_list: [{ chat: string }, Aside[]];
  aside_ask: [{ chat: string; question: string; mode: string | null; level: string | null }, Aside];
  aside_stop: [{ chat: string; id: number }, void];
  chat_seen: [{ chat: string | null }, void];
  chat_checkpoints: [{ chat: string }, string[]];
  /** `replace`: only these files, also when they changed since. */
  chat_undo_edits: [{ chat: string; reply: string; replace?: string[] }, UndoFile[]];
  chat_removed_list: [{ chat: string }, RemovedFile[]];
  chat_restore_removed: [{ chat: string; id: string }, string];
  checkpoints_clear: [{}, number];
  chat_context: [{ id: string }, Context];
  /** Deletes it in Gemini at once; here it stays in the bin for 30 days. */
  chat_delete: [{ id: string }, void];
  bin_list: [{}, BinEntry[]];
  bin_restore: [{ ids: string[] }, BinBack];
  bin_delete: [{ ids: string[] }, void];
  export_save: [{ folder: string; look: unknown }, Exported];
  import_check: [{ path: string }, ImportCheck];
  import_run: [{ path: string; choices: ImportChoices }, Imported];
  research_start: [{ chat: string; reply: string; id: string }, void];
  research_change: [{ chat: string; reply: string; id: string; text: string }, void];
  research_cancel: [{ chat: string; reply: string; id: string }, void];
  chat_search: [{ query: string }, ChatSummary[]];
  /** The chats with a message that has every word (chat/search.rs). Null when a newer search began. */
  chat_find: [{ query: string }, FoundMessages | null];
  chat_rename: [{ id: string; title: string }, ChatSummary];
  chat_pin: [{ id: string; pinned: boolean }, ChatSummary];
  chat_choose_permission: [{ chat: string; permission: Perm }, ChatSummary];
  /** Without `chat`: for new chats. */
  chat_style: [{ chat: string | null; style: string | null }, void];
  styles_list: [{ project?: string }, PromptInfo[]];
  styles_save: [{ scope: FileScope; project?: string; name: string; text: string; description?: string }, void];
  styles_delete: [{ scope: FileScope; project?: string; name: string }, void];
  chat_keep_paused: [{ ids: string[] }, null];
  storage_report: [{}, StorageReport];
  storage_clean: [{}, number];
  chat_archive: [{ id: string; archived: boolean }, ChatSummary];
  chat_move: [{ id: string; project: string }, ChatSummary];
  command_list: [{ chat: string }, CommandSummary[]];
  /** `chat`: as that chat's own copy of the project has them. */
  actions_list: [{ project: string; chat?: string | null }, ProjectAction[]];
  checks_list: [{ project: string; chat?: string }, CheckSummary[]];
  check_get: [{ project: string; id: string }, CheckResult];
  actions_suggest: [{ project: string }, ActionDefinition[]];
  action_add: [{ project: string; definition: ActionDefinition }, void];
  action_edit: [{ project: string; name: string; definition: ActionDefinition }, void];
  action_delete: [{ project: string; name: string }, void];
  action_revoke: [{ project: string; name: string }, void];
  command_output: [{ chat: string; id: number }, CommandOutput];
  command_stop: [{ chat: string; id: number }, void];
  /** Ends only the watch; the command goes on. */
  command_watch_end: [{ chat: string; id: number }, void];
  /** Continue: Gemini goes on with the background news that waited. */
  chat_wake_go: [{ chat: string }, void];
  chat_report: [{ chat: string }, RunReport | null];
  chat_typing: [{ mode?: string | null; level?: string | null }, void];
  terminal_open: [{ project: string; chat?: string; cols: number; rows: number; restart?: boolean }, TerminalSnapshot];
  terminal_write: [{ project: string; id: number; data: string }, void];
  terminal_resize: [{ project: string; id: number; cols: number; rows: number }, void];
  terminal_clear: [{ project: string; id: number }, void];
  /** Whether the shell's job runs more than the shell; null when the core cannot tell. */
  terminal_busy: [{ project: string; id: number }, boolean | null];
  terminal_close: [{ project: string; id: number }, void];
  /** A folder chosen in the app's own picker (Browse.tsx). */
  project_add: [{ path: string }, Project | null];
  project_main: [{ project: string }, ChatSummary];
  project_main_set: [{ project: string; chat: string | null }, Project];
  project_goal: [{ project: string; goal: string }, Project];
  /** Picking one allows that exact action. */
  project_auto_check: [{ project: string; name: string | null; fingerprint?: string }, Project];
  type_errors_state: [{ project: string }, LanguageServer[]];
  project_type_errors: [{ project: string; on: boolean }, Project];
  chat_check_allow: [{ chat: string; reply: string; fingerprint: string }, void];
  /** `reviewed`: the check's action as the form showed it. */
  goal_start: [{ chat: string | null; project: string; goal: { objective: string; most: number; check: string | null; reviewed?: string; mode: string | null; level: string | null }; permission: TurnPermission }, SendResult];
  goal_change: [{ chat: string; to: 'pause' | 'go' | 'more' | 'drop' }, void];
  /** The user's answer to the note a reply offers. Keep saves it. */
  memory_suggested: [{ chat: string; reply: string; keep: boolean }, void];
  project_context_folder_add: [{ project: string; path: string }, Project];
  project_context_folder_remove: [{ project: string; id: string }, Project];
  project_context_folder_write: [{ project: string; id: string; write: boolean }, Project];
  project_context_folder_open: [{ project: string; id: string }, void];
  /** Returns the chats that went to the bin with it. */
  project_remove: [{ id: string }, string[]];
  open_link: [{ url: string }, void];
  chat_send: [{ confirmedMedia?: 'image' | 'video' | 'music'; chat: string | null; project: string; text: string; mode: string | null; level: string | null; permission: TurnPermission; files: string[]; mentions?: string[] }, SendResult];
  chat_resend: [{ chat: string; reply: string; confirmed: boolean; files?: string[]; model?: { mode: string; level?: string | null } }, { chat: string; turn: number; reply: string }];
  chat_mark_delivered: [{ chat: string; reply: string }, void];
  /** Show the original profile's conversation, or its history when no path was seen. */
  chat_check_delivery: [{ chat: string; reply: string }, boolean];
  /** Files chosen in the app's own picker. */
  attach_pick: [{ paths: string[] }, Added];
  attach_add: [{ paths: string[] }, Added];
  attach_read: [{ id: string }, ArrayBuffer];
  look_image: [{ image: string }, ArrayBuffer];
  attach_remove: [{ id: string }, void];
  chat_stop: [{ turn: number }, void];
  agents_list: [{ chat: string }, AgentInfo[]];
  /** Let an interrupted or failed subagent go on, in its own chat. */
  agents_go_on: [{ chat: string; handle: string }, void];
  /** Bring what a subagent changed in its copy into the project. True: it clashes, and the subagent goes on to settle it. */
  agents_bring_back: [{ chat: string; handle: string }, boolean];
  agents_drop_copy: [{ chat: string; handle: string }, void];
  chat_copy_back: [{ chat: string }, boolean];
  chat_copy_drop: [{ chat: string }, void];
  /** The user's message to a subagent (agents/words.rs), and taking one back that it has not read. */
  agents_write: [{ chat: string; handle: string; text: string }, void];
  agents_unwrite: [{ chat: string; handle: string; id: string }, void];
  agents_pause: [{ chat: string; paused: boolean }, void];
  agents_looked: [{ chat: string; handle: string }, void];
  agents_cancel: [{ chat: string; handle: string | null }, void];
  project_open: [{ id: string; chat?: string }, void];
  data_folder_open: [{}, void];
  chat_approve: [{ id: Ask['id']; allow: boolean; reason?: string; remember?: boolean }, void];
  chat_set_permission: [{ turn: number; permission: TurnPermission }, void];
  usage_get: [{}, Usage | null];
  models_get: [{}, Modes];
  relay_setup: [{ token: string }, void];
  relay_sign_in: [{}, void];
  relay_sign_in_cancel: [{}, void];
  relay_forget_token: [{}, void];
  relay_link_again: [{}, void];
  update_status: [{}, UpdateStatus];
  update_check: [{}, UpdateStatus];
  update_notes: [{ text: string }, Block[]];
  /** Ends in a restart on success; rejects with a short reason (busy, offline, signature, ...). */
  update_install: [{}, void];
  settings_get: [{}, { settings: CoreSettings; gpuNow: boolean; subagentsAvailable?: boolean }];
  settings_set: [{ settings: CoreSettings }, void];
  app_restart: [{}, void];
  gemini_open: [{ visible: boolean }, void];
  gemini_set_visible: [{ visible: boolean }, void];
  /** delivery: "card" (Gemini gets it in this turn) or "queued" (sent as the next message). */
  chat_answer: [{ chat: string; requestId: string; answers: QuestionAnswer[] }, { delivery: string }];
  chat_plan_decide: [{ chat: string; requestId: string; permission: TurnPermission | null; feedback: string | null;
    /** The steps as the user left them, when they changed some. */
    steps?: PlanEdit[] }, { delivery: string }];
  chat_agents_decide: [{ chat: string; requestId: string; keep: number[] | null }, void];
  chat_step_decide: [{ chat: string; requestId: string; decision: 'done' | 'skip' }, { delivery: 'card' | 'queued' }];
  chat_request_dismiss: [{ chat: string; requestId: string }, void];
  chat_queue: [{ turn: number; text: string }, string];
  chat_steer: [{ turn: number; text: string; queuedId?: never } | { turn: number; queuedId: string; text?: never }, string];
  /** text null removes the item. */
  chat_queue_edit: [{ chat: string; id: string; text: string | null }, void];
  /** Moves a queued message to just before another queued message, in any chat, or to the end (null). */
  /** The first waiting messages that can go as one become one. */
  chat_queue_join: [{ chat: string }, void];
  chat_queue_move: [{ chat: string; id: string; before: { chat: string; id: string } | null }, void];
  chat_queue_resume: [{ chat?: string }, void];
  queue_list: [undefined, QueueSnapshot];
  /** "Add to my message": a media item's files move to the composer. */
  chat_media_take: [{ chat: string; id: string }, Added];
  files_list: [{ project: string; chat?: string; dir?: string }, { entries: DirEntry[]; truncated: boolean }];
  files_read: [{ project: string; chat?: string; path: string }, FileShown];
  /** A picture's bytes; one page of a PDF (from 0) as a JPEG. */
  files_image: [{ project: string; chat?: string; path: string }, ArrayBuffer];
  files_page: [{ project: string; chat?: string; path: string; page: number }, ArrayBuffer];
  /** Open a file in its own program, or show it in its folder. */
  files_open: [{ project: string; chat?: string; path: string; folder: boolean }, void];
  files_find: [{ project: string; chat?: string; query: string; limit?: number }, { paths: string[]; truncated: boolean }];
  prompts_list: [{ project?: string }, PromptInfo[]];
  prompts_save: [{ scope: FileScope; project?: string; name: string; text: string; description?: string }, null];
  prompts_delete: [{ scope: FileScope; project?: string; name: string }, null];
  instructions_get_global: [{}, TextFile];
  /** With `version`, a file changed since is not saved over: it fails with FILE_CHANGED. Answers the new version. */
  instructions_set_global: [{ text: string; version?: string }, string];
  instructions_open_global: [{}, null];
  instructions_get_local: [{ project: string }, TextFile];
  instructions_set_local: [{ project: string; text: string; version?: string }, string];
  agent_files_status: [{ project?: string }, AgentFilesStatus];
  agent_files_set_project_enabled: [{ project: string; enabled: boolean }, null];
  memory_get: [{ scope: FileScope; project?: string }, TextFile];
  memory_set: [{ scope: FileScope; project?: string; text: string; version?: string }, string];
  prompts_expand: [{ name: string; args: string; project?: string }, string];
  git_status: [{ project: string; chat?: string }, GitStatus];
  /** `lossy`: the file is not UTF-8, so the text shown is not exactly what it holds. */
  git_diff: [{ project: string; chat?: string; path: string; scope: GitDiffScope }, { text: string; truncated: boolean; lossy?: boolean }];
  git_stage_file: [{ project: string; chat?: string; path: string }, null];
  git_unstage_file: [{ project: string; chat?: string; path: string }, null];
  git_stage_hunk: [{ project: string; chat?: string; path: string; patch: string }, null];
  git_unstage_hunk: [{ project: string; chat?: string; path: string; patch: string }, null];
  git_review_bundle: [{ project: string; chat?: string; scope: GitScope }, ReviewBundle];
  /** Commits staged changes when `stagedOnly` is true, else stages every change (git add -A) first. */
  git_commit: [{ project: string; chat?: string; message: string; stagedOnly?: boolean }, { sha: string; summary: string }];
  /** Ends the commit that runs now, with its hooks; nothing without one. */
  git_commit_stop: [{}, void];
  git_suggest_message: [{ project: string; chat?: string }, string];
  /** `shown`: what the user saw when they said yes. Anything else by now is not pushed. */
  git_push: [{ project: string; chat?: string; shown: { branch: string | null; commit?: string; upstream?: string } }, { output: string }];
  git_branch_create: [{ project: string; chat?: string; name: string }, void];
  /** `chat`: the worktree's chat, as for Git. Without `look`, GitHub is not asked. */
  pr_status: [{ project: string; chat?: string; look: boolean }, Pulls];
  pr_states: [{ links: PullLink[] }, PullStanding[]];
  pr_open: [{ project: string; chat?: string; title: string; body: string; base: string; draft: boolean; approved: { repo: string; into: string; public: boolean; branch: string; head: string } }, { number: number; url: string }];
  pr_comment: [{ project: string; chat?: string; repo: string; number: number; text: string; answers?: number }, void];
  /** Puts failed checks with their logs, or those comments, before the next message of the open chat (`seenIn`). */
  pr_collect: [{ project: string; chat?: string; seenIn?: string; repo: string; number: number; comments: number[] }, BangRunResult];
  pr_watch: [{ project: string; chat: string; repo: string; number: number; on: boolean; mode?: string | null; level?: string | null; permission?: Perm }, void];
  git_worktree_create: [{ project: string; branch?: string; title?: string }, ChatSummary];
  git_worktree_handoff: [{ chat: string; mode: 'apply' | 'merge'; remove?: boolean }, WorktreeHandoff];
  git_worktree_remove: [{ chat: string; force?: boolean }, void];
  /** Where the Snap Layouts overlay sits: the maximize button, in CSS px of the window (null removes it). */
  chrome_snap: [{ rect: Rect | null }, void];
  /** The user's choice in our right-click menu (command null: nothing chosen). */
  context_menu_pick: [{ id: number; command: number | null }, void];
  spell_suggest: [{ word: string }, string[]];
  spell_add: [{ word: string }, void];
  browse_places: [{}, Place[]];
  browse_list: [{ path: string; files: boolean }, Listing];
  /** Makes folder `name` inside `parent` (the picker's New folder) and returns its path. */
  browse_create_dir: [{ parent: string; name: string }, string];
  /** The message box over other programs, in its own window (ask.rs). */
  ask_state: [undefined, { projects: { id: string; name: string }[] }];
  ask_send: [{ project: string; text: string; mode: string | null; level: string | null; permission: Perm }, { chat: string; waits: boolean; tells: boolean }];
  ask_open: [{ chat: string | null }, void];
  ask_resize: [{ height: number }, void];
  ask_close: [undefined, void];
  /** The shortcut that opens it, from the app's own window. */
  ask_shortcut_get: [undefined, AskShortcut];
  ask_shortcut_set: [{ on: boolean; shortcut: string }, AskShortcut];
  tray_action: [{ action: 'open' | 'quit' | 'close' | 'ask' } | { action: 'open-chat'; chat: string }, void];
  tray_chats: [undefined, StandingChat[]];
  tray_resize: [{ height: number }, void];
  /** A chat a notification asked to open before the UI was listening. */
  take_open_chat: [{}, string | null];
  accounts_get: [{}, Accounts];
  /** Opens a new profile and its Google sign-in; Gemini's tools link by themselves after that. */
  account_add: [{}, Accounts];
  account_switch: [{ id: string }, Accounts];
  account_remove: [{ id: string }, Accounts];
  /** The answer to an `account-limit` offer (the core waits 120 s). */
  account_limit_reply: [{ turn: number; accept: boolean }, void];
  /** /compact: the chat's next message starts a fresh Gemini conversation, with these notes. */
  chat_compact: [{ chat: string; notes: string | null }, void];
  chat_handoff_preview: [{ chat: string; notes?: string | null }, HandoffPreview];
  chat_fork: [{ chat: string; preamble: string; title?: string | null }, ChatSummary];
  permission_rules_list: [{ project?: string }, PermissionRulesSnapshot];
  permission_rule_add: [{ scope: FileScope; project?: string; effect: RuleEffect; kind: RuleKind; pattern: string }, PermissionRulesSnapshot];
  permission_rule_remove: [{ scope: FileScope; project?: string; id: string }, PermissionRulesSnapshot];
  permission_program_forget: [{ project: string; program: string }, PermissionRulesSnapshot];
  chat_rewind_preview: [{ chat: string }, RewindPreview];
  restore_reply_files: [{ chat: string; reply: string; undo?: string; confirm?: string }, { files: string[]; skipped: string[]; preview: string; applied: boolean }];
  chat_rewind: [{ chat: string; reply: string; inclusive: boolean; mode: RewindMode; force?: boolean }, RewindResult];
  hooks_status: [{ project?: string }, HooksStatus];
  project_config_trust: [{ project: string; name: ProjectConfigName; sha256: string | null }, null];
  chat_bang_run: [{ chat?: string; project: string; command: string }, BangRunResult];
  chat_bang_toggle: [{ chat: string; id: string; included: boolean }, BangEntry[]];
  mcp_servers_list: [{ project?: string }, McpServersStatus];
  mcp_server_refresh: [{ project?: string; name: string }, McpServerInfo];
  schedules_list: [{ project?: string }, Schedule[]];
  schedule_upsert: [{ input: ScheduleInput }, Schedule];
  schedule_delete: [{ id: string }, null];
  schedule_toggle: [{ id: string; enabled: boolean }, Schedule];
  schedule_run_now: [{ id: string }, Schedule];
  harness_run_start: [{ project: string; chat?: string | null; task?: string | null }, HarnessRun];
  harness_run_list: [{ project: string }, HarnessRun[]];
  harness_run_pause: [{ run: string }, HarnessRun];
  harness_run_resume: [{ run: string }, HarnessRun];
  harness_run_stop: [{ run: string }, HarnessRun];
  harness_run_result: [{ run: string }, HarnessResult];
  harness_attempt_part: [{ run: string; part: number }, string];
  harness_apply_attempt: [{ run: string }, string[]];
  harness_discard_attempt: [{ run: string }, HarnessRun];
  harness_adopt_file: [{ run: string; path: string }, HarnessRun];
  harness_library_get: [{ project: string }, HarnessLibrary];
  local_bridge_status: [{}, LocalBridgeStatus];
  local_bridge_set: [{ enabled: boolean; allowFullAccess?: boolean; askHere?: boolean }, LocalBridgeStatus];
}

export interface Rect { x: number; y: number; width: number; height: number }
/** An item of WebView2's own right-click menu; `name` is its fixed identifier ("cut", "copy", …). */
export interface MenuEntry { id: number; name: string; label: string; enabled: boolean; separator: boolean }
export interface ContextMenu {
  id: number; x: number; y: number; editable: boolean; link: string | null; selection: string | null;
  kind: 'page' | 'image' | 'selectedText' | 'audio' | 'video'; items: MenuEntry[];
}
export interface Place { name: string; path: string; kind: 'drive' | 'home' | 'desktop' | 'documents' | 'downloads' | 'pictures' | 'project' }
export interface BrowseEntry { name: string; dir: boolean; size: number | null; modified: number | null }
export interface Listing { path: string; parent: string | null; entries: BrowseEntry[]; truncated?: boolean }

/** Settings the core reads before any window opens; they apply on the next start. */
export interface CoreSettings {
  /** How Gemini answers in new chats. */
  answerStyle?: string | null;
  hardwareAcceleration: boolean;
  /** Subagents at once (1 to 3); the core defaults it to 1. */
  subagents?: number;
  /** Which Windows notifications the core shows. */
  notifications?: { replies: 'never' | 'background' | 'always'; approvals: boolean; questions: boolean;
    /** The notice that Gemini finished shows how its answer starts. */
    preview?: boolean };
  keepAwake?: boolean;
  /** For how many minutes a command that still runs after a reply keeps the computer awake; null: until it ends. */
  awakeAfter?: number | null;
  /** Start a fresh Gemini conversation at this upper token estimate (50K to 900K); null: never by itself. */
  compactAt?: number | null;
  /** Ask Gemini for a state snapshot in the old conversation before handoff. Defaults to on. */
  compactSnapshot?: boolean;
  /** At a usage limit, continue on another account without asking. */
  autoSwitchAccount?: boolean;
  /** Check for updates at start and every 15 minutes (release builds). Defaults to on. */
  updateCheck?: boolean;
  /** Hide the main window in the tray on Close. Defaults to on. */
  closeToTray?: boolean;
  /** Whether the user acknowledged the first-run data & risk notice (R7). */
  privacyAccepted?: boolean;
  /** False only on a first run until the user sets up Cloudflare or skips it. */
  connectionChosen?: boolean;
  permissionRules?: PermissionRule[];
  localBridgeEnabled?: boolean;
  localBridgeAllowFullAccess?: boolean;
  /** A harness run pauses at or above this share of the 5-hour window (percent, default 90). */
  harnessWindow?: number;
  /** Keep Progravity's chats in Gemini notebooks, one per project (notebooks.rs). Defaults to on. */
  notebooks?: boolean;
  /** Background work that ends lets Gemini go on by itself (chat/wake.rs). Defaults to on. */
  wakeChats?: boolean;
  /** A reply that the usage limit cut off goes on by itself after the reset (chat/wake.rs). Defaults to on. */
  goOnAfterLimit?: boolean;
  /** A question nobody answers for ten minutes gets the choice Gemini recommends (chat/interaction.rs). Defaults to off. */
  awayAnswers?: boolean;
  /** Subagents that change files at the same time each work in a copy of the project (agents/copy.rs). On when unset. */
  ownCopies?: boolean;
  /** Gemini may search the project's other chats and read one (chat/recall.rs). On when unset. */
  lookInChats?: boolean;
  /** Gemini may offer notes to remember. */
  suggestNotes?: boolean;
  /** A harness run pauses at or above this share of the weekly limit (percent, default 95). */
  harnessWeekly?: number;
  /** The Gemini model and thinking level every harness run chat uses, by name (default Helium High). */
  harnessModel?: string;
  harnessLevel?: string;
}

/** update.rs: where the app's own update stands. */
export type UpdateStatus =
  | { state: 'idle' | 'checking' | 'current' | 'ready' }
  | { state: 'available'; version: string; notes: string | null; date: string | null }
  | { state: 'downloading'; percent: number }
  | { state: 'failed'; reason: string };

export interface Events {
  connection: string;
  'relay-info': RelayInfo;
  /** Cloudflare let the app in; the setup follows. */
  'relay-signed-in': null;
  'update-status': UpdateStatus;
  startup: StartupState;
  /** Quit was chosen while something runs: ask, then `quit_answer`. */
  'quit-asked': QuitWork;
  /** `thought`: one plain line of what Gemini thinks now (thought.rs), null once text or a step came. Never saved. */
  chat: { chat: string; turn: number; done: boolean; reconnecting?: boolean; blocks?: Block[]; status?: string; segments?: Message['segments'] | null; thought?: string | null };
  'chat-approval': { chat: string; turn: number; ask: Ask | null; detached?: boolean };
  /** A call that may run starts now; its step comes with 'chat-tool' and has the same `call`. */
  'chat-tool-started': { chat: string; turn: number; call: number; name: string; args: Record<string, unknown> };
  'chat-tool': { call?: number; chat: string; turn: number; tool: ToolEvent; segments?: Message['segments'] };
  /** A saved step changed after its turn (deep_research's progress and report). */
  /** Undo, Put back or going back changed which edits of the chat's replies count: every reply that has some undone. */
  'chat-undone': { chat: string; replies: Record<string, Record<string, string>> };
  /** The documents a reply left that no step names (chat/made.rs), some time after its end. */
  'chat-made': { chat: string; reply: string; files: string[] };
  'chat-check': { chat: string; reply: string; check: AutoCheck | null };
  aside: { chat: string; aside: Aside };
  'chat-tool-updated': { chat: string; reply: string; tool: ToolEvent; waited?: string };
  'chat-receipt': { chat: string; reply: string };
  'chat-delivery': { chat: string; reply: string; delivery: Delivery };
  usage: Usage;
  agent: { parent: string; agent: AgentInfo };
  /** Stop ended a chat's own reply while these of its subagents go on. */
  'chat-agents-left': { chat: string; turn: number; running: number; queued: number };
  'store-error': string;
  /** A chat's conversation grew (a prompt was sent, a tool ran). */
  context: { chat: string };
  'compact-snapshot': { chat: string; turn: number; status: CompactSnapshotStatus };
  'chat-input': { chat: string; input: Input };
  'chat-organized': ChatSummary;
  'command-update': { chat: string; id: number; kind: 'started' | 'output' | 'updated' | 'ended';
    expires_at: number | null; stop_reason: CommandStopReason | null; last_line?: string };
  /** What could get in the way of a long command that starts now, said once per task. */
  'long-run-check': { chat: string; text: string };
  goal: { chat: string; goal: Goal | null };
  'chat-wake': Wakes;
  /** Every chat that is not at rest. */
  'chat-stands': Record<string, Standing>;
  /** What a pull request's checks say to the chat that fixes them has changed (git/prs/watch.rs). */
  'pr-changed': string;
  'terminal-output': { project: string; id: number; data: string };
  'terminal-exit': { project: string; id: number; exit_code: number | null };
  'check-result': { project: string };
  /** A queued message started its own turn. */
  'chat-started': { chat: string; turn: number; reply: string; id: string; text: string; permission: TurnPermission; mode?: string | null; level?: string | null;
    /** The app sent it for background work. */ wake?: boolean };
  'queue-changed': null;
  'tray-chats-changed': null;
  /** The mode changed inside a turn (an approved plan). */
  'chat-permission': { chat: string; turn: number; permission: TurnPermission };
  /** The pointer over the native Snap Layouts overlay on our maximize button. */
  'chrome-snap': { hover: boolean; pressed: boolean };
  'context-menu': ContextMenu;
  /** A notification was clicked: show this chat. */
  'open-chat': { chat: string };
  accounts: Accounts;
  'account-limit': LimitOffer;
  'account-continued': { chat: string; turn: number; note: string };
  'permission-rules-changed': { project: string | null };
  'chat-rewound': { chat: string; mode: RewindMode };
  'hook-run': HookRunEvent;
  'schedules-changed': null;
  'harness-run': HarnessRun;
  'local-bridge-changed': LocalBridgeStatus;
}

export interface Bridge {
  invoke<K extends keyof Commands>(cmd: K, args?: Commands[K][0]): Promise<Commands[K][1]>;
  listen<K extends keyof Events>(event: K, handle: (payload: Events[K]) => void): Promise<unknown> | void;
  setTheme(theme: 'light' | 'dark' | null): void;
  /** Text size: WebView2's page zoom, so layout and media queries follow it. */
  setZoom(scale: number): void;
  version(): Promise<string>;
  /** A pasted file: its bytes go to the core as they are (no JSON). */
  paste(name: string, bytes: ArrayBuffer): Promise<Attachment>;
  /** Files dragged over or dropped on the window, with their paths. */
  onDragDrop(handle: (e: DragDrop) => void): void;
  /** This window: our own title bar's buttons and drag. */
  win: WindowControls;
}

export interface WindowControls {
  minimize(): void;
  toggleMaximize(): void;
  close(): void;
  startDragging(): void;
  isMaximized(): Promise<boolean>;
  onResized(handle: () => void): Promise<(() => void) | unknown> | (() => void) | void;
}

interface TauriWindow {
  setTheme(theme: 'light' | 'dark' | null): Promise<void>;
  minimize(): Promise<void>; toggleMaximize(): Promise<void>; close(): Promise<void>; startDragging(): Promise<void>;
  isMaximized(): Promise<boolean>; onResized(handle: () => void): Promise<unknown>;
}

declare global {
  interface Window {
    __TAURI__?: {
      core: { invoke(cmd: string, args?: object | ArrayBuffer, options?: { headers: Record<string, string> }): Promise<unknown> };
      webview: { getCurrentWebview(): { onDragDropEvent(handle: (e: { payload: DragDrop }) => void): Promise<unknown>; setZoom(scale: number): Promise<void> } };
      event: { listen(event: string, handle: (e: { payload: unknown }) => void): Promise<unknown> };
      window: { getCurrentWindow(): TauriWindow };
      app: { getVersion(): Promise<string> };
    };
  }
}

function tauriBridge(t: NonNullable<Window['__TAURI__']>): Bridge {
  return {
    invoke: (cmd, args) => t.core.invoke(cmd, args ?? {}) as never,
    listen: (event, handle) => t.event.listen(event, e => handle(e.payload as never)),
    // The title bar follows the app's theme; null hands it back to Windows.
    setTheme: theme => { t.window.getCurrentWindow().setTheme(theme).catch(() => {}); },
    setZoom: scale => { t.webview.getCurrentWebview().setZoom(scale).catch(() => {}); },
    version: () => t.app.getVersion(),
    paste: (name, bytes) => t.core.invoke('attach_paste', bytes, { headers: { 'x-name': encodeURIComponent(name) } }) as Promise<Attachment>,
    onDragDrop: handle => { void t.webview.getCurrentWebview().onDragDropEvent(e => handle(e.payload)); },
    win: windowControls(t.window.getCurrentWindow()),
  };
}

function windowControls(w: TauriWindow): WindowControls {
  const quiet = (p: Promise<unknown>) => { p.catch(() => {}); };
  return {
    minimize: () => quiet(w.minimize()),
    toggleMaximize: () => quiet(w.toggleMaximize()),
    close: () => quiet(w.close()),
    startDragging: () => quiet(w.startDragging()),
    isMaximized: () => w.isMaximized().catch(() => false),
    onResized: handle => w.onResized(handle).catch(() => {}),
  };
}

/** Set before the app starts: the real core, or (in `npm run dev` without Tauri) the mock. */
export let bridge: Bridge;

export async function connect(): Promise<void> {
  if (window.__TAURI__) bridge = tauriBridge(window.__TAURI__);
  else if (import.meta.env.DEV) bridge = await (await import('./mock')).mockBridge();
  else throw new Error('Progravity must run inside its app window.');
}
