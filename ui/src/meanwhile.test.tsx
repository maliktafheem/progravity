// @vitest-environment jsdom
// What the core says while the window waits for an answer: nothing of it gets lost, whatever the order.
import { act } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import type { ChatSummary, CommandSummary } from './tauri';
import { buildReviewPrompt } from './review';
import { button, click, forget, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return { ...r, s: r.store.useApp.getState }; };
/** An answer that comes when the test says so. */
const later = () => { let ok!: (v: unknown) => void, no!: (e: unknown) => void; const answer = new Promise((a, b) => { ok = a; no = b; }); return { answer, ok, no }; };
const words = (text: string) => [{ t: 'p', c: [{ s: text }] }];
const ask = (id: number) => ({ id, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test' }, left_ms: 95_000 });
const offer = (turn: number) => ({ chat: 'c1', turn, fromId: 'a', fromLabel: 'A', toId: 'b', toLabel: 'B', reset: '18:40', automatic: false });
const chat = (id: string, turn: number) => ({ id, project: 'p1', title: id, updated: 1, messages: [{ role: 'user', text: 'x' }, { role: 'gemini', id: `r${turn}`, time: 1, blocks: [], tools: [] }] });

describe('while a send is on its way', () => {
  for (const how of ['send', 'review'] as const) it(`keeps the news of other chats when the ${how} is refused`, async () => {
    const { emit, store, core, s } = await open('?s=live&two');
    await act(async () => { await store.newChat('p1'); });
    const sent = later();
    core('chat_send', () => sent.answer);
    core('git_review_bundle', () => ({ branch: 'x', base: null, files: [], diff: '', truncated: false, skipped_hidden: 0 }));
    await act(async () => { store.setDraft('Hello'); });
    let done!: Promise<void>;
    await act(async () => { done = how === 'send' ? store.send() : store.reviewChanges(); await new Promise(r => setTimeout(r, 20)); });
    await emit('chat', { chat: 'c1', turn: 1, done: true });
    await emit('chat-approval', { chat: 'c4', turn: 40, ask: ask(4) });
    await act(async () => { sent.no('Refused.'); await done; });
    await settle(100);
    expect([store.worksIn(s(), 'c1'), (s().running === 'c4' ? s().live : s().others.c4?.live)?.ask?.id, s().sending]).toEqual([false, 4, false]);
  });

  it('shows an offer to switch accounts that comes before the reply is followed', async () => {
    const { emit, store, core, s } = await open('?s=done');
    const read = later();
    core('chat_send', () => ({ chat: 'c1', turn: 77, reply: 'r77' }));
    core('chat_get', () => read.answer);
    let done!: Promise<void>;
    await act(async () => { store.setDraft('Hello'); done = store.send(); await new Promise(r => setTimeout(r, 20)); });
    await emit('account-limit', offer(77));
    await act(async () => { read.ok(chat('c1', 77)); await done; });
    expect(s().live?.offer?.toLabel).toBe('B');
  });

  it('keeps only what was typed after the sent text', async () => {
    const { store, core, s } = await open('?s=done');
    const sent = later();
    core('chat_send', () => sent.answer);
    let done!: Promise<void>;
    await act(async () => { store.setDraft('First'); done = store.send(); });
    await type(document.querySelector<HTMLTextAreaElement>('#prompt')!, 'First, and more');
    await act(async () => { sent.ok({ chat: 'c1', turn: 60, reply: 'r60' }); await done; });
    expect(s().draft).toBe(', and more');
  });

  it('shows new words and takes Stop while Git collects the changes for a review', async () => {
    const { emit, store, core, s } = await open('?s=live');
    const bundle = later(), stopped: unknown[] = [];
    core('git_review_bundle', () => bundle.answer);
    core('chat_stop', a => { stopped.push(a); });
    let done!: Promise<void>;
    await act(async () => { done = store.reviewChanges(); });
    await emit('chat', { chat: 'c1', turn: 1, done: false, blocks: words('New words'), status: 'Working' });
    await settle(500);
    await click(button('Stop'));
    expect([JSON.stringify(s().live!.blocks).includes('New words'), stopped]).toEqual([true, [{ turn: 1 }]]);
    await act(async () => { bundle.no('Git failed.'); await done; });
    expect([s().notice, s().sending, s().reviewBusy]).toEqual(['Git failed.', false, false]);
  });
});

describe('while the window reads', () => {
  it('takes up every running reply after a reload, with its question or offer', async () => {
    const { store, core, s } = await open('?s=done');
    const now = { projects: s().projects, chats: s().chats, connection: 'connected', relay: null, relayNotice: null, tokenKept: false, developer: false };
    core('state_get', () => ({ ...now, running: [{ chat: 'c4', turn: 40 }, { chat: 'c1', turn: 41 }] }));
    core('chat_get', (({ id }: { id: string }) => id === 'c4' ? { ...chat('c4', 40), offer: { ...offer(40), chat: 'c4', leftMs: 60_000 } }
      : { ...chat('c1', 41), asks: [{ turn: 41, ask: ask(1) }] }) as never);
    await act(async () => { await store.refresh(); });
    await settle(100);
    expect([s().running, s().live?.ask?.id, s().others.c4?.live.offer?.toLabel]).toEqual(['c1', 1, 'B']);
  });

  it('keeps the newer connection, and the newer of two reads', async () => {
    const { emit, store, core, s } = await open('?s=done');
    const state = (connection: string, title: string) => ({ projects: s().projects, chats: s().chats.map((c: ChatSummary) => c.id === 'c1' ? { ...c, title } : c), connection, relay: null, relayNotice: null, tokenKept: false, developer: false });
    const first = later(), second = later();
    let n = 0;
    core('state_get', () => (n++ ? second.answer : first.answer));
    let done!: Promise<unknown>;
    await act(async () => { done = Promise.all([store.refresh(), store.refresh()]); });
    await emit('connection', 'connected');
    await act(async () => { second.ok(state('starting', 'new')); await new Promise(r => setTimeout(r, 5)); first.ok(state('starting', 'old')); await done; });
    expect([s().conn, s().chats.find(c => c.id === 'c1')!.title]).toEqual(['connected', 'new']);
  });

  it('reads the chat again when a file it made was saved on the way', async () => {
    const { emit, core, s } = await open('?s=done');
    const old = { id: 'c1', project: 'p1', title: 'x', updated: 1, messages: structuredClone(s().messages) };
    const reply = old.messages.findLast(m => m.role === 'gemini')!, files = ['report.pdf'];
    await emit('chat-started', { chat: 'c1', turn: 50, reply: reply.id, id: 'q', text: 'x', permission: 'ask' });
    await settle(50);
    const read = later();
    let reads = 0;
    core('chat_get', () => (reads++ ? { ...old, messages: old.messages.map(m => m.id === reply.id ? { ...m, made: files } : m) } : read.answer));
    await emit('chat', { chat: 'c1', turn: 50, done: true });
    await emit('chat-made', { chat: 'c1', reply: reply.id, files });
    await act(async () => { read.ok(old); });
    await settle(50);
    expect([reads, s().messages.find(m => m.id === reply.id)!.made]).toEqual([2, files]);
  });

  it('takes a running reply up at the next word when the first read failed', async () => {
    const { emit, core, s } = await open('?s=done');
    let reads = 0;
    core('chat_get', () => { if (!reads++) throw 'busy'; return chat('c1', 90); });
    for (const text of ['one', 'two']) { await emit('chat', { chat: 'c1', turn: 90, done: false, blocks: words(text), status: 'Working' }); await settle(20); }
    expect(s().running).toBe('c1');
  });

  it('keeps the messages that did not change, so they are not drawn again', async () => {
    const { store, s } = await open('?s=done');
    const before = s().messages;
    await act(async () => { await store.selectChat('c1'); });
    expect(s().messages.length > 1 && s().messages.every((m, i) => m === before[i])).toBe(true);
  });
});

describe('what the user is told', () => {
  it('drops a style that was cleared', async () => {
    const { emit, s } = await open('?s=done');
    const bare = JSON.parse(JSON.stringify({ ...s().chats.find(c => c.id === 'c1'), style: undefined }));
    await emit('chat-organized', { ...bare, style: 'short' });
    await emit('chat-organized', bare);
    expect(s().chats.find(c => c.id === 'c1')!.style).toBeUndefined();
  });

  it('says that Stop was refused', async () => {
    const { store, core, s } = await open('?s=live');
    core('chat_stop', () => { throw 'Refused.'; });
    await act(async () => { await store.send(); });
    expect(s().notice).toBe('Refused.');
  });

  it('keeps the change to a queued message that goes out meanwhile', async () => {
    const { emit, s } = await open('?s=queue');
    await click(document.querySelector('[aria-label="Edit queued message"]'));
    await type(document.querySelector<HTMLInputElement>('[aria-label="Queued message"]')!, 'A much better text');
    await emit('chat-input', { chat: 'c1', input: { ...s().input!, queue: [] } });
    await settle();
    expect([s().draft.endsWith('\n\nA much better text'), s().notice.includes('went out')]).toEqual([true, true]);
  });

  it('says once that typed text cannot be kept', async () => {
    const { store, s } = await open('?s=done');
    const { setItem } = Storage.prototype;
    Storage.prototype.setItem = () => { throw new Error('full'); };
    try {
      await act(async () => { store.setDraft('Not kept'); });
      await settle(350);
      expect(s().notice).toContain('cannot be kept');
    } finally { Storage.prototype.setItem = setItem; }
  });

  it('gives a diff a fence that nothing in it can close', () => {
    const text = buildReviewPrompt({ branch: 'x', base: null, files: [], diff: ' ```\n ````js', truncated: false, skipped_hidden: 0 } as never, [] as CommandSummary[] as never, {});
    expect(text).toContain('`````diff\n ```\n ````js\n`````\n');
  });
});
