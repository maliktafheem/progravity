// @vitest-environment jsdom
// Moving queued messages (v1.0.2 task 32): the keys, the focus and what a screen reader hears, in the mock.
import { afterEach, describe, expect, it } from 'vitest';
import { click, press, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; };
const active = () => document.activeElement as HTMLElement | null;
describe('moving queued messages', () => {
  const order = () => [...document.querySelectorAll('[data-region="panel"] [data-queue-id]')].map(li => li.getAttribute('data-queue-id'));
  const said = () => document.querySelector('[data-region="panel"] [role="status"]')?.textContent;
  it('moves across chats with Alt+Up and Alt+Down, keeps focus on the row and says the new place', async () => {
    await open('?s=chat&upnext');
    await settle(400);
    expect(order()).toEqual(['g1', 'g2', 'g3', 'g4']);
    const row = (id: string) => document.querySelector<HTMLElement>(`[data-queue-id="${id}"] [data-qf="row"]`)!;
    row('g3').focus();
    await press('ArrowUp', { altKey: true });
    await settle(200);
    expect(order()).toEqual(['g1', 'g3', 'g2', 'g4']);
    expect(active()?.closest('[data-queue-id]')?.getAttribute('data-queue-id')).toBe('g3');
    expect(said()).toBe('Moved to place 2 of 4');
    await press('ArrowDown', { altKey: true });
    await press('ArrowDown', { altKey: true });
    await settle(200);
    expect(order()).toEqual(['g1', 'g2', 'g4', 'g3']);
    expect(said()).toBe('Moved to place 4 of 4');
    // The last row has no way down, the first none up; a plain arrow key moves nothing.
    expect(document.querySelector<HTMLButtonElement>('[data-queue-id="g3"] [data-qf="down"]')!.disabled).toBe(true);
    expect(document.querySelector<HTMLButtonElement>('[data-queue-id="g1"] [data-qf="up"]')!.disabled).toBe(true);
    await press('ArrowUp');
    await settle(100);
    expect(order()).toEqual(['g1', 'g2', 'g4', 'g3']);
  }, 20_000);

  it('moves within the chat\'s own list above the message box, past its own messages only', async () => {
    await open('?s=queue');
    await settle(500);
    const own = () => [...document.querySelectorAll('[aria-label="Waiting messages"] [data-queue-id]')].map(li => li.getAttribute('data-queue-id'));
    expect(own()).toEqual(['s1', 'm1', 'm2']);
    expect(document.querySelector('[data-queue-id="s1"] [data-qf="up"]'), 'steering never moves').toBeNull();
    await click(document.querySelector('[data-queue-id="m2"] [data-qf="up"]'));
    await settle(200);
    expect(own()).toEqual(['s1', 'm2', 'm1']);
  }, 20_000);
});

describe('waiting messages as one', () => {
  it('joins them on a press, and the offer goes', async () => {
    await open('?s=queue');
    await settle(500);
    const list = () => document.querySelector('[aria-label="Waiting messages"]')!;
    expect(list().textContent).toContain('2 messages, 2 replies');
    const join = [...list().querySelectorAll('button')].find(b => b.textContent === 'Send as one')!;
    await click(join);
    await settle(200);
    expect(list().querySelectorAll('[data-queue-id]')).toHaveLength(2);
    expect(list().textContent).not.toContain('Send as one');
  }, 20_000);
});

describe('the queue and the message box in a narrow window', () => {
  it('keeps a long queued text on its label\'s line, and Stop in one group with the two ways to send', async () => {
    await open('?s=queue');
    await settle(500);
    expect(document.querySelector('[aria-label="Waiting messages"]')!.textContent).toMatch(/^Waiting messages are paused\. The reply ended with an error\.Continue/);
    // jsdom has no layout: what may wrap is read from which controls share a group.
    const text = document.querySelector('[data-queue-id="m2"] [data-queued-text]')!;
    expect(text.parentElement!.textContent).toMatch(/^ThenAnd bump the minor version/);
    expect(text.parentElement!.className).not.toContain('flex-wrap');
    expect(text.parentElement!.querySelector('button')).toBeNull();
    const group = document.querySelector('[data-send-group]')!;
    const names = [...group.querySelectorAll('button')].map(b => b.getAttribute('aria-label') ?? b.textContent);
    expect(names).toEqual(expect.arrayContaining(['Send when this reply ends', 'Stop', 'Tell Gemini now']));
    expect(group.className).not.toContain('flex-wrap');
  }, 20_000);

  it('says Sending at every width, since the thread shows nothing of the message yet', async () => {
    const r = await renderApp('?s=chat');
    unmount = r.unmount;
    await settle(300);
    r.store.useApp.setState({ sending: true, draft: 'Add a test' });
    await settle(50);
    const word = document.querySelector('[data-activity]')!;
    expect(word.textContent).toBe('Sending');
    expect(word.className).not.toContain('sr-only');
  }, 20_000);
});
