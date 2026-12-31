// @vitest-environment jsdom
// The conversation in the mock. jsdom does no layout, so where the thread scrolls is checked against sizes set here.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { blocksMarkdown } from './logic';
import type { Block, Message } from './tauri';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(300);
  return r;
};
const thread = () => document.getElementById('thread')!;

describe("keeping the reader's place at the end of a reply", () => {
  // The view is 600 px high; the content ends 40 px below the finished answer, which starts at 1500.
  let height = 2000;
  const real = { rect: Element.prototype.getBoundingClientRect, ...Object.fromEntries((['scrollHeight', 'clientHeight'] as const).map(k => [k, Object.getOwnPropertyDescriptor(Element.prototype, k)!])) } as { rect: () => DOMRect; scrollHeight: PropertyDescriptor; clientHeight: PropertyDescriptor };
  beforeEach(() => {
    height = 2000;
    Object.defineProperty(Element.prototype, 'scrollHeight', { configurable: true, get(this: Element) { return this.id === 'thread' ? height : 0; } });
    Object.defineProperty(Element.prototype, 'clientHeight', { configurable: true, get(this: Element) { return this.id === 'thread' ? 600 : 0; } });
    Element.prototype.getBoundingClientRect = function (this: Element) {
      return this.matches('[data-answer]') ? new DOMRect(0, 1500 - thread().scrollTop, 100, height - 1540) : new DOMRect(0, 0, 100, 600);
    };
  });
  afterEach(() => {
    Object.defineProperty(Element.prototype, 'scrollHeight', real.scrollHeight);
    Object.defineProperty(Element.prototype, 'clientHeight', real.clientHeight);
    Element.prototype.getBoundingClientRect = real.rect;
  });
  /** Gemini's reply ends: its steps fold and the answer shows whole, in a thread `tall` px high. */
  const end = async (r: Awaited<ReturnType<typeof open>>, tall: number, input?: object) => {
    const { messages } = r.store.useApp.getState();
    r.core('chat_get', () => ({ messages: [messages[0], { ...messages[1], blocks: [{ t: 'p', c: [{ s: 'The first line.' }] }], tools: [], done: Date.now() }], input }));
    height = tall;
    await r.emit('chat', { chat: 'c1', turn: 1, done: true });
    await settle();
    expect(document.querySelector('[data-answer]')?.textContent).toBe('The first line.');
  };
  const scroll = async (top: number) => { thread().scrollTop = top; await act(async () => { thread().dispatchEvent(new Event('scroll')); }); };

  it('a long answer shows from its first line when the thread was following', async () => {
    const r = await open('?s=live');
    await end(r, 4000);
    expect(thread().scrollTop).toBe(1484);
    await scroll(1484);
    expect(r.store.useApp.getState().scrolledUp).toBe(true);
    // Something else on the page changes: the reader's place stays.
    r.store.useApp.setState({ messages: [...r.store.useApp.getState().messages] });
    await settle();
    expect(thread().scrollTop).toBe(1484);
    // Jump to latest goes to the end.
    r.store.useApp.setState(s => ({ toBottom: s.toBottom + 1 }));
    await settle();
    expect(thread().scrollTop).toBe(4000);
  });

  it('keeps the place of a long answer whose end is almost in view', async () => {
    const r = await open('?s=live');
    await end(r, 2120);
    await scroll(thread().scrollTop);
    r.store.useApp.setState({ messages: [...r.store.useApp.getState().messages] });
    await settle();
    expect(thread().scrollTop).toBe(1484);
  });

  it('a short answer stays at the end, and a reader who scrolled away stays where they are', async () => {
    const r = await open('?s=live');
    await end(r, 2050);
    expect(thread().scrollTop).toBe(1450);
    r.unmount();
    const other = await open('?s=live');
    await scroll(300);
    await end(other, 4000);
    expect(thread().scrollTop).toBe(300);
  });

  it('a question under a long answer stays in view', async () => {
    const r = await open('?s=live');
    await end(r, 4000, { queue: [], steering: [], paused: null, request: { id: 'q9', reply: 'r1', config: {}, kind: 'question', questions: [{ header: 'Which', question: 'Which one?', options: [{ label: 'A' }, { label: 'B' }] }] } });
    expect(thread().scrollTop).toBe(3400);
  });
});

