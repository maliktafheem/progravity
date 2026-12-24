// @vitest-environment jsdom
// Deleted chats: the question before, Undo right after, and the bin in Settings, Storage.
import { afterEach, describe, expect, it } from 'vitest';
import { binWhen } from './logic';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  return r;
};
/** Undo in the notice, not a receipt's own. */
const takeBack = () => document.querySelector<HTMLElement>('button[aria-keyshortcuts="Control+Z"]');
const row = (title: string) => [...document.querySelectorAll('[data-chat-row]')].find(b => b.textContent?.includes(title)) ?? null;
const binned = () => [...document.querySelectorAll('[data-bin-row]')];
const inRow = (title: string, name: RegExp) => [...binned().find(r => r.textContent?.includes(title))!.querySelectorAll('button')].find(b => name.test(b.textContent ?? ''))!;

describe('deleting a chat', () => {
  it('says where it goes, and Undo brings it back open as it was', async () => {
    const { store, core } = await open('?s=chat');
    expect(store.useApp.getState().chat).toBe('c1');
    const entry = () => [...document.querySelectorAll('[role="menuitem"]')].find(i => i.textContent === 'Delete') ?? null;
    // Opened here: the mock's own click (&chatmenu) comes once and finds nothing when the app draws late.
    const more = () => document.querySelector('[aria-label^="More for Add a --json"]');
    for (let i = 0; i < 40 && !more(); i++) await settle(100);
    await click(more());
    for (let i = 0; i < 40 && !entry(); i++) await settle(100);
    await click(entry());
    const ask = document.querySelector('[role="group"][aria-label^="Delete here and in Gemini?"]')!;
    expect(ask.getAttribute('aria-label')).toBe('Delete here and in Gemini? You can bring it back here for 30 days.');
    const asked: unknown[] = [];
    core('bin_restore', (a: { ids: string[] }) => { asked.push(a.ids); return { chats: [{ id: 'c1', project: 'p1', title: 'Add', updated: 1 }], notes: ['It works in another folder now.'], failed: null }; });
    await click([...ask.querySelectorAll('button')].find(b => b.textContent === 'Delete')!);
    await settle();
    expect(row('Add a --json flag')).toBeNull();
    expect(store.useApp.getState().chat).toBeNull();
    expect(document.body.textContent).toContain('Deleted "Add a --json flag to the export command"');
    await click(takeBack());
    await settle();
    expect(asked).toEqual([['c1']]);
    expect(store.useApp.getState().chat).toBe('c1');
    expect(document.body.textContent).toContain('It works in another folder now.');
  });

  it('a chat that could not be deleted stays, with the reason and no Undo', async () => {
    const { store, core } = await open('?s=chat');
    core('chat_delete', () => { throw '"Add" could not be moved to the bin, so nothing was deleted.'; });
    await store.deleteChat('c1');
    await settle();
    expect(row('Add a --json flag')).not.toBeNull();
    expect(document.querySelector('[role="alert"]')!.textContent).toContain('nothing was deleted');
    expect(takeBack()).toBeNull();
  });

  it('a removed project comes back with its chats, or alone when it had none', async () => {
    const { store, core } = await open('?s=chat');
    const calls: string[] = [];
    core('project_remove', () => ['c1', 'c2']);
    core('bin_restore', (a: { ids: string[] }) => { calls.push(a.ids.join()); return { chats: [], notes: [], failed: null }; });
    core('project_add', (a: { path: string }) => { calls.push(a.path); return null; });
    await store.removeProject('p1');
    await settle();
    expect(document.body.textContent).toContain('Removed invoice-cli and its 2 chats');
    await click(takeBack());
    core('project_remove', () => []);
    await store.removeProject('p2');
    await settle();
    await click(takeBack());
    await settle();
    expect(calls).toEqual(['c1,c2', 'C:\\Users\\dev\\code\\portfolio-site']);
  });

  it('a chat without its conversation says so above the message box', async () => {
    const { store } = await open('?s=chat');
    store.useApp.setState({ detached: 'bin' });
    await settle();
    expect(document.body.textContent).toContain('Back from the bin. Your next message starts a new Gemini conversation');
  });
});

describe('the bin', () => {
  it('restores a chat in place, says where it is and opens it', async () => {
    const { store } = await open('?s=settings&section=storage');
    expect(binned()).toHaveLength(4);
    expect(binned()[1].textContent).toContain('portfolio-site, deleted yesterday, kept 29\u00a0more\u00a0days, 234 KB');
    inRow('Try the new export', /Restore/).focus();
    await click(document.activeElement);
    await settle();
    expect(binned()[1].textContent).toContain('Back in portfolio-site');
    expect(document.querySelector('[data-region="settings-page"]')!.textContent).toContain("so it works in the project's own folder now");
    expect(document.activeElement?.textContent).toContain('Open');
    await click(document.activeElement);
    await settle();
    expect(store.useApp.getState()).toMatchObject({ view: 'chat', chat: 'b2' });
  });

  it('deletes for good only after a question, one or all', async () => {
    const { core } = await open('?s=settings&section=storage');
    const gone: string[][] = [];
    core('bin_delete', (a: { ids: string[] }) => { gone.push(a.ids); });
    await click(inRow('Trip plan', /Delete now/));
    expect(inRow('Trip plan', /Cancel/)).toBeTruthy();
    expect(document.activeElement?.textContent).toBe('Delete for good');
    await click(inRow('Trip plan', /Cancel/));
    expect(gone).toEqual([]);
    await click(inRow('Trip plan', /Delete now/));
    await click(button('Delete for good'));
    await settle();
    await click(button('Empty bin…'));
    expect(document.body.textContent).toContain('Delete 4 chats for good? They cannot be brought back.');
    await click(button('Delete for good'));
    await settle();
    expect(gone).toEqual([['b3'], ['b1', 'b2', 'b3', 'b4']]);
  });

  it('shows the first rows of a long list, and says when there is nothing', async () => {
    await open('?s=settings&section=storage&bin=many');
    expect(binned()).toHaveLength(8);
    await click(button('Show all 34'));
    expect(binned()).toHaveLength(34);
    unmount!();
    await open('?s=settings&section=storage&bin=empty');
    expect(document.body.textContent).toContain('Here it stays for 30 days, and one you bring back goes on in a new Gemini conversation.No deleted chats.');
    expect(button('Empty bin…')).toBeNull();
  });

  it('counts the days as people do', () => {
    const DAY = 86_400_000, at = (days: number) => binWhen({ deleted_at: 0, goes_at: 30 * DAY }, days * DAY);
    expect(at(0.5)).toBe('deleted today, kept 30\u00a0more\u00a0days');
    expect(at(1.5)).toBe('deleted yesterday, kept 29\u00a0more\u00a0days');
    expect(at(29.2)).toBe('deleted 29 days ago, kept 1\u00a0more\u00a0day');
    expect(at(30.5)).toBe('deleted 30 days ago, kept until the next start');
  });
});
