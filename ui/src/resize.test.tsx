// @vitest-environment jsdom
// Resizing the sidebar and the panel by their edge (owner 2026-12-20): keys, limits, reset and the saved width.
import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { press, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
beforeEach(() => {
  // jsdom's window is 1024 px wide, which leaves the sidebar no room past its reset width.
  Object.defineProperty(window, 'innerWidth', { value: 1600, configurable: true });
  localStorage.clear();
});
afterEach(() => { unmount?.(); unmount = null; });
const open = async (search: string) => { const r = await renderApp(search, { width: 1600 }); unmount = r.unmount; };
const edge = (name: string) => document.querySelector<HTMLElement>(`[role="separator"][aria-label="${name}"]`)!;
const now = (name: string) => Number(edge(name).getAttribute('aria-valuenow'));
const saved = () => JSON.parse(localStorage.getItem('progravity.widths') ?? '{}');

describe('resizing the sidebar and the panel (owner 2026-12-20)', () => {
  it('moves the sidebar edge with the arrow keys, stops at its limits and resets', async () => {
    await open('?s=chat&chat=c1');
    const e = edge('Resize the sidebar');
    expect(e.getAttribute('aria-orientation')).toBe('vertical');
    expect(now('Resize the sidebar')).toBe(264);
    e.focus();
    await press('ArrowRight');
    expect(now('Resize the sidebar')).toBe(280);
    await press('ArrowLeft', { shiftKey: true });
    expect(now('Resize the sidebar')).toBe(216);
    await press('Home');
    expect(now('Resize the sidebar')).toBe(200);
    await press('End');
    expect(now('Resize the sidebar')).toBe(420);
    expect(saved().sidebar).toBe(420);
    await act(async () => { e.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })); });
    expect(now('Resize the sidebar')).toBe(264);
    await press('ArrowRight');
    await press('Enter');
    expect(now('Resize the sidebar')).toBe(264);
  });

  it('widens the panel when its edge moves left, and keeps the width after a restart', async () => {
    await open('?s=chat&chat=c1');
    const e = edge('Resize the panel');
    expect(now('Resize the panel')).toBe(320);
    e.focus();
    await press('ArrowLeft');
    expect(now('Resize the panel')).toBe(336);
    expect(saved().panel).toBe(336);
    unmount?.(); unmount = null;
    await open('?s=chat&chat=c1');
    expect(now('Resize the panel')).toBe(336);
    expect(document.querySelector<HTMLElement>('[data-region="panel"]')!.style.width).toContain('336px');
  });

  it('never lets the chat fall below its minimum width', async () => {
    Object.defineProperty(window, 'innerWidth', { value: 1100, configurable: true });
    await open('?s=chat&chat=c1');
    edge('Resize the sidebar').focus();
    await press('End');
    // 1100 − (320 panel + 24 gaps) − 440 chat = 316
    expect(now('Resize the sidebar')).toBe(316);
    await settle(10);
  });
});
