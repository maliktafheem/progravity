// The store against a fake core: sends, permission changes and events stay bound to the turn
// the core acknowledged (ported from the plain-JS UI's test).
import { beforeAll, expect, it } from 'vitest';

const calls = new Map<string, number>();
const pending: Record<string, { resolve: (v: unknown) => void; reject: (e: unknown) => void }> = {};
const listeners = new Map<string, (e: { payload: unknown }) => void>();
// What the fake core has saved: the chats and the messages of chat "c".
let chats = [{ id: 'c', project: 'p', title: 't', updated: 0 }];
let saved: object[] = [];
// While set, state reads wait for it (to finish a refresh late).
let hold: Promise<void> | null = null;
let holdChat: Promise<unknown> | null = null;
let contextTokens = 15_000;
// The relay notice the fake core reports (each state read keeps the value it was taken with).
let relayNotice: 'update' | null = null;
// Saved preferences, as the app's localStorage would keep them.
const disk = new Map([
  ['gos.auto', 'true'], ['gos.theme', '"dark"'], ['progravity.theme', '"light"'],
  ['gos.closedProjects', '["p"]'], ['gos.blocked', 'true'], ['unrelated', 'true'],
  // Notes of a version this app ("0") is not: dropped at start.
  ['progravity.whatsNew', '{"version":"0.7","notes":"old"}'],
]);
(globalThis as { localStorage?: unknown }).localStorage = {
  get length() { return disk.size; },
  key: (i: number) => [...disk.keys()][i] ?? null,
  getItem: (k: string) => disk.get(k) ?? null,
  setItem: (k: string, v: string) => {
    if (k === 'progravity.blocked') throw new Error('storage is full');
    disk.set(k, v);
  },
  removeItem: (k: string) => disk.delete(k),
};
function invoke(name: string): Promise<unknown> {
  calls.set(name, (calls.get(name) ?? 0) + 1);
  if (name === 'usage_get') return Promise.resolve(null);
  if (name === 'chat_search') return Promise.resolve(chats);
  if (name === 'state_get') { const notice = relayNotice; return (hold ?? Promise.resolve()).then(() => ({ projects: [{ id: 'p', name: 'p', path: 'C:\\p' }], chats, connection: 'idle', relay: null, relayNotice: notice, tokenKept: false })); }
  if (name === 'chat_get') return holdChat ?? Promise.resolve({ messages: saved });
  if (name === 'chat_context') return Promise.resolve({ tokens: contextTokens, window: 1_048_576, unseen: 10_000, estimated: false });
  return new Promise((resolve, reject) => { pending[name] = { resolve, reject }; });
}
// The arguments of each command's latest call.
const args = new Map<string, unknown>();
(globalThis as { window?: unknown }).window = {
  __TAURI__: {
    core: { invoke: (n: string, a?: unknown) => { args.set(n, a); return invoke(n); } },
    event: { listen: (n: string, fn: (e: { payload: unknown }) => void) => { listeners.set(n, fn); return Promise.resolve(); } },
    webview: { getCurrentWebview: () => ({ onDragDropEvent: (fn: (e: { payload: unknown }) => void) => { listeners.set('drag-drop', fn); return Promise.resolve(); } }) },
    window: { getCurrentWindow: () => ({ setTheme: () => Promise.resolve() }) },
    app: { getVersion: () => Promise.resolve('0') },
  },
};
const flush = () => new Promise(r => setTimeout(r, 0));
const emit = (n: string, payload: object) => listeners.get(n)!({ payload: { chat: 'c', ...payload } });

let store: typeof import('./store');
beforeAll(async () => {
  await (await import('./tauri')).connect();
  store = await import('./store');
  await store.start();
});

it('clears the connection wait on dispatch while retaining the worker chat', () => {
  const { chat, agents } = store.useApp.getState();
  store.useApp.setState({ chat: 'c', agents: [] });
  try {
    emit('agent', { parent: 'c', agent: { handle: 'agent-1', status: 'queued', waiting: 'Waiting for a free connection.' } });
    expect(store.useApp.getState().agents[0].waiting).toBeTruthy();
    emit('agent', { parent: 'c', agent: { handle: 'agent-1', status: 'running', chat: 'child' } });
    emit('agent', { parent: 'c', agent: { handle: 'agent-1', status: 'done' } });
    expect(store.useApp.getState().agents[0].waiting).toBeUndefined();
    expect(store.useApp.getState().agents[0].chat).toBe('child');
  } finally { store.useApp.setState({ chat, agents }); }
});

it('never opens or loads a project harness in folderless chats', async () => {
  await store.loadHarnessRuns('chats');
  await store.openHarnessStart(null, 'chats');
  expect(calls.get('harness_run_list')).toBeUndefined();
  expect(store.useApp.getState().harnessDialog).toBeNull();
});

it('a state read taken before a relay-info event never brings back its older notice', async () => {
  const { useApp } = store;
  // The core still reports an outdated relay when the read starts; the update finishes before it returns.
  relayNotice = 'update';
  let release!: () => void;
  hold = new Promise(r => { release = r; });
  const reading = store.refresh();
  relayNotice = null;
  listeners.get('relay-info')!({ payload: { relay: null, relayNotice: null, tokenKept: false } });
  release();
  await reading;
  hold = null;
  expect(useApp.getState().relayNotice).toBeNull();
  // A read with no event since it started still applies.
  relayNotice = 'update';
  await store.refresh();
  expect(useApp.getState().relayNotice).toBe('update');
  relayNotice = null;
  await store.refresh();
  expect(useApp.getState().relayNotice).toBeNull();
});

it('migrates old preferences, keeps newer values, and leaves a failed copy to retry', async () => {
  expect(store.useApp.getState()).toMatchObject({ perm: 'auto', theme: 'light' });
  expect(disk.get('progravity.closedProjects')).toBe('["p"]');
  expect(disk.get('progravity.auto')).toBe('true');
  expect([...disk.keys()].filter(k => k.startsWith('gos.'))).toEqual(['gos.blocked']);
  expect(disk.get('unrelated')).toBe('true');
  await store.setPerm('ask');
});

it('binds approvals, mode changes and the end of a reply to the acknowledged turn', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: 'hello' });

  // Whenever the live reply is shown or removed, the thread must already hold the saved messages.
  const seen: string[] = [];
  const stop = useApp.subscribe((s, prev) => {
    if ((s.live == null) !== (prev.live == null)) seen.push(`${s.live ? 'live' : 'done'}:${s.messages.length}:${s.messages.at(-1)?.blocks ? 'reply' : '-'}`);
  });
  const sending = store.send();
  await store.send(); // a second send while the first waits is ignored
  expect(calls.get('chat_send')).toBe(1);
  expect(useApp.getState().sending).toBe(true);
  expect(store.composerActivity(useApp.getState())).toBe('Sending');

  // An event that arrives before chat_send answers is queued, then applied to that turn.
  emit('chat-approval', { turn: 8, ask: { id: 1, kind: 'card', tool: 'write file', args: {} } });
  saved = [{ role: 'user', text: 'hello' }, { role: 'gemini' }];
  pending.chat_send.resolve({ chat: 'c', turn: 8 });
  await sending;
  expect(useApp.getState().live?.ask?.id).toBe(1);
  const state = useApp.getState();
  expect(store.composerActivity(state)).toBeNull();
  const active = { ...state, live: { ...state.live!, ask: undefined } };
  expect(store.composerActivity(active)).toBe('Working');
  const blocks = [{ t: 'p', c: [{ s: 'Partial' }] }];
  emit('chat', { turn: 8, done: false, blocks });
  const heard = useApp.getState().live?.heard;
  emit('chat', { turn: 8, done: false, reconnecting: true });
  expect(useApp.getState().live).toMatchObject({ blocks, heard, reconnecting: true });
  expect(store.composerActivity({ ...active, live: { ...active.live, reconnecting: true } })).toBe('Reconnecting');
  emit('chat', { turn: 8, done: false, reconnecting: false });
  expect(useApp.getState().live).toMatchObject({ blocks, heard, reconnecting: false });
  expect(store.composerActivity({ ...active, chat: 'other' })).toBeNull();
  expect(store.composerActivity({ ...active, running: null })).toBeNull();
  expect(useApp.getState().draft).toBe('');

  await store.send();
  expect(args.get('chat_stop')).toEqual({ turn: 8 });

  // Events of an older turn change nothing.
  emit('chat-approval', { turn: 7, ask: null });
  emit('chat', { turn: 7, done: true });
  expect(useApp.getState().live?.ask?.id).toBe(1);

  // A failed switch keeps the old mode and says why; a second switch waits for the first.
  const switching = store.setPerm('auto');
  await store.setPerm('plan');
  expect(calls.get('chat_set_permission')).toBe(1);
  pending.chat_set_permission.reject('IPC unavailable');
  await switching;
  expect(useApp.getState().perm).toBe('ask');
  expect(useApp.getState().notice).toBe('IPC unavailable');

  saved = [{ role: 'user', text: 'hello' }, { role: 'gemini', blocks: [{ t: 'p', c: [{ s: 'hi' }] }] }];
  emit('chat', { turn: 8, done: true });
  await flush();
  expect(useApp.getState().running).toBe(null);
  expect(useApp.getState().messages).toEqual(saved);
  // The model list was never read (not connected at start); the end of the reply reads it.
  expect(calls.get('models_get')).toBe(1);
  // Never an empty ("interrupted") reply in between: the saved reply replaced the live one in one step.
  expect(seen).toEqual(['live:2:-', 'done:2:reply']);
  stop();
});

