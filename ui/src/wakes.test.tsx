// @vitest-environment jsdom
// Background work (chat/wake.rs): the strip, the app's line in the thread, a result that waits, the setting, and a goal.
import { afterEach, describe, expect, it } from 'vitest';
import { announcement, askView, recallSent, spokenOf, stepArg, type Spoken } from './logic';
import { harnessTask } from './harness';
import type { GoalRun } from './goal';
import type { Chat, Message, Wakes } from './tauri';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return r; };
const wake = () => document.querySelector('[data-wake]')!;
const waits = () => document.querySelector('[data-wake-waits]');
const wakes = (more: Partial<Wakes> = {}): Wakes => ({ chat: 'c1', pending: false, held: null, row: 5, ...more });

describe('background work in the chat', () => {
  it('is a line of the app with its output, never the words of the user', async () => {
    await open('?s=chat&background');
    expect(wake().textContent).toContain('Progravity: npm run build ended after 4 min, exit code 1. Gemini goes on.');
    const output = wake().querySelector('details')!;
    expect(output.open).toBe(false);
    await click(output.querySelector('summary'));
    expect(output.open).toBe(true);
    expect(output.querySelector('pre')!.textContent).toContain('error TS2345');
    // What Gemini read stays out of the thread, with every action on a message of the user's.
    expect(document.getElementById('thread')!.textContent).not.toContain('From the app');
    expect(wake().querySelector('button')).toBeNull();
    // The strip says what happens at the end.
    const strip = document.querySelector('[aria-label="1 command running"]')!;
    expect(strip.textContent).toContain('In the background. Gemini goes on when it ends.');
    expect(button('Stop npm run build')).not.toBeNull();
  });

  it('says what the end does while the setting is off', async () => {
    const { store } = await open('?s=chat&background');
    await store.setWakeChats(false);
    await settle();
    expect(document.querySelector('[aria-label="1 command running"]')!.textContent).toContain('Its result goes with your next message.');
  });

  it('a failed reply to it is continued, not sent again', async () => {
    const { store } = await open('?s=chat&background');
    const { messages } = store.useApp.getState();
    store.useApp.setState({ messages: [...messages.slice(0, -1), { id: 'x', role: 'gemini', blocks: [], error: 'No connection. Then press Try again.' }] });
    await settle();
    expect(button('Try again')).toBeNull();
    expect(button('Continue')).not.toBeNull();
    expect(spokenOf({ ...store.useApp.getState(), chat: 'c1', running: null }).error).toContain('Continue');
  });

  it('behind a paused queue says so, and offers what opens the queue instead of Continue', async () => {
    const { store } = await open('?s=chat&background');
    const queue = store.useApp.getState().queue;
    store.useApp.setState({ running: null, wakes: { c1: wakes({ pending: true, held: 'paused' }) }, queue: { items: [], ...queue, paused: 'The app restarted. Resume the queue when ready.' } });
    await settle();
    expect(waits()!.textContent).toContain('The next background result waits, because the queue is paused. The app restarted.');
    expect([...waits()!.querySelectorAll('button')].map(b => b.textContent)).toEqual(['Continue']);
  });

  it('stands in the queue without Edit, and can be removed', async () => {
    const { core } = await open('?s=chat&background=queued');
    const row = document.querySelector('[data-queue-id="w1"]')!;
    expect(row.textContent).toContain('Background worknpm run build ended after 4 min, exit code 1.');
    expect(row.querySelector('[data-edit]')).toBeNull();
    expect(document.querySelector('[data-queue-id="m1"] [data-edit]')).not.toBeNull();
    const edits: unknown[] = [];
    core('chat_queue_edit', a => { edits.push(a); });
    await click(row.querySelector('[aria-label="Remove from the queue"]'));
    expect(edits).toEqual([{ chat: 'c1', id: 'w1', text: null }]);
  });

  it('is not what the user last wrote', () => {
    const messages: Message[] = [{ role: 'user', text: 'Build it' }, { role: 'gemini' }, { role: 'user', text: 'From the app', wake: [{ text: 'It ended.' }] }];
    expect(recallSent(messages, '', 1)).toBe('Build it');
    expect(harnessTask(messages)).toBe('Build it');
  });
});

