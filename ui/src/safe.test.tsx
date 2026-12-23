// @vitest-environment jsdom
// A part that fails to draw takes only itself off the screen, and never the window's own buttons.
import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
beforeEach(() => { vi.spyOn(console, 'error').mockImplementation(() => {}); });
afterEach(() => { unmount?.(); unmount = null; vi.restoreAllMocks(); vi.doUnmock('./Palette'); vi.doUnmock('./Thread'); forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; return r; };
const alerts = () => [...document.querySelectorAll('[role="alert"]')].map(a => a.textContent);

it('a dialog that fails to draw leaves the rest of the window and can be closed', async () => {
  let broken = true;
  vi.doMock('./Palette', () => ({ CommandPalette: () => { if (broken) throw new Error('bad item'); return null; } }));
  const { store } = await open('?s=chat');
  store.setPalette(true);
  await settle();
  expect(alerts().join()).toContain("Couldn't show this command palette.");
  expect(document.getElementById('prompt')).not.toBeNull();
  expect(button('Close')).not.toBeNull();
  broken = false;
  await click([...document.querySelectorAll('[role="alert"] button')].find(b => b.textContent === 'Close')!);
  expect(alerts()).toEqual([]);
  expect(store.useApp.getState().palette).toBe(false);
});

it('an error in one chat is gone in the next one', async () => {
  vi.doMock('./Thread', async load => {
    const real = await load<typeof import('./Thread')>();
    const { useApp } = await import('./store');
    return { ...real, Thread: () => { if (useApp(s => s.chat) === 'c1') throw new Error('bad message'); return <p>Another chat</p>; } };
  });
  const { store } = await open('?s=chat');
  expect(alerts().join()).toContain("Couldn't show this chat.");
  await act(async () => { await store.selectChat('c2'); });
  await settle();
  expect(alerts()).toEqual([]);
  expect(document.body.textContent).toContain('Another chat');
});

it('an error outside every guarded part keeps the window buttons and offers Reload', async () => {
  document.body.innerHTML = '<div id="root"></div>';
  vi.resetModules();
  const tauri = await import('./tauri');
  await tauri.connect();
  const { createRoot } = await import('react-dom/client');
  const { RootSafe } = await import('./RootSafe');
  const closed = vi.spyOn(tauri.bridge.win, 'close');
  const root = createRoot(document.getElementById('root')!);
  const Broken = () => { throw new Error('no such thing'); };
  await act(async () => { root.render(<RootSafe><Broken /></RootSafe>); });
  unmount = () => act(() => root.unmount());
  expect(alerts().join()).toContain('no such thing');
  expect(button('Reload')).not.toBeNull();
  await click(button('Close'));
  expect(closed).toHaveBeenCalled();
});