it('clears the thread when the open chat is gone', async () => {
  const { useApp } = store;
  useApp.setState({ chat: 'c', messages: [{ role: 'user', text: 'old' }] });
  chats = [];
  await store.refresh();
  expect(useApp.getState().chat).toBe(null);
  expect(useApp.getState().messages).toEqual([]);
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0 }];
});

it('keeps the stable-address setup in the store, never the token', async () => {
  const { useApp } = store;
  const setup = store.setupRelay('secret-token');
  expect(useApp.getState().relayBusy).toBe(true);
  void store.setupRelay('secret-token'); // a second setup while one runs is ignored
  pending.relay_setup.reject('Cloudflare said no');
  await setup;
  expect(calls.get('relay_setup')).toBe(1);
  expect(useApp.getState()).toMatchObject({ relayBusy: false, relayStatus: 'Cloudflare said no' });
  expect(JSON.stringify(useApp.getState())).not.toContain('secret-token');
});

it('starts a new chat in the mode chosen in Settings, never while a reply runs', async () => {
  const { useApp } = store;
  store.setNewChatMode('plan');
  await store.selectChat(null);
  expect(useApp.getState().perm).toBe('plan');
  await store.setPerm('ask');
  useApp.setState({ running: 'c' }); // a reply runs elsewhere: its mode is not changed by opening a new chat
  await store.selectChat(null);
  expect(useApp.getState().perm).toBe('ask');
  useApp.setState({ running: null });
  store.setNewChatMode('last');
  await store.selectChat(null);
  expect(useApp.getState().perm).toBe('ask');
});

it('a send that finishes late never clears the guard of a newer send', async () => {
  const { useApp } = store;
  chats = [...chats, { id: 'c2', project: 'p', title: 'n', updated: 1 }];
  useApp.setState({ project: 'p', chat: null, conn: 'connected', draft: 'one', running: null, turn: null, live: null });
  let release!: () => void;
  hold = new Promise<void>(r => { release = r; });
  const first = store.send();
  pending.chat_send.resolve({ chat: 'c2', turn: 20 });
  await flush(); // the first send now waits in its refresh
  emit('chat', { chat: 'c2', turn: 20, done: true }); // and its reply already ended
  await flush();
  expect(useApp.getState().running).toBe(null);
  useApp.setState({ draft: 'two' });
  const second = store.send();
  expect(useApp.getState().sending).toBe(true);
  hold = null;
  release();
  await first;
  expect(useApp.getState().sending).toBe(true); // still held for the second send
  pending.chat_send.resolve({ chat: 'c2', turn: 21 });
  await second;
  expect(useApp.getState()).toMatchObject({ sending: false, running: 'c2', turn: 21 });
  emit('chat', { chat: 'c2', turn: 21, done: true });
  await flush();
});

it('forgets a model Gemini no longer offers, also in the saved preferences', async () => {
  const { useApp } = store;
  store.pick('mode', 'Gone');
  expect(JSON.parse(disk.get('progravity.mode')!)).toEqual({ mode: 'Gone' });
  useApp.setState({ modes: null, running: null, conn: 'connected' });
  const loading = store.loadModes();
  pending.models_get.resolve({ modes: [{ label: 'Pro', on: true, levels: [] }] });
  await loading;
  expect(useApp.getState().choice).toEqual({});
  expect(JSON.parse(disk.get('progravity.mode')!)).toEqual({});
});

it('keeps the saved model while Gemini shows a model at its usage limit (its name is hidden then)', async () => {
  const { useApp } = store;
  store.pick('mode', '4 Neon');
  useApp.setState({ modes: null, running: null, conn: 'connected' });
  const loading = store.loadModes();
  pending.models_get.resolve({ modes: [{ label: 'Auto', on: true, levels: [] },
    { label: 'Deeper analysis', hint: 'Limit resets 2 Dec, 23:22', limited: 'Limit resets 2 Dec, 23:22', levels: [] }] });
  await loading;
  expect(useApp.getState().choice).toEqual({ mode: '4 Neon' });
  expect(JSON.parse(disk.get('progravity.mode')!)).toEqual({ mode: '4 Neon' });
});

it('attaches dropped files up to ten, sends their ids, and keeps them until a send succeeds', async () => {
  const { useApp } = store;
  const file = (i: number) => ({ id: `f${i}`, name: `n${i}.txt`, size: 1, image: false });
  const drop = (payload: object) => listeners.get('drag-drop')!({ payload });
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: '', running: null, turn: null, live: null, attachments: [], notice: '' });
  drop({ type: 'enter', paths: [] }); // dragged text, not files
  expect(useApp.getState().dragging).toBe(false);
  drop({ type: 'enter', paths: ['C:/a.txt'] });
  expect(useApp.getState().dragging).toBe(true);
  drop({ type: 'leave' });
  expect(useApp.getState().dragging).toBe(false);
  drop({ type: 'drop', paths: ['C:/a.txt'] });
  expect(args.get('attach_add')).toEqual({ paths: ['C:/a.txt'] });
  pending.attach_add.resolve({ files: Array.from({ length: 12 }, (_, i) => file(i)), refused: ['big.zip is larger than Gemini takes (100 MB per file).'] });
  await flush();
  expect(useApp.getState().attachments.map(a => a.id)).toEqual(Array.from({ length: 10 }, (_, i) => `f${i}`));
  expect(args.get('attach_remove')).toEqual({ id: 'f11' }); // the extras are let go again
  expect(useApp.getState().notice).toBe('big.zip is larger than Gemini takes (100 MB per file). Gemini takes up to 10 files per message.');

  // A message of attachments alone can be sent; a failed send keeps them.
  const failing = store.send();
  expect((args.get('chat_send') as { files: string[] }).files).toHaveLength(10);
  pending.chat_send.reject('Gemini is not ready yet (connecting).');
  await failing;
  expect(useApp.getState().notice).toBe('Gemini is not ready yet (connecting).');
  expect(useApp.getState().attachments).toHaveLength(10);
  store.removeAttachment('f0');
  expect(args.get('attach_remove')).toEqual({ id: 'f0' });
  const sent = store.send();
  expect((args.get('chat_send') as { files: string[] }).files).toEqual(Array.from({ length: 9 }, (_, i) => `f${i + 1}`));
  pending.chat_send.resolve({ chat: 'c', turn: 30 });
  await sent;
  expect(useApp.getState().notice).toBe('');
  expect(useApp.getState().attachments).toEqual([]);
  emit('chat', { chat: 'c', turn: 30, done: true });
  await flush();
});

