// @vitest-environment jsdom
// The composer's model button and the notice above it, in the mock (found in the live checks 2026-12-15).
import { afterEach, describe, expect, it } from 'vitest';
import { renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; });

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
    expect(document.querySelector('.pointer-events-auto[role="status"]')?.textContent ?? '').toContain('updated to 1.0.2');
    r.store.showNotice('Could not save.');
    await settle(50);
    expect(document.querySelector('.pointer-events-auto[role="alert"]')?.textContent ?? '').toContain('Could not save.');
  });
});
