// The store against a fake core: sends, permission changes and events stay bound to the turn
// the core acknowledged (ported from the plain-JS UI's test).
import { beforeAll, expect, it } from 'vitest';
import type { Perm } from './tauri';

const calls = new Map<string, number>();
const pending: Record<string, { resolve: (v: unknown) => void; reject: (e: unknown) => void }> = {};
const listeners = new Map<string, (e: { payload: unknown }) => void>();
// What the fake core has saved: the chats and the messages of chat "c".
let chats: { id: string; project: string; title: string; updated: number; interrupted?: boolean; permission?: Perm }[] = [{ id: 'c', project: 'p', title: 't', updated: 0 }];
let saved: object[] = [];
// While set, state reads wait for it (to finish a refresh late).
let hold: Promise<void> | null = null;
let runningNow: { chat: string; turn: number } | null = null;
let openAsks: unknown[] = [];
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
  if (name === 'state_get') { const notice = relayNotice; return (hold ?? Promise.resolve()).then(() => ({ projects: [{ id: 'p', name: 'p', path: 'C:\\p' }], chats, connection: 'idle', relay: null, relayNotice: notice, tokenKept: false, running: runningNow })); }
  if (name === 'chat_get') return holdChat ?? Promise.resolve({ messages: saved, asks: openAsks });
  if (name === 'chat_context') return Promise.resolve({ tokens: contextTokens, window: 1_048_576, unseen: 10_000, estimated: false });
  if (name === 'chat_choose_permission') {
    const { chat, permission } = args.get(name) as { chat: string; permission: Perm };
    if (choiceFails) return Promise.reject('Chats could not be saved.');
    chats = chats.map(c => (c.id === chat ? { ...c, permission } : c));
    return Promise.resolve(chats.find(c => c.id === chat));
  }
  return new Promise((resolve, reject) => { pending[name] = { resolve, reject }; });
}
let choiceFails = false;
/** The mode the message box shows. */
const box = () => store.boxPerm(store.useApp.getState());
/** The mode the core and the list on screen have for a chat. */
const kept = (id: string) => [chats.find(c => c.id === id)?.permission, store.useApp.getState().chats.find(c => c.id === id)?.permission];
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

it('shows what happened to a data file while the app was still starting', async () => {
  // Asked once, after the subscription, so nothing falls between the two.
  expect(calls.get('store_notices')).toBe(1);
  expect(listeners.has('store-error')).toBe(true);
  pending.store_notices.resolve(['Your chats were restored.', 'Your settings too.']);
  await flush();
  expect(store.useApp.getState().notice).toBe('Your chats were restored. Your settings too.');
  store.showNotice('');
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
  expect(store.useApp.getState()).toMatchObject({ theme: 'light' });
  expect(store.startPerm(store.useApp.getState())).toBe('ask'); // the old Auto switch never starts a new chat in Auto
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

  // An event that arrives before chat_send answers is queued, then applied to that turn.
  emit('chat-approval', { turn: 8, ask: { id: 1, kind: 'card', tool: 'write file', args: {} } });
  saved = [{ role: 'user', text: 'hello' }, { role: 'gemini' }];
  pending.chat_send.resolve({ chat: 'c', turn: 8 });
  await sending;
  expect(useApp.getState().live?.ask?.id).toBe(1);
  const blocks = [{ t: 'p', c: [{ s: 'Partial' }] }];
  emit('chat', { turn: 8, done: false, blocks });
  const heard = useApp.getState().live?.heard;
  emit('chat', { turn: 8, done: false, reconnecting: true });
  expect(useApp.getState().live).toMatchObject({ blocks, heard, reconnecting: true });
  emit('chat', { turn: 8, done: false, reconnecting: false });
  expect(useApp.getState().live).toMatchObject({ blocks, heard, reconnecting: false });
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
  expect(box()).toBe('ask');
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

it('starts a new chat in the mode chosen in Settings, also while a reply runs in another chat', async () => {
  const { useApp } = store;
  store.setNewChatMode('plan');
  await store.selectChat(null);
  expect(box()).toBe('plan');
  await store.setPerm('ask');
  expect(box()).toBe('ask');
  const switches = calls.get('chat_set_permission') ?? 0;
  useApp.setState({ running: 'c', turn: 9, turnPerm: 'auto' });
  await store.selectChat(null);
  expect(box()).toBe('plan');
  // The reply running elsewhere keeps its own mode.
  expect(calls.get('chat_set_permission') ?? 0).toBe(switches);
  expect(useApp.getState().turnPerm).toBe('auto');
  useApp.setState({ running: null, turn: null, turnPerm: null });
  // Choosing another start mode shows at once in a new chat whose mode was not picked.
  store.setNewChatMode('accept_edits');
  expect(box()).toBe('accept_edits');
  store.setNewChatMode('last');
});

it('"Last used" is the last mode below Auto that was picked or sent in, never Auto or Full access', async () => {
  const { useApp } = store;
  const had = chats;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0, permission: 'plan' }, { id: 'c2', project: 'p', title: 'n', updated: 1, permission: 'accept_edits' }];
  await store.refresh();
  await store.selectChat(null);
  await store.setPerm('ask');
  for (const loose of ['auto', 'full_access'] as const) {
    await store.setPerm(loose);
    expect(box()).toBe(loose); // picked for this new chat
    await store.selectChat('c');
    await store.selectChat(null);
    expect(box()).toBe('ask'); // the next one starts careful again
    expect(disk.get('progravity.perm')).toBe('"ask"');
  }
  // Working in a chat uses its mode, though nothing was picked there today; opening one does not.
  await store.selectChat('c2');
  await store.selectChat(null);
  expect(box()).toBe('ask');
  await store.selectChat('c2');
  useApp.setState({ conn: 'connected', draft: 'go on' });
  const sending = store.send();
  await flush();
  expect(args.get('chat_send')).toMatchObject({ chat: 'c2', permission: 'accept_edits' });
  pending.chat_send.resolve({ chat: 'c2', queued: 'q' });
  await sending;
  await store.selectChat(null);
  expect(box()).toBe('accept_edits');
  await store.setPerm('ask');
  useApp.setState({ conn: 'idle' });
  chats = had;
  await store.refresh();
});

