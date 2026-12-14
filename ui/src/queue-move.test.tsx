// @vitest-environment jsdom
// Moving queued messages (v1.0.2 task 32): the keys, the focus and what a screen reader hears, in the mock.
import { afterEach, describe, expect, it } from 'vitest';
import { click, press, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; };
const active = () => document.activeElement as HTMLElement | null;
describe('moving queued messages (v1.0.2, owner 2026-12-14)', () => {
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
    click(document.querySelector('[data-queue-id="m2"] [data-qf="up"]'));
    await settle(200);
    expect(own()).toEqual(['s1', 'm2', 'm1']);
  }, 20_000);
});