describe('a piece of text while Gemini works', () => {
  const p = (s: string) => ({ t: 'p', c: [{ s }] });
  const piece = (blocks: object[], segments: object | null = null) => ({ chat: 'c1', turn: 1, done: false, status: '', blocks, segments });

  it('reads no chat title and none of the saved steps again: the palette is shut, and only the reply changed', async () => {
    const { store, emit } = await open('?s=live');
    let titles = 0, steps = 0;
    const chat = { id: 'z1', project: 'p1', updated: 1, get title() { titles++; return 'Counted'; } };
    const tool = { name: 'edit_file', ok: true, args: { path: 'a.ts' }, get summary() { steps++; return '+1 −0'; } };
    await act(async () => store.useApp.setState(s => ({ chats: [...s.chats, chat], messages: [{ role: 'user', text: 'x' }, { role: 'gemini', id: 'g0', blocks: [], tools: [tool] }, ...s.messages] })));
    await settle();
    titles = steps = 0;
    await emit('chat', piece([p('One')]));
    await emit('chat', piece([p('One two')]));
    expect([titles, steps]).toEqual([0, 0]);
    expect(document.querySelector('[data-live]')!.textContent).toContain('One two');
    // Open, the palette lists chats and actions.
    await act(async () => store.setPalette(true));
    expect(document.querySelector('[role="listbox"]')!.textContent).toContain('New chat');
  });

  it('draws its finished steps and blocks once, not with every piece', async () => {
    const { store, emit } = await open('?s=live');
    let drawn = 0;
    const tool = { name: 'read_file', ok: true, args: { path: 'a.ts' }, get detail() { drawn++; return 'one line'; } };
    await act(async () => store.useApp.setState(s => ({ live: { ...s.live!, tools: [tool] } })));
    // Each event is new data from the core, never the same objects.
    const segments = (text: string) => ({ work: [{ blocks: [p('First I read.')] }, { tool: 0 }], answer: [p('Read it.'), p(text)] });
    await emit('chat', piece([], segments('Now')));
    const before = store.useApp.getState().live!.segments!;
    drawn = 0;
    await emit('chat', piece([], segments('Now I')));
    expect(drawn).toBe(0);
    const after = store.useApp.getState().live!.segments!;
    expect(after.work).toBe(before.work);
    expect(after.answer[0]).toBe(before.answer[0]);
    expect(document.querySelector('[data-live]')!.textContent).toContain('Read it.Now I');
  });

  it('keeps the newest three steps in view, with the text that leads to them, and gathers the older ones', async () => {
    const { store } = await open('?s=live&between');
    const rows = () => [...document.querySelectorAll('[data-live] :is([data-step], [data-between])')].map(x => (x.hasAttribute('data-step') ? 'step' : x.textContent!.slice(0, 12)));
    expect(rows()).toEqual(['The flag fit', 'step', 'step', 'step', 'Running the ']);
    // Find in chat reaches the gathered ones too.
    await act(async () => store.useApp.setState({ find: 'read the export' }));
    expect(button('2 earlier steps')).toBeNull();
    await act(async () => store.useApp.setState({ find: null }));
    await click(button('2 earlier steps'));
    expect(rows()).toEqual(['I will read ', 'step', 'step', 'The flag fit', 'step', 'step', 'step', 'Running the ']);
  });
});

it('says how many hooks ran and what went wrong, with each run on a click', async () => {
  const { emit } = await open('?s=chat');
  const run = (o: object) => emit('hook-run', { chat: 'c1', event: 'PreToolUse', tool: 'write_file', command_label: 'npm run lint', status: 'ok', duration_ms: 40, output_preview: '', ...o });
  await run({});
  const strip = () => [...document.querySelectorAll('details')].find(d => /hooks? ran/.test(d.textContent!))!;
  expect(strip().querySelector('summary')!.textContent).toBe('1 hook ran');
  await run({ event: 'Stop', tool: null });
  await run({ status: 'blocked' });
  expect(strip().querySelector('summary')!.textContent).toBe('3 hooks ran1 blocked');
  expect([...strip().querySelectorAll('li')].map(li => li.textContent)).toEqual([
    'ranbefore write_filenpm run lint40 ms', 'ranat the end of the replynpm run lint40 ms', 'blockedbefore write_filenpm run lint40 ms']);
  // One that sent Gemini back to work stopped nothing.
  await run({ event: 'Stop', tool: null, status: 'blocked' });
  expect(strip().querySelector('summary')!.textContent).toBe('4 hooks ran1 blocked, 1 sent back');
});

