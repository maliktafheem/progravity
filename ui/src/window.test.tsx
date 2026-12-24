// @vitest-environment jsdom
// The window around a chat in the mock: what the title says, and what a chat without messages shows.
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(300);
  return r;
};

it('an archived chat keeps its title in the title bar and in its dialogs', async () => {
  const { store, core } = await open('?s=chat&organize');
  core('chat_get', () => ({ id: 'c9', messages: [{ role: 'user', text: 'Hi' }, { role: 'gemini', id: 'g', blocks: [{ t: 'p', c: [{ s: 'Hello' }] }] }] }));
  await store.selectChat('c9');
  await settle();
  expect(document.querySelector('header')!.textContent).toContain('Old spike: canvas charts');
  store.openRewindDialog();
  await settle();
  expect(document.querySelector('[role="dialog"]')!.textContent).toContain('Old spike: canvas charts');
});

it('a chat without messages starts like a new chat, and moves on with its first message', async () => {
  const { store, core } = await open('?s=chat&git');
  const said: unknown[] = [];
  let messages: object[] = [];
  let answer!: () => void;
  core('chat_get', () => new Promise(r => { answer = () => r({ id: 'c5', messages }); }));
  void store.selectChat('c5');
  await settle();
  // Not while it is still being read.
  expect(document.querySelector('h1')).toBeNull();
  answer();
  await settle();
  expect(document.querySelector('h1')?.textContent).toBe('What should Gemini work on?');
  expect(document.querySelector('header')!.textContent).toContain('Fix the dark mode contrast');
  await type(document.querySelector<HTMLTextAreaElement>('#prompt')!, 'Start here');
  core('chat_get', () => ({ id: 'c5', messages }));
  core('chat_send', a => { said.push(a); messages = [{ role: 'user', text: 'Start here' }, { role: 'gemini', id: 'g1' }]; return { chat: 'c5', turn: 9, reply: 'g1' }; });
  await click(button('Send'));
  await settle();
  expect(said).toMatchObject([{ chat: 'c5', text: 'Start here' }]);
  expect(document.querySelector('h1')).toBeNull();
  expect(document.querySelector('[data-live]')).not.toBeNull();
});

it('the search reaches every Settings page and every setting, and the two ways on from a long chat', async () => {
  const { store } = await open('?s=chat&agents');
  const { SECTIONS, SETTINGS } = await import('./Settings');
  const found = async (q: string) => {
    store.setPalette(true);
    await settle();
    await type(document.querySelector<HTMLInputElement>('[role="dialog"] input')!, q);
    const rows = [...document.querySelectorAll<HTMLElement>('[role="option"]')].map(o => o.querySelector('span span span')!.textContent);
    store.setPalette(false);
    await settle();
    return rows;
  };
  for (const p of SECTIONS) expect(await found(p.label), p.label).toContain(p.label);
  expect(await found('theme')).toContain('Theme');
  expect(await found('/compact')).toEqual(["Shorten this chat's memory"]);
  expect(await found('fork')).toContain('Continue in a new chat');
  // Each entry of the search stands on its page, so opening it finds something to show.
  const missing: string[] = [];
  for (const { id } of SECTIONS) {
    store.openSettings(id);
    await settle(150);
    const here = [...document.querySelectorAll<HTMLElement>('[data-setting]')].map(e => e.dataset.setting);
    missing.push(...SETTINGS.filter(e => e[0] === id && !here.includes(e[1])).map(e => `${id}: ${e[1]}`));
  }
  expect(missing).toEqual([]);
}, 20_000);

it('marks chats in Auto and Full access in the sidebar, and the mode menu changes the open chat only', async () => {
  const { store, core } = await open('?s=chat&modes&organize');
  const row = (id: string) => document.querySelector(`[data-chat-row="${id}"]`)!;
  const mark = (id: string) => row(id).querySelector('[data-loose]')?.getAttribute('aria-label') ?? null;
  // c2 plans, c3 asks first and c5 edits: those stay unmarked.
  expect(['c1', 'c2', 'c3', 'c4', 'c5', 'c6'].map(mark)).toEqual(['Auto mode', null, null, 'Full access mode', null, 'Auto mode']);
  const modeButton = () => document.querySelector<HTMLButtonElement>('[data-mode-menu]')!;
  expect(modeButton().textContent).toBe('Auto');
  await click(row('c4'));
  await settle();
  expect(modeButton().textContent).toBe('Full access');

  const saved: unknown[] = [];
  core('chat_choose_permission', a => { saved.push(a); });
  await press('m', { ctrlKey: true, shiftKey: true });
  await settle();
  await click([...document.querySelectorAll('[role="menuitemradio"]')].find(i => i.textContent!.startsWith('Ask first'))!);
  await settle();
  expect(saved).toEqual([{ chat: 'c4', permission: 'ask' }]);
  expect([modeButton().textContent, mark('c4'), mark('c1')]).toEqual(['Ask first', null, 'Auto mode']);
  store.setNewChatMode('last');
});

it('the line under a first chat names Ask first only while that is the mode', async () => {
  const { store } = await open('?s=new');
  store.useApp.setState({ chats: [] });
  await store.setPerm('ask');
  await settle();
  expect(document.body.textContent).toContain('Ask first is on');
  await store.setPerm('full_access');
  await settle();
  expect(document.querySelector('[data-mode-menu]')?.textContent).toContain('Full access');
  expect(document.body.textContent).not.toContain('Ask first is on');
});

it('a long list of chats draws the newest, the open one, and more on request', async () => {
  const { store } = await open('?s=chat');
  const { project } = store.useApp.getState();
  const many = Array.from({ length: 120 }, (_, i) => ({ id: `n${i}`, project: project!, title: `Chat ${i}`, updated: 1000 - i }));
  store.useApp.setState({ chats: many, chat: 'n100' });
  await settle();
  const rows = () => [...document.querySelectorAll('[data-chat-row]')].map(r => r.getAttribute('data-chat-row'));
  expect([rows().length, rows().at(-1)]).toEqual([51, 'n100']);
  const more = () => document.querySelector<HTMLButtonElement>('[data-more-chats]');
  expect(more()!.textContent).toBe('Show 50 more (70 left)');
  await click(more());
  expect(more()!.textContent).toBe('Show 20 more');
  await click(more());
  expect([rows().length, new Set(rows()).size, more()]).toEqual([120, 120, null]);
});

it('a paused queue names the chat it waits for, and offers the way there', async () => {
  const { store } = await open('?s=chat&upnext=paused');
  const line = () => [...document.querySelectorAll('span')].find(x => x.textContent?.startsWith('Paused.'))?.parentElement;
  expect(line()!.textContent).toContain('The app restarted.');
  expect(line()!.querySelector('button')!.textContent).toBe('Continue');
  const queue = store.useApp.getState().queue!;
  store.useApp.setState({ queue: { ...queue, unclear: { chat: 'c2', title: 'Parser rewrite', project: 'p1' } } });
  await settle();
  expect(line()!.textContent).toContain('It is not clear whether a message in "Parser rewrite" reached Gemini.');
  await click(line()!.querySelector('button'));
  await settle();
  expect(store.useApp.getState().chat).toBe('c2');
  // There, the card in the thread is the way on.
  expect(line()?.querySelector('button') ?? null).toBeNull();
});