describe('a reply that left its plan open', () => {
  const p = (s: string) => ({ t: 'p' as const, c: [{ s }] });
  const said = (id: string, s: string): Message => ({ id, role: 'gemini', time: 1000, done: 61_000, tools: [{ name: 'read_file', args: { path: `${id}.ts` }, ok: true, summary: '3 lines' }], segments: { work: [{ tool: 0 }], answer: [p(s)] }, blocks: [p(s)] });
  const on: Message = { role: 'user', text: 'x', wake: [{ text: 'The plan still has open steps.', plan: true }] };
  const answers = () => [...document.querySelectorAll('#thread [data-answer]')].map(e => e.textContent);

  it('folds with its words once Gemini goes on, and the last reply has the answer', async () => {
    const { store } = await open('?s=chat');
    const show = async (messages: Message[], w: Record<string, Wakes>) => { store.useApp.setState({ running: null, live: null, messages: [{ role: 'user', text: 'Do it' }, ...messages], wakes: w }); await settle(); };
    // The next one is on its way: nothing is finished.
    await show([said('r1', 'Half is done.')], { c1: wakes({ pending: true, plan: true }) });
    expect(answers()).toEqual([]);
    expect(document.querySelector('#thread [data-fold]')!.getAttribute('aria-expanded')).toBe('false');
    expect(document.getElementById('thread')!.textContent).not.toMatch(/cut off|closed before/i);
    expect(spokenOf(store.useApp.getState()).goesOn).toBe(true);
    // It waits for the user: what Gemini said so far shows, with what it waits for.
    await show([said('r1', 'Half is done.')], { c1: wakes({ pending: true, plan: true, held: 'failed' }) });
    expect(answers()).toEqual(['Half is done.']);
    expect(waits()!.textContent).toContain("so the rest of Gemini's plan waits for you.");
    expect(spokenOf(store.useApp.getState()).goesOn).toBe(false);
    await show([said('r1', 'Half is done.'), on, said('r2', 'All of it is done.')], {});
    expect(answers()).toEqual(['All of it is done.']);
    await click(document.querySelector<HTMLElement>('#thread [data-fold]'));
    expect(document.getElementById('thread')!.textContent).toContain('Half is done.');
  });

  it('is not announced as finished', () => {
    const at = (o: Partial<Spoken>): Spoken => ({ chat: 'c1', turn: 1, running: false, asks: 0, waits: false, error: null, ...o });
    expect(announcement(at({ running: true }), at({ goesOn: true }))).toBeNull();
    expect(announcement(at({ running: true }), at({}))).toBe('Gemini finished.');
  });
});

it('an approval says that the command runs on after the reply', () => {
  const view = askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test', background: true } });
  expect(view.notes).toEqual(['Runs on after the reply, for 60 minutes at most. Its end can start the next reply.']);
  expect(view.rest).toEqual([]);
});

it('a long background command shows the time Gemini asked for', () => {
  const view = askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: 'python train.py', background: true, expected_runtime_ms: 3 * 3_600_000 } });
  expect(view.notes).toEqual(['Runs on after the reply, for 4.5 hours at most. Its end can start the next reply.']);
});

describe('a watch', () => {
  it('says what it waits for until when, and can be ended without the command', async () => {
    const { core } = await open('?s=chat&watch');
    const strip = document.querySelector('[aria-label="1 command running"]')!;
    expect(strip.textContent).toMatch(/Watching for"error"until \d{1,2}:\d{2}/);
    expect(wake().textContent).toContain('2 lines matched "error". Gemini goes on.');
    const ended: unknown[] = [];
    core('command_watch_end', a => { ended.push(a); });
    core('command_list', () => [{ id: 16, command: 'npm run dev', folder: 'C:\\p', started_at: 1, ended_at: null, exit_code: null, stopped: false, output_bytes: 1, expires_at: null, stop_reason: null, watch: null }]);
    await click(button('End the watch of npm run dev -- --port 5180'));
    await settle();
    expect(ended).toEqual([{ chat: 'c1', id: 16 }]);
    expect(document.activeElement?.id).toBe('prompt');
    expect(document.querySelector('[aria-label="1 command running"]')!.textContent).not.toContain('Watching');
    expect(button('Stop npm run dev')).not.toBeNull();
  });

  it('is said in words on an approval and in the step', () => {
    const notes = (tool: string, args: Record<string, unknown>) => { const v = askView({ id: 1, kind: 'call', tool, args }); return [v.notes, v.rest]; };
    expect(notes('exec_command', { cmd: 'npm run dev', background: true, watch: 'error', watch_minutes: 1 }))
      .toEqual([['Gemini watches its output for "error" for 1 minute. Lines that match, and its end, can start the next reply.'], []]);
    expect(notes('write_stdin', { session_id: 3, chars: 'y', watch: '/x/' })).toEqual([[expect.stringContaining('for "/x/" for 10 minutes.')], []]);
    expect(notes('write_stdin', { session_id: 3, chars: 'y', watch: '' })).toEqual([['Ends the watch of its output. The command goes on.'], []]);
    expect(stepArg({ name: 'write_stdin', args: { session_id: 3, watch: 'ready' }, ok: true } as never)).toBe('session 3, watch for ready');
    expect(stepArg({ name: 'write_stdin', args: { session_id: 3 }, ok: true } as never)).toBe('session 3');
  });
});