it('waits for paste registration, and keeps attachments when another chat opens (like the draft)', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: 'hello', attachments: [], running: null });
  const f = new File(['x'], 'notes.txt');
  const paste = store.pasteFiles([f]);
  await flush();
  const before = calls.get('chat_send');
  await store.send();
  expect(calls.get('chat_send')).toBe(before);
  await store.newChat();
  pending.attach_paste.resolve({ id: 'late', name: f.name, image: false, size: 1 });
  await paste;
  expect(useApp.getState().attaching).toBe(0);
  expect(useApp.getState().attachments.map(a => a.id)).toEqual(['late']);
  store.removeAttachment('late');
  expect(args.get('attach_remove')).toEqual({ id: 'late' });
});

it('counts overlapping paste and drop results and removes a sent chip whose preview arrived late', async () => {
  const { useApp } = store;
  const entry = (id: string) => ({ id, name: id, size: 1, image: false });
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: 'hello', running: null,
    attachments: Array.from({ length: 9 }, (_, i) => entry(String(i))) });
  const paste = store.pasteFiles([new File(['x'], 'x.txt')]);
  const drop = store.addPaths(['p.png']);
  pending.attach_add.resolve({ files: [{ ...entry('pic'), image: true }], refused: [] });
  await drop;
  await flush();
  pending.attach_paste.resolve(entry('extra'));
  await paste;
  expect(useApp.getState().attachments).toHaveLength(10);
  expect(args.get('attach_remove')).toEqual({ id: 'extra' });
  const sent = store.send();
  pending.attach_read.resolve(new ArrayBuffer(1));
  await flush();
  expect(useApp.getState().attachments.at(-1)?.preview).toMatch(/^blob:/);
  pending.chat_send.resolve({ chat: 'c', turn: 31 });
  await sent;
  expect(useApp.getState().attachments).toEqual([]);
  emit('chat', { turn: 31, done: true });
  await flush();
});

it('keeps newer input events when an older thread read finishes', async () => {
  const input = { queue: [], steering: [], paused: 'Stopped.', request: null };
  let finish!: (value: unknown) => void;
  holdChat = new Promise(resolve => { finish = resolve; });
  const opened = store.selectChat('c');
  emit('chat-input', { input });
  finish({ messages: [], input: null });
  await opened;
  holdChat = null;
  expect(store.useApp.getState().input).toEqual(input);
});

it('steers only the open chat and keeps a newer draft while a queue call finishes', async () => {
  const { useApp } = store;
  useApp.setState({ chat: 'c', running: 'c', turn: 41, draft: 'same text', attachments: [], attaching: 0 });
  const queue = store.sendWhileRunning('queue');
  await store.sendWhileRunning('queue');
  expect(calls.get('chat_queue')).toBe(1);
  expect(args.get('chat_queue')).toEqual({ turn: 41, text: 'same text' });
  // Drafts are kept per chat: the user opens another chat and types the same text there.
  useApp.setState({ chat: 'other' });
  expect(useApp.getState().draft).toBe('');
  useApp.setState({ draft: 'same text' });
  await store.steerQueued('item');
  expect(calls.get('chat_steer') ?? 0).toBe(0);
  pending.chat_queue.resolve('item');
  await queue;
  expect(useApp.getState().draft).toBe('same text');
  useApp.setState({ chat: 'c' });
  // The queued text left chat c's draft although c was not open when the queue call finished.
  expect(useApp.getState().draft).toBe('');
  const move = store.steerQueued('item');
  expect(args.get('chat_steer')).toEqual({ turn: 41, queuedId: 'item' });
  pending.chat_steer.resolve('item');
  await move;
  expect(calls.get('chat_queue_edit') ?? 0).toBe(0);
});

it('sends zero-based answers in question order and accepts a reopened staged request', async () => {
  const { useApp } = store;
  const request = {
    id: 'question', reply: 'reply', config: { permission: 'ask' }, kind: 'question',
    questions: [
      { header: 'One', question: 'Choose one', options: [{ label: 'First' }, { label: 'Second' }] },
      { header: 'Many', question: 'Choose several', options: [{ label: 'First' }, { label: 'Second' }], multiSelect: true },
    ],
  };
  const input = { queue: [], steering: [], paused: null, request };
  const answers = [{ options: [1] }, { options: [0, 1], other: 'also this' }];
  const answer = store.answerQuestion(request.id, answers);
  expect(args.get('chat_answer')).toEqual({ chat: 'c', requestId: request.id, answers });
  emit('chat-input', { input: { ...input, request: { ...request, staged: { result: 'answered' } } } });
  pending.chat_answer.resolve({ delivery: 'card' });
  await answer;
  expect(useApp.getState().input?.request?.staged).toBeTruthy();
  emit('chat-input', { input });
  expect(useApp.getState().input?.request?.id).toBe(request.id);
  expect(useApp.getState().input?.request?.staged).toBeUndefined();
});

it('keeps queued turn and permission events that arrive before the initial send settles', async () => {
  const { useApp } = store;
  useApp.setState({ chat: 'c', running: null, turn: null, draft: 'first', conn: 'connected', perm: 'plan' });
  const send = store.send();
  emit('chat-started', { turn: 43, reply: 'reply', id: 'queued', text: 'next', permission: 'plan' });
  emit('chat-permission', { turn: 43, permission: 'ask' });
  pending.chat_send.resolve({ chat: 'c', turn: 42 });
  await send;
  expect(useApp.getState().turn).toBe(43);
  expect(useApp.getState().perm).toBe('ask');
});

it("refreshes the open chat's context when its conversation grows, and only that chat's", async () => {
  const { useApp } = store;
  await store.selectChat('c');
  await flush();
  expect(useApp.getState().context?.tokens).toBe(15_000);
  contextTokens = 20_000;
  listeners.get('context')!({ payload: { chat: 'other' } });
  await flush();
  expect(useApp.getState().context?.tokens).toBe(15_000);
  emit('context', {});
  await flush();
  expect(useApp.getState().context?.tokens).toBe(20_000);
  await store.selectChat(null);
  expect(useApp.getState().context).toBe(null);
});

it('keeps /compact out of a running turn and remembers a declined usage-limit offer', async () => {
  const { useApp } = store;
  useApp.setState({ chat: 'c', running: 'c', turn: 50, draft: '/compact keep the parser notes', live: { blocks: [], tools: [], status: '', segments: null, started: 0, heard: 0 } });
  const steers = calls.get('chat_steer') ?? 0;
  void store.sendWhileRunning('steer');
  expect(args.get('chat_compact')).toEqual({ chat: 'c', notes: 'keep the parser notes' });
  expect(calls.get('chat_steer') ?? 0).toBe(steers);
  pending.chat_compact.resolve(undefined);
  await flush();
  expect(useApp.getState()).toMatchObject({ draft: '', compactNotes: 'keep the parser notes' });
  emit('account-limit', { turn: 50, fromId: 'a', fromLabel: 'A', toId: 'b', toLabel: 'B', reset: '', automatic: false });
  store.answerLimit(false);
  expect(useApp.getState().live?.offer?.answered).toBe('stop');
  expect(args.get('account_limit_reply')).toEqual({ turn: 50, accept: false });
});

it("keeps each chat's handoff notes run until its own final status", () => {
  const snaps = () => store.useApp.getState().snapshots;
  emit('compact-snapshot', { turn: 60, status: 'running' });
  emit('compact-snapshot', { chat: 'd', turn: 61, status: 'running' });
  expect(snaps()).toEqual({ c: 60, d: 61 });
  emit('compact-snapshot', { turn: 59, status: 'stopped' });
  expect(snaps()).toEqual({ c: 60, d: 61 });
  emit('compact-snapshot', { turn: 60, status: 'saved' });
  emit('compact-snapshot', { chat: 'd', turn: 61, status: 'timed_out' });
  expect(snaps()).toEqual({});
});

