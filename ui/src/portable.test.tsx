// @vitest-environment jsdom
// Export… and Import… in Settings, Storage: what each says before it does anything, and what goes to the core.
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import axe from 'axe-core';
import { button, click, forget, press, renderApp, settle } from './testing/dom';
import type { ImportChoices } from './tauri';

// Read once before: the mock opens its scene within a second, and the first load takes longer.
beforeAll(async () => { await renderApp('?s=chat').then(r => r.unmount()); }, 30_000);
let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (more = '') => {
  const r = await renderApp(`?s=settings&section=storage${more}`);
  unmount = r.unmount;
  return r;
};
const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
const text = () => dialog()?.textContent ?? '';
const tick = (label: string) => [...dialog()!.querySelectorAll('label')].find(l => l.textContent?.startsWith(label))!.querySelector('input')!;
/** The picker, with its choice: the folder it shows, or the file named. */
const choose = async (act: string, file?: string) => {
  await settle(200);
  if (file) await click([...document.querySelectorAll('[role="option"]')].find(o => o.textContent?.includes(file))!);
  await click(button(act));
  await settle(200);
};

// Contrast needs real colours; "region" wants every bit of text in a landmark.
const violations = async () => (await axe.run(dialog()!, { resultTypes: ['violations'], rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })).violations.map(v => v.id);

describe('export', () => {
  it('says what the file holds, what it leaves out and who can read it, and writes where the user picks', async () => {
    const { core } = await open();
    const asked: { folder: string; look: unknown }[] = [];
    core('export_save', (a: { folder: string; look: unknown }) => { asked.push(a); return { path: 'C:\\x\\Progravity export 2026-12-22.json', bytes: 2048, chats: 1, notes: ['The memory notes of thesis are not in the file: too large.'] }; });
    await click(button('Export…'));
    await settle();
    for (const words of ['Anyone who has it can read your chats', 'Attachments and pictures', 'Google sign-in', 'Permission rules', 'deleted chats']) expect(text()).toContain(words);
    expect(asked).toEqual([]);
    expect(await violations()).toEqual([]);
    await click(button('Choose folder…'));
    await choose('Export here');
    expect(asked).toHaveLength(1);
    expect(asked[0].look).toEqual({ theme: 'system', zoom: 1, enterSends: true });
    expect(text()).toContain('Exported 1 chat, 2 KB');
    expect(text()).toContain('C:\\x\\Progravity export 2026-12-22.json');
    expect(text()).toContain('The memory notes of thesis are not in the file');
    await click(button('Done'));
    await settle(200);
    expect(document.activeElement).toBe(button('Export…'));
  });

  it('a cancelled picker goes back to the dialog, and a failure is said there', async () => {
    const { core } = await open();
    core('export_save', () => { throw 'The export could not be written (storage full).'; });
    await click(button('Export…'));
    await settle();
    await click(button('Choose folder…'));
    await choose('Cancel');
    expect(text()).toContain('Not in the file');
    await click(button('Choose folder…'));
    await choose('Export here');
    expect(dialog()!.querySelector('[role="alert"]')!.textContent).toBe('The export could not be written (storage full).');
    expect(button('Choose folder…')).not.toBeNull();
  });
});

describe('import', () => {
  const start = async (more = '') => {
    const r = await open(more);
    const runs: { path: string; choices: ImportChoices }[] = [];
    await click(button('Import…'));
    await choose('Open', 'Progravity export 2026-12-20.json');
    return { ...r, runs };
  };

  it('shows what is in the file, takes nothing but chats and projects unless ticked, and sends the chosen folders', async () => {
    const { core, runs, store } = await start();
    core('import_run', (a: { path: string; choices: ImportChoices }) => { runs.push(a); return { chats: 34, same: 12, projects: 2, schedules: 0, look: null, notes: [] }; });
    expect(text()).toContain('34 chats to add, 12 already here');
    expect(text()).toContain('Permission rules, approvals and approved hooks are never imported');
    expect([...dialog()!.querySelectorAll('input[type="checkbox"]')].map(i => (i as HTMLInputElement).checked)).toEqual([false, false, false]);
    expect(await violations()).toEqual([]);
    const thesis = dialog()!.querySelector('[data-import-project="i3"]')!;
    expect(thesis.textContent).toContain('This folder is not on this computer');
    expect(dialog()!.querySelector('[data-import-project="i1"] button')).toBeNull();
    await click(tick('2 schedules'));
    await click(thesis.querySelector('button'));
    await choose('Use folder');
    expect(tick('2 schedules').checked).toBe(true);
    const chosen = dialog()!.querySelector('[data-import-project="i3"]')!;
    expect(chosen.textContent).toContain('The project works in this folder.');
    await click(button('Import'));
    await settle(200);
    expect(runs).toHaveLength(1);
    expect(runs[0].path).toMatch(/Progravity export 2026-12-20\.json$/);
    expect(runs[0].choices).toEqual({ folders: { i3: expect.stringMatching(/^C:\\/) }, settings: false, schedules: true, instructions: false });
    expect(text()).toContain('Added 34 chats, 2 projects');
    expect(text()).toContain('new Gemini conversation');
    expect(store.useApp.getState().theme).toBe('system');
  });

  it('settings bring the look along, but only what this window knows', async () => {
    const { core, store } = await start();
    core('import_run', () => ({ chats: 1, same: 0, projects: 0, schedules: 0, look: { theme: 'dark', zoom: 40, enterSends: false, perm: 'full_access' }, notes: [] }));
    await click(tick('Settings'));
    await click(button('Import'));
    await settle(200);
    const { theme, zoom, enterSends, perm } = store.useApp.getState();
    expect([theme, zoom, enterSends]).toEqual(['dark', 1, false]);
    expect(perm).not.toBe('full_access');
  });

  it('a file that cannot be read says why, and another one can be chosen', async () => {
    await start('&import=damaged');
    expect(dialog()!.querySelector('[role="alert"]')!.textContent).toBe('This file is damaged, so nothing was imported.');
    expect(button('Import')).toBeNull();
    await click(button('Choose another file…'));
    await choose('Cancel');
    expect(dialog()).toBeNull();
  });

  it('says when nothing is new', async () => {
    await start('&import=same');
    expect(text()).toContain('No new chats in this file, 46 already here');
    expect(button('Import')!.disabled).toBe(true);
    await click(tick('Settings'));
    expect(button('Import')!.disabled).toBe(false);
    await press('Escape');
    await settle(200);
    expect(dialog()).toBeNull();
  });
});
