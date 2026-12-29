// @vitest-environment jsdom
// The terminal pane in the mock: output that comes faster than it can be drawn, and mentioning it.
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const screen = () => document.querySelector('[aria-label="Terminal output and input"]')!;
const prompt = () => (document.getElementById('prompt') as HTMLTextAreaElement).value;

it('draws once per frame, and only the lines that changed', async () => {
  const { store, emit, unmount: end } = await renderApp('?s=chat&term');
  unmount = end;
  await settle(700);
  const id = store.useApp.getState().terminals.p1!.id;
  const put = (data: string) => emit('terminal-output', { project: 'p1', id, data });
  await put('\r\nbuild started\r\n');
  await settle();
  const line = [...screen().querySelectorAll('pre > span')].find(l => l.textContent === 'build started')!;
  const frames: FrameRequestCallback[] = [];
  const { requestAnimationFrame: real } = window;
  window.requestAnimationFrame = f => frames.push(f);
  try {
    for (const n of [1, 2, 3]) await put(`step ${n}\r\n`);
    expect(screen().textContent).not.toContain('step');
    // Continuous chunks coalesce onto one pending frame without cancelling/starving it.
    expect(frames.length).toBe(1);
    frames.splice(0).forEach(f => f(16));
    await settle();
    expect(screen().textContent).toContain('step 1step 2step 3');
  } finally { window.requestAnimationFrame = real; }
  await put('step 4\r\n');
  await settle();
  expect(screen().textContent).toContain('step 1step 2step 3step 4');
  expect([...screen().querySelectorAll('pre > span')]).toContain(line);
});

it('mentions the output when asked, and says so when there is none', async () => {
  const { store, emit, unmount: end } = await renderApp('?s=chat&term');
  unmount = end;
  await settle(700);
  const { id, project } = store.useApp.getState().terminals.p1!;
  await emit('terminal-output', { project, id, data: '\r\nfailed: 2 tests\r\n' });
  await click(button('Put the output in your message'));
  expect(prompt()).toContain('Output from the project terminal');
  expect(prompt()).toContain('failed: 2 tests');
  const typed = prompt();
  await click(button('Clear the terminal'));
  await click(button('Put the output in your message'));
  await settle();
  expect(prompt()).toBe(typed);
  expect(document.querySelector('[data-region="composer"]')!.textContent).toContain('The terminal has no output to mention yet.');
});
