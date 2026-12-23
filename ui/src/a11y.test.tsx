// @vitest-environment jsdom
// Keyboard, focus and screen-reader checks over the whole app, drawn from the design mock. jsdom does
// no layout, so reflow at 400 % zoom and colour contrast are checked by hand.
import { afterEach, describe, expect, it } from 'vitest';
import axe from 'axe-core';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';
import { keepFocus } from './ui';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const openApp = async (search: string, width?: number) => {
  const r = await renderApp(search, { width });
  unmount = r.unmount;
  return r;
};
const open = async (search: string, width?: number) => (await openApp(search, width)).store;
const active = () => document.activeElement as HTMLElement | null;
const region = () => active()?.closest('[data-region]')?.getAttribute('data-region') ?? null;

describe('names, roles and states (axe)', () => {
  // Contrast needs real layout and colours; "region" wants every bit of text in a landmark, which a
  // desktop window's title bar and floating cards are not.
  const rules = { 'color-contrast': { enabled: false }, region: { enabled: false } };
  const scenes: [string, number?][] = [
    ['?s=chat'], ['?s=chat&fold'], ['?s=ask'], ['?s=chat&asks'], ['?s=question'], ['?s=plan'], ['?s=step'], ['?s=queue'], ['?s=chat&git'],
    ['?s=new'], ['?s=welcome'], ['?s=limit'], ['?s=settings'], ['?s=settings&section=about'], ['?s=settings&section=permissions'],
    ['?s=ask&new'], ['?s=settings&section=permissions&rules'],
    ['?s=chat&nav', 600], ['?s=settings', 400],
    // Harness² (start dialog, the run in each stage the mock offers, the result, library and limits) and
    // the Phase 3 flow features (UI review 2026-12-12).
    ['?s=chat&harness=running'], ['?s=chat&harness=paused'], ['?s=chat&harness=failed'], ['?s=chat&harness=done'],
    ['?s=chat&harness=result'], ['?s=chat&harness=result', 540], ['?s=chat&harness=start'],
    ['?s=settings&section=instructions&harness=done'], ['?s=settings&section=usage'], ['?s=settings&section=storage'],
    ['?s=chat&privacy&cloudflare&launch=steps'], ['?s=chat&cloudflare&launch=steps'], ['?s=chat&cloudflare&launch=steps', 400], ['?s=chat&launch=damaged', 400], ['?s=chat&earlier'],
    ['?s=live&quiet'], ['?s=live&steer'], ['?s=live', 900], ['?interrupted'], ['?upnext=held'], ['?s=chat&organize&picked'], ['?s=chat&background'], ['?s=chat&background=row', 540], ['?s=chat&background=queued'], ['?s=chat&watch'],
  ];
  it.each(scenes)('%s has no violations', async (scene, width) => {
    await open(scene, width);
    const r = await axe.run(document.body, { resultTypes: ['violations'], rules });
    expect(r.violations.map(v => `${v.id}: ${v.nodes.map(n => n.html.slice(0, 120)).join(' | ')}`)).toEqual([]);
  }, 20_000);

  // States that only show after a moment, or that say what happened to a reply.
  it.each(['?s=chat&quit', '?s=chat&agents&stopped', '?chat=c2&partial', '?chat=c2&archived', '?s=chat&failed', '?s=uncertain', '?s=chat&git&big',
    '?s=chat&git&slowcommit', '?s=chat&deleted', '?s=chat&nomodels&modelmenu', '?s=chat&commands', '?s=chat&term'])('%s has no violations', async scene => {
    await open(scene);
    await settle(1300);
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
    expect(win.map(r => r.textContent)).toEqual(['50%', '70%', '80%', '90%', '95%']);
    expect(win.find(r => r.getAttribute('aria-checked') === 'true')?.textContent).toBe('90%');
    await click(win.find(r => r.textContent === '80%')!);
    await settle();
    expect(store.useApp.getState().core?.settings.harnessWindow).toBe(80);
    expect(store.useApp.getState().core?.settings.harnessWeekly ?? 95).toBe(95);
    expect(radios('Pause at this share of the weekly limit').find(r => r.getAttribute('aria-checked') === 'true')?.textContent).toBe('95%');
  });

  it('"Nothing new from Gemini" is read out once, not again as its minutes count up', async () => {
    await open('?s=live&quiet');
    const line = document.querySelector('[data-quiet]')!;
    const said = () => line.querySelector('[role="status"]')!.textContent;
    const first = said();
    expect(first).toMatch(/^Nothing new from Gemini for \d+ minutes?\. It may still answer/);
    const shown = line.querySelector('[aria-hidden="true"]')!.textContent;
    const real = Date.now;
    const later = real() + 3 * 60_000;
    Date.now = () => later;
    try { await new Promise(r => setTimeout(r, 1100)); await settle(); } finally { Date.now = real; }
    expect(line.querySelector('[aria-hidden="true"]')!.textContent).not.toBe(shown);
    expect(said()).toBe(first);
  });

  it('a large harness change offers Apply only after every part has been shown (PR #11 finding 1)', async () => {
    await open('?s=chat&harness=result&parts');
    await settle(300);
    const apply = () => button('Apply to my project')!;
    expect(apply().disabled).toBe(true);
    expect(document.body.textContent).toContain('Part 1 of 3 of this large change is shown.');
    await click(button('Show the next part'));
    await settle();
    expect(document.body.textContent).toContain('Part 2 of 3');
    expect(document.body.textContent).toContain('export const part = 1;');
    expect(apply().disabled).toBe(true);
    await click(button('Show the next part'));
    await settle();
    expect(document.body.textContent).toContain('export const part = 2;');
    expect(button('Show the next part')).toBeNull();
    expect(apply().disabled).toBe(false);
  });

  it('the harness start dialog opens with focus in its Task field', async () => {
    const store = await open('?s=chat');
    await store.openHarnessStart('c1');
    await settle();
    expect(active()?.id).toBe('harness-task');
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

  it('the picked-chats toolbar is one Tab stop that the arrow keys move through', async () => {
    await open('?s=chat&organize&picked');
    const bar = document.querySelector<HTMLElement>('[role="toolbar"][aria-label="Selected chats"]')!;
    const items = [...bar.querySelectorAll<HTMLButtonElement>('button')];
    expect(items.map(b => b.getAttribute('aria-label'))).toEqual(['Move to project', 'Archive', 'Clear selection (Esc)']);
    expect(items.filter(b => b.tabIndex === 0).length).toBe(1);
    items[0].focus();
    await press('ArrowRight', {}, items[0]);
    expect(active()).toBe(items[1]);
    await press('ArrowRight', {}, items[1]);
    expect(active()).toBe(items[2]);
    await press('ArrowRight', {}, items[2]);
    expect(active()).toBe(items[0]);
    await press('ArrowLeft', {}, items[0]);
    expect(active()).toBe(items[2]);
    expect(items.filter(b => b.tabIndex === 0)).toEqual([items[2]]);
  });

  it('the title bar\'s "Waiting for you" gives way to its hand below 800 px, and is still heard', async () => {
    // At 720 px the words left no room for the chat's title, at 560 px the panel button lay over Minimize.
    await open('?s=ask');
    await settle(400);
    const words = [...document.querySelectorAll('span')].find(s => s.textContent === 'Waiting for you' && s.previousElementSibling?.tagName === 'svg');
    expect(words).toBeDefined();
    expect(words!.className.split(' ')).toContain('max-[799px]:sr-only');
    expect(words!.previousElementSibling!.getAttribute('aria-hidden')).toBe('true');
    // At 360 px the project's name goes as well.
    const project = [...document.querySelectorAll('span')].find(s => s.textContent === 'invoice-cli' && s.nextElementSibling?.textContent === '/');
    expect(project!.className.split(' ')).toContain('max-[439px]:sr-only');
  });

  it('marks that contrast themes would drop carry the attributes their forced-colours rules use', async () => {
    await open('?s=chat&organize&picked&waiting&unread');
    const picked = document.querySelectorAll('[data-chat-row][data-picked]');
    expect(picked.length).toBe(3);
    expect(document.querySelectorAll('[data-chat-row]:not([data-picked])').length).toBeGreaterThan(0);
    expect([...document.querySelectorAll('[data-dot]')].map(d => d.getAttribute('aria-label'))).toEqual(['Waiting for you']);
    expect(document.querySelector('[data-dot]')!.getAttribute('data-dot')).toBe('waiting');
    close();
    await open('?s=chat&unread');
    expect([...document.querySelectorAll('[data-dot]')].map(d => d.getAttribute('aria-label'))).toEqual(['New reply']);
    // A ring, not a dot, in contrast themes (styles.css), so it differs from waiting by shape.
    expect(document.querySelector('[data-dot]')!.getAttribute('data-dot')).toBe('unread');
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
    // Enter saves and cancels its default: in a browser the same key would press the Edit button that
    // now has focus, and the edit would reopen (accessibility checklist, 2026-12-14).
    const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    active()!.dispatchEvent(enter);
    await settle();
    expect(enter.defaultPrevented).toBe(true);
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

  it('the folded sidebar closes when Tab past its end leaves the page and comes back elsewhere', async () => {
    // The overlay comes last in the page: its blur names no target, and focus returns at the title bar.
    const store = await open('?s=chat&nav', 600);
    const inside = document.querySelector<HTMLElement>('[aria-label="Projects and chats"] button')!;
    inside.focus();
    inside.blur();
    await settle();
    expect(store.useApp.getState().navOpen).toBe(true);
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

describe('chats without a project', () => {
  it('sit in their own Chats section with its own new chat, never among the projects or as a move target', async () => {
    const store = await open('?s=chat');
    const nav = document.querySelector('nav[aria-label="Projects"]')!;
    expect(nav.querySelector('[data-chat-row="c6"]')).not.toBeNull();
    expect(button('More for Chats')).toBeNull();
    await click(button('New chat without a project'));
    await settle();
    expect(store.useApp.getState().project).toBe('chats');
    expect(store.useApp.getState().chat).toBeNull();
    expect(document.body.textContent).toContain('No project. Files this chat makes stay in a folder of its own.');
    expect(button('Add a project folder')).not.toBeNull();
  });

  it('let a first start chat at once, with a way to add a folder', async () => {
    const store = await open('?s=welcome');
    expect(store.useApp.getState().project).toBe('chats');
    expect(document.body.textContent).toContain('Add a folder to work on its files with Gemini.');
    expect(document.getElementById('prompt')).not.toBeNull();
  });
});

describe('startup screens', () => {
  // The core's reason already ends with a full stop; the screen read "Gemini's window.. Gemini's page
  // opens" on the fresh 1.0.1 install (2026-12-14).
  it.each(['signin', 'robot', 'setup'])('?launch=%s says the reason with one full stop', async launch => {
    await open(`?s=chat&launch=${launch}`);
    await settle(200);
    const text = document.querySelector('main p')?.textContent ?? '';
    expect(text).toMatch(/^[^.]+\. \S/);
    expect(text).not.toContain('..');
  });
});

describe('first run', () => {
  it('opens the privacy notice at its first line, though Continue has the focus', async () => {
    // With large text the notice is taller than the window, and focus scrolls to what it lands on.
    const real = HTMLElement.prototype.focus;
    HTMLElement.prototype.focus = function (this: HTMLElement, ...a) { real.apply(this, a); const page = this.closest('main'); if (page) page.scrollTop = 400; };
    try {
      await open('?s=chat&privacy');
      expect(active()?.textContent).toContain('Continue');
      expect(document.querySelector('main')!.scrollTop).toBe(0);
    } finally { HTMLElement.prototype.focus = real; }
  });

  it('goes privacy, stable address or Skip, then Gemini, and never opens the workspace early', async () => {
    await open('?s=chat&privacy&cloudflare&launch=steps');
    await settle(200);
    const current = () => document.querySelector('[aria-current="step"] span:not([aria-hidden])')?.textContent;
    expect(current()).toBe('Privacy');
    expect(document.querySelector('textarea')).toBeNull();
    await click(button('Continue'));
    await settle(200);
    expect(current()).toBe('Connection');
    expect(document.querySelector('#relay-token')).not.toBeNull();
    await click(button('Skip for now'));
    await settle(3000);
    // The mock's start never becomes ready, and a first run ignores the 2.5 s timer.
    expect(current()).toBe('Gemini');
    expect(document.querySelector('h1')?.textContent).toBe('Getting Gemini ready');
    expect(document.querySelector('textarea')).toBeNull();
  }, 20_000);
});

describe('the @ and / list', () => {
  const box = () => document.getElementById('prompt') as HTMLTextAreaElement;
  const write = async (text: string) => { box().focus(); await type(box(), text); await settle(200); };
  const marked = () => document.getElementById(box().getAttribute('aria-activedescendant') ?? '');

  it('tells of itself and its marked row, and scrolls to it', async () => {
    const { core } = await openApp('?s=chat');
    core('files_find', () => ({ truncated: false, paths: Array.from({ length: 12 }, (_, i) => `src/part-${i}.ts`) }));
    const seen: string[] = [];
    const into = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element) { seen.push(this.id); };
    try {
      expect(box().hasAttribute('aria-controls')).toBe(false);
      await write('look at @part');
      expect(document.getElementById(box().getAttribute('aria-controls')!)?.getAttribute('role')).toBe('listbox');
      expect(document.querySelector('[data-region="composer"]')!.textContent).toContain('12 files. Up and Down choose, Enter picks.');
      expect(marked()?.textContent).toBe('src/part-0.ts');
      for (let i = 0; i < 10; i++) await press('ArrowDown');
      expect(marked()?.textContent).toBe('src/part-10.ts');
      expect(marked()?.getAttribute('aria-selected')).toBe('true');
      expect(seen.at(-1)).toBe(marked()!.id);
      expect(active()).toBe(box());
      const r = await axe.run(document.querySelector('[data-region="composer"]')!, { resultTypes: ['violations'], rules: { 'color-contrast': { enabled: false } } });
      expect(r.violations.map(v => v.id)).toEqual([]);
      await press('Enter');
      expect(box().value).toBe('look at @src/part-10.ts ');
      expect(box().hasAttribute('aria-controls')).toBe(false);
    } finally { Element.prototype.scrollIntoView = into; }
  });

  it('a command typed in full runs at the first Enter; one that needs text waits for it', async () => {
    const { store } = await openApp('?s=chat');
    await write('/compact');
    await press('Enter');
    await settle();
    expect(box().value).toBe('');
    expect(store.useApp.getState().compactNotes).not.toBeNull();
    // Half a name, and Tab, only pick.
    await write('/goa');
    await press('Enter');
    expect(box().value).toBe('/goal ');
    await write('/goal');
    await press('Tab');
    expect(box().value).toBe('/goal ');
    await write('/imagine');
    await press('Enter');
    expect(box().value).toBe('/imagine ');
  });
});