it('keeps a mode for each chat: a pick changes the open one only and is saved with it', async () => {
  const { useApp } = store;
  const had = chats;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0, permission: 'plan' }, { id: 'c2', project: 'p', title: 'n', updated: 1, permission: 'full_access' },
    { id: 'c3', project: 'p', title: 'fresh worktree', updated: 2 }];
  await store.refresh();
  await store.selectChat('c2');
  expect(box()).toBe('full_access');
  await store.selectChat('c');
  expect(box()).toBe('plan'); // the other chat's Full access stays there
  await store.setPerm('auto');
  expect(args.get('chat_choose_permission')).toEqual({ chat: 'c', permission: 'auto' });
  expect([box(), kept('c'), kept('c2')]).toEqual(['auto', ['auto', 'auto'], ['full_access', 'full_access']]);
  // A chat without a message or a choice yet starts like a new chat.
  await store.selectChat('c3');
  expect(box()).toBe(store.startPerm(useApp.getState()));
  // A choice that cannot be saved goes back, and says so.
  await store.selectChat('c');
  choiceFails = true;
  await store.setPerm('full_access');
  choiceFails = false;
  expect([box(), useApp.getState().notice]).toEqual(['auto', 'Chats could not be saved.']);
  store.showNotice('');
  chats = had;
  await store.refresh();
});

