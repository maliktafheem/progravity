// @vitest-environment jsdom
// Two chats at work at the same time: each shows its own reply, and one that worked in a copy says where its changes are.
import { act } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { apartText, bulkPlan, chatMark, waitText, waitingChats } from './logic';
import type { ChatSummary, QueueSnapshot } from './tauri';
import { button, click, forget, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return r; };
const box = () => document.querySelector<HTMLTextAreaElement>('#prompt')!;
const thread = () => document.querySelector('#thread')!.textContent!;
const row = (id: string) => document.querySelector(`[data-chat-row="${id}"]`)?.parentElement ?? null;
const words = (text: string) => [{ t: 'p', c: [{ s: text }] }];

describe('two replies at once', () => {
  it('shows the one of the open chat, and each ends by itself', async () => {
    const { core, emit, store } = await open('?s=live&two');
    const s = store.useApp.getState;
    expect([s().chat, s().running, s().turn, Object.keys(s().others)]).toEqual(['c1', 'c1', 1, ['c4']]);
    // Words of the other one stay out of this chat.
    await emit('chat', { chat: 'c4', turn: 40, done: false, blocks: words('Only in the gallery chat.'), status: 'Working' });
    await emit('chat', { chat: 'c1', turn: 1, done: false, blocks: words('Only in the export chat.'), status: 'Working' });
    expect([thread().includes('Only in the gallery chat.'), thread().includes('Only in the export chat.')]).toEqual([false, true]);
    await act(async () => { store.selectProject('p2'); await store.selectChat('c4'); });
    await settle();
    expect([s().running, s().turn, s().others.c1?.turn]).toEqual(['c4', 40, 1]);
    expect(row('c4')!.innerHTML).toContain('Working');
    // Stop here stops this one.
    const stopped: unknown[] = [];
    core('chat_stop', a => { stopped.push(a); });
    await act(async () => { await store.send(); });
    expect(stopped).toEqual([{ turn: 40 }]);
    // The one in the back ends: the open one goes on. A late word of it does not bring it back.
    await emit('chat', { chat: 'c1', turn: 1, done: true });
    await emit('chat', { chat: 'c1', turn: 1, done: false, blocks: words('Late'), status: 'Working' });
    await settle();
    expect([s().running, s().others]).toEqual(['c4', {}]);
    await emit('chat', { chat: 'c4', turn: 40, done: true });
    await settle();
    expect([s().running, s().turn, s().live]).toEqual([null, null, null]);
  });

  it('keeps the other one at work when the open one ends', async () => {
    const { emit, store } = await open('?s=live&two');
    const s = store.useApp.getState;
    await emit('chat', { chat: 'c1', turn: 1, done: true });
    await settle();
    expect([s().running, s().turn, s().others]).toEqual(['c4', 40, {}]);
    // A message here goes beside it at once, in any mode.
    await type(box(), 'Next one');
    expect([!!button('Send'), !!button('Queue')]).toEqual([true, false]);
    await act(async () => { store.setPerm('auto'); });
    expect([!!button('Send'), !!button('Queue')]).toEqual([true, false]);
  });

  it('says that the other one waits for an answer, and goes there', async () => {
    const { emit, store } = await open('?s=live&two=asks');
    const s = store.useApp.getState;
    expect([s().live!.ask, s().others.c4.live.ask?.tool]).toEqual([null, 'exec_command']);
    expect(waitingChats(s().chats, s().running, s().live, s().asks, s().others)).toContain('c4');
    await act(async () => { await store.goToRunning(); });
    await settle();
    expect([s().chat, s().live!.ask?.tool]).toEqual(['c4', 'exec_command']);
    expect(document.body.textContent).toContain('npm run build');
    // Both wait: from here the way leads back to the first.
    await emit('chat-approval', { chat: 'c1', turn: 1, ask: { id: 41, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test' }, left_ms: 95_000 } });
    await act(async () => { await store.goToRunning(); });
    expect([s().chat, s().live!.ask?.id, s().others.c4.live.ask?.id]).toEqual(['c1', 41, 40]);
  });

  it('takes up a reply it does not know beside the one it shows', async () => {
    const { core, emit, store } = await open('?s=live&two');
    const s = store.useApp.getState;
    core('chat_get', (a: { id: string }) => ({ id: a.id, project: 'p1', title: 't', updated: 0, messages: [{ role: 'user', text: 'x' }, { id: 'r', role: 'gemini', blocks: words('So far'), time: 5 }] }));
    await emit('chat', { chat: 'c2', turn: 50, done: false, blocks: words('So far and on'), status: 'Working' });
    await settle();
    expect([s().running, Object.keys(s().others), s().others.c2.turn, s().others.c2.live.blocks.length]).toEqual(['c1', ['c4', 'c2'], 50, 1]);
  });
});

describe('a chat in its own copy of the project', () => {
  const line = () => document.querySelector('[data-copy]')?.textContent;
  it('says so while it works, also when it settles a clash', async () => {
    const { emit } = await open('?s=live&two&apart=works');
    expect(line()).toBe('This chat works in its own copy of the project, because another one works in the folder. Its changes come back at the end.');
    // Its changes are not back when the reply has ended: now it is for the user.
    await emit('chat', { chat: 'c1', turn: 1, done: true });
    await settle();
    expect(line()).toContain('The changes of this chat are still in its own copy, not in the project.');
    unmount!(); await open('?s=live&two&apart=clash');
    expect(line()).toBe('The changes of this chat clash with the project in src/report.ts. Gemini settles that in its own copy.');
  });

  it('brings kept changes back, opens the copy, and deletes it only after a question', async () => {
    const { core, store } = await open('?s=chat&apart=kept');
    expect(line()).toContain('They clash with the project in src/report.ts.');
    expect(row('c1')!.innerHTML).toContain('Its changes are not in the project');
    const sent: unknown[] = [];
    core('chat_copy_drop', a => { sent.push(['drop', a]); });
    core('project_open', a => { sent.push(['open', a]); });
    await click(button('Open its folder'));
    await click(button('Delete the copy'));
    expect([sent, line()!.startsWith('Delete the copy, with every change in it? This cannot be undone.')]).toEqual([[['open', { id: 'p1', chat: 'c1' }]], true]);
    await click(button('Keep it'));
    expect(sent).toHaveLength(1);
    await click(button('Delete the copy'));
    await click(button('Delete the copy'));
    expect(sent[1]).toEqual(['drop', { chat: 'c1' }]);
    let answer: () => boolean = () => { throw 'A command still runs in its copy.'; };
    core('chat_copy_back', () => answer());
    await click(button('Bring them back'));
    expect(store.useApp.getState().notice).toBe('A command still runs in its copy.');
    answer = () => true;
    await click(button('Bring them back'));
    expect(store.useApp.getState().notice).toContain('Gemini goes on and settles that first');
  });

  it('says under the reply where its changes are', async () => {
    await open('?s=chat&apart=commits');
    expect(thread()).toContain('Its changes are in the project now. The commits it made are on the branch progravity/c1.');
    expect(apartText({ state: 'back', files: [], left: [] })).toBeNull();
    expect(apartText({ state: 'works', settles: [] })).toBeNull();
    expect(apartText({ state: 'back', files: ['a'], left: ['AGENTS.md'] })).toContain('Left out, because only you change such files: AGENTS.md.');
    expect(apartText({ state: 'branch', branch: 'fix' })).toContain('on the branch fix, not in the project folder');
    expect(apartText({ state: 'kept', why: null } as never)).toContain('you deleted that copy');
  });
});

it('a message waits only for what holds it up', async () => {
  const queue = (more: object): QueueSnapshot => ({ items: [], paused: null, held: false, holds: {}, ...more });
  expect([waitText(queue({ holds: { x: 'Waits for "Fix the login" to finish with auth.rs.' } }), 'x'), waitText(queue({}), 'x'), waitText(queue({ holds: { x: 'y.' }, paused: 'z' }), 'x'), waitText(queue({ held: true }), null)])
    .toEqual(['Waits for "Fix the login" to finish with auth.rs', null, null, 'Sends when the usage limit resets']);
  const { store } = await open('?s=chat&two=held');
  const { queue: q, chat } = store.useApp.getState();
  expect([q!.holds, chat]).toEqual([{ c1: 'Works in its own copy, because "Fix the login" is changing auth.rs.' }, 'c1']);
  await act(async () => { store.useApp.setState({ input: { queue: [{ id: 'w1', text: 'And the tests', kind: 'message' }], steering: [] } as never }); });
  expect(document.querySelector('[data-held]')!.textContent).toBe('Works in its own copy, because "Fix the login" is changing auth.rs.');
});

it('a chat with a copy keeps its place and is marked', () => {
  const chat = (id: string, more: object = {}) => ({ id, project: 'p1', title: id, updated: 0, ...more }) as ChatSummary;
  const copy = { settles: [], why: null }, around = { waiting: [], running: null, open: null, now: 1 };
  expect(bulkPlan([chat('a', { copy }), chat('b')], ['a', 'b'], [], 'move', 'p2')).toEqual({ restore: false, ids: ['b'], left: 1 });
  expect(chatMark(chat('a', { copy }), around)?.status).toBe('you');
  expect(chatMark(chat('a'), { ...around, stands: { a: { is: 'waits', why: 'A message waits: Another chat works in this folder' } } })?.status).toBe('todo');
  expect(chatMark(chat('a', { copy }), { ...around, running: 'z', others: { a: {} } })?.status).toBe('work');
});

it('a chat takes messages while its subagents go on, in any mode', async () => {
  const { store } = await open('?s=chat&agents');
  const line = () => [...document.querySelectorAll<HTMLElement>('[data-thread-body] > [data-app-note]')].at(-1)?.textContent;
  expect([line()!.includes('1 subagent is still working, 1 more waits to start. You can go on writing.'), box().placeholder]).toEqual([true, 'Message Gemini now, the subagents work on']);
  await act(async () => { store.setPerm('auto'); });
  await type(box(), 'How is it going?');
  expect([button('Send')!.disabled, button('Queue')]).toEqual([false, null]);
  // The usage limit is used up and its reset is not known yet: a message waits, and says for what.
  await act(async () => { store.useApp.setState({ queue: { ...store.useApp.getState().queue!, held: true } }); });
  expect([!!button('Queue'), line()!.includes('You can go on writing.')]).toEqual([true, false]);
});

it('says which other app works in a chat', async () => {
  await open('?s=chat&app');
  expect(document.querySelector('[data-app]')?.textContent).toBe('T3 Code');
  unmount!(); await open('?s=chat');
  expect(document.querySelector('[data-app]')).toBeNull();
});
