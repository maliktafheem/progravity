// @vitest-environment jsdom
// What the window says of the chats that are not open: who waits, who works, what failed, and that one chat holds up no other.
import { act, createElement } from 'react';
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return { ...r, s: r.store.useApp.getState }; };
const others = () => [...document.querySelectorAll<HTMLElement>('[data-other-chat]')].map(li => [li.dataset.otherChat, li.querySelector('[data-status]')!.getAttribute('data-status'), li.querySelector('button')!.textContent]);

it('the start page lists the others once, the most pressing first, with what they wait for', async () => {
  await open('?s=new&stands');
  expect(others()).toEqual([['c2', 'you', 'Open'], ['c4', 'bad', 'Open'], ['c3', 'work', 'Open'], ['c5', 'todo', 'Open']]);
  const words = document.body.textContent!;
  expect(words).toContain('A command runs: python train.py');
  expect(words).toMatch(/Goes on when the usage limit resets, (at|tomorrow at) /);
});

it('the sidebar counts a chat whose command still runs as working, and one that is held as waiting for you', async () => {
  const { emit } = await open('?s=chat&stands');
  expect([document.querySelector('[data-waiting-nav]')!.textContent, document.querySelector('[data-working-nav]')!.textContent]).toEqual(['Waiting for you1', 'Working1']);
  await emit('chat-stands', {});
  expect([document.querySelector('[data-waiting-nav]')!.textContent, document.querySelector('[data-working-nav]')]).toEqual(['Waiting for you', null]);
});

it('a message that may have arrived is settled while Gemini works elsewhere', async () => {
  const { emit } = await open('?s=uncertain');
  await emit('chat-started', { chat: 'c4', turn: 40, reply: 'r40', id: 'q', text: 'x', permission: 'ask' });
  await settle();
  expect([button('It arrived')!.disabled, button('Send again…')!.disabled, button('Check in Gemini')!.disabled]).toEqual([false, false, true]);
});

it('says which chat waits, and Enter on the way there presses nothing', async () => {
  const { s } = await open('?s=chat&two=asks');
  const pill = button(/^Waiting in /)!;
  expect(pill.textContent).toContain('Make the gallery load lazily');
  await click(pill);
  await settle(100);
  expect(s().chat).toBe('c4');
  expect(document.activeElement?.tagName).not.toBe('BUTTON');
});

it('Undo waits only for a reply in the same project', async () => {
  const { emit } = await open('?s=done');
  await click(button(/^Undo/));
  await settle();
  const undo = () => button('Undo edits')!;
  const start = (chat: string, turn: number) => emit('chat-started', { chat, turn, reply: `r${turn}`, id: 'q', text: 'x', permission: 'ask' });
  expect(undo().disabled).toBe(false);
  await start('c4', 40);
  expect(undo().disabled, 'c4 is in another project').toBe(false);
  await start('c2', 41);
  expect(undo().disabled, 'c2 is in this one').toBe(true);
});

it('at the limit the plan says when it goes on', async () => {
  const { store } = await open('?s=chat&limit');
  await act(async () => { store.useApp.setState({ wakes: { c1: { chat: 'c1', pending: true, held: null, row: 3, limit: true } }, queue: { ...store.useApp.getState().queue!, held_until: Date.now() + 3_600_000 } }); });
  await settle();
  expect(document.body.textContent).toMatch(/Goes on by itself/);
  expect(document.body.textContent).not.toContain('The reply ended');
});

it('a schedule that failed is marked until the user looks', async () => {
  const { store } = await open('?s=chat&schedules');
  const mark = () => document.querySelector('[aria-label="A scheduled run did not finish"]');
  expect(mark()).not.toBeNull();
  await act(async () => { store.openSettings('schedules'); });
  await settle(100);
  await act(async () => { store.closeSettings(); });
  expect(mark()).toBeNull();
});

it('the tray menu names the chats that are not at rest, and why', async () => {
  await open('?s=chat&stands');
  const { createRoot } = await import('react-dom/client');
  const { Tray } = await import('./Tray');
  const root = createRoot(document.body.appendChild(document.createElement('div')));
  await act(async () => { root.render(createElement(Tray)); });
  await settle(50);
  const parts = [...document.querySelectorAll('[role="menu"][aria-label="Progravity"] [role="group"]')].map(g => [g.getAttribute('aria-label'), g.querySelectorAll('[role="menuitem"]').length]);
  expect(parts).toEqual([['Waiting for you', 1], ['Did not finish', 1], ['Working', 1]]);
  expect(document.querySelector('[role="group"][aria-label="Working"]')!.textContent).toContain('A command runs: python train.py');
  await act(async () => { root.unmount(); });
});