it('stays at the end when the view gets shorter, and leaves a reader who scrolled away alone', async () => {
  const observers: { el?: Element; run: () => void }[] = [];
  vi.stubGlobal('ResizeObserver', class { o: typeof observers[number]; constructor(run: () => void) { this.o = { run }; observers.push(this.o); } observe(el: Element) { this.o.el = el; } unobserve() {} disconnect() {} });
  try {
    await open('?s=chat');
    const shorter = () => act(async () => { observers.filter(o => o.el === thread()).forEach(o => o.run()); });
    Object.defineProperty(thread(), 'scrollHeight', { configurable: true, value: 3000 });
    Object.defineProperty(thread(), 'clientHeight', { configurable: true, value: 300 });
    await shorter();
    expect(thread().scrollTop).toBe(3000);
    thread().scrollTop = 1000;
    await act(async () => { thread().dispatchEvent(new Event('scroll')); });
    await shorter();
    expect(thread().scrollTop).toBe(1000);
  } finally { vi.unstubAllGlobals(); }
});

describe('what Gemini is thinking', () => {
  const now = () => document.querySelector('[data-now]')?.textContent ?? null;
  const say = { chat: 'c1', turn: 1, done: false, blocks: [], status: 'Thinking' };
  const text = [{ t: 'p', c: [{ s: 'I will read it first.' }] }];

  it('stands beside the status as one cut line, and goes when text or a step comes', async () => {
    const { emit } = await open('?s=live');
    await emit('chat', { ...say, thought: null });
    expect(now()).toBe('Thinking');
    await emit('chat', { ...say, thought: 'Reading the <b>notes</b>' });
    expect(now()).toBe('ThinkingReading the <b>notes</b>');
    const line = document.querySelector('[data-thought]')!;
    expect(line.className).toContain('truncate');
    expect(line.children, 'text only').toHaveLength(0);
    // Screen readers hear the announcements, never every thought.
    expect(line.closest('[aria-live], [role="status"], [role="log"], [role="alert"]')).toBeNull();
    // A step: the thought before it is past.
    await emit('chat-tool', { chat: 'c1', turn: 1, tool: { name: 'read_file', ok: true, args: { path: 'a.ts' }, summary: '3 lines' } });
    expect(now()).toBe('Thinking');
    // A step that runs is named until it ends.
    await settle(1100);
    await emit('chat-tool-started', { chat: 'c1', turn: 1, call: 1, name: 'exec_command', args: { cmd: 'npm test' } });
    expect(now()).toBe('WorkingRun npm test');
    await emit('chat-tool', { chat: 'c1', turn: 1, call: 1, tool: { name: 'exec_command', ok: true, args: { cmd: 'npm test' }, summary: 'exit 0' } });
    expect(now()).toBe('Thinking');
    // Gemini writes: the text takes the line's place.
    await emit('chat', { ...say, blocks: text, status: 'Writing', thought: null });
    expect(now()).toBeNull();
    // It thinks again between two steps, after that text.
    await settle(1100);
    await emit('chat', { ...say, blocks: text, thought: 'Planning the change' });
    expect(now()).toBe('ThinkingPlanning the change');
    await emit('chat-tool', { chat: 'c1', turn: 1, tool: { name: 'read_file', ok: true, args: { path: 'b.ts' }, summary: '3 lines' } });
    expect(now()).toBeNull();
  }, 20_000);

  it('changes at most once a second, and then to the newest', async () => {
    const { emit } = await open('?s=live');
    await emit('chat', { ...say, thought: 'One' });
    await emit('chat', { ...say, thought: 'Two' });
    await settle(300);
    await emit('chat', { ...say, thought: 'Three' });
    expect(now()).toBe('ThinkingOne');
    await settle(900);
    expect(now()).toBe('ThinkingThree');
  }, 20_000);

  it('is not shown while Gemini waits for the user, reconnects or makes an image', async () => {
    const { emit, store } = await open('?s=live&thought');
    expect(now()).toContain('Checking how the export command writes its rows');
    await emit('chat', { chat: 'c1', turn: 1, done: false, reconnecting: true });
    expect(now()).toBeNull();
    await emit('chat', { chat: 'c1', turn: 1, done: false, reconnecting: false });
    expect(now()).toContain('Checking how');
    await act(async () => { store.useApp.setState(s => ({ live: { ...s.live!, tools: [{ name: 'generate_image', ok: true, summary: 'still running' }] } })); });
    expect(now()).toBe('Generating image');
  }, 20_000);
});