it('a new chat keeps the mode picked for it, and nothing of it stays behind for the next', async () => {
  const { useApp } = store;
  const had = chats;
  await store.selectChat(null);
  await store.setPerm('ask');
  await store.setPerm('auto');
  useApp.setState({ project: 'p', conn: 'connected', draft: 'first' });
  const sending = store.send();
  await flush();
  expect(args.get('chat_send')).toMatchObject({ chat: null, permission: 'auto' });
  chats = [...chats, { id: 'fresh', project: 'p', title: 'first', updated: 5, permission: 'auto' }];
  pending.chat_send.resolve({ chat: 'fresh', queued: 'q' });
  await sending;
  expect([useApp.getState().chat, box()]).toEqual(['fresh', 'auto']);
  await flush();
  expect(box()).toBe('auto');
  // The chat is gone (deleted elsewhere): the new chat in its place is careful.
  chats = had;
  await store.refresh();
  expect([useApp.getState().chat, box()]).toEqual([null, 'ask']);
  useApp.setState({ conn: 'idle' });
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

it('keeps the saved model and the menu when the model list cannot be read or comes back empty', async () => {
  const { useApp } = store;
  const chosen = { mode: '4 Neon', level: 'High' };
  store.pick('mode', chosen.mode); store.pick('level', chosen.level);
  const kept = () => { expect(useApp.getState().choice).toEqual(chosen); expect(JSON.parse(disk.get('progravity.mode')!)).toEqual(chosen); };
  const answer = async (reply: (p: typeof pending[string]) => void) => { reply(pending.models_get); await flush(); };
  useApp.setState({ modes: null, modesFailed: false, running: null, conn: 'connected' });
  store.modelMenuOpened();
  await answer(p => p.resolve({ modes: [] }));
  kept();
  expect(useApp.getState()).toMatchObject({ modes: null, modesFailed: true });
  // Opened again: read again. A good list then stays through a failed read.
  store.modelMenuOpened();
  expect(useApp.getState().modesFailed).toBe(false);
  const menu = { modes: [{ label: '4 Neon', on: true, levels: [{ label: 'High' }] }, { label: 'Fast', levels: [], limited: 'Limit resets 18:40' }] };
  await answer(p => p.resolve(menu));
  expect(useApp.getState()).toMatchObject({ modes: menu, modesFailed: false });
  const reads = calls.get('models_get')!;
  store.modelMenuOpened(); // a model was at its limit: it may have reset
  expect(calls.get('models_get')).toBe(reads + 1);
  await answer(p => p.reject("Gemini's model list could not be read."));
  kept();
  expect(useApp.getState()).toMatchObject({ modes: menu, modesFailed: true });
  // A list with nothing to renew is not read again.
  useApp.setState({ modes: { modes: [menu.modes[0]] }, modesFailed: false });
  store.modelMenuOpened();
  expect(calls.get('models_get')).toBe(reads + 1);
});

it('pauses a goal whose waiting message is removed from the queue', async () => {
  const { useApp } = store;
  const goal = { id: 'g', chat: 'c', project: 'p', objective: 'x', maxTurns: 5, status: 'active', turnsUsed: 1, history: [], pendingQueueId: 'q7' };
  useApp.setState({ goals: { c: goal } as never });
  emit('chat-withdrawn', { id: 'q6' }); // another message of the chat
  expect(useApp.getState().goals.c.status).toBe('active');
  emit('chat-withdrawn', { id: 'q7' });
  expect(useApp.getState().goals.c).toMatchObject({ status: 'paused', pendingQueueId: null, pauseReason: 'Paused because its next message was removed from the queue.' });
  store.dismissGoal('c');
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

it('keeps newer input and check events when an older thread read finishes', async () => {
  const input = { queue: [], steering: [], paused: 'Stopped.', request: null };
  let finish!: (value: unknown) => void;
  holdChat = new Promise(resolve => { finish = resolve; });
  const opened = store.selectChat('c');
  emit('chat-input', { input });
  const check = { name: 'test', state: 'refused', why: 'Project input changed: package.json', fingerprint: 'shown' };
  emit('chat-check', { reply: 'reply', check });
  finish({ messages: [{ id: 'reply', role: 'gemini', auto_check: { name: 'test', state: 'running' } }], input: null });
  await opened;
  holdChat = null;
  expect(store.useApp.getState().input).toEqual(input);
  expect(store.useApp.getState().messages[0].auto_check).toEqual(check);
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
  useApp.setState({ chat: 'c', running: null, turn: null, draft: '', conn: 'connected' });
  await store.setPerm('plan');
  useApp.setState({ draft: 'first' });
  const send = store.send();
  emit('chat-started', { turn: 43, reply: 'reply', id: 'queued', text: 'next', permission: 'plan' });
  emit('chat-permission', { turn: 43, permission: 'ask' });
  pending.chat_send.resolve({ chat: 'c', turn: 42 });
  await send;
  expect(useApp.getState()).toMatchObject({ turn: 43, turnPerm: 'ask' });
  expect(box()).toBe('ask');
});

it('a turn that starts by itself never changes or saves the mode of the message box', async () => {
  const { useApp } = store;
  const had = chats;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0, permission: 'plan' }, { id: 'b', project: 'p', title: 'b', updated: 1, permission: 'plan' }];
  useApp.setState({ chat: 'b', chats, running: null, turn: null, turnPerm: null, live: null, draft: '', notice: '' });
  await store.setPerm('ask');
  // A schedule in another chat starts in Auto.
  emit('chat-started', { chat: 'c', turn: 44, reply: 'r', id: 'q', text: 'nightly', permission: 'auto' });
  expect(useApp.getState()).toMatchObject({ running: 'c', turn: 44, turnPerm: 'auto' });
  expect([box(), kept('b'), kept('c')]).toEqual(['ask', ['ask', 'ask'], ['plan', 'plan']]);
  expect(disk.get('progravity.perm')).toBe('"ask"');

  // A mode chosen here is this chat's: the reply in the other chat is not touched.
  const switches = calls.get('chat_set_permission') ?? 0;
  await store.setPerm('full_access');
  expect(calls.get('chat_set_permission') ?? 0).toBe(switches);
  expect(useApp.getState()).toMatchObject({ turnPerm: 'auto' });
  expect(useApp.getState().live?.note).toBeUndefined();
  expect(box()).toBe('full_access');
  await store.setPerm('ask');
  // Nor does a plan approved over there change this message box: it is that chat's.
  emit('chat-permission', { chat: 'c', turn: 44, permission: 'accept_edits' });
  expect(useApp.getState().turnPerm).toBe('accept_edits');
  expect([box(), kept('c')[1]]).toEqual(['ask', 'accept_edits']);

  // In the chat where it runs, the mode in force shows, and choosing one changes that reply and the chat.
  emit('chat-started', { chat: 'c', turn: 44, reply: 'r', id: 'q', text: 'nightly', permission: 'auto' });
  useApp.setState({ chat: 'c' });
  await flush();
  expect(box()).toBe('auto');
  const lowering = store.setPerm('ask');
  expect(args.get('chat_set_permission')).toEqual({ turn: 44, permission: 'ask' });
  pending.chat_set_permission.resolve(undefined);
  await lowering;
  expect(useApp.getState().turnPerm).toBe('ask');
  expect([box(), kept('c')[1]]).toEqual(['ask', 'ask']);
  expect(useApp.getState().live?.note).toBe('Ask first is on for the rest of this reply.');

  // A switch that lands after a new chat was opened is the first chat's, not the new one's.
  const late = store.setPerm('auto');
  store.setNewChatMode('plan');
  await store.selectChat(null);
  pending.chat_set_permission.resolve(undefined);
  await late;
  expect(useApp.getState()).toMatchObject({ chat: null, turnPerm: 'auto' });
  expect([box(), kept('c')[1]]).toEqual(['plan', 'auto']);
  store.setNewChatMode('last');
  // A reply that ended meanwhile: the choice is the chat's all the same.
  useApp.setState({ chat: 'c' });
  const ended = store.setPerm('ask');
  pending.chat_set_permission.reject('That reply has already finished.');
  await ended;
  expect(kept('c')).toEqual(['ask', 'ask']);
  emit('chat', { chat: 'c', turn: 44, done: true });
  await flush();
  expect(useApp.getState().turnPerm).toBe(null);
  expect(box()).toBe('ask');
  chats = had;
  await store.refresh();
});

it('a plan approved after its reply ended moves its chat to the approved mode', async () => {
  const { useApp } = store;
  useApp.setState({ chat: 'c', running: null, turn: null, turnPerm: null, live: null });
  await store.setPerm('plan');
  const decide = store.decidePlan('plan-1', 'auto', null);
  pending.chat_plan_decide.resolve({ delivery: 'queued' });
  await decide;
  expect(box()).toBe('auto');
  // Given to the reply that still runs, it counts once the core says so (chat-permission).
  await store.setPerm('plan');
  const card = store.decidePlan('plan-2', 'auto', null);
  pending.chat_plan_decide.resolve({ delivery: 'card' });
  await card;
  expect(box()).toBe('plan');
  await store.setPerm('ask');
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

it('expands a saved command sent while Gemini works, and keeps /rewind for after the turn', async () => {
  const { useApp } = store;
  const before = useApp.getState();
  useApp.setState({ chat: 'c', project: 'p', running: 'c', turn: 40, draft: '/review the parser', attachments: [], attaching: 0, comments: [], notice: '',
    prompts: [{ name: 'review', description: 'Review', scope: 'builtin' }] });
  const steers = calls.get('chat_steer') ?? 0;
  const sent = store.sendWhileRunning('steer');
  expect(args.get('prompts_expand')).toEqual({ name: 'review', args: 'the parser', project: 'p' });
  expect(calls.get('chat_steer') ?? 0).toBe(steers);
  pending.prompts_expand.resolve('Review this: the parser');
  await flush();
  expect(args.get('chat_steer')).toEqual({ turn: 40, text: 'Review this: the parser' });
  pending.chat_steer.resolve('item');
  await sent;
  expect(useApp.getState().draft).toBe('');
  useApp.setState({ draft: '/rewind' });
  await store.sendWhileRunning('steer');
  expect(calls.get('chat_steer')).toBe(steers + 1);
  expect(useApp.getState().notice).toBe('You can go back to an earlier point once Gemini has finished this reply.');
  expect(useApp.getState().draft).toBe('/rewind');
  useApp.setState({ draft: '!npm test' });
  await store.sendWhileRunning('steer');
  expect(calls.get('chat_steer'), 'never to Gemini as text').toBe(steers + 1);
  expect(args.get('chat_bang_run')).toMatchObject({ command: 'npm test' });
  const loads = calls.get('chat_get') ?? 0;
  pending.chat_bang_run.resolve({ chat: useApp.getState().chat, entry: { id: 'b0', command: 'npm test', exit_code: 1, output: 'one fails', truncated: false, duration_ms: 20, time: 1, included: true, later: true } });
  await flush();
  expect(calls.get('chat_get') ?? 0, 'the messages of the running reply stay as they are').toBe(loads);
  expect(useApp.getState()).toMatchObject({ draft: '', bangBusy: false, pendingBangs: [{ id: 'b0', later: true }] });
  useApp.setState({ pendingBangs: [] });
  useApp.setState({ ...before, draft: '', notice: '' });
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
  await flush();
  pending.settings_set.reject('Disk full');
  expect(await failAccept).toBe('Disk full');
  expect(useApp.getState().core?.settings.privacyAccepted).toBe(false);

  const okAccept = store.acceptPrivacy();
  await flush();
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
    project: 'p', chat: 'c', conn: 'disconnected', running: null, turn: null, notice: '',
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

  // Accepted chat_send runs in plan mode without leaving its chat in it, and advances the baseline.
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
  useApp.setState({ running: null, turn: null });
  expect(box()).toBe('ask');

  // Fix this one switches out of plan mode to ask first and populates the draft.
  useApp.setState({ draft: '' });
  await store.setPerm('plan');
  await store.fixFinding({ severity: 'high', file: 'src/a.ts', line: 10, title: 'Bug', detail: 'Details.' });
  expect(box()).toBe('ask');
  expect(useApp.getState().draft).toContain('`src/a.ts:10`');

  // It goes after what was already typed, once.
  useApp.setState({ draft: 'Half a message' });
  const finding = { severity: 'high' as const, file: 'src/a.ts', line: 10, title: 'Bug', detail: 'Details.' };
  await store.fixFinding(finding);
  await store.fixFinding(finding);
  expect(useApp.getState().draft).toMatch(/^Half a message\n\n/);
  expect(useApp.getState().draft.split('`src/a.ts:10`')).toHaveLength(2);

  // Fix all puts every finding into one message, in the order of the review.
  useApp.setState({ draft: '' });
  await store.fixFindings([finding, { severity: 'low', file: 'src/b.ts', line: 3, title: 'Typo', detail: 'Wrong word.' }]);
  const all = useApp.getState().draft;
  expect(all.indexOf('`src/a.ts:10`')).toBeGreaterThan(-1);
  expect(all.indexOf('`src/b.ts:3`')).toBeGreaterThan(all.indexOf('`src/a.ts:10`'));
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

it('saves two quick settings changes one after the other, both kept, and takes back one that failed', async () => {
  const { useApp } = store;
  const now = () => useApp.getState().core!.settings;
  useApp.setState({ core: { settings: { hardwareAcceleration: false, keepAwake: false, closeToTray: true }, gpuNow: false }, notice: '' });
  void store.setKeepAwake(true);
  void store.setCloseToTray(false);
  // Shown at once, so a second click on a switch turns it back.
  expect(now()).toMatchObject({ keepAwake: true, closeToTray: false });
  await flush();
  const first = calls.get('settings_set');
  pending.settings_set.resolve(null);
  await flush();
  expect(calls.get('settings_set')).toBe(first! + 1);
  expect(args.get('settings_set')).toMatchObject({ settings: { keepAwake: true, closeToTray: false } });
  pending.settings_set.reject('The settings file could not be written.');
  await flush();
  expect(now()).toMatchObject({ keepAwake: true, closeToTray: true });
  expect(useApp.getState().notice).toBe('The settings file could not be written.');
  // The privacy step counts only once it is saved.
  const accepting = store.acceptPrivacy();
  await flush();
  expect(now().privacyAccepted).toBeUndefined();
  pending.settings_set.resolve(null);
  expect(await accepting).toBeNull();
  expect(now().privacyAccepted).toBe(true);
  useApp.setState({ core: null, notice: '' });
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

it('keeps what the shell printed before the answer that opened it, once', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', terminals: {} });
  const out = (id: number, data: string) => listeners.get('terminal-output')!({ payload: { project: 'p', id, data } });
  const open = async (id: number, buffer: string, during: () => void) => {
    const opening = store.openTerminal('p', 100, 24, true);
    await flush();
    during();
    pending.terminal_open.resolve({ id, project: 'p', running: true, buffer, dropped_bytes: 0, exit_code: null });
    await opening;
    return useApp.getState().terminals.p;
  };
  expect((await open(11, '', () => { out(11, 'Power'); out(11, 'Shell\r\nPS> '); }))?.buffer).toBe('PowerShell\r\nPS> ');
  // The state may hold some of it already.
  expect((await open(12, 'PowerShell\r\n', () => { out(12, 'Shell\r\n'); out(12, 'PS> '); }))?.buffer).toBe('PowerShell\r\nPS> ');
  // Another session's output is not this one's; an end that came early counts.
  const ended = await open(13, 'PS> ', () => { out(12, 'old'); listeners.get('terminal-exit')!({ payload: { project: 'p', id: 13, exit_code: 1 } }); });
  expect(ended).toMatchObject({ buffer: 'PS> ', running: false, exit_code: 1 });
  useApp.setState({ terminals: {} });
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
  expect(useApp.getState().goalSetup).toEqual({ chat: 'c', project: 'p', objective: 'Fix lint warnings' });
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
  pending.project_remove.resolve([]);
  await removing;
  expect(useApp.getState().goals.c).toBeUndefined();
  expect(useApp.getState().archived).toEqual([]);
});

it('a goal starts only with the check that its form showed', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', running: null, turn: null, goals: {}, goalSetup: { chat: 'c', project: 'p', objective: 'Fix it', requiredCheck: 'test' } });
  args.delete('chat_send');
  const spec = { objective: 'Fix it', maxTurns: 3, requiredCheck: 'test', reviewed: 'shown' };
  const refused = store.startGoal(spec);
  expect(args.get('goal_check_allow')).toEqual({ project: 'p', chat: 'c', name: 'test', fingerprint: 'shown' });
  pending.goal_check_allow.reject('The action changed again. Review it in Settings, Actions.');
  await refused;
  expect(args.has('chat_send')).toBe(false);
  expect(useApp.getState()).toMatchObject({ goals: {}, goalSetup: { requiredCheck: 'test' }, notice: expect.stringContaining('changed again') });
  const accepted = store.startGoal(spec);
  pending.goal_check_allow.resolve(undefined);
  await flush();
  expect(args.has('chat_send')).toBe(true);
  pending.chat_send.resolve({ chat: 'c', turn: 93 });
  await accepted;
  expect(useApp.getState().goals.c).toMatchObject({ requiredCheck: 'test', appChecks: true, status: 'active' });
});

it('a goal\'s next step waits for the chat\'s subagents, a goal the user starts or resumes does not', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', running: null, turn: null, sending: false, goals: {}, goalSetup: null });
  const starting = store.startGoal({ objective: 'Fix lint warnings', maxTurns: 3, requiredCheck: null });
  expect(args.get('chat_send')).not.toHaveProperty('afterAgents');
  pending.chat_send.resolve({ chat: 'c', turn: 95, reply: 'g95' });
  await starting;
  const before = saved;
  saved = [{ role: 'user', text: 'x' }, { role: 'gemini', id: 'g95', blocks: [{ t: 'p', c: [{ s: 'Two subagents are on it.' }] }], receipt: { mode: 'ask', input_sha256: 'a', delivery: 'delivered', attempts: [] } }] as never;
  // The mock core answers every read with "idle".
  const connected = useApp.subscribe(s => { if (s.conn !== 'connected') useApp.setState({ conn: 'connected' }); });
  emit('chat', { turn: 95, done: true });
  for (let i = 0; i < 20 && !(args.get('chat_send') as { text: string }).text.includes('turn 2 of 3'); i++) await flush();
  connected();
  expect(args.get('chat_send')).toMatchObject({ chat: 'c', afterAgents: true });
  pending.chat_send.resolve({ chat: 'c', queued: 'q2' });
  await flush();
  saved = before;
  store.dismissGoal('c');
  useApp.setState({ running: null, turn: null, live: null, goals: {} });
});

it('a goal that could not start keeps its form, the message and the earlier goal', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', running: null, turn: null, sending: false, draft: 'Fix every lint warning', goals: {}, goalSetup: null, notice: '' });
  const first = store.startGoal({ objective: 'An earlier goal', maxTurns: 2, requiredCheck: null });
  pending.chat_send.resolve({ chat: 'c', turn: 93, reply: 'r93' });
  await first;
  emit('chat', { turn: 93, done: true });
  await flush();
  store.pauseGoal('c');
  useApp.setState({ conn: 'connected' }); // the refresh after a reply reads the fake core's
  store.openGoalSetup('Fix every lint warning');
  store.editGoalSetup({ objective: 'Fix every lint warning in src' });
  const refused = store.startGoal({ objective: 'Fix every lint warning in src', maxTurns: 3, requiredCheck: null });
  pending.chat_send.reject('The queue is full.');
  await refused;
  expect(useApp.getState().notice).toBe('The queue is full.');
  expect(useApp.getState().goalSetup?.objective).toBe('Fix every lint warning in src');
  expect(useApp.getState().draft).toBe('Fix every lint warning');
  expect(useApp.getState().goals.c).toMatchObject({ objective: 'An earlier goal', status: 'paused' });

  const accepted = store.startGoal({ objective: 'Fix every lint warning in src', maxTurns: 3, requiredCheck: null });
  pending.chat_send.resolve({ chat: 'c', turn: 94, reply: 'r94' });
  await accepted;
  expect(useApp.getState().goalSetup).toBeNull();
  // The message the form was opened with became the goal; anything else typed meanwhile would stay.
  expect(useApp.getState().draft).toBe('');
  expect(useApp.getState().goals.c).toMatchObject({ objective: 'Fix every lint warning in src', status: 'active' });
  useApp.setState({ running: null, turn: null, live: null, goals: {} });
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
  const enableBridge = store.setLocalBridge({ enabled: true, allowFullAccess: false });
  expect(args.get('local_bridge_set')).toEqual({ enabled: true, allowFullAccess: false });
  pending.local_bridge_set.resolve({ enabled: true, allow_full_access: false, running: true, pipe_name: '\\\\.\\pipe\\test', connected_clients: 0, ask_here: false, program: null });
  expect(await enableBridge).toBeNull();
  expect(useApp.getState().bridgeStatus?.running).toBe(true);
  listeners.get('local-bridge-changed')!({ payload: { enabled: true, allow_full_access: false, running: true, pipe_name: '\\\\.\\pipe\\test', connected_clients: 2, ask_here: false, program: null } });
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

it('a message held until Gemini connects goes to its own chat, and only as it was when it was held', async () => {
  const { useApp } = store;
  const had = chats;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0 }, { id: 'other', project: 'p', title: 'Other', updated: 0 }];
  const before = calls.get('chat_send') ?? 0;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connecting', draft: 'first', sending: false, running: null, turn: null, switching: false, attaching: 0, notice: '' });
  await store.send();
  expect(useApp.getState().held).toMatchObject([{ chat: 'c', project: 'p', text: 'first', draft: true }]);
  // Edited before Gemini was ready: the edited draft is not sent in its place.
  useApp.setState({ draft: 'edited' });
  listeners.get('connection')!({ payload: 'connected' });
  await flush();
  expect(calls.get('chat_send') ?? 0).toBe(before);
  expect(useApp.getState().held).toEqual([]);
  expect(useApp.getState().notice).toContain('was not sent');
  // Unchanged: it goes out once connected, to the chat it was written in, whatever chat is open by then.
  useApp.setState({ conn: 'connecting', draft: 'first', notice: '' });
  await store.setPerm('auto');
  await store.send();
  // It goes in the mode its own chat has by then, not in the open one's.
  await store.setPerm('plan');
  useApp.setState({ chat: 'other', draft: 'for the other chat' });
  await store.setPerm('auto');
  listeners.get('connection')!({ payload: 'connected' });
  await flush();
  expect(calls.get('chat_send')).toBe(before + 1);
  expect(args.get('chat_send')).toMatchObject({ chat: 'c', text: 'first', permission: 'plan' });
  pending.chat_send.resolve({ chat: 'c', queued: 'q-held' });
  await flush();
  expect(useApp.getState()).toMatchObject({ sending: false, chat: 'other', draft: 'for the other chat', held: [], notice: '' });
  useApp.setState({ chat: 'c' });
  expect(useApp.getState().draft).toBe('');
  await store.setPerm('ask');
  chats = had;
});

it('Resume on two interrupted chats before Gemini is connected resumes both', async () => {
  const { useApp } = store;
  const had = chats;
  chats = [{ id: 'c', project: 'p', title: 'One', updated: 2, interrupted: true }, { id: 'c2', project: 'p', title: 'Two', updated: 1, interrupted: true }];
  useApp.setState({ project: 'p', chat: 'c', conn: 'connecting', draft: 'half a thought', chats, sending: false, running: null, turn: null, live: null, held: [] });
  const sends = calls.get('chat_send') ?? 0;
  for (const id of ['c', 'c2']) { expect(await store.openInterrupted(id)).toBe(true); store.resumeChat(id); }
  // Neither counts as resumed until its message was accepted.
  expect(useApp.getState().chats.map(c => c.interrupted)).toEqual([true, true]);
  expect(useApp.getState().held.map(h => h.chat)).toEqual(['c', 'c2']);
  // The user makes the first one stricter before Gemini is there.
  useApp.setState(s => ({ chats: s.chats.map(c => (c.id === 'c' ? { ...c, permission: 'plan' as const } : c)) }));
  listeners.get('connection')!({ payload: 'connected' });
  await flush();
  expect(calls.get('chat_send')).toBe(sends + 1);
  expect(args.get('chat_send')).toMatchObject({ chat: 'c', text: 'Continue where you stopped.', permission: 'plan' });
  chats = chats.map(c => ({ ...c, interrupted: c.id !== 'c' }));
  pending.chat_send.resolve({ chat: 'c', turn: 95, reply: 'r95' });
  await flush();
  // The first runs; the second goes out next and waits in the core's queue.
  expect(calls.get('chat_send')).toBe(sends + 2);
  expect(args.get('chat_send')).toMatchObject({ chat: 'c2', text: 'Continue where you stopped.' });
  expect(useApp.getState().chats.map(c => !!c.interrupted)).toEqual([false, true]);
  chats = chats.map(c => ({ ...c, interrupted: false }));
  pending.chat_send.resolve({ chat: 'c2', queued: 'q2' });
  await flush();
  expect(useApp.getState().chats.some(c => c.interrupted)).toBe(false);
  // The draft of the first chat was not touched.
  useApp.setState({ chat: 'c' });
  expect(useApp.getState().draft).toBe('half a thought');
  chats = had;
  useApp.setState({ draft: '', running: null, turn: null, live: null, sending: false });
});

it('a send that starts after the user left its chat never empties the chat they opened', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'c', conn: 'connected', draft: 'hello', sending: false, running: null, turn: null, held: [] });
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

it('opens the chat of a notification that came before the chats were read, and says why a chat did not open', async () => {
  const { useApp } = store;
  const before = chats;
  chats = [...before, { id: 'late', project: 'p', title: 'Late', updated: 1 }];
  useApp.setState({ view: 'settings', chat: 'c', project: 'p', chats: before, archived: null, running: null, turn: null, live: null, notice: '' });
  emit('open-chat', { chat: 'late' });
  await flush(); await flush();
  expect(useApp.getState().chat).toBe('late');
  expect(useApp.getState().view).toBe('chat');
  // One that is gone is left alone.
  emit('open-chat', { chat: 'gone' });
  await flush(); await flush();
  expect(useApp.getState().chat).toBe('late');
  holdChat = Promise.reject('That chat no longer exists.');
  await store.selectChat('c');
  holdChat = null;
  expect(useApp.getState().chat).toBeNull();
  expect(useApp.getState().notice).toBe('That chat no longer exists.');
  chats = before;
  await store.refresh();
  useApp.setState({ notice: '' });
});

it('takes up a reply that already runs after the window was reloaded, but not one that ended', async () => {
  const { useApp } = store;
  const step = { name: 'read_file', ok: true, args: { path: 'a.ts' } };
  const reply = { role: 'gemini', id: 'g', time: 5, tools: [step] };
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0 }];
  saved = [{ role: 'user', text: 'Go' }, reply];
  useApp.setState({ project: 'p', chat: 'c', chats, running: null, turn: null, live: null, sending: false, messages: [] });
  emit('chat', { turn: 5000, done: false, blocks: [], status: 'Thinking' });
  // What comes while the chat is read is not lost.
  emit('chat-tool', { turn: 5000, tool: { name: 'grep_search', ok: true } });
  await flush();
  expect(useApp.getState()).toMatchObject({ running: 'c', turn: 5000 });
  expect(useApp.getState().live?.tools.map(t => t.name)).toEqual(['read_file', 'grep_search']);
  const stopped = store.send();
  expect(args.get('chat_stop')).toEqual({ turn: 5000 });
  await stopped;
  saved = [{ role: 'user', text: 'Go' }, { ...reply, done: 9 }];
  emit('chat', { turn: 5000, done: true });
  await flush(); await flush();
  expect(useApp.getState().running).toBeNull();
  // A late piece of the ended turn, a subagent's own chat, and a reply that is over: none runs here.
  emit('chat', { turn: 5000, done: false, blocks: [] });
  emit('chat', { chat: 'worker', turn: 5001, done: false, blocks: [] });
  emit('chat', { turn: 5002, done: false, blocks: [] });
  await flush();
  expect(useApp.getState().running).toBeNull();
  saved = [];
});

it('shows the approval a running reply waits for after the window was reloaded', async () => {
  const { useApp } = store;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0 }];
  saved = [{ role: 'user', text: 'Go' }, { role: 'gemini', id: 'g', time: 5, blocks: [{ t: 'p', c: [{ s: 'So far' }] }] }];
  openAsks = [{ chat: 'c', turn: 5500, ask: { id: 3, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test' }, left_ms: 60_000 } }];
  useApp.setState({ project: 'p', chat: 'c', chats, running: null, turn: null, live: null, sending: false, messages: [], asks: {} });
  // Nothing comes from a reply that waits: the state itself says that one runs.
  runningNow = { chat: 'c', turn: 5500 };
  await store.refresh(); await flush(); await flush();
  expect(useApp.getState()).toMatchObject({ running: 'c', turn: 5500, asks: {}, live: { ask: { id: 3, tool: 'exec_command' }, blocks: [{ t: 'p' }] } });
  // A message on its way brings its own turn.
  runningNow = { chat: 'c', turn: 5501 };
  useApp.setState({ running: null, turn: null, live: null, draft: 'Next', conn: 'connected' });
  const sent = store.send();
  await store.refresh(); await flush();
  expect(useApp.getState().live).toBeNull();
  runningNow = null; openAsks = [];
  pending.chat_send.resolve({ chat: 'c', turn: 5501, reply: 'r' });
  await sent; await flush();
  expect(useApp.getState().turn).toBe(5501);
  saved = [];
  useApp.setState({ running: null, turn: null, live: null });
});

it('text typed while the first message of a new chat goes out stays in the message box', async () => {
  const { useApp } = store;
  for (const answer of [{ chat: 'fresh1', turn: 6001, reply: 'r' }, { chat: 'fresh2', queued: 'q' }]) {
    useApp.setState({ project: 'p', chat: null, conn: 'connected', running: null, turn: null, live: null, sending: false, draft: 'First message', attachments: [], comments: [] });
    const sent = store.send();
    useApp.setState({ draft: 'And then this' });
    chats = [{ id: answer.chat, project: 'p', title: 't', updated: 0 }];
    pending.chat_send.resolve(answer);
    await sent; await flush();
    expect(useApp.getState().chat).toBe(answer.chat);
    expect(useApp.getState().draft).toBe('And then this');
    // The next new chat starts empty.
    useApp.setState({ running: null, turn: null, live: null });
    await store.selectChat(null);
    expect(useApp.getState().draft).toBe('');
  }
});

it('a goal being set up stays with the chat it was opened in', () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: 'a', draft: '' });
  store.openGoalSetup('Make the tests pass');
  expect(store.goalCard(useApp.getState())?.objective).toBe('Make the tests pass');
  useApp.setState({ chat: 'b' });
  expect(store.goalCard(useApp.getState())).toBeNull();
  useApp.setState({ chat: 'a' });
  expect(store.goalCard(useApp.getState())?.objective).toBe('Make the tests pass');
  store.cancelGoalSetup();
});

