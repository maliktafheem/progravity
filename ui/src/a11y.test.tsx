// @vitest-environment jsdom
// Keyboard, focus and screen-reader checks over the whole app, drawn from the design mock. jsdom does
// no layout, so reflow at 400 % zoom and colour contrast are checked by hand (docs/accessibility-checklist.md).
import { afterEach, describe, expect, it } from 'vitest';
import axe from 'axe-core';
import { button, click, press, renderApp, settle } from './testing/dom';
import { keepFocus } from './ui';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; });
const open = async (search: string, width?: number) => {
  const r = await renderApp(search, { width });
  unmount = r.unmount;
  return r.store;
};
const active = () => document.activeElement as HTMLElement | null;
const region = () => active()?.closest('[data-region]')?.getAttribute('data-region') ?? null;

describe('names, roles and states (axe)', () => {
  // Contrast needs real layout and colours; "region" wants every bit of text in a landmark, which a
  // desktop window's title bar and floating cards are not.
  const rules = { 'color-contrast': { enabled: false }, region: { enabled: false } };
  const scenes: [string, number?][] = [
    ['?s=chat'], ['?s=chat&fold'], ['?s=ask'], ['?s=question'], ['?s=plan'], ['?s=step'], ['?s=queue'], ['?s=chat&git'],
    ['?s=new'], ['?s=welcome'], ['?s=limit'], ['?s=settings'], ['?s=settings&section=about'], ['?s=settings&section=permissions'],
    ['?s=chat&nav', 600], ['?s=settings', 400],
    // Harness² (start dialog, the run in each stage the mock offers, the result, library and limits) and
    // the Phase 3 flow features (UI review 2026-12-12).
    ['?s=chat&harness=running'], ['?s=chat&harness=paused'], ['?s=chat&harness=failed'], ['?s=chat&harness=done'],
    ['?s=chat&harness=result'], ['?s=chat&harness=result', 540], ['?s=chat&harness=start'],
    ['?s=settings&section=instructions&harness=done'], ['?s=settings&section=usage'], ['?s=settings&section=storage'],
    ['?s=live&quiet'], ['?s=live&steer'], ['?s=live', 900], ['?interrupted'], ['?upnext=held'], ['?s=chat&organize&picked'],
  ];
  it.each(scenes)('%s has no violations', async (scene, width) => {
    await open(scene, width);
    const r = await axe.run(document.body, { resultTypes: ['violations'], rules });
    expect(r.violations.map(v => `${v.id}: ${v.nodes.map(n => n.html.slice(0, 120)).join(' | ')}`)).toEqual([]);
  }, 20_000);

  it('a turn\'s model and mode are beside its fold button, not inside it', async () => {
    await open('?s=chat&fold');
    const folds = [...document.querySelectorAll('[data-fold]')];
    expect(folds.length).toBeGreaterThan(0);
    for (const b of folds) expect(b.querySelector('[data-meta], [tabindex]')).toBeNull();
  });
});

describe('Harness² and flow features (UI review 2026-12-12)', () => {
  const close = () => { unmount?.(); unmount = null; };
  const radios = (group: string) => [...document.querySelectorAll<HTMLElement>(`[role="radiogroup"][aria-label="${group}"] [role="radio"]`)];

  it('the run\'s usage limits are the app\'s own choices, not a native select', async () => {
    const store = await open('?s=settings&section=usage');
    expect(document.querySelector('select')).toBeNull();
    const win = radios('Pause at this share of the 5-hour window');
    expect(win.map(r => r.textContent)).toEqual(['50 %', '70 %', '80 %', '90 %', '95 %']);
    expect(win.find(r => r.getAttribute('aria-checked') === 'true')?.textContent).toBe('90 %');
    await click(win.find(r => r.textContent === '80 %')!);
    await settle();
    expect(store.useApp.getState().core?.settings.harnessWindow).toBe(80);
    expect(store.useApp.getState().core?.settings.harnessWeekly ?? 95).toBe(95);
    expect(radios('Pause at this share of the weekly limit').find(r => r.getAttribute('aria-checked') === 'true')?.textContent).toBe('95 %');
  });

  it('a schedule that starts a harness run passes axe', async () => {
    await open('?s=settings&section=schedules');
    await click(button('New schedule'));
    await click(radios('What the schedule starts').find(r => r.textContent === 'A harness run')!);
    expect(document.querySelector('label[for="sched-prompt"]')?.textContent).toBe('Task');
    const r = await axe.run(document.body, { resultTypes: ['violations'], rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } });
    expect(r.violations.map(v => v.id)).toEqual([]);
  }, 20_000);

  it('Keep paused and Resume keep their visible words in their names (WCAG 2.5.3)', async () => {
    await open('?interrupted');
    const rows = [...document.querySelectorAll<HTMLButtonElement>('[data-interrupted] li button')];
    expect(rows.length).toBe(4);
    for (const b of rows) expect(b.getAttribute('aria-label')!.startsWith(b.textContent!.trim())).toBe(true);
  });

  it('marks that contrast themes would drop carry the attributes their forced-colours rules use', async () => {
    await open('?s=chat&organize&picked&waiting&unread');
    const picked = document.querySelectorAll('[data-chat-row][data-picked]');
    expect(picked.length).toBe(3);
    expect(document.querySelectorAll('[data-chat-row]:not([data-picked])').length).toBeGreaterThan(0);
    expect([...document.querySelectorAll('[data-dot]')].map(d => d.getAttribute('aria-label'))).toEqual(['Waiting for you']);
    close();
    await open('?s=chat&unread');
    expect([...document.querySelectorAll('[data-dot]')].map(d => d.getAttribute('aria-label'))).toEqual(['New reply']);
    close();
    await open('?s=settings&section=storage');
    const parts = [...document.querySelectorAll('[data-storage-part]')];
    expect(parts.length).toBeGreaterThan(3);
    for (const p of parts) expect(p.querySelector('[data-meter] > [data-meter-fill]')).not.toBeNull();
  });
});

