// Renders the whole app in jsdom with the design mock (mock.ts), for keyboard, focus and screen-reader
// tests. jsdom draws nothing, so layout (reflow at 400 % zoom, focus that a box hides) is not tested
// here but checked by hand on Windows.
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
  g.IntersectionObserver ??= class { observe() {} unobserve() {} disconnect() {} };
  // A formula is MathML, whose elements have no style in jsdom.
  if (!('style' in Element.prototype)) Object.defineProperty(Element.prototype, 'style', { get(this: { drawn?: object }) { return this.drawn ??= {}; } });
  Element.prototype.scrollIntoView ??= function () {};
  Range.prototype.getBoundingClientRect ??= () => new DOMRect();
}

/** Renders the app for a mock scene (`?s=chat`, `?s=ask`, …; see mock.ts) and waits for its timers.
 *  `core(cmd, answer)` replaces the mock core's answer to one command; `emit` sends an event as the core would. */
export async function renderApp(search: string, opts: { width?: number; ask?: boolean } = {}) {
  width = opts.width ?? 1280;
  install();
  document.body.innerHTML = '';
  history.replaceState(null, '', `/${search}`);
  vi.resetModules();
  const tauri = await import('../tauri');
  await tauri.connect();
  // A test's own answers (or refusals, by throwing) in place of the mock's.
  const answers = new Map<string, (args: never) => unknown>();
  const { asSent } = await import('../mock');
  const { invoke } = tauri.bridge;
  tauri.bridge.invoke = (async (cmd: never, args: never) => { const own = answers.get(cmd); return own ? asSent(await own(args)) : invoke(cmd, args); }) as typeof invoke;
  const heard = new Map<string, ((p: never) => void)[]>();
  const { listen } = tauri.bridge;
  tauri.bridge.listen = ((event: string, handle: (p: never) => void) => { heard.set(event, [...(heard.get(event) ?? []), handle]); return listen(event as never, handle); }) as typeof listen;
  const { createRoot } = await import('react-dom/client');
  const { App } = await import('../App');
  const store = await import('../store');
  const host = document.createElement('div');
  host.id = 'root';
  document.body.append(host);
  const root = createRoot(host);
  if (opts.ask) {
    // The message box over other programs, alone as in its own window.
    const { Ask } = await import('../Ask');
    await act(async () => { root.render(<Ask />); });
    await settle(50);
  } else {
    // Pre-resolve lazy Settings chunk in tests so synchronous openSettings() assertions don't race cold Vitest transforms.
    await import('../Settings');
    await act(async () => { root.render(<App />); void store.start(); });
    await settle(1000);
  }
  return { store, core: (cmd: string, answer: (args: never) => unknown) => { answers.set(cmd, answer); },
    emit: (event: string, payload: unknown) => act(async () => { heard.get(event)?.forEach(h => h(asSent(payload) as never)); }),
    unmount: () => act(() => root.unmount()) };
}

/** Typed text and choices are kept in local storage, some of it a moment later: none may reach the next test. */
export function forget() {
  window.dispatchEvent(new Event('beforeunload'));
  localStorage.clear();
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

/** Types into a field: `text` replaces what it holds, as a paste over a selection would. */
export async function type(el: HTMLInputElement | HTMLTextAreaElement, text: string) {
  await act(async () => {
    // Past React's own value tracking, so it sees a change.
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value')!.set!.call(el, text);
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

/** The button whose visible text or accessible name is `name`. */
export function button(name: string | RegExp): HTMLButtonElement | null {
  const all = [...document.querySelectorAll<HTMLButtonElement>('button')];
  const fits = (s: string | null | undefined) => s != null && (typeof name === 'string' ? s.trim() === name : name.test(s));
  return all.find(b => fits(b.getAttribute('aria-label')) || fits(b.textContent)) ?? null;
}