it('keeps an update event over an older first read, and shows only the refusals that need words', async () => {
  const { useApp } = store;
  expect(useApp.getState().whatsNew).toBe(null);
  listeners.get('update-status')!({ payload: { state: 'checking' } });
  pending.update_status.resolve({ state: 'idle' });
  await flush();
  expect(useApp.getState().update).toEqual({ state: 'checking' });
  // A second check while one runs is refused with "busy": its status arrives as an event, no note.
  const check = store.checkUpdate();
  pending.update_check.reject('busy');
  await check;
  expect(useApp.getState().updateNote).toBe('');
  // Restart refused while Gemini works: the reason is shown.
  const install = store.installUpdate();
  pending.update_install.reject('busy');
  await install;
  expect(useApp.getState().updateNote).toMatch(/^Wait until Gemini/);
});

it('persists privacy notice acceptance and reports save or data-folder errors', async () => {
  const { useApp } = store;
  useApp.setState({ core: { settings: { hardwareAcceleration: false, privacyAccepted: false }, gpuNow: false }, notice: '' });

  const failAccept = store.acceptPrivacy();
  pending.settings_set.reject('Disk full');
  expect(await failAccept).toBe('Disk full');
  expect(useApp.getState().core?.settings.privacyAccepted).toBe(false);

  const okAccept = store.acceptPrivacy();
  expect(args.get('settings_set')).toEqual({ settings: { hardwareAcceleration: false, privacyAccepted: true } });
  pending.settings_set.resolve(undefined);
  expect(await okAccept).toBe(null);
  expect(useApp.getState().core?.settings.privacyAccepted).toBe(true);

  const openFail = store.openDataFolder();
  pending.data_folder_open.reject('Folder unavailable');
  await openFail;
  expect(useApp.getState().notice).toBe('Folder unavailable');
});

it('offers Undo toast for archive and queue removal, and toggles expanded work density', async () => {
  const { useApp } = store;
  expect(useApp.getState().expandedWork).toBe(false);
  store.toggleExpandedWork();
  expect(useApp.getState().expandedWork).toBe(true);
  expect(disk.get('progravity.expandedWork')).toBe('true');
  store.toggleExpandedWork();
  expect(useApp.getState().expandedWork).toBe(false);

  // Archiving a chat surfaces an Undo toast that unarchives it.
  useApp.setState({ chats: [{ id: 'c', project: 'p', title: 'Alpha', updated: 10 }], chat: 'c', project: 'p' });
  const archiving = store.organizeChat({ archived: true }, 'c');
  pending.chat_archive.resolve({ id: 'c', project: 'p', title: 'Alpha', updated: 10, archived: true });
  await archiving;
  expect(useApp.getState().undoToast?.text).toBe('Archived "Alpha"');
  const undoingArchive = store.runUndoToast();
  expect(args.get('chat_archive')).toEqual({ id: 'c', archived: false });
  pending.chat_archive.resolve({ id: 'c', project: 'p', title: 'Alpha', updated: 10, archived: false });
  await undoingArchive;
  expect(useApp.getState().undoToast).toBe(null);

  // Removing a queued message while idle restores it to the draft on Undo (never auto-sending).
  useApp.setState({
    running: null, turn: null, draft: '',
    input: { queue: [{ id: 'q1', kind: 'message', text: 'Follow up please', config: { permission: 'ask' } }], steering: [], paused: null, request: null },
  });
  const removing = store.editQueued('q1', null, 'c');
  pending.chat_queue_edit.resolve(undefined);
  await removing;
  expect(useApp.getState().undoToast?.text).toBe('Removed queued message');
  await store.runUndoToast();
  expect(useApp.getState().draft).toBe('Follow up please');

  // Removing a queued message with attachments or from another chat does NOT offer a misleading Undo toast.
  useApp.setState({
    running: null, turn: null, draft: '', undoToast: null, chat: 'c',
    input: { queue: [{ id: 'q2', kind: 'message', text: 'Has file', attachment_names: ['a.png'], config: { permission: 'ask' } }], steering: [], paused: null, request: null },
  });
  const removingWithFile = store.editQueued('q2', null, 'c');
  pending.chat_queue_edit.resolve(undefined);
  await removingWithFile;
  expect(useApp.getState().undoToast).toBe(null);

  // Switching projects updates the open chat too so two projects never mix.
  useApp.setState({
    projects: [{ id: 'p', name: 'P', path: 'C:\\p' }, { id: 'p2', name: 'P2', path: 'C:\\p2' }],
    chats: [{ id: 'c', project: 'p', title: 'Alpha', updated: 10 }, { id: 'c2', project: 'p2', title: 'Beta', updated: 20 }],
    project: 'p', chat: 'c',
  });
  await store.switchProject('p2');
  expect(useApp.getState()).toMatchObject({ project: 'p2', chat: 'c2' });

  // Jumping to next waiting chat shows a notice when nothing is waiting.
  useApp.setState({ notice: '', live: null, chats: [{ id: 'c', project: 'p', title: 'Alpha', updated: 10 }] });
  await store.jumpToNextWaiting();
  expect(useApp.getState().notice).toBe('No chats are waiting for you.');
});

it('runs Review my changes in read-only plan mode, advances baseline only on acceptance, and prepares Fix this one out of plan mode', async () => {
  const { useApp } = store;
  useApp.setState({
    project: 'p', chat: 'c', conn: 'disconnected', perm: 'ask', running: null, turn: null, notice: '',
    checkBaselines: { p: { test: 'passed' } },
  });

  // Refuses while disconnected.
  await store.reviewChanges('uncommitted');
  expect(useApp.getState().notice).toBe('Gemini is not connected yet.');

  // Rejected chat_send must NOT advance the saved check baseline.
  useApp.setState({ conn: 'connected', notice: '' });
  const failingReview = store.reviewChanges('uncommitted');
  pending.git_review_bundle.resolve({
    scope: 'uncommitted', branch: 'main', base: null,
    files: [{ path: 'src/a.ts', status: 'M', added: 2, removed: 0, binary: false }],
    diff: '+export const ok = true;', truncated: false, skipped_hidden: 0,
  });
  pending.checks_list.resolve([
    { id: 'k1', name: 'test', program: 'npm', args: ['test'], folder: '.', started_at: 1, ended_at: 2, exit_code: 1, stop_reason: 'exited', state: 'failed', output_bytes: 5 },
  ]);
  await flush();
  pending.chat_send.reject('Queue full');
  await failingReview;
  expect(useApp.getState().checkBaselines.p?.test).toBe('passed');

  // Accepted chat_send runs in plan mode without changing saved perm and advances the baseline.
  const reviewing = store.reviewChanges('uncommitted');
  pending.git_review_bundle.resolve({
    scope: 'uncommitted', branch: 'main', base: null,
    files: [{ path: 'src/a.ts', status: 'M', added: 2, removed: 0, binary: false }],
    diff: '+export const ok = true;', truncated: false, skipped_hidden: 0,
  });
  pending.checks_list.resolve([
    { id: 'k1', name: 'test', program: 'npm', args: ['test'], folder: '.', started_at: 1, ended_at: 2, exit_code: 1, stop_reason: 'exited', state: 'failed', output_bytes: 5 },
  ]);
  await flush();
  const sent = args.get('chat_send') as { permission: string; text: string; chat: string | null };
  expect(sent.permission).toBe('plan');
  expect(sent.chat).toBe(null);
  expect(sent.text).toContain('NEWLY REGRESSED from passed');
  pending.chat_send.resolve({ chat: 'c', turn: 70 });
  await reviewing;
  expect(useApp.getState().checkBaselines.p?.test).toBe('failed');
  expect(useApp.getState().perm).toBe('ask');

  // Fix this one switches out of plan mode to ask first and populates the draft.
  useApp.setState({ running: null, turn: null, perm: 'plan', draft: '' });
  await store.fixFinding({ severity: 'high', file: 'src/a.ts', line: 10, title: 'Bug', detail: 'Details.' });
  expect(useApp.getState().perm).toBe('ask');
  expect(useApp.getState().draft).toContain('`src/a.ts:10`');
});