describe('F6 moves between the main regions', () => {
  it('goes sidebar, conversation, message box, panel and round again; Shift goes back', async () => {
    await open('?s=chat');
    document.getElementById('prompt')!.focus();
    expect(region()).toBe('composer');
    const seen: (string | null)[] = [];
    for (let i = 0; i < 4; i++) { await press('F6'); seen.push(region()); }
    expect(seen).toEqual(['panel', 'sidebar', 'conversation', 'composer']);
    expect(active()?.id).toBe('prompt');
    // The sidebar lands on the open chat, not its first button.
    await press('F6'); await press('F6');
    expect(active()?.getAttribute('aria-current')).toBe('page');
    await press('F6', { shiftKey: true });
    expect(region()).toBe('panel');
  });

  it('does nothing under a dialog, which keeps focus', async () => {
    const store = await open('?s=chat');
    store.useApp.setState({ keys: true });
    await settle();
    const before = active();
    await press('F6');
    expect(active()).toBe(before);
  });

  it('in Settings it goes between the sections and the page', async () => {
    await open('?s=settings');
    document.querySelector<HTMLElement>('[aria-label="Settings sections"] button')!.focus();
    await press('F6');
    expect(active()?.getAttribute('data-region')).toBe('settings-page');
    await press('F6');
    expect(region()).toBe('settings-nav');
    expect(active()?.getAttribute('aria-current')).toBe('page');
  });

  it('the conversation takes focus, so the arrow and Page keys scroll it', async () => {
    await open('?s=chat');
    const thread = document.getElementById('thread')!;
    expect(thread.tabIndex).toBe(0);
    expect(thread.getAttribute('role')).toBe('region');
    expect(thread.getAttribute('aria-label')).toBe('Conversation');
  });
});

describe('tabs answer the arrow keys', () => {
  it('questions: arrows move between the questions, one tab stop for the row', async () => {
    await open('?s=question');
    const tabs = () => [...document.querySelectorAll<HTMLElement>('[role="tablist"][aria-label="Questions"] [role="tab"]')];
    expect(tabs().map(t => t.tabIndex)).toEqual([0, -1]);
    tabs()[0].focus();
    await press('ArrowRight');
    expect(tabs()[1].getAttribute('aria-selected')).toBe('true');
    expect(active()).toBe(tabs()[1]);
    expect(tabs().map(t => t.tabIndex)).toEqual([-1, 0]);
    await press('ArrowRight');
    expect(active()).toBe(tabs()[0]);
    await press('End');
    expect(active()).toBe(tabs()[1]);
    await press('ArrowDown');
    expect(active()).toBe(tabs()[1]);
  });

  it('Git: Uncommitted and vs main', async () => {
    await open('?s=chat&git');
    await settle(300);
    const list = document.querySelector<HTMLElement>('[role="tablist"][aria-label="Changes shown"]');
    expect(list).not.toBeNull();
    const tabs = [...list!.querySelectorAll<HTMLElement>('[role="tab"]')];
    tabs[0].focus();
    await press('ArrowLeft');
    const now = [...list!.querySelectorAll<HTMLElement>('[role="tab"]')];
    expect(now[1].getAttribute('aria-selected')).toBe('true');
    expect(active()).toBe(now[1]);
  });
});

