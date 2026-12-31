// @vitest-environment jsdom
// The rewind and handoff dialogs in the mock: what they show first, and that typed text stays.
import { afterEach, describe, expect, it } from 'vitest';
import type { QuitWork } from './tauri';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(400);
  return r;
};
const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]')!;

describe('rewind', () => {
  const rows = () => [...dialog().querySelectorAll<HTMLElement>('[aria-label="Choose a point in the chat"] [role="radio"]')];
  const chosen = () => rows().findIndex(r => r.getAttribute('aria-checked') === 'true');

  it('opens at the last turn, with what it will do outside the scrolling list', async () => {
    const into = Element.prototype.scrollIntoView;
    const seen: Element[] = [];
    Element.prototype.scrollIntoView = function (this: Element) { seen.push(this); };
    try {
      await open('?s=chat&rewind');
      expect(rows()).toHaveLength(24);
      expect(chosen()).toBe(23);
      expect(seen.at(-1)).toBe(rows()[23]);
      expect(document.activeElement).toBe(rows()[23]);
      const files = dialog().querySelector('[data-rewind-says]')!;
      expect(files.textContent).toBe('The reply after this point leaves this chat, and 2 files go back to how they were then.');
      const list = rows()[0].closest('.overflow-y-auto')!;
      expect(list.contains(files)).toBe(false);
      expect(list.contains(dialog().querySelector('[aria-label="What goes back"]'))).toBe(false);
      // Turns of different days read apart.
      const times = rows().map(r => r.querySelector('.tabular-nums')!.textContent);
      expect(new Set(times).size).toBe(24);
    } finally { Element.prototype.scrollIntoView = into; }
  });

  it('moves between the turns with the arrow keys, Home and End', async () => {
    await open('?s=chat&rewind');
    await press('ArrowUp');
    expect(chosen()).toBe(22);
    expect(document.activeElement).toBe(rows()[22]);
    expect(rows().filter(r => r.tabIndex === 0)).toEqual([rows()[22]]);
    await press('Home');
    expect(chosen()).toBe(0);
    await press('ArrowDown');
    expect(chosen()).toBe(1);
    await press('End');
    expect(chosen()).toBe(23);
  });

  it('names what cannot go back, and puts back what commands changed', async () => {
    const { core } = await open('?s=chat&rewind');
    const point = () => dialog().querySelector('[data-restore-point]');
    expect(dialog().querySelector('[data-rewind-lost]')).toBeNull();
    await press('ArrowUp');
    expect(dialog().querySelector('[data-rewind-lost]')!.textContent).toContain('src/old-format.ts');
    const calls: unknown[] = [];
    core('restore_reply_files', a => { calls.push(a); return { files: ['dist/a.js', 'b.lock'], skipped: ['.env'], preview: `p${calls.length}`, applied: !!(a as { confirm?: string }).confirm }; });
    await click(button('See what changed'));
    await settle();
    expect(point()!.textContent).toContain('2 files differ from before');
    expect(point()!.textContent).toContain('dist/a.js');
    expect(point()!.textContent).toContain('Not kept, so not put back: .env.');
    await click(button('Put them back'));
    await settle();
    expect(point()!.textContent).toContain('2 files are as before');
    await click([...point()!.querySelectorAll('button')].find(b => b.textContent === 'Undo')!);
    await settle(200);
    expect(calls).toEqual([{ chat: 'c1', reply: 't22' }, { chat: 'c1', reply: 't22', confirm: 'p1' }, { chat: 'c1', reply: 't22', undo: 'p2' }, { chat: 'c1', reply: 't22', undo: 'p2', confirm: 'p3' }]);
    core('restore_reply_files', () => { throw 'There is no restore point for this reply in this folder.'; });
    await click(button('See what changed'));
    await settle();
    expect(point()!.querySelector('[role="alert"]')!.textContent).toContain('no restore point');
    // Before the first of them there is nothing kept.
    await press('Home');
    await click([...dialog().querySelectorAll('[role="radio"]')].find(b => b.textContent === 'Chat only')!);
    expect(point()).toBeNull();
  });
});