it('records coreError if settings_get fails so the privacy gate cannot be silently bypassed', async () => {
  const { useApp } = store;
  const load = store.loadCoreSettings();
  pending.settings_get.reject('Settings file locked');
  await load;
  expect(useApp.getState().coreError).toBe('Settings file locked');
  const retry = store.loadCoreSettings();
  pending.settings_get.resolve({ settings: { hardwareAcceleration: false, privacyAccepted: true }, gpuNow: false });
  await retry;
  expect(useApp.getState().coreError).toBe('');
  expect(useApp.getState().core?.settings.privacyAccepted).toBe(true);
});

it('tracks project terminal output, clear, exit, and error states cleanly', async () => {
  const { useApp } = store;
  const opening = store.openTerminal('p', 100, 24, false);
  pending.terminal_open.resolve({ id: 7, project: 'p', running: true, buffer: 'PS> ', dropped_bytes: 0, exit_code: null });
  await opening;
  expect(useApp.getState().terminals.p).toMatchObject({ id: 7, running: true, buffer: 'PS> ' });

  listeners.get('terminal-output')!({ payload: { project: 'p', id: 7, data: 'hello\r\n' } });
  // Stale session output is ignored.
  listeners.get('terminal-output')!({ payload: { project: 'p', id: 99, data: 'stale' } });
  expect(useApp.getState().terminals.p?.buffer).toBe('PS> hello\r\n');

  const clearing = store.clearTerminal('p', 7);
  pending.terminal_clear.resolve(undefined);
  await clearing;
  expect(useApp.getState().terminals.p?.buffer).toBe('');

  listeners.get('terminal-exit')!({ payload: { project: 'p', id: 7, exit_code: 0 } });
  expect(useApp.getState().terminals.p).toMatchObject({ running: false, exit_code: 0 });

  const closing = store.closeTerminal('p', 7);
  pending.terminal_close.resolve(undefined);
  await closing;
  expect(useApp.getState().terminals.p).toBeUndefined();
});

it('forks a chat with a reviewed handoff summary and reports errors', async () => {
  const { useApp } = store;
  const bad = store.forkChat('c', '', null);
  pending.chat_fork.reject('Handoff summary cannot be empty.');
  expect(await bad).toBe('Handoff summary cannot be empty.');

  const ok = store.forkChat('c', 'Reviewed summary', 'Custom fork');
  expect(args.get('chat_fork')).toEqual({ chat: 'c', preamble: 'Reviewed summary', title: 'Custom fork' });
  pending.chat_fork.resolve({ id: 'c-fork', project: 'p', title: 'Custom fork', updated: 100 });
  expect(await ok).toBe(null);
  expect(useApp.getState().chat).toBe('c-fork');
});

it('requires explicit quota confirmation for /imagine and /video and blocks them during running turns', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', running: null, turn: null, notice: '', pendingMediaGen: null });

  // Missing prompt text refuses cleanly.
  useApp.setState({ draft: '/imagine   ' });
  await store.send();
  expect(useApp.getState().pendingMediaGen).toBe(null);
  expect(useApp.getState().notice).toContain('/imagine');

  // Valid /imagine holds for confirmation without calling chat_send yet.
  const beforeCalls = calls.get('chat_send') ?? 0;
  useApp.setState({ draft: '/imagine a watercolor diagram of a cache', notice: '' });
  await store.send();
  expect(useApp.getState().pendingMediaGen).toMatchObject({ kind: 'image', prompt: 'a watercolor diagram of a cache', chat: 'c', project: 'p' });
  expect(calls.get('chat_send') ?? 0).toBe(beforeCalls);

  // Confirming sends the explicit prompt and clears the draft + pending card.
  const confirming = store.confirmMediaGen();
  expect(useApp.getState().pendingMediaGen).toBe(null);
  expect(calls.get('chat_send')).toBe(beforeCalls + 1);
  expect(args.get('chat_send')).toMatchObject({ confirmedMedia: 'image' });
  expect((args.get('chat_send') as { text: string }).text).toContain('Generate an image with generate_image (with a path if the project needs it):\n\na watercolor diagram of a cache');
  pending.chat_send.resolve({ chat: 'c', queued: 'q-img' });
  await confirming;
  expect(useApp.getState().draft).toBe('');

  // During a running turn it asks for confirmation too, and sends nothing until then.
  const sends = calls.get('chat_send');
  useApp.setState({ running: 'c', turn: 88, draft: '/video sunset timelapse', notice: '' });
  await store.sendWhileRunning('queue');
  expect(useApp.getState().pendingMediaGen).toMatchObject({ kind: 'video', prompt: 'sunset timelapse', chat: 'c' });
  expect(calls.get('chat_send')).toBe(sends);
  store.cancelMediaGen();

  // /music asks for generate_music the same way.
  useApp.setState({ running: null, turn: null, sending: false, conn: 'connected', draft: '/Music a calm lo-fi loop', notice: '' });
  await store.send();
  expect(useApp.getState().pendingMediaGen).toMatchObject({ kind: 'music', prompt: 'a calm lo-fi loop' });
  const music = store.confirmMediaGen();
  expect((args.get('chat_send') as { text: string }).text).toContain('Generate music with generate_music (with a path if the project needs it):\n\na calm lo-fi loop');
  pending.chat_send.resolve({ chat: 'c', queued: 'q-music' });
  await music;

  // /deepresearch asks for deep_research the same way; an empty one says what is missing.
  useApp.setState({ running: null, turn: null, sending: false, conn: 'connected', draft: '/deepresearch', notice: '' });
  await store.send();
  expect(useApp.getState().pendingMediaGen).toBe(null);
  expect(useApp.getState().notice).toBe('Say what to research after /deepresearch.');
  useApp.setState({ draft: '/DeepResearch which TOML crate fits', notice: '' });
  await store.send();
  expect(useApp.getState().pendingMediaGen).toMatchObject({ kind: 'research', prompt: 'which TOML crate fits' });
  // The /music send's refresh may have read the connection again meanwhile.
  useApp.setState({ conn: 'connected', sending: false });
  const research = store.confirmMediaGen();
  expect((args.get('chat_send') as { text: string }).text).toBe('Run a deep research with deep_research and save its report as a new Markdown file in the project (a fitting path such as docs/research/<topic>.md):\n\nwhich TOML crate fits');
  pending.chat_send.resolve({ chat: 'c', queued: 'q-research' });
  await research;
  useApp.setState({ running: null, turn: null, draft: '' });
});

it('stages/unstages files and hunks, refreshes open diffs, and commits staged-only when requested', async () => {
  const { useApp } = store;
  useApp.setState({
    project: 'p',
    gitBusy: '',
    gitSuggest: 'Fallback',
    panelDiff: { path: 'src/a.ts', scope: 'unstaged', text: '@@ -1 +1 @@\n-a\n+b\n', truncated: false },
  });

  const stageHunk = store.gitStageHunk('src/a.ts', '--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-a\n+b\n');
  expect(args.get('git_stage_hunk')).toEqual({
    project: 'p',
    path: 'src/a.ts',
    patch: '--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-a\n+b\n',
  });
  pending.git_stage_hunk.resolve(null);
  await flush();
  // When all hunks are staged, refreshed unstaged diff is empty and closes panelDiff cleanly.
  pending.git_diff.resolve({ text: '', truncated: false });
  expect(await stageHunk).toBe(true);
  expect(useApp.getState().panelDiff).toBeNull();
  expect(useApp.getState().gitBusy).toBe('');

  const unstage = store.gitUnstageFile('src/a.ts');
  expect(args.get('git_unstage_file')).toEqual({ project: 'p', path: 'src/a.ts' });
  pending.git_unstage_file.resolve(null);
  expect(await unstage).toBe(true);

  const commitStaged = store.gitCommit('Only staged', false, true);
  expect(args.get('git_commit')).toEqual({ project: 'p', message: 'Only staged', stagedOnly: true });
  pending.git_commit.resolve({ sha: 'abc123', summary: 'Only staged' });
  expect(await commitStaged).toBe(true);
});