it('a goal does not go back to the looser mode after the user made the chat stricter', async () => {
  const { useApp } = store;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0, permission: 'full_access' }];
  useApp.setState({ project: 'p', chat: 'c', chats, archived: [], conn: 'connected', running: null, turn: null, live: null, sending: false, switching: false, goals: {}, goalSetup: null });
  const connected = useApp.subscribe(s => { if (s.conn !== 'connected') useApp.setState({ conn: 'connected' }); });
  const starting = store.startGoal({ objective: 'Fix lint warnings', maxTurns: 5, requiredCheck: null });
  expect(args.get('chat_send')).toMatchObject({ permission: 'full_access' });
  pending.chat_send.resolve({ chat: 'c', turn: 6001, reply: 'h1' });
  await starting;
  // While the first reply works, the user takes Full access away.
  const switching = store.setPerm('ask');
  pending.chat_set_permission.resolve(null);
  await switching;
  chats = chats.map(c => ({ ...c, permission: 'ask' as const })); // as the core saved it
  expect(box()).toBe('ask');
  const before = saved;
  saved = [{ role: 'user', text: 'x' }, { role: 'gemini', id: 'h1', blocks: [{ t: 'p', c: [{ s: 'GOAL_CONTINUE: the rest' }] }], receipt: { mode: 'ask', input_sha256: 'a', delivery: 'delivered', attempts: [] } }] as never;
  emit('chat', { turn: 6001, done: true });
  for (let i = 0; i < 30 && !(args.get('chat_send') as { text: string }).text.includes('turn 2 of 5'); i++) await flush();
  const next = args.get('chat_send') as { text: string; permission: Perm };
  pending.chat_send.resolve({ chat: 'c', turn: 6002, reply: 'h2' });
  await flush(); await flush();
  const shown = box();
  connected();
  saved = before;
  store.dismissGoal('c');
  useApp.setState({ running: null, turn: null, turnPerm: null, live: null, goals: {} });
  expect(next.text).toContain('turn 2 of 5');
  expect([next.permission, shown]).toEqual(['ask', 'ask']);
});