describe('next messages that Gemini suggests', () => {
  const p = (s: string): Block => ({ t: 'p', c: [{ s }] });
  const said: Message = { id: 'r1', role: 'gemini', blocks: [p('Both files are new.'), { t: 'next', message: 'What now?', items: [{ label: 'Review them', query: 'Review both files for mistakes.' }, { label: 'Write the tests', query: 'Write the tests.' }] }] };
  const group = () => document.querySelector('[data-suggested]');
  it('are buttons under the last reply, and a click puts one in the message box without sending it', async () => {
    const r = await renderApp('?s=chat'); unmount = r.unmount;
    const sent: unknown[] = [];
    r.core('chat_start', a => { sent.push(a); });
    r.store.useApp.setState({ running: null, live: null, draft: '', messages: [{ role: 'user', text: 'Do it' }, said] });
    await settle();
    expect(group()!.getAttribute('aria-label')).toBe('What now?');
    expect([...group()!.querySelectorAll('button')].map(b => b.textContent)).toEqual(['Review them', 'Write the tests']);
    await click(group()!.querySelector('button'));
    expect([r.store.useApp.getState().draft, sent]).toEqual(['Review both files for mistakes.', []]);
    expect(document.activeElement!.id).toBe('prompt');
    // Another one takes its place, and what the user wrote stays.
    await click(group()!.querySelectorAll('button')[1]);
    expect(r.store.useApp.getState().draft).toBe('Write the tests.');
    r.store.setDraft(' !echo hello');
    await click(group()!.querySelector('button'));
    expect(r.store.useApp.getState().draft).toBe(' !echo hello');
    // Copy has only what Gemini wrote as text.
    expect(blocksMarkdown(said.blocks as Block[])).toBe('Both files are new.');
    // Once the chat went on they are of no use.
    r.store.useApp.setState({ messages: [{ role: 'user', text: 'Do it' }, said, { role: 'user', text: 'Thanks' }, { id: 'r2', role: 'gemini', blocks: [p('Gladly.')] }] });
    await settle();
    expect(group()).toBeNull();
    r.store.useApp.setState({ messages: [{ role: 'user', text: 'Do it' }, said], running: 'c1', turn: 1 });
    await settle();
    expect(group()).toBeNull();
  });
});

describe('a script of Gemini’s', () => {
  const row = () => document.querySelector<HTMLElement>('[data-script]')!;
  it('is one row that opens to its calls, its code and its result', async () => {
    await open('?s=chat&script');
    await click([...document.querySelectorAll('[data-fold]')].at(-1)!);
    expect(row().querySelector('summary')!.textContent).toBe('Ran a scriptDoubles every request timeout and runs the tests6 calls');
    const steps = [...row().querySelectorAll('ul > li summary')].map(s => s.textContent);
    expect(steps).toHaveLength(6);
    expect(steps[1]).toContain('src/api/client.ts');
    expect(row().textContent).toContain('new_string: \'timeout: 60\'');
    expect(row().textContent).toContain('Result');
    expect(document.querySelectorAll('[data-script]')).toHaveLength(1);
  });
  it('says so when it did not get to its end', async () => {
    await open('?s=chat&script=failed');
    await click([...document.querySelectorAll('[data-fold]')].at(-1)!);
    expect(row().querySelector('summary')!.textContent).toContain('5 calls, then an error');
    expect(row().textContent).toContain('You denied this call.');
    expect(row().textContent).not.toContain('Result');
  });
});