it('opens Goal setup via /goal, starts a budgeted goal turn, and pauses if user stops the turn', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', running: null, turn: null, draft: '/goal Fix lint warnings', goals: {}, goalSetup: null });
  await store.send();
  expect(useApp.getState().goalSetup).toEqual({ objective: 'Fix lint warnings' });
  expect(useApp.getState().draft).toBe('');

  const starting = store.startGoal({ objective: 'Fix lint warnings', maxTurns: 3, requiredCheck: null });
  expect((args.get('chat_send') as { text: string }).text).toContain('Goal mode (turn 1 of 3)');
  pending.chat_send.resolve({ chat: 'c', turn: 91 });
  await starting;
  expect(useApp.getState().goals.c?.status).toBe('active');
  expect(useApp.getState().goals.c?.turnsUsed).toBe(1);

  // Stopping the running turn pauses the active goal immediately.
  useApp.setState({ running: 'c', turn: 91 });
  await store.send();
  expect(useApp.getState().goals.c?.status).toBe('paused');
  expect(useApp.getState().goals.c?.pauseReason).toContain('stopped');

  // A new goal in the same chat replaces the earlier one instead of looking superseded.
  useApp.setState({ running: null, turn: null, chat: 'c' });
  const again = store.startGoal({ objective: 'Fix the docs', maxTurns: 2, requiredCheck: null });
  pending.chat_send.resolve({ chat: 'c', turn: 92 });
  await again;
  expect(useApp.getState().goals.c).toMatchObject({ objective: 'Fix the docs', status: 'active', turnsUsed: 1 });
  useApp.setState({ running: null, turn: null, chat: null, archived: [{ ...chats[0], id: 'c', project: 'p', archived: true }] });
  const denied = store.deleteChat('c');
  pending.chat_delete.reject('busy');
  await denied;
  expect(useApp.getState().goals.c).toBeDefined();
  const removing = store.removeProject('p');
  pending.project_remove.resolve(null);
  await removing;
  expect(useApp.getState().goals.c).toBeUndefined();
  expect(useApp.getState().archived).toEqual([]);
});

it('creates, routes workspace calls for, hands off, and removes per-chat Git worktrees', async () => {
  const { useApp } = store;
  const wt = {
    root: 'C:\\Users\\dev\\.progravity\\worktrees\\p\\wt1',
    path: 'C:\\Users\\dev\\.progravity\\worktrees\\p\\wt1',
    branch: 'feat/wt-test',
    base: '1234567890abcdef1234567890abcdef12345678',
  };
  useApp.setState({
    project: 'p',
    chat: 'c',
    projects: [{ id: 'p', name: 'Proj', path: 'C:\\code\\proj' }],
    chats: [
      { id: 'c', project: 'p', title: 'Main chat', updated: 1 },
      { id: 'wt1', project: 'p', title: 'Worktree: feat/wt-test', updated: 2, worktree: wt },
    ],
    worktreeDialog: { mode: 'create', project: 'p' },
    worktreeBusy: false,
  });

  // Regular chat does not attach `chat` to Git/files calls.
  expect(store.activeWorktreeChat()).toBeUndefined();
  const regGit = store.loadGit();
  expect(args.get('git_status')).toEqual({ project: 'p' });
  pending.git_status?.resolve({ repo: true, branch: 'main', ahead: 0, behind: 0, base: null, uncommitted: [], staged: [], unstaged: [] });
  await regGit;

  // Selecting the worktree chat routes git_status, git_stage_file, files_list, and terminal_open with chat: 'wt1'.
  await store.selectChat('wt1');
  expect(store.activeWorktreeChat()).toBe('wt1');
  expect(args.get('git_status')).toEqual({ project: 'p', chat: 'wt1' });

  const stage = store.gitStageFile('src/a.ts');
  expect(args.get('git_stage_file')).toEqual({ project: 'p', chat: 'wt1', path: 'src/a.ts' });
  pending.git_stage_file.resolve(null);
  expect(await stage).toBe(true);

  const list = store.listDir('src');
  expect(args.get('files_list')).toEqual({ project: 'p', chat: 'wt1', dir: 'src' });
  pending.files_list?.resolve({ entries: [], truncated: false });
  await list;

  const term = store.openTerminal('p', 100, 20, false, 'wt1');
  expect(args.get('terminal_open')).toEqual({ project: 'p', chat: 'wt1', cols: 100, rows: 20, restart: false });
  pending.terminal_open?.resolve({ id: 9, project: 'p', running: true, buffer: '', dropped_bytes: 0, exit_code: null });
  await term;

  // Create trims inputs and closes the dialog on success.
  const creating = store.createWorktreeChat('p', '  feat/wt-test  ', '  ');
  expect(args.get('git_worktree_create')).toEqual({ project: 'p', branch: 'feat/wt-test' });
  pending.git_worktree_create.resolve({ id: 'wt1', project: 'p', title: 'Worktree: feat/wt-test', updated: 3, worktree: wt });
  const created = await creating;
  expect(created.chat?.id).toBe('wt1');
  expect(useApp.getState().worktreeDialog).toBeNull();
  expect(useApp.getState().worktreeBusy).toBe(false);

  // Handoff forwards mode/remove and displays the returned summary.
  store.openWorktreeHandoff('wt1');
  const handing = store.handoffWorktree('wt1', 'merge', true);
  expect(args.get('git_worktree_handoff')).toEqual({ chat: 'wt1', mode: 'merge', remove: true });
  pending.git_worktree_handoff.resolve({ mode: 'merge', branch: 'feat/wt-test', removed: true, summary: 'Merged cleanly.' });
  const handed = await handing;
  expect(handed.result?.removed).toBe(true);
  expect(useApp.getState().notice).toBe('Merged cleanly.');

  // Removal failure surfaces error without closing dialog so user can confirm force removal.
  store.openWorktreeHandoff('wt1');
  const failing = store.removeWorktree('wt1', false);
  expect(args.get('git_worktree_remove')).toEqual({ chat: 'wt1', force: false });
  pending.git_worktree_remove.reject('The worktree has unmerged commits.');
  const failed = await failing;
  expect(failed).toEqual({ ok: false, error: 'The worktree has unmerged commits.' });
  expect(useApp.getState().worktreeDialog).toEqual({ mode: 'handoff', chat: 'wt1' });
  expect(useApp.getState().worktreeBusy).toBe(false);
});

