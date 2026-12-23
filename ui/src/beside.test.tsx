// @vitest-environment jsdom
// Writing to a chat whose subagents work on after its own reply: whether a message goes out now, or what it waits for.
import { afterEach, describe, expect, it } from 'vitest';
import { besideAgents, besideText, waitText } from './beside';
import type { Perm, QueueItem } from './tauri';
import { button, forget, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return r; };
const box = () => document.querySelector<HTMLTextAreaElement>('#prompt')!;
const line = () => [...document.querySelectorAll<HTMLElement>('[data-thread-body] > [data-app-note]')].at(-1)?.textContent;

const item = (chat: string, permission: Perm, alone = false) => ({ id: chat, chat, title: '', project: 'p', kind: 'message', preview: '', position: 1, config: { permission }, attachment_names: [], alone }) as QueueItem;
const queue = (items: QueueItem[] = [], more = {}) => ({ items, paused: null, agents: { chat: 'c', permission: 'auto' as Perm }, ...more });

it('only the chat\'s own message in the subagents\' mode goes out now', () => {
  expect(besideAgents(queue(), 'c', 'auto')).toBe('now');
  expect([besideAgents(queue(), 'c', 'plan'), besideAgents(queue(), 'other', 'auto'), besideAgents(queue(), null, 'auto')]).toEqual(['mode', 'other', 'other']);
  // Nothing works, messages wait already, or the usage limit holds everything: the subagents do not decide it.
  expect([besideAgents(null, 'c', 'auto'), besideAgents({ items: [], paused: null }, 'c', 'auto'), besideAgents(queue([item('c', 'auto')]), 'c', 'auto'),
    besideAgents(queue([], { held_until: 1 }), 'c', 'auto')]).toEqual([null, null, null, null]);
  expect(besideText(queue(), 'c', 'plan')).toBe('They work in Auto, so a message in Plan waits for them.');
  expect(besideText(queue(), 'other', 'auto')).toBeNull();
});

it('a waiting message says that it waits for the subagents, and why', () => {
  expect(waitText(queue([item('c', 'plan')]), 'c')).toBe('Goes out when the subagents have finished: they work in Auto, this message is for Plan');
  expect(waitText(queue([item('c', 'auto', true)]), 'c')).toBe('Goes out when the subagents have finished');
  expect(waitText(queue([item('d', 'auto')]), 'd')).toBe('Goes out when the subagents of another chat have finished');
  expect(waitText(queue([item('d', 'auto'), item('c', 'auto')]), 'c')).toBe('Goes out after another chat’s message, which waits for the subagents');
  // It is about to go, the queue is paused or held (said already), or nothing works.
  expect([waitText(queue([item('c', 'auto')]), 'c'), waitText(queue([item('c', 'plan')], { paused: 'x' }), 'c'), waitText(queue([item('c', 'plan')], { held_until: 1 }), 'c'),
    waitText({ items: [item('c', 'plan')], paused: null }, 'c'), waitText(queue(), 'c')]).toEqual([null, null, null, null, null]);
});

describe('the message box while subagents work', () => {
  it('sends beside them at once, and says so', async () => {
    const { core, store } = await open('?s=chat&agents');
    expect(line()).toContain('1 subagent is still working, 1 more waits to start. You can go on writing.');
    expect(box().placeholder).toBe('Message Gemini now, the subagents work on');
    const sent: unknown[] = [];
    core('chat_send', a => { sent.push(a); return new Promise(() => {}); });
    await type(box(), 'How is it going?');
    expect(button('Send')!.disabled).toBe(false);
    expect(button('Queue')).toBeNull();
    button('Send')!.click();
    await settle();
    expect(sent).toMatchObject([{ chat: 'c1', text: 'How is it going?', permission: store.boxPerm(store.useApp.getState()) }]);
    expect(sent[0]).not.toHaveProperty('afterAgents');
  });

  it('says Queue, and why, when they work in another mode', async () => {
    const { store } = await open('?s=chat&agents&beside=auto');
    expect(line()).toContain('They work in Auto, so a message in Ask first waits for them.');
    expect(box().placeholder).toBe('Queue a message for when the subagents are done');
    expect(button('Queue')).not.toBeNull();
    store.setPerm('auto');
    await settle();
    expect(line()).toContain('You can go on writing.');
    expect(button('Send')).not.toBeNull();
    // In another chat a message waits for this one's subagents.
    await store.selectChat('c2');
    await settle(300);
    expect(box().placeholder).toBe('Queue a message for when another chat’s subagents are done');
    await store.selectChat('c1');
    await settle(300);
    // A reply that runs decides it instead.
    store.useApp.setState({ running: 'c1', turn: 1 });
    await settle();
    expect(line() ?? '').not.toContain('still working');
    expect(button('Stop')).not.toBeNull();
  });
});
