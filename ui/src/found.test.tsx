// @vitest-environment jsdom
// Search inside the chats: the sidebar, Ctrl+K, and a result opened at its message.
import axe from 'axe-core';
import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
beforeEach(() => {
  // jsdom lays nothing out: every element counts as drawn, and the marks keep their ranges.
  Element.prototype.getClientRects = () => [{}] as unknown as DOMRectList;
  (globalThis as Record<string, unknown>).Highlight = class { priority = 0; ranges: Range[]; constructor(...ranges: Range[]) { this.ranges = ranges; } };
});
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string, opts?: { width: number }) => { const r = await renderApp(search, opts); unmount = r.unmount; await settle(); return r; };
const $ = <T extends HTMLElement>(s: string) => document.querySelector<T>(s);
/** Types into the sidebar's search (or Ctrl+K's) and waits for what it finds. */
const look = async (text: string, field = '#search') => { await type($<HTMLInputElement>(field)!, text); await settle(250); };
const palette = '[role="dialog"] input';
const found = () => [...document.querySelectorAll<HTMLElement>('[data-found]')];
const list = () => $('[aria-label="Projects"]')!.textContent!;
const marks = (name = 'find') => ((CSS.highlights as unknown as Map<string, { ranges: Range[] }>).get(name)?.ranges ?? []).map(r => r.toString());

describe('the sidebar', () => {
  it('lists the messages under the titles and opens one at its place, with every word marked', async () => {
    const { store } = await open('?s=chat');
    await look('gives rounded');
    expect(list()).toContain('No chat titles match.');
    expect(found().map(f => f.dataset.found)).toEqual(['c3']);
    expect(found()[0].textContent).toContain('Tax is rounded half up to the cent');
    expect([...found()[0].querySelectorAll('mark')].map(m => m.textContent)).toEqual(['rounded']);
    expect($('nav [role="status"]')!.textContent).toBe('1 chat has a message that matches.');
    await click(found()[0]);
    await settle(100);
    expect(store.useApp.getState().chat).toBe('c3');
    expect(document.activeElement).toBe($('#find'));
    expect($<HTMLInputElement>('#find')!.value).toBe('gives rounded');
    // Only in the message that has both, in reading order; other messages of the chat hold just one of them.
    expect(marks()).toEqual(['rounded', 'rounded', 'gives', 'Rounded']);
    expect(marks('find-now')).toEqual(['rounded']);
    expect($('[role="search"]')!.textContent).toContain('1 of 4');
    await press('Enter');
    expect($('[role="search"]')!.textContent).toContain('2 of 4');
    // Typing in the bar looks for the text as it stands again.
    await type($<HTMLInputElement>('#find')!, 'half up');
    expect(new Set(marks())).toEqual(new Set(['half up']));
    await press('Escape');
    expect(store.useApp.getState()).toMatchObject({ find: null, foundAt: null });
  });

  it('goes to the line it showed, not to an earlier match in the same message', async () => {
    await open('?s=chat');
    await look('export.test');
    expect(found()[0].textContent).toContain('…test in test/export.test.ts instead of a new file?');
    await click(found()[0]);
    await settle(100);
    const all = (CSS.highlights as unknown as Map<string, { ranges: Range[] }>);
    expect(all.get('find')!.ranges.length).toBeGreaterThan(1);
    expect(all.get('find-now')!.ranges[0].startContainer.parentElement!.closest('p')?.textContent).toContain('Want me to add the test in');
  });

  it('marks a match with accents that were not typed', async () => {
    const { core } = await open('?s=chat');
    core('chat_get', () => ({ id: 'c3', project: 'p1', title: 'x', updated: 1, messages: [{ role: 'user', text: 'Zażółć gęślą cafe\u0301s jaźń' }] }));
    core('chat_find', () => ({ hits: [{ chat: { id: 'c3', project: 'p1', title: 'x', updated: 1 }, message: 0, time: 1, excerpt: [['x', true]] }], more: false }));
    await look('gesla cafe');
    await click(found()[0]);
    await settle(100);
    expect(marks()).toEqual(['gęślą', 'cafe\u0301']);
  });

  it('opens a result in the open chat without reading the chat again', async () => {
    const { core } = await open('?s=chat');
    let reads = 0;
    core('chat_get', () => { reads++; throw new Error('not again'); });
    await look('pipe invoices');
    await click(found()[0]);
    await settle(100);
    expect(reads).toBe(0);
    expect(marks()).toEqual(['pipe', 'invoices']);
  });

  it('says that it searches, that nothing matches, and why it could not', async () => {
    const { core } = await open('?s=chat');
    let answer: (v: unknown) => void = () => {};
    core('chat_find', () => new Promise(r => { answer = r; }));
    await look('zzzz');
    expect(list()).toContain('Searching…');
    expect($('nav [role="status"]')!.textContent).toBe('');
    await act(async () => answer({ hits: [], more: false }));
    expect(list()).toContain('No messages match.');
    expect($('nav [role="status"]')!.textContent).toBe('No messages match.');
    core('chat_find', () => { throw 'The search failed.'; });
    await look('zzzzz');
    expect($('nav [role="alert"]')!.textContent).toBe('The search failed.');
    await look('z');
    expect(list(), 'one letter is no search').not.toContain('In messages');
  });

  it('goes on while older messages are read, and after another search came between', async () => {
    const { core, store } = await open('?s=chat');
    const chat = store.useApp.getState().chats[1], hit = { chat, message: 0, time: 1, excerpt: [['old', true]] };
    const answers = [{ hits: [], more: true }, null, { hits: [hit], more: true }, { hits: [hit], more: false }];
    let asked = 0;
    core('chat_find', () => answers[asked++]);
    await type($<HTMLInputElement>('#search')!, 'old');
    await settle(170);
    expect(list()).toContain('Searching older messages…');
    await settle(700);
    expect(asked).toBe(4);
    expect(list()).not.toContain('Searching');
    expect(found()).toHaveLength(1);
  });

  it('offers no chat that is gone, and looks again when the user comes back to the field', async () => {
    const { store, core } = await open('?s=chat');
    await look('json');
    expect(found()).toHaveLength(1);
    await act(async () => { store.useApp.setState(s => ({ chats: s.chats.filter(c => c.id !== 'c1'), archived: [] })); });
    expect(found()).toHaveLength(0);
    let asked = 0;
    core('chat_find', () => { asked++; return { hits: [], more: false }; });
    $('#prompt')!.focus();
    await act(async () => $('#search')!.focus());
    await settle(250);
    expect(asked).toBe(1);
  });

  it('closes over the chat in a narrow window when a result opens', async () => {
    const { store } = await open('?s=chat&nav', { width: 600 });
    await look('gives rounded');
    await click(found()[0]);
    await settle(100);
    expect(store.useApp.getState().navOpen).toBe(false);
    expect(document.activeElement).toBe($('#find'));
  });
});

