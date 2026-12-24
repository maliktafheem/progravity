// @vitest-environment jsdom
// The screen of a start that failed on a damaged data file: which ways out it offers.
import { act } from 'react';
import { afterEach, expect, it } from 'vitest';
import type { StartupState } from './tauri';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
type Fatal = NonNullable<StartupState['fatal']>;
async function failed(fatal: Partial<Fatal> = {}) {
  const r = await renderApp('?s=chat&launch=damaged');
  unmount = r.unmount;
  await settle();
  const { startup } = r.store.useApp.getState();
  await act(async () => { r.store.useApp.setState({ startup: { ...startup!, fatal: { ...startup!.fatal!, ...fatal } } }); });
  return r;
}
const labels = () => [...document.querySelectorAll('main button')].map(b => b.textContent);

it('offers a start without the damaged file and its folder, and says what that costs', async () => {
  const { core } = await failed();
  expect(labels()).toEqual(expect.arrayContaining(['Restart Progravity', 'Start without it', 'Open data folder', 'Quit Progravity']));
  expect(document.activeElement?.textContent).toBe('Restart Progravity');
  expect(document.body.textContent).toContain('You can also start without connection.json. You connect Gemini again as on a first start. Your chats stay. The damaged file is kept in the data folder.');
  const called: string[] = [];
  core('data_folder_open', () => { called.push('folder'); });
  core('startup_without_file', () => { called.push('without'); throw new Error('connection.json could not be renamed.'); });
  await click(button('Open data folder'));
  expect(called).toEqual(['folder']);
  await click(button('Start without it'));
  expect(called).toEqual(['folder', 'without']);
  expect([...document.querySelectorAll('main [role="alert"]')].at(-1)?.textContent).toContain('connection.json could not be renamed.');
});

it('never offers a start without the chats, but opens the folder', async () => {
  await failed({ title: 'Could not load chats.json', file: undefined });
  expect(labels()).toContain('Open data folder');
  expect(labels()).not.toContain('Start without it');
  expect(document.body.textContent).not.toContain('start without');
});

it('offers neither when no data file is the reason', async () => {
  await failed({ title: 'Could not open Progravity', reason: 'main_window_failed', file: undefined });
  expect(labels()).toContain('Restart Progravity');
  expect(labels()).not.toContain('Open data folder');
  expect(labels()).not.toContain('Start without it');
});

it('shows the connection above the message box only while the sidebar, which shows it, is hidden', async () => {
  const r = await renderApp('?s=chat&conn=sign%20in%20needed');
  unmount = r.unmount;
  await settle();
  const line = () => document.querySelector('form')!.parentElement!.textContent ?? '';
  const says = document.querySelector('[data-conn]')!.textContent!;
  expect(says.length).toBeGreaterThan(10);
  expect(line()).not.toContain('Sign in');
  await act(async () => { r.store.useApp.setState({ sidebar: false }); });
  expect(document.querySelector('[data-conn]')).toBeNull();
  expect([...document.querySelectorAll('[role="status"]')].map(e => e.textContent).join(' ')).toMatch(/sign in/i);
});