describe('focus is never dropped', () => {
  it('Next on a question puts focus on the next question\'s first choice', async () => {
    await open('?s=question');
    await click(document.querySelector('[data-ask] input[type="radio"]'));
    const next = button('Next')!;
    next.focus();
    await click(next);
    const now = active() as HTMLInputElement;
    expect(now.tagName).toBe('INPUT');
    expect(now.type).toBe('checkbox');
    expect(now.closest('fieldset')?.textContent).toContain('Which other formats');
  });

  it('answering a question leaves focus in the message box, not on the page', async () => {
    await open('?s=question');
    await click(document.querySelector('[data-ask] input[type="radio"]'));
    await click(button('Next'));
    await click(document.querySelector('[data-ask] input[type="checkbox"]'));
    const send = button('Send answer')!;
    send.focus();
    await click(send);
    await settle(100);
    expect(active()?.id).toBe('prompt');
  });

  it('a step marked as done leaves focus in the message box', async () => {
    await open('?s=step');
    const done = button('Mark as done')!;
    done.focus();
    await click(done);
    await settle(100);
    expect(active()?.id).toBe('prompt');
  });

  it('a card does not take focus back when the user has moved on', async () => {
    const store = await open('?s=step');
    button('Mark as done')!.focus();
    const thread = document.getElementById('thread')!;
    thread.focus();
    store.useApp.setState({ draft: 'x' });
    await settle(50);
    expect(active()).toBe(thread);
  });

  it('closing a queued message\'s edit gives focus back to its Edit button', async () => {
    await open('?s=queue');
    const edit = () => document.querySelector<HTMLElement>('[aria-label="Edit queued message"]')!;
    await click(edit());
    expect(active()?.getAttribute('aria-label')).toBe('Queued message');
    await press('Escape');
    expect(active()).toBe(edit());
    await click(edit());
    await press('Enter');
    expect(active()).toBe(edit());
  });

  it('keepFocus: a control that goes away hands focus to the message box', async () => {
    document.body.innerHTML = '<textarea id="prompt"></textarea><div id="card"><button>Allow</button></div><button id="away">Elsewhere</button>';
    const b = document.querySelector('#card button') as HTMLButtonElement;
    b.focus();
    keepFocus(document.getElementById('card'));
    b.remove();
    await new Promise(r => requestAnimationFrame(r));
    expect(active()?.id).toBe('prompt');
    // Disabled in place counts as lost too.
    const c = document.createElement('button');
    document.getElementById('card')!.append(c);
    c.focus();
    keepFocus(document.getElementById('card'));
    c.disabled = true;
    await new Promise(r => requestAnimationFrame(r));
    expect(active()?.id).toBe('prompt');
  });

  it('keepFocus leaves focus alone when it was outside the box, or the user moved it', async () => {
    document.body.innerHTML = '<textarea id="prompt"></textarea><div id="card"><button>Allow</button></div><button id="away">Elsewhere</button>';
    const away = document.getElementById('away')!;
    away.focus();
    keepFocus(document.getElementById('card'));
    await new Promise(r => requestAnimationFrame(r));
    expect(active()).toBe(away);
    (document.querySelector('#card button') as HTMLElement).focus();
    keepFocus(document.getElementById('card'));
    away.focus();
    await new Promise(r => requestAnimationFrame(r));
    expect(active()).toBe(away);
  });

  it('the folded sidebar closes when focus moves on to the chat', async () => {
    const store = await open('?s=chat&nav', 600);
    expect(store.useApp.getState().navOpen).toBe(true);
    const overlayButton = document.querySelector<HTMLElement>('[aria-label="Projects and chats"] button')!;
    overlayButton.focus();
    document.getElementById('prompt')!.focus();
    await settle();
    expect(store.useApp.getState().navOpen).toBe(false);
  });

  it('the folded sidebar stays open while focus moves inside it', async () => {
    const store = await open('?s=chat&nav', 600);
    const inside = [...document.querySelectorAll<HTMLElement>('[aria-label="Projects and chats"] button')];
    inside[0].focus();
    inside[1].focus();
    await settle();
    expect(store.useApp.getState().navOpen).toBe(true);
  });
});

describe('text size', () => {
  it('goes up to 200 % and back to 100 %', async () => {
    const store = await open('?s=chat');
    for (let i = 0; i < 10; i++) store.stepZoom(1);
    expect(store.useApp.getState().zoom).toBe(2);
    store.stepZoom(0);
    expect(store.useApp.getState().zoom).toBe(1);
  });
});