it('many changes to the list of chats read it again a few times, not twice for each', async () => {
  const { useApp } = store;
  chats = [{ id: 'c', project: 'p', title: 't', updated: 0 }];
  useApp.setState({ project: 'p', chat: 'c', chats, archived: [] });
  const before = [calls.get('state_get') ?? 0, calls.get('chat_search') ?? 0];
  // Forty chats archived together: the core reports each of them.
  for (let i = 0; i < 40; i++) emit('chat-organized', { id: `x${i}`, project: 'p' });
  for (let i = 0; i < 10; i++) await flush();
  const reads = [calls.get('state_get')! - before[0], calls.get('chat_search')! - before[1]];
  expect(Math.max(...reads)).toBeLessThan(5);
});

it('Undo of a removed project still says what did not come back', async () => {
  const { useApp } = store;
  useApp.setState({ project: 'p', chat: null, archived: [], notice: '', projects: [{ id: 'p', name: 'shop', path: 'C:\\shop', permission_rules: [{ id: 'r', effect: 'allow', kind: 'command', pattern: 'npm test' }] }] as never });
  const removing = store.removeProject('p');
  pending.project_remove.resolve(['a', 'b']);
  await removing;
  const undoing = store.runUndoToast();
  await flush();
  const why = '"Fix the checkout" could not be read from the bin. Its file may be damaged or in use.';
  pending.bin_restore.resolve({ chats: [{ id: 'a', project: 'p', title: 'A', updated: 1 }], notes: [], failed: why });
  await undoing;
  const { notice, noticeOk } = useApp.getState();
  useApp.setState({ notice: '' });
  expect(notice).toContain(why);
  expect(noticeOk).toBe(false);
});