it('guards Git mutations, terminal opens, media confirmation, queue edits, goals, and worktree review against workspace/race bugs', async () => {
  const { useApp } = store;
  const wt = { root: 'C:\\code\\proj', path: 'C:\\Users\\me\\.progravity\\worktrees\\p\\wt1', branch: 'feat/wt', base: 'abc123' };
  useApp.setState({
    project: 'p',
    chat: 'c',
    conn: 'connected',
    perm: 'ask',
    sending: false,
    switching: false,
    running: null,
    turn: null,
    draft: '',
    notice: '',
    projects: [{ id: 'p', name: 'Proj', path: 'C:\\code\\proj' }],
    chats: [
      { id: 'c', project: 'p', title: 'Main', updated: 1 },
      { id: 'wt1', project: 'p', title: 'Worktree', updated: 2, worktree: wt },
    ],
    git: { repo: true, branch: 'main', ahead: 0, behind: 0, base: null, uncommitted: [{ path: 'a.ts', status: 'M', added: 1, removed: 0, binary: false }], staged: [], unstaged: [] },
    gitSuggest: 'old msg',
    terminals: { p: { id: 1, project: 'p', chat: null, running: true, buffer: 'main$', dropped_bytes: 0, exit_code: null } },
  });

  // Switching to worktree clears stale Git state immediately and rejects stale-target commits.
  const switching = store.selectChat('wt1');
  expect(useApp.getState().git).toBeNull();
  expect(useApp.getState().gitSuggest).toBe('');
  expect(await store.gitCommit('msg', false, false, { project: 'p', chat: undefined })).toBe(false);
  pending.git_status?.resolve({ repo: true, branch: 'feat/wt', ahead: 0, behind: 0, base: null, uncommitted: [], staged: [], unstaged: [] });
  await switching;

  // Switching terminal workspace immediately clears the old checkout's session so input cannot hit the previous worktree.
  const termOpen = store.openTerminal('p', 100, 20, false, 'wt1');
  expect(useApp.getState().terminals.p).toBeUndefined();
  pending.terminal_open?.resolve({ id: 2, project: 'p', chat: 'wt1', running: true, buffer: 'wt$', dropped_bytes: 0, exit_code: null });
  await termOpen;
  expect(useApp.getState().terminals.p?.chat).toBe('wt1');

  // Media confirmation stays bound to its original chat/project and never stops a running turn or wipes a new draft.
  useApp.setState({ chat: 'c', draft: '/imagine a blue robot', running: null, turn: null });
  await store.send();
  expect(useApp.getState().pendingMediaGen).toMatchObject({ kind: 'image', prompt: 'a blue robot', chat: 'c', project: 'p', rawDraft: '/imagine a blue robot' });
  useApp.setState({ chat: 'wt1', running: 'wt1', turn: 77, draft: 'new draft in wt1' });
  const stopsBefore = calls.get('chat_stop') ?? 0;
  const confirm = store.confirmMediaGen();
  expect(args.get('chat_send')).toMatchObject({ chat: 'c', project: 'p', files: [] });
  pending.chat_send.resolve({ chat: 'c', queued: 'q-media' });
  await confirm;
  expect(calls.get('chat_stop') ?? 0).toBe(stopsBefore);
  expect(useApp.getState().draft).toBe('new draft in wt1');

  // Queue editing blocks reserved /imagine and /video bypass attempts.
  const editsBefore = calls.get('chat_queue_edit') ?? 0;
  await store.editQueued('q1', '/imagine bypass', 'c');
  await store.editQueued('q1', '/video bypass', 'c');
  expect(calls.get('chat_queue_edit') ?? 0).toBe(editsBefore);

  // Pausing a goal cancels its unclaimed backend queued prompt.
  useApp.setState({
    goals: {
      c: {
        id: 'g1', chat: 'c', project: 'p', objective: 'Test', maxTurns: 3, requiredCheck: null, perm: 'ask',
        pendingQueueId: 'q-goal-1', activeTurn: null, expectedReplyId: null, activeTurnStartedAt: null,
        status: 'active', turnsUsed: 1, startedAt: 1, updatedAt: 1, pauseReason: null, completionSummary: null, history: [],
      },
    },
  });
  store.pauseGoal('c');
  expect(args.get('chat_queue_edit')).toEqual({ chat: 'c', id: 'q-goal-1', text: null });
  expect(useApp.getState().goals.c?.pendingQueueId).toBeNull();
  expect(useApp.getState().goals.c?.status).toBe('paused');

  // Review inside a worktree routes chat_send into the worktree chat (not chat: null).
  await flush();
  useApp.setState({
    project: 'p',
    chat: 'wt1',
    conn: 'connected',
    chats: [
      { id: 'c', project: 'p', title: 'Main', updated: 1 },
      { id: 'wt1', project: 'p', title: 'Worktree', updated: 2, worktree: wt },
    ],
    running: null,
    turn: null,
    reviewBusy: false,
    sending: false,
  });
  const review = store.reviewChanges('uncommitted');
  pending.git_review_bundle?.resolve({ scope: 'uncommitted', branch: 'feat/wt', base: 'main', files: [{ path: 'a.ts', status: 'M', added: 1, removed: 0, binary: false }], diff: '+x', truncated: false, skipped_hidden: 0 });
  pending.checks_list?.resolve([]);
  await flush();
  expect(args.get('chat_send')).toMatchObject({ chat: 'wt1', project: 'p', permission: 'plan' });
  pending.chat_send.resolve({ chat: 'wt1', turn: 88, reply: 'r88' });
  await review;
});

it('attaches, opens, and removes read-only context folders on a project and reports errors', async () => {
  const { useApp } = store;
  useApp.setState({
    project: 'p',
    projects: [{ id: 'p', name: 'Proj', path: 'C:\\code\\proj', context_folders: [] }],
    notice: '',
  });

  const adding = store.addContextFolder('p', 'C:\\code\\shared-ui');
  expect(args.get('project_context_folder_add')).toEqual({ project: 'p', path: 'C:\\code\\shared-ui' });
  pending.project_context_folder_add.resolve({
    id: 'p',
    name: 'Proj',
    path: 'C:\\code\\proj',
    context_folders: [{ id: 'cf1', name: 'shared-ui', path: 'C:\\code\\shared-ui' }],
  });
  await adding;
  expect(useApp.getState().projects[0].context_folders).toEqual([{ id: 'cf1', name: 'shared-ui', path: 'C:\\code\\shared-ui' }]);

  const opening = store.openContextFolder('p', 'cf1');
  expect(args.get('project_context_folder_open')).toEqual({ project: 'p', id: 'cf1' });
  pending.project_context_folder_open.resolve(undefined);
  await opening;

  const failing = store.addContextFolder('p', 'C:\\code\\proj\\sub');
  pending.project_context_folder_add.reject('Choose a context folder outside the project and its parent folders.');
  await failing;
  expect(useApp.getState().notice).toContain('outside the project');

  const removing = store.removeContextFolder('p', 'cf1');
  expect(args.get('project_context_folder_remove')).toEqual({ project: 'p', id: 'cf1' });
  pending.project_context_folder_remove.resolve({
    id: 'p',
    name: 'Proj',
    path: 'C:\\code\\proj',
    context_folders: [],
  });
  await removing;
  expect(useApp.getState().projects[0].context_folders).toEqual([]);
});

it('handles permission rules, /rewind, inline ! shell commands, hooks, MCP refresh, schedules, and local bridge', async () => {
  const { useApp } = store;
  useApp.setState({
    project: 'p', chat: 'c', conn: 'disconnected', running: null, turn: null, notice: '', draft: '',
    bangBusy: false, pendingBangs: [], rewindDialog: null, hookRuns: {},
    projects: [{ id: 'p', name: 'Proj', path: 'C:\\code\\proj' }],
    chats: [{ id: 'c', project: 'p', title: 'Main', updated: 1 }],
  });

  // Permission rules add/error/remove.
  const badRule = store.addPermissionRule('project', 'allow', 'tool', 'screenshot', 'p');
  pending.permission_rule_add.reject('Invalid permission rule pattern.');
  expect(await badRule).toBe('Invalid permission rule pattern.');

  const okRule = store.addPermissionRule('project', 'allow', 'command', 'cargo test', 'p');
  expect(args.get('permission_rule_add')).toEqual({ scope: 'project', project: 'p', effect: 'allow', kind: 'command', pattern: 'cargo test' });
  pending.permission_rule_add.resolve({ global: [], project: [{ id: 'r1', effect: 'allow', kind: 'command', pattern: 'cargo test' }] });
  expect(await okRule).toBeNull();
  expect(useApp.getState().permissionRules?.project).toHaveLength(1);

  // /rewind opens the rewind dialog and clears the draft.
  useApp.setState({ draft: '/rewind' });
  await store.send();
  expect(useApp.getState().rewindDialog).toBe('c');
  expect(useApp.getState().draft).toBe('');
  store.closeRewindDialog();

  // Inline ! shell command works even when Gemini is disconnected (no chat_send) and empty ! refuses cleanly.
  const sendsBefore = calls.get('chat_send') ?? 0;
  useApp.setState({ draft: '!   ', notice: '' });
  await store.send();
  expect(useApp.getState().notice).toContain('Type a shell command after !');

  useApp.setState({ draft: '!git status', notice: '' });
  const runningBang = store.send();
  expect(args.get('chat_bang_run')).toEqual({ chat: 'c', project: 'p', command: 'git status' });
  pending.chat_bang_run.resolve({
    chat: 'c',
    entry: { id: 'b1', command: 'git status', exit_code: 0, output: 'clean\n', truncated: false, duration_ms: 20, time: 1, included: true },
  });
  await runningBang;
  expect(calls.get('chat_send') ?? 0).toBe(sendsBefore);
  expect(useApp.getState().draft).toBe('');

  const toggling = store.toggleBangEntry('b1', false);
  expect(args.get('chat_bang_toggle')).toEqual({ chat: 'c', id: 'b1', included: false });
  pending.chat_bang_toggle.resolve([{ id: 'b1', command: 'git status', exit_code: 0, output: 'clean\n', truncated: false, duration_ms: 20, time: 1, included: false }]);
  await toggling;
  expect(useApp.getState().pendingBangs[0]?.included).toBe(false);

  // hook-run event caps to latest 20 per chat.
  for (let i = 0; i < 25; i++) {
    listeners.get('hook-run')!({
      payload: { chat: 'c', event: 'PostToolUse', tool: 'edit_file', command_label: `h${i}`, status: 'ok', duration_ms: 5, output_preview: '' },
    });
  }
  expect(useApp.getState().hookRuns.c).toHaveLength(20);
  expect(useApp.getState().hookRuns.c[0]?.command_label).toBe('h5');

  // Local Agent Bridge updates both via IPC and live event.
  const enableBridge = store.setLocalBridge(true, false);
  expect(args.get('local_bridge_set')).toEqual({ enabled: true, allowFullAccess: false });
  pending.local_bridge_set.resolve({ enabled: true, allow_full_access: false, running: true, pipe_name: '\\\\.\\pipe\\test', connected_clients: 0 });
  expect(await enableBridge).toBeNull();
  expect(useApp.getState().bridgeStatus?.running).toBe(true);
  listeners.get('local-bridge-changed')!({ payload: { enabled: true, allow_full_access: false, running: true, pipe_name: '\\\\.\\pipe\\test', connected_clients: 2 } });
  expect(useApp.getState().bridgeStatus?.connected_clients).toBe(2);
});

