// @vitest-environment jsdom
// The composer's model button and the notice above it, in the mock (found in the live checks 2026-12-15).
import { act } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });

describe('composer', () => {
  it('names the model only once the list is loaded, and never repeats the level', async () => {
    const r = await renderApp('?s=chat'); unmount = r.unmount;
    await settle(300);
    // Offline at start: no model list yet, and a saved choice with only a level.
    r.store.useApp.setState({ modes: null, choice: { level: 'High' } });
    await settle(50);
    expect(document.querySelector('[data-model-menu]')?.textContent?.trim()).toBe('Model High');
  });
  it('shows good news as a status in plain text and problems as an alert', async () => {
    const r = await renderApp('?s=chat'); unmount = r.unmount;
    await settle(300);
    r.store.showNotice('Progravity updated to 1.0.2.', true);
    await settle(50);
    expect([...document.querySelectorAll('section[role="status"]')].map(e => e.textContent).join()).toContain('updated to 1.0.2');
    r.store.showNotice('Could not save.');
    await settle(50);
    expect(document.querySelector('section[role="alert"]')?.textContent ?? '').toContain('Could not save.');
  });
  it('folds a long paste into a mark, sends it in full, and drops it with its mark', async () => {
    const r = await renderApp('?s=chat'); unmount = r.unmount;
    await settle(300);
    const box = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    const long = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`).join('\n');
    const paste = (text: string) => act(async () => {
      box.focus();
      const e = new Event('paste', { bubbles: true, cancelable: true });
      Object.assign(e, { clipboardData: { types: ['text/plain'], files: [], items: [], getData: () => text } });
      box.dispatchEvent(e);
      if (!e.defaultPrevented) box.setRangeText(text, box.selectionStart, box.selectionEnd, 'end');
    });
    await type(box, 'Look at this: ');
    box.setSelectionRange(14, 14);
    await paste(long.replace(/\n/g, '\r\n'));
    await settle(50);
    expect(r.store.useApp.getState().draft).toBe('Look at this: [Pasted text 1, 30 lines]');
    const sent: { text: string }[] = [];
    r.core('chat_send', a => { sent.push(a); throw 'Not now.'; });
    await act(() => r.store.send());
    expect(sent[0]?.text).toBe(`Look at this: ${long}`);
    const original = r.store.useApp.getState().chat;
    await act(async () => {
      r.store.useApp.setState({ chat: 'other' });
      r.store.setDraft('[Pasted text 1, 30 lines]');
      await r.store.send();
      r.store.useApp.setState({ chat: original });
    });
    expect(sent[1]?.text).toBe('[Pasted text 1, 30 lines]');
    // The mark is one piece for Backspace, and its paste goes from the list with it.
    expect(document.querySelector('[aria-label="Pasted text"]')!.textContent).toContain('line 1');
    box.setSelectionRange(box.value.length, box.value.length);
    await press('Backspace', {}, box);
    await settle(50);
    expect(r.store.useApp.getState().draft).toBe('Look at this: ');
    expect(document.querySelector('[aria-label="Pasted text"]')).toBeNull();
    // Into the box as it is.
    await paste(long);
    await settle(50);
    await click(button('Unfold'));
    expect(r.store.useApp.getState().draft).toContain('line 30');
  });
  it('goes through the older messages with the arrow keys, and never over a draft', async () => {
    const r = await renderApp('?s=chat'); unmount = r.unmount;
    await settle(300);
    const box = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    const draft = () => r.store.useApp.getState().draft;
    await act(async () => { r.store.useApp.setState(s => ({ messages: [{ role: 'user', text: 'An older one' }, ...s.messages] })); });
    box.focus();
    await press('ArrowUp', {}, box);
    const last = draft();
    await settle(50);
    await press('ArrowUp', {}, box);
    expect(draft()).not.toBe(last);
    await settle(50);
    await press('ArrowDown', {}, box);
    expect(draft()).toBe(last);
    await settle(50);
    await press('ArrowDown', {}, box);
    expect(draft()).toBe('');
    await type(box, 'My own words');
    await press('ArrowUp', {}, box);
    expect(draft()).toBe('My own words');
  });
  it('runs an own command while Gemini works, and its output waits for the next message', async () => {
    const r = await renderApp('?s=live'); unmount = r.unmount;
    await settle(300);
    const s = r.store.useApp.getState, box = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    const cards = () => [...document.querySelectorAll('#thread [aria-label="Local shell command"]')].map(c => c.textContent!);
    const waits = () => document.querySelector('[aria-label="Local shell outputs"]')?.textContent ?? '';
    const reads = r.store.useApp.getState().messages, before = cards().length;
    let end: (v: unknown) => void = () => {};
    r.core('chat_bang_run', (a: { chat: string; command: string }) => new Promise(done => { end = () => done({ chat: a.chat, entry: { id: 'b9', command: a.command, exit_code: 0, output: 'clean', truncated: false, duration_ms: 9, time: 9, included: true, later: true } }); }));
    r.core('chat_steer', () => 'q1');
    await type(box, '!git status');
    expect(button('Send when this reply ends'), 'a command does not wait').toBeFalsy();
    await click(button('Run local command'));
    await settle(50);
    // Beside it a message can still go to Gemini, but no second command.
    r.store.setDraft('!git diff'); await settle(50);
    expect((button('Run local command') as HTMLButtonElement).disabled).toBe(true);
    r.store.setDraft('And look at the tests'); await settle(50);
    expect((button('Tell Gemini now') as HTMLButtonElement).disabled).toBe(false);
    end(null);
    await settle(50);
    expect([s().draft, s().messages === reads, s().running]).toEqual(['And look at the tests', true, s().chat]);
    expect(cards().slice(before)).toEqual([expect.stringContaining('! git status')]);
    expect(cards().at(-1)).toContain('In your next message');
    expect(waits()).toContain('1 local shell output goes with your next message');
    // Gemini reads the message with a step, and the output with it.
    await r.emit('chat-tool', { chat: s().chat, turn: s().turn, tool: { name: 'read_file', ok: true, args: { path: 'a' }, steered: [{ id: 'q1', text: 'And look at the tests' }] } });
    await settle(50);
    expect(waits()).toBe('');
    expect(cards().at(-1)).toContain('Gemini has read it');
  });
  it('asks a side question while Gemini works, and only the message box can bring it into the chat', async () => {
    const r = await renderApp('?s=live'); unmount = r.unmount;
    await settle(300);
    const s = r.store.useApp.getState;
    expect(s().running).toBe(s().chat);
    const sent: string[] = [];
    r.core('chat_send', () => { sent.push('chat_send'); throw 'no'; });
    r.core('chat_steer', () => { sent.push('chat_steer'); throw 'no'; });
    r.core('chat_enqueue', () => { sent.push('chat_enqueue'); throw 'no'; });
    const box = document.querySelector<HTMLTextAreaElement>('#prompt')!, card = () => document.querySelector('[data-aside]');
    await type(box, '/btw Where is the flag?');
    expect(button('Ask at the side')).toBeTruthy();
    await press('Enter', {}, box);
    await settle(150);
    expect([sent, s().draft, s().running]).toEqual([[], '', s().chat]);
    expect(card()!.textContent).toContain('Where is the flag?');
    expect(card()!.textContent).toContain('beside the CSV writer');
    // Another one, written in the card; it can be stopped, and only one goes at a time.
    const field = document.querySelector<HTMLInputElement>('#aside')!;
    await type(field, 'And why there…');
    await act(() => new Promise<void>(done => { field.form!.requestSubmit(); setTimeout(done, 100); }));
    expect(card()!.textContent).toContain('2 of 2');
    await type(field, 'More');
    expect(field.form!.querySelector<HTMLButtonElement>('[type="submit"]')!.disabled).toBe(true);
    await click([...card()!.querySelectorAll('button')].find(b => b.textContent === 'Stop')!);
    await settle(50);
    expect(card()!.textContent).toContain('You stopped it.');
    await click(button('Earlier side question'));
    await click(button('Put in the message box'));
    expect(s().draft).toBe('From a side question, “Where is the flag?”:\n> In `src/commands/export.ts`. Gemini added the flag there, beside the CSV writer.\n>\n> The chat does not say why it is not in a file of its own.\n\n');
    expect(card()).toBeNull();
    // The command alone brings them back; what could not be asked stays in the box.
    r.store.setDraft('/side'); await act(() => r.store.sendWhileRunning('queue')); await settle(50);
    expect(card()!.textContent).toContain('2 of 2');
    await press('Escape', {}, document.querySelector('#aside'));
    expect(card()).toBeNull();
    r.core('aside_ask', () => { throw 'Gemini still answers your last side question here.'; });
    r.store.setDraft('/btw What now?'); await act(() => r.store.sendWhileRunning('steer')); await settle(50);
    expect([s().draft, sent]).toEqual(['/btw What now?', []]);
    // A command of the user's own with that name is theirs.
    r.store.useApp.setState({ prompts: [{ name: 'side', scope: 'project' }] });
    expect([r.store.isAsideCommand('/side x'), r.store.isAsideCommand('/btw x'), r.store.isAsideCommand('/sidebar')]).toEqual([false, true, false]);
  });
  it('shows the answer style beside the mode, only while the chat has one', async () => {
    const r = await renderApp('?s=chat&ownstyle'); unmount = r.unmount;
    await settle(300);
    const row = (name: string) => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find(e => e.textContent!.startsWith(name))!;
    const pill = () => document.querySelector<HTMLElement>('[data-style-menu]');
    expect(pill()).toBeNull();
    // By command, with a name that is none first.
    await type(document.querySelector<HTMLTextAreaElement>('#prompt')!, '/style loud');
    await act(async () => { await r.store.send(); });
    expect(r.store.useApp.getState().notice).toBe('Type /style and one of these: normal, explaining, diagram-first, short, teaching.');
    await type(document.querySelector<HTMLTextAreaElement>('#prompt')!, '/style teaching');
    await act(async () => { await r.store.send(); });
    await settle(50);
    expect([pill()?.textContent, r.store.useApp.getState().draft]).toEqual(['Teaching', '']);
    // By the menu, where it also goes away.
    await click(pill()!);
    await settle(100);
    expect(row('Teaching').getAttribute('aria-checked')).toBe('true');
    await click(row('Normal'));
    await settle(100);
    expect(pill()).toBeNull();
    // A new chat has its own.
    await act(async () => { r.store.useApp.setState({ chat: null }); await r.store.setStyle('short'); });
    await settle(50);
    expect([pill()?.textContent, r.store.useApp.getState().core?.settings.answerStyle]).toEqual(['Short', 'short']);
  });
  it('takes no click on Stop in the moment Send turned into it', async () => {
    const r = await renderApp('?s=chat'); unmount = r.unmount;
    await settle(300);
    let stops = 0;
    r.core('chat_stop', () => { stops += 1; return null; });
    // A reply starts by itself (a background result, a queued message) just as the user clicks Send.
    await act(async () => { r.store.useApp.setState({ draft: 'And the docs', running: r.store.useApp.getState().chat, turn: 77 }); });
    const stop = () => act(async () => { document.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!.click(); });
    await stop();
    expect(stops).toBe(0);
    expect(r.store.useApp.getState().draft).toBe('And the docs');
    await settle(450);
    await stop();
    expect(stops).toBe(1);
  });
});