describe('compact, and continue in a new chat', () => {
  const summary = () => dialog().querySelector<HTMLTextAreaElement>('#handoff-summary')!;

  it('compact is its main action, with a summary to read only; a refusal keeps the notes', async () => {
    const { core } = await open('?s=chat&handoff=compact');
    const calls: unknown[] = [];
    core('chat_compact', a => { calls.push(a); throw 'Handoff notes can be at most 8,000 bytes.'; });
    expect(dialog().textContent).toContain("Shorten this chat's memory");
    expect(summary().readOnly).toBe(true);
    const notes = dialog().querySelector<HTMLInputElement>('#compact-notes')!;
    expect(document.activeElement).toBe(notes);
    await type(notes, 'the parser');
    await click(button('Shorten it'));
    await settle();
    expect(calls).toEqual([{ chat: 'c1', notes: 'the parser' }]);
    expect(dialog().querySelector('[role="alert"]')?.textContent).toContain('8,000 bytes');
    expect(notes.value).toBe('the parser');
    core('chat_compact', () => null);
    await press('Enter', {}, notes);
    await settle(300);
    expect(dialog()).toBeNull();
  });

  it('a title the chat gets meanwhile does not take back what was typed', async () => {
    const { store, core } = await open('?s=chat&handoff=compact');
    let reads = 0;
    core('chat_handoff_preview', () => { reads++; return { tokens: 1, preamble: 'Again', preamble_tokens: 1, has_snapshot: false }; });
    await click(button('Continue in a new chat instead'));
    await settle();
    expect(summary().readOnly).toBe(false);
    expect(document.activeElement).toBe(summary());
    await type(summary(), 'My own summary');
    await type(dialog().querySelector<HTMLInputElement>('#fork-title')!, 'Part two');
    store.useApp.setState(s => ({ chats: s.chats.map(c => (c.id === 'c1' ? { ...c, title: 'Named now' } : c)) }));
    await settle();
    expect(summary().value).toBe('My own summary');
    expect(reads).toBe(0);
    const sent: unknown[] = [];
    core('chat_fork', a => { sent.push(a); throw 'No room.'; });
    await click(button('Start the new chat'));
    await settle();
    expect(sent).toEqual([{ chat: 'c1', preamble: 'My own summary', title: 'Part two' }]);
  });
});

describe('quit while something runs', () => {
  const asked = async (work: QuitWork) => {
    const r = await open('?s=chat');
    const answers: unknown[] = [];
    r.core('quit_answer', a => { answers.push(a); return null; });
    await r.emit('quit-asked', work);
    await settle(100);
    return { ...r, answers };
  };

  it('says what runs, starts on the safe answer, and Esc keeps running', async () => {
    const { answers } = await asked({ chats: 2, commands: true });
    expect(dialog().textContent).toContain('Gemini is still working in 2 chats and a command is running.');
    expect(document.activeElement).toBe(button('Keep running'));
    // A screen reader hears what runs with the title.
    const said = dialog().getAttribute('aria-describedby');
    expect(document.getElementById(said!)?.textContent).toContain('2 chats');
    await press('Escape');
    await settle(300);
    expect(answers).toEqual([{ quit: false, leaveRunning: false }]);
    expect(dialog()).toBeNull();
  });

  it('quits only on Quit anyway, and a refusal says why', async () => {
    const { answers, core } = await asked({ chats: 0, commands: true });
    expect(dialog().textContent).toContain('A command is still running. Quitting ends it.');
    await click(button('Quit anyway'));
    await settle();
    expect(answers).toEqual([{ quit: true, leaveRunning: false }]);
    expect(dialog()).not.toBeNull();
    core('quit_answer', () => { throw 'This command is not available in this window.'; });
    await click(button('Quit anyway'));
    await settle(300);
    expect(dialog()).toBeNull();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('not available');
  });

  it('offers to leave a command running that can go on without the app', async () => {
    const { answers } = await asked({ chats: 0, commands: false, terminal: true, waiting: ['c2'], until: Date.now() + 60_000, runners: ['python train.py'] });
    const text = dialog().textContent;
    for (const part of ['A command in your terminal', 'A chat waits to go on by itself, when the usage limit resets', 'This command can go on without Progravity', 'python train.py']) expect(text).toContain(part);
    expect(document.activeElement).toBe(button('Don’t quit'));
    await click(button('Leave it running and quit'));
    await settle();
    expect(answers).toEqual([{ quit: true, leaveRunning: true }]);
  });
});