describe('a result that waits', () => {
  it('says why, and Continue lets Gemini go on', async () => {
    const { core, emit } = await open('?s=chat&background=row');
    expect(waits()!.getAttribute('role')).toBe('status');
    expect(waits()!.textContent).toContain('Gemini went on by itself 5 times. Its next result waits for you.');
    const went: unknown[] = [];
    core('chat_wake_go', a => { went.push(a); });
    await click(waits()!.querySelector('button'));
    expect(went).toEqual([{ chat: 'c1' }]);
    expect(document.activeElement?.id).toBe('prompt');
    for (const [held, text] of [['failed', 'did not finish'], ['account', 'Another Google account']] as const) {
      await emit('chat-wake', wakes({ held }));
      expect(waits()!.textContent).toContain(text);
    }
    await emit('chat-wake', wakes());
    expect(waits()).toBeNull();
  });

  it('keeps its chat marked as waiting when its queue changes', async () => {
    const { store, core, emit } = await open('?s=chat');
    const state = (await (await import('./tauri')).bridge.invoke('state_get'));
    core('state_get', () => ({ ...state, chats: state.chats.map(c => (c.id === 'c2' ? { ...c, waiting: true } : c)) }));
    await emit('chat-wake', wakes({ chat: 'c2', held: 'row' }));
    await settle();
    const waiting = () => store.useApp.getState().chats.find(c => c.id === 'c2')!.waiting;
    expect(waiting()).toBe(true);
    await emit('chat-input', { chat: 'c2', input: { queue: [], steering: [], paused: null, request: null } });
    expect(waiting()).toBe(true);
  });
});

it('the setting is on by default and is saved', async () => {
  const { store, core } = await open('?s=settings');
  const saved: { settings: { wakeChats?: boolean } }[] = [];
  core('settings_set', a => { saved.push(a as never); });
  const toggle = document.querySelector('[aria-label="Continue by itself"]')!;
  expect(toggle.getAttribute('aria-checked')).toBe('true');
  expect(document.querySelector('[data-region="settings-page"]')!.textContent).toContain('After 5 such replies in a row it waits for you.');
  await click(toggle);
  await settle();
  expect(saved.at(-1)!.settings.wakeChats).toBe(false);
  expect(store.useApp.getState().core!.settings.wakeChats).toBe(false);
  expect(document.querySelector('[data-region="settings-page"]')!.textContent).toContain('A result waits and goes with your next message');
});

describe('a reply that the usage limit cut off', () => {
  const note = () => [...document.querySelectorAll<HTMLElement>('[data-app-note]')].at(-1)!;

  it('says when it goes on, and one button keeps it from that', async () => {
    const { core, store } = await open('?s=chat&limit');
    expect(note().textContent).toMatch(/^Gemini reached its usage limit\s*This continues by itself/);
    expect(note().textContent).toMatch(/at 18:40\./);
    expect(document.querySelector('[data-error]')).toBeNull();
    expect(document.querySelector('[aria-label="Waiting messages"]')).toBeNull();
    const edits: unknown[] = [];
    core('chat_queue_edit', a => { edits.push(a); });
    await click(button('Do not continue'));
    expect(edits).toEqual([{ chat: 'c1', id: 'z1', text: null }]);
    // The core took it out of the queue.
    store.useApp.setState({ input: null, wakes: {} });
    await settle();
    expect(document.querySelector('[data-error]')!.textContent).toContain('usage limit');
    expect(button('Continue')).not.toBeNull();
  });

  it('has a switch', async () => {
    const { store, core } = await open('?s=settings&section=accounts');
    const saved: { settings: { goOnAfterLimit?: boolean } }[] = [];
    core('settings_set', a => { saved.push(a as never); });
    const toggle = document.querySelector('[aria-label="Continue by itself after the reset"]')!;
    expect(toggle.getAttribute('aria-checked')).toBe('true');
    await click(toggle);
    await settle();
    expect(saved.at(-1)!.settings.goOnAfterLimit).toBe(false);
    expect(store.useApp.getState().core!.settings.goOnAfterLimit).toBe(false);
  });
});