it('moves a queued message with the place the core expects, and shows a refusal', async () => {
  const { useApp } = store;
  const up = store.moveQueued('a', 'A2', { chat: 'b', id: 'B1' });
  expect(args.get('chat_queue_move')).toEqual({ chat: 'a', id: 'A2', before: { chat: 'b', id: 'B1' } });
  pending.chat_queue_move.resolve(undefined);
  expect(await up).toBe(true);
  const end = store.moveQueued('a', 'A1', null);
  expect(args.get('chat_queue_move')).toEqual({ chat: 'a', id: 'A1', before: null });
  pending.chat_queue_move.reject('A steering message goes with the turn it was sent to, so it cannot be moved.');
  expect(await end).toBe(false);
  expect(useApp.getState().notice).toBe('A steering message goes with the turn it was sent to, so it cannot be moved.');
});

it('never allocates inline empty arrays or objects inside useApp(useShallow(...)) selectors', () => {
  const sources = import.meta.glob('./*.tsx', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;
  const offenders: string[] = [];
  for (const [name, src] of Object.entries(sources)) {
    const re = /useApp\(\s*useShallow\([\s\S]*?\)\s*\)/g;
    let m: RegExpExecArray | null;
    while ((m = re.exec(src))) {
      const block = m[0];
      if (/(\?\?\s*\[\]|:\s*\[\]|\?\?\s*\{\}|:\s*\{\})/.test(block)) {
        offenders.push(`${name}: ${block.slice(0, 120).replace(/\s+/g, ' ')}`);
      }
    }
  }
  expect(Object.keys(sources).length).toBeGreaterThan(10);
  expect(offenders).toEqual([]);
});

it('a message held until Gemini connects goes out only while it is the same message in the same chat', async () => {
  const { useApp } = store;
  const before = calls.get('chat_send') ?? 0;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connecting', draft: 'first', sending: false, running: null, turn: null, switching: false, attaching: 0, notice: '' });
  await store.send();
  expect(useApp.getState().pendingSend).toEqual({ chat: 'c', project: 'p', text: 'first', override: false });
  // Edited before Gemini was ready: the edited draft is not sent in its place.
  useApp.setState({ draft: 'edited' });
  listeners.get('connection')!({ payload: 'connected' });
  expect(calls.get('chat_send') ?? 0).toBe(before);
  expect(useApp.getState().pendingSend).toBeNull();
  expect(useApp.getState().notice).toContain('was not sent');
  // Another chat opened meanwhile: nothing goes out either.
  useApp.setState({ conn: 'connecting', draft: 'first' });
  await store.send();
  useApp.setState({ chat: 'other' });
  listeners.get('connection')!({ payload: 'connected' });
  expect(calls.get('chat_send') ?? 0).toBe(before);
  // Unchanged: it goes out once connected.
  useApp.setState({ conn: 'connecting', chat: 'c', draft: 'first' });
  await store.send();
  listeners.get('connection')!({ payload: 'connected' });
  expect(calls.get('chat_send')).toBe(before + 1);
  expect(args.get('chat_send')).toMatchObject({ chat: 'c', text: 'first' });
  pending.chat_send.reject('stopped for the test');
  await flush();
  expect(useApp.getState().sending).toBe(false);
});

it('a send that starts after the user left its chat never empties the chat they opened', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: 'hello', sending: false, running: null, turn: null, pendingSend: null });
  const sending = store.send();
  await flush();
  // The user opens another chat while the send waits; its read is still on its way.
  let answer!: (v: unknown) => void;
  holdChat = new Promise(r => { answer = r; });
  const opening = store.selectChat('d');
  holdChat = null;
  pending.chat_send.resolve({ chat: 'c', turn: 31 });
  await sending;
  answer({ messages: [{ role: 'user', text: 'in d' }] });
  await opening;
  expect(useApp.getState().chat).toBe('d');
  expect(useApp.getState().messages).toEqual([{ role: 'user', text: 'in d' }]);
});

it('a deep_research step that finishes after its turn is updated in place', () => {
  const { useApp } = store;
  const running = { name: 'deep_research', ok: true, summary: 'Research started', research: { id: 'r1', state: 'running' as const } };
  const other = { name: 'read_file', ok: true, args: { path: 'a.md' } };
  useApp.setState({ chat: 'c', live: null, messages: [{ role: 'user', text: 'research it' }, { role: 'gemini', id: 'm1', tools: [other, running] }] });
  const done = { ...running, summary: 'Report saved, 3 sources', saved: 'docs/r.md', research: { id: 'r1', state: 'done' as const } };
  emit('chat-tool-updated', { reply: 'm1', tool: done });
  expect(useApp.getState().messages[1].tools).toEqual([other, done]);
  // Another chat's step, or one without a job, changes nothing here.
  emit('chat-tool-updated', { chat: 'd', reply: 'm1', tool: { ...done, summary: 'other chat' } });
  emit('chat-tool-updated', { reply: 'm1', tool: { name: 'deep_research', ok: false } });
  expect(useApp.getState().messages[1].tools).toEqual([other, done]);
});

it('the open chat moved to another project takes the view with it; another chat does not', async () => {
  const { useApp } = store;
  useApp.setState({ chat: 'c', project: 'chats' });
  listeners.get('chat-organized')!({ payload: { id: 'x', project: 'p', title: 't', updated: 0 } });
  expect(useApp.getState().project).toBe('chats');
  listeners.get('chat-organized')!({ payload: { id: 'c', project: 'p', title: 't', updated: 0 } });
  expect(useApp.getState().project).toBe('p');
  await flush();
});

it('keeps send errors in their own chat and retains global warnings', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: 'hello', running: null, turn: null, live: null, sending: false, switching: false, attaching: 0, attachments: [] });
  const attempt = store.send();
  pending.chat_send.reject('Settle the uncertain delivery before sending another message in this chat.');
  await attempt;
  expect(useApp.getState().notice).toContain('uncertain delivery');
  await store.newChat();
  expect(useApp.getState().notice).toBe('');
  store.showNotice('Could not save settings.');
  await store.selectChat('c');
  expect(useApp.getState().notice).toBe('Could not save settings.');
  store.showNotice('');
});
