// @vitest-environment jsdom
// The message box that a shortcut opens over any program, and the setting for its shortcut, in the mock.
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async () => { const r = await renderApp('?view=ask', { ask: true }); unmount = r.unmount; return r; };
const box = () => document.querySelector<HTMLTextAreaElement>('#prompt')!;

it('sends a new chat to the chosen project and says what happens next', async () => {
  localStorage.setItem('progravity.newChatMode', '"plan"');
  localStorage.setItem('progravity.mode', '{"mode":"Neon","level":"High"}');
  const { core } = await open();
  const calls: [string, unknown][] = [];
  core('ask_send', a => { calls.push(['send', a]); return { chat: 'c9', waits: false, tells: true }; });
  core('ask_open', a => { calls.push(['open', a]); });
  expect(document.activeElement).toBe(box());
  await click(button(/^Project: /));
  await click([...document.querySelectorAll<HTMLElement>('[role="option"]')].find(o => o.textContent === 'portfolio-site')!);
  expect(document.activeElement).toBe(box());
  await type(box(), 'What is left to do?');
  // Shift+Enter is a new line, as in the app.
  await press('Enter', { shiftKey: true }, box());
  expect(calls).toEqual([]);
  await press('Enter', {}, box());
  expect(calls[0]).toEqual(['send', { project: 'p2', text: 'What is left to do?', mode: 'Neon', level: 'High', permission: 'plan' }]);
  expect(document.body.textContent).toContain('Sent. A notification tells you when Gemini is done.');
  await click(button('Open chat'));
  expect(calls[1]).toEqual(['open', { chat: 'c9' }]);
  expect(localStorage.getItem('progravity.askDraft')).toBe('""');
});

it('keeps what was written when it is closed or refused', async () => {
  const { core } = await open();
  let closed = 0;
  core('ask_close', () => { closed += 1; });
  core('ask_send', () => { throw 'Wait for the account change or restart before queueing a message.'; });
  await type(box(), 'Half a thought');
  await press('Enter', {}, box());
  expect(document.querySelector('[role="alert"]')!.textContent).toContain('Wait for the account change');
  expect(box().value).toBe('Half a thought');
  // Esc shuts the open list first, then the box.
  await click(button(/^Project: /));
  await press('Escape');
  expect([closed, document.querySelector('[role="listbox"]')]).toEqual([0, null]);
  await press('Escape', {}, box());
  expect(closed).toBe(1);
  unmount?.();
  await open();
  expect(box().value).toBe('Half a thought');
});

it('changes the shortcut to a pressed combination and says why one does not work', async () => {
  const r = await renderApp('?s=settings'); unmount = r.unmount;
  await settle(300);
  const change = () => button(/^Change the shortcut/);
  expect(change()!.textContent).toBe('Alt+Shift+Space');
  await click(change());
  const listening = button('Press the new combination')!;
  listening.focus();
  await press('Alt', { keyCode: 18, altKey: true } as KeyboardEventInit, listening);
  await press('g', { keyCode: 71, altKey: true, ctrlKey: true } as KeyboardEventInit, listening);
  expect(document.querySelector('[data-setting="Shortcut for it"] [role="alert"]')!.textContent).toContain('Another program uses this combination');
  await press('j', { keyCode: 74, altKey: true, ctrlKey: true } as KeyboardEventInit, listening);
  expect(change()!.textContent).toBe('Ctrl+Alt+J');
});

it('does not overwrite main-window drafts in localStorage on close', async () => {
  const saved = JSON.stringify({ 'chat:c1': { text: 'important draft', at: 1 } });
  localStorage.setItem('progravity.drafts', saved);
  await open();
  // Simulate the main window editing a draft while Quick Ask is open, then closing Quick Ask.
  const updated = JSON.stringify({ 'chat:c1': { text: 'newer main-window draft', at: 2 } });
  localStorage.setItem('progravity.drafts', updated);
  window.dispatchEvent(new Event('beforeunload'));
  expect(localStorage.getItem('progravity.drafts')).toBe(updated);
});