describe('Ctrl+K', () => {
  const rows = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')];
  const chosen = () => $('[role="option"][aria-selected="true"]')?.dataset.paletteId;

  it('puts the messages under the chats with that title, and Enter opens one', async () => {
    const { store } = await open('?s=chat');
    await press('k', { ctrlKey: true });
    await look('the', palette);
    const groups = rows().map(r => r.dataset.paletteId!.split('-')[0]);
    expect(groups.lastIndexOf('chat')).toBe(groups.indexOf('found') - 1);
    expect(groups.lastIndexOf('act'), 'commands that only mention it come after').toBeGreaterThan(groups.lastIndexOf('found'));
    await look('gives rounded', palette);
    expect(chosen()).toBe('found-c3');
    expect($('[role="dialog"] [role="status"]')!.textContent).toBe('1 chat has a message that matches.');
    await press('Enter');
    await settle(150);
    expect(store.useApp.getState()).toMatchObject({ palette: false, chat: 'c3' });
    expect(document.activeElement).toBe($('#find'));
    expect(marks()).toHaveLength(4);
  });

  it('keeps the chosen row when messages come in above it', async () => {
    const { core } = await open('?s=chat');
    let answer: (v: unknown) => void = () => {};
    core('chat_find', () => new Promise(r => { answer = r; }));
    await press('k', { ctrlKey: true });
    await look('the', palette);
    await press('End');
    const last = chosen();
    expect(last).toMatch(/^act-/);
    await act(async () => answer({ hits: [{ chat: { id: 'c4', project: 'p2', title: 'x', updated: 1 }, message: 0, time: 1, excerpt: [['the', true]] }], more: false }));
    expect(rows().some(r => r.dataset.paletteId === 'found-c4')).toBe(true);
    expect(chosen()).toBe(last);
    await press('ArrowDown');
    expect(chosen(), 'round to the first').toBe(rows()[0].dataset.paletteId);
    await press('ArrowUp');
    expect(chosen()).toBe(last);
  });

  it('says that it searches and that nothing matches', async () => {
    await open('?s=chat&found=none');
    await press('k', { ctrlKey: true });
    await look('zzzz', palette);
    expect($('[role="listbox"]')!.textContent).toBe('No chats, messages or commands match.');
    await look('json', palette);
    expect($('[role="listbox"]')!.textContent).toMatch(/In messagesNo messages match\.$/);
  });
});