it('Ctrl+Tab goes on past a chat that cannot be read', async () => {
  const { useApp } = store;
  const before = chats;
  chats = [{ id: 'one', project: 'p', title: '1', updated: 3 }, { id: 'broken', project: 'p', title: '2', updated: 2 }, { id: 'three', project: 'p', title: '3', updated: 1 }];
  useApp.setState({ project: 'p', chat: 'one', chats, archived: [], running: null, turn: null, live: null });
  holdChat = Promise.reject('That chat could not be read.');
  await store.cycleChat(1);
  holdChat = null;
  await store.cycleChat(1);
  const at = useApp.getState().chat;
  chats = before;
  await store.refresh();
  useApp.setState({ notice: '' });
  expect(at).toBe('three');
});

it('keeps terminal keys in order and releases the queue after a failed write', async () => {
  const first = store.writeTerminal('p', 12, 'r');
  const next = store.writeTerminal('p', 12, 'i');
  expect(args.get('terminal_write')).toMatchObject({ data: 'r' });
  pending.terminal_write.reject('Shell closed');
  await first;
  expect(args.get('terminal_write')).toMatchObject({ data: 'i' });
  pending.terminal_write.resolve(null);
  await next;
});

it('an open chat shows the model its last message went with, and a new chat the one picked last', async () => {
  store.pick('mode', 'Helium');
  store.pick('level', 'Low');
  // The chat's last message came from another app, on another model.
  holdChat = Promise.resolve({ messages: [], asks: [], turn_choice: { mode: 'Neon', level: 'High' } });
  try {
    await store.selectChat('c');
    expect(store.useApp.getState().choice).toEqual({ mode: 'Neon', level: 'High' });
    expect(JSON.parse(disk.get('progravity.mode')!)).toEqual({ mode: 'Helium', level: 'Low' });
    await store.selectChat(null);
    expect(store.useApp.getState().choice).toEqual({ mode: 'Helium', level: 'Low' });
  } finally { holdChat = null; }
});