describe('a goal whose reply left work in the background', () => {
  const goal: GoalRun = { id: 'g', chat: 'c1', project: 'p1', objective: 'Make the build pass', maxTurns: 5, requiredCheck: null, perm: 'ask', status: 'active', turnsUsed: 1,
    activeTurn: 7, expectedReplyId: 'r7', startedAt: 1, updatedAt: 1, pauseReason: null, completionSummary: null, history: [] };
  const reply = (id: string, s: string): Message => ({ id, role: 'gemini', done: 2, blocks: s.split('\n').map(line => ({ t: 'p' as const, c: [{ s: line }] })), receipt: { mode: 'ask', input_sha256: 'x', delivery: 'confirmed', attempts: [] } as never });
  const setUp = async () => {
    const r = await open('?s=chat');
    const chat: { messages: Message[]; wakes: Wakes } = { messages: [reply('r7', 'The build runs.\nGOAL_CONTINUE: read its result')], wakes: wakes({ pending: true }) };
    const sent: { text: string; afterAgents?: boolean }[] = [];
    r.core('chat_get', () => ({ id: 'c1', project: 'p1', title: 't', updated: 1, ...chat }) as Chat);
    r.core('chat_send', a => { sent.push(a as never); return { chat: 'c1', turn: 9, reply: 'r9' }; });
    r.store.useApp.setState({ goals: { c1: goal }, running: 'c1', turn: 7, live: { blocks: [], status: '', tools: [], segments: null, started: 1, heard: 1 } });
    await r.emit('chat', { chat: 'c1', turn: 7, done: true });
    await settle(50);
    return { ...r, chat, sent, now: () => r.store.useApp.getState().goals.c1 };
  };

  it('waits, takes the reply the work starts as its next turn, then goes on', async () => {
    const { emit, chat, sent, now } = await setUp();
    expect(sent).toEqual([]);
    expect(now()).toMatchObject({ status: 'active', turnsUsed: 1, activeTurn: null });
    expect(document.querySelector('[aria-label="Goal status"]')!.textContent).toContain('Goes on when the background work ends.');
    await emit('chat-started', { chat: 'c1', turn: 8, reply: 'r8', id: 'w', text: 'x', permission: 'ask', wake: true });
    expect(now()).toMatchObject({ turnsUsed: 2, activeTurn: 8, expectedReplyId: 'r8', waitingPrompt: null });
    chat.messages = [...chat.messages, reply('r8', 'One error is left.\nGOAL_CONTINUE: fix it')];
    chat.wakes = wakes();
    await emit('chat', { chat: 'c1', turn: 8, done: true });
    await settle(50);
    expect(sent).toHaveLength(1);
    expect(sent[0].text).toContain('Goal mode (turn 3 of 5)');
    expect(sent[0].text).toContain('fix it');
    expect(sent[0].afterAgents).toBe(true);
    expect(now()).toMatchObject({ turnsUsed: 3, activeTurn: 9 });
  });

  it('goes on after the usage limit as the same turn, and pauses when the user does not want that', async () => {
    const { store, emit, core } = await open('?s=chat&limit');
    const cut = store.useApp.getState().messages.at(-1)!;
    const chat = { id: 'c1', project: 'p1', title: 't', updated: 1, messages: [{ ...cut, id: 'r7' }], input: store.useApp.getState().input, wakes: wakes({ pending: true, limit: true }) };
    core('chat_get', () => chat as never);
    store.useApp.setState({ goals: { c1: goal }, running: 'c1', turn: 7, live: { blocks: [], status: '', tools: [], segments: null, started: 1, heard: 1 } });
    await emit('chat', { chat: 'c1', turn: 7, done: true });
    await settle(50);
    const now = () => store.useApp.getState().goals.c1;
    expect(now()).toMatchObject({ status: 'active', turnsUsed: 0, activeTurn: null });
    expect(document.querySelector('[aria-label="Goal status"]')!.textContent).toContain('Goes on when the usage limit has reset.');
    await emit('chat-started', { chat: 'c1', turn: 8, reply: 'r8', id: 'z1', text: 'x', permission: 'ask', wake: true });
    expect(now()).toMatchObject({ turnsUsed: 1, activeTurn: 8, expectedReplyId: 'r8' });
    store.useApp.setState({ goals: { c1: { ...goal, waitingPrompt: 'Go on' } } });
    store.cancelAfterLimit();
    expect(now().status).toBe('paused');
  });

  it('sends its step once nothing can start a reply any more', async () => {
    const { emit, chat, sent, now } = await setUp();
    chat.wakes = wakes();
    await emit('chat-wake', wakes());
    await settle(50);
    expect(sent).toHaveLength(1);
    expect(sent[0].text).toContain('read its result');
    expect(now()).toMatchObject({ turnsUsed: 2, activeTurn: 9, waitingPrompt: null });
  });

  it('sends nothing after Pause', async () => {
    const { store, emit, chat, sent, now } = await setUp();
    store.pauseGoal('c1');
    chat.wakes = wakes();
    await emit('chat-wake', wakes());
    await emit('chat-started', { chat: 'c1', turn: 8, reply: 'r8', id: 'w', text: 'x', permission: 'ask', wake: true });
    await settle(50);
    expect(sent).toEqual([]);
    expect(now()).toMatchObject({ status: 'paused', turnsUsed: 1, activeTurn: null });
  });
});