describe('a message that left the chat', () => {
  const text = () => $('[data-thread-body]')!.textContent!;
  const button = (start: string) => [...document.querySelectorAll('button')].find(b => b.textContent!.startsWith(start)) ?? null;

  it('is shown with what is around it, and the messages in between on request', async () => {
    const { core, store } = await open('?s=chat&earlier=400');
    await look('question 312');
    await click(found()[0]);
    await settle(150);
    expect(marks()).toEqual(['question', '312']);
    expect(marks('find-now')).toEqual(['question']);
    expect(text()).toContain('Earlier question 282');
    expect(text()).toContain('Earlier answer 331');
    expect(text()).not.toContain('Earlier question 332');
    expect(button('Show earlier messages')!.textContent).toBe('Show earlier messages (282)');
    expect(button('Show the messages in between')!.textContent).toBe('Show the messages in between (68)');
    // Messages that leave the chat meanwhile are part of what lies in between.
    await act(async () => { store.useApp.setState({ earlier: 402 }); });
    await settle();
    expect(button('Show the messages in between')!.textContent).toBe('Show the messages in between (70)');
    await click(button('Show the messages in between'));
    await settle(300);
    expect(button('Show the messages in between')!.textContent).toBe('Show the messages in between (20)');
    expect(marks('find-now'), 'the match the user was at stays').toEqual(['question']);
    button('Show the messages in between')!.focus();
    await click(button('Show the messages in between'));
    await settle(300);
    expect(button('Show the messages in between')).toBeNull();
    expect(document.activeElement?.id).toBe('thread');
    expect(text().match(/Earlier (question|answer) \d+/g)).toHaveLength(120);
    // Another result close by needs no reading.
    let read = 0;
    core('chat_earlier', () => { read++; return { from: 0, messages: [] }; });
    await look('question 390');
    await click(found()[0]);
    await settle(100);
    expect(read).toBe(0);
    expect(marks()).toEqual(['question', '390']);
  });

  it('is found by its place when one before it could not be read', async () => {
    const { core } = await open('?s=chat&earlier');
    core('chat_earlier', () => ({ from: 20, at: [20, 22, 23], messages: [{ role: 'user', text: 'needle a' }, { role: 'user', text: 'needle b' }, { role: 'user', text: 'needle c' }] }));
    core('chat_find', () => ({ hits: [{ chat: { id: 'c1', project: 'p1', title: 'x', updated: 1 }, message: 22, time: 1, excerpt: [['needle', true]] }], more: false }));
    await look('needle');
    await click(found()[0]);
    await settle(150);
    expect($('[role="search"]')!.textContent).toContain('2 of 3');
  });

  it('says when it could not be read', async () => {
    const { core } = await open('?s=chat&earlier');
    core('chat_earlier', () => { throw 'The earlier messages could not be read.'; });
    await look('question 12');
    await click(found()[0]);
    await settle(150);
    expect($('[data-thread-body] [role="alert"]')!.textContent).toBe('The earlier messages could not be read.');
    expect($('[role="search"]')!.textContent).toContain('No matches');
  });
});

it('has names, roles and states for all of it (axe)', async () => {
  await open('?s=chat&earlier=400');
  const rules = { 'color-contrast': { enabled: false }, region: { enabled: false } };
  const problems = async () => (await axe.run(document.body, { resultTypes: ['violations'], rules })).violations.map(v => `${v.id}: ${v.nodes[0].html.slice(0, 160)}`);
  await look('question 312');
  expect(await problems()).toEqual([]);
  await click(found()[0]);
  await settle(150);
  expect(await problems()).toEqual([]);
  await press('k', { ctrlKey: true });
  await look('the', palette);
  expect(await problems()).toEqual([]);
}, 30_000);
