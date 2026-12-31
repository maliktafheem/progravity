// @vitest-environment jsdom
// The start of a long chat: messages kept outside it come back a page at a time.
import { act } from 'react';
import { afterEach, expect, it } from 'vitest';
import { click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(); return r; };
const more = () => [...document.querySelectorAll('button')].find(b => b.textContent!.startsWith('Show earlier messages')) ?? null;
const text = () => document.querySelector('[data-thread-body]')!.textContent!;

it('shows the older messages above the chat, page by page, down to its start', async () => {
  await open('?s=chat&earlier');
  expect(more()?.textContent).toBe('Show earlier messages (74)');
  expect(text()).not.toContain('Earlier question');
  const thread = document.getElementById('thread')!;
  // jsdom lays nothing out: the place in the view is read and set through these.
  Object.defineProperty(thread, 'scrollHeight', { configurable: true, get: () => (text().includes('Earlier question 24') ? 4000 : 1000) });
  thread.scrollTop = 200;
  more()!.focus();
  await click(more());
  await settle();
  expect(more()?.textContent).toBe('Show earlier messages (24)');
  expect(text()).toContain('Earlier question 24');
  expect(text()).toContain('Earlier answer 73');
  expect(text()).not.toContain('Earlier question 22');
  expect(text().indexOf('Earlier question 24')).toBeLessThan(text().indexOf('Earlier answer 73'));
  expect(thread.scrollTop, 'what the user was reading stays where it was').toBe(3200);
  await click(more());
  await settle();
  expect(more()).toBeNull();
  expect(text().startsWith('ConversationThe start of this chat')).toBe(true);
  expect(text().match(/Earlier question \d+/g)).toHaveLength(37);
  expect(document.activeElement?.textContent).toBe('The start of this chat');
});

it('has no row in a chat that keeps all its messages, and starts shut in the next chat', async () => {
  const { store } = await open('?s=chat&earlier');
  await click(more());
  await settle();
  expect(text()).toContain('Earlier question 24');
  await act(async () => { await store.selectChat('c2'); });
  await settle();
  expect(more()).toBeNull();
  await act(async () => { await store.selectChat('c1'); });
  await settle();
  expect(more()?.textContent).toBe('Show earlier messages (74)');
  expect(text()).not.toContain('Earlier question');
});

it('takes in messages that leave the chat while the older ones are shown', async () => {
  const { store, core } = await open('?s=chat&earlier');
  await click(more());
  await settle();
  const asked: unknown[] = [];
  core('chat_earlier', args => { asked.push(args); return { from: 74, messages: [{ role: 'user', text: 'Just moved out' }] }; });
  await act(async () => { store.useApp.setState({ earlier: 75 }); });
  await settle();
  expect(asked).toEqual([{ chat: 'c1', before: 75, after: 74 }]);
  expect(text().indexOf('Just moved out')).toBeGreaterThan(text().indexOf('Earlier answer 73'));
});

it('says why older messages could not be read, and can be asked again', async () => {
  const { core } = await open('?s=chat&earlier');
  core('chat_earlier', () => { throw new Error('That chat no longer exists.'); });
  await click(more());
  await settle();
  expect([...document.querySelectorAll('[data-thread-body] [role="alert"]')].map(a => a.textContent).join()).toContain('That chat no longer exists.');
  expect(more()?.textContent).toBe('Show earlier messages (74)');
});
