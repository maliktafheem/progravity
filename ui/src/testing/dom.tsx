// Renders the whole app in jsdom with the design mock (mock.ts), for keyboard, focus and screen-reader
// tests. jsdom draws nothing, so layout (reflow at 400 % zoom, focus that a box hides) is not tested
// here: docs/accessibility-checklist.md lists what is checked by hand on Windows.
import { act } from 'react';
import { vi } from 'vitest';

/** The window width matchMedia answers for: below 720 px the sidebar folds, below 1000 px the panel. */
let width = 1280;

function install() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  window.matchMedia = ((query: string) => {
    const max = /max-width:\s*(\d+)px/.exec(query);
    return { matches: max ? width <= Number(max[1]) : false, media: query, onchange: null,
      addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false };
  }) as typeof window.matchMedia;
  // Find in chat paints with the CSS Custom Highlight API, which jsdom lacks.
  const g = globalThis as Record<string, unknown>;
  g.CSS ??= {};
  (g.CSS as Record<string, unknown>).highlights ??= new Map();
  g.Highlight ??= class { priority = 0; constructor(..._r: unknown[]) {} };
  g.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} };
  Element.prototype.scrollIntoView ??= function () {};
}

/** Renders the app for a mock scene (`?s=chat`, `?s=ask`, …; see mock.ts) and waits for its timers. */
export async function renderApp(search: string, opts: { width?: number } = {}) {
  width = opts.width ?? 1280;
  install();
  document.body.innerHTML = '';
  history.replaceState(null, '', `/${search}`);
  vi.resetModules();
  const { connect } = await import('../tauri');
  await connect();
  const { createRoot } = await import('react-dom/client');
  const { App } = await import('../App');
  const store = await import('../store');
  const host = document.createElement('div');
  host.id = 'root';
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => { root.render(<App />); void store.start(); });
  await settle(1000);
  return { store, unmount: () => act(() => root.unmount()) };
}

/** Lets the mock's timers (scenes start 300 to 900 ms in) and React's updates run. */
export async function settle(ms = 50) {
  await act(async () => { await new Promise(r => setTimeout(r, ms)); });
}

/** A key press on the focused element (or `target`), as the browser would send it. */
export async function press(key: string, init: KeyboardEventInit = {}, target: Element | null = document.activeElement) {
  await act(async () => { (target ?? document.body).dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init })); });
}

export async function click(el: Element | null) {
  if (!el) throw new Error('nothing to click');
  await act(async () => { (el as HTMLElement).click(); });
}

/** The button whose visible text or accessible name is `name`. */
export function button(name: string | RegExp): HTMLButtonElement | null {
  const all = [...document.querySelectorAll<HTMLButtonElement>('button')];
  const fits = (s: string | null | undefined) => s != null && (typeof name === 'string' ? s.trim() === name : name.test(s));
  return all.find(b => fits(b.getAttribute('aria-label')) || fits(b.textContent)) ?? null;
}
