// @vitest-environment jsdom
// The cards Gemini's work waits on, in the mock: an answer the core refuses, and answers half written.
import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { firstUse, workBrief } from './logic';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(300);
  return r;
};
const card = () => document.querySelector<HTMLElement>('[data-ask]')!;

describe('approval card', () => {
  it('opens again with the reason when the core does not take the answer', async () => {
    const { core } = await open('?s=ask&rule');
    core('chat_approve', () => { throw 'This project already has 200 permission rules.'; });
    await click(button(/^Always allow/));
    await settle();
    expect(card().hasAttribute('data-answered')).toBe(false);
    expect(card().querySelector('[role="alert"]')?.textContent).toBe('This project already has 200 permission rules.');
    const sent: unknown[] = [];
    core('chat_approve', args => { sent.push(args); });
    expect(button(/^Allow once/)!.disabled).toBe(false);
    await click(button(/^Allow once/));
    await settle();
    expect(sent).toEqual([{ id: 10, allow: true }]);
    expect(card().hasAttribute('data-answered')).toBe(true);
    expect(card().querySelector('[role="alert"]')).toBeNull();
  });
});

describe('a program that is new to the project', () => {
  it('says why Auto asks, and one Allow runs and remembers it', async () => {
    const { core } = await open('?s=ask&new');
    expect(card().querySelector('[data-first-use]')?.textContent).toBe('First use of ffmpeg and gifsicle in this project. Allow remembers them.');
    expect(button(/^Always allow/)).toBeNull();
    const sent: unknown[] = [];
    core('chat_approve', args => { sent.push(args); });
    await click(button(/^Allow/));
    await settle();
    expect(sent).toEqual([{ id: 12, allow: true }]);
  });

  it('names every new program and what Allow does, in one line', () => {
    expect(firstUse(['ffmpeg'], false)).toBe('First use of ffmpeg in this project. Allow remembers it.');
    expect(firstUse(['a', 'b', 'c'], true)).toBe('First use of a, b and c in your chats without a project. Allow remembers them.');
    expect(firstUse(['x\u202Eexe'], false)).toContain('\u27E8U+202E\u27E9');
  });

  it('has no such line on any other card', async () => {
    await open('?s=ask');
    expect(card().querySelector('[data-first-use]')).toBeNull();
  });

  it('says in Gemini\'s words what the step does, above the exact command', async () => {
    await open('?s=ask');
    const purpose = card().querySelector('[data-purpose]')!;
    expect(purpose.textContent).toBe('Gemini says: Builds the command line tool and runs its tests.');
    expect(purpose.compareDocumentPosition(card().querySelector('pre')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(card().querySelector('pre')!.textContent).toContain('npm run build && npm test');
  });
});

describe('an approval with more text than fits', () => {
  // jsdom does no layout: a line is 20 px high, a clipped box shows 13 of them, and what scrolls into view is noted.
  const LINE = 20;
  const cmd = ['npm test', ...Array.from({ length: 24 }, (_, i) => `echo ${i}`), 'Remove-Item -Recurse -Force src'].join('\n');
  const real = { rect: Element.prototype.getBoundingClientRect, into: Element.prototype.scrollIntoView };
  const sizes = (['scrollHeight', 'clientHeight'] as const).map(k => [k, Object.getOwnPropertyDescriptor(Element.prototype, k)!] as const);
  let shown: unknown[] = [];
  beforeEach(() => {
    shown = [];
    const lines = (el: Element) => el.querySelectorAll('.mono-block > span, li').length * LINE;
    const height = (el: Element) => (el.className.includes('max-h-65') ? Math.min(260, lines(el)) : lines(el));
    Object.defineProperty(Element.prototype, 'scrollHeight', { configurable: true, get(this: Element) { return this.hasAttribute('data-clip') ? lines(this) : 0; } });
    Object.defineProperty(Element.prototype, 'clientHeight', { configurable: true, get(this: Element) { return this.hasAttribute('data-clip') ? height(this) : 0; } });
    Element.prototype.getBoundingClientRect = function (this: Element) {
      const box = this.closest('[data-clip]');
      if (box && this !== box) { const at = [...box.querySelectorAll('.mono-block > span, li')].indexOf(this) * LINE - box.scrollTop; return new DOMRect(0, at, 100, LINE); }
      return new DOMRect(0, 0, 100, box ? height(box) : 100);
    };
    Element.prototype.scrollIntoView = function (this: Element, how) { if (this.hasAttribute('data-ask')) shown.push((how as ScrollIntoViewOptions).block); };
  });
  afterEach(() => {
    sizes.forEach(([k, d]) => Object.defineProperty(Element.prototype, k, d));
    Element.prototype.getBoundingClientRect = real.rect;
    Element.prototype.scrollIntoView = real.into;
  });
  const start = async (args: object) => {
    const r = await open('?s=ask');
    const sent: unknown[] = [];
    r.core('chat_approve', a => { sent.push(a); });
    await r.emit('chat-approval', { chat: 'c1', turn: 1, ask: { id: 12, kind: 'call', tool: 'exec_command', args, left_ms: 40_000 } });
    await settle();
    document.getElementById('prompt')!.focus();
    return sent;
  };
  const ctrlEnter = () => press('Enter', { ctrlKey: true });

  it('says how much is below, and Ctrl+Enter shows it before it allows', async () => {
    const sent = await start({ cmd });
    expect(button('Show 13 more lines')).not.toBeNull();
    await ctrlEnter();
    expect(sent).toEqual([]);
    expect(button(/^Show \d+ more/)).toBeNull();
    expect(shown).toEqual(['end']);
    expect(card().querySelector('[role="status"]')?.textContent).toContain('Press Ctrl+Enter again to allow it.');
    // A key held down is one press.
    await press('Enter', { ctrlKey: true, repeat: true });
    expect(sent).toEqual([]);
    await ctrlEnter();
    expect(sent).toEqual([{ id: 12, allow: true }]);
  });

  it('counts down while the box scrolls, and allows at once when its end was read', async () => {
    const sent = await start({ cmd });
    const box = card().querySelector('[data-clip]')!;
    const scroll = async (top: number) => { box.scrollTop = top; await act(async () => { box.dispatchEvent(new Event('scroll')); }); };
    await scroll(240);
    expect(button('Show 1 more line')).not.toBeNull();
    await scroll(260);
    expect(button(/^Show \d+ more/)).toBeNull();
    // Back at the top the count is there again; the end has been seen.
    await scroll(0);
    expect(button('Show 13 more lines')).not.toBeNull();
    await ctrlEnter();
    expect(sent).toHaveLength(1);
  });

  it('a short one is allowed at the first press', async () => {
    const sent = await start({ cmd: 'npm test' });
    await ctrlEnter();
    expect(sent).toHaveLength(1);
  });
});

describe("subagents' approvals after the chat's own reply has ended", () => {
  const cards = () => [...document.querySelectorAll<HTMLElement>('[data-ask]')];
  const titles = () => cards().map(c => c.querySelector('h3')!.textContent);
  const ask = (id: number, worker: string) => ({ id, kind: 'call', tool: 'exec_command', args: { cmd: `echo ${id}` }, left_ms: 40_000, worker });
  // jsdom does no layout, and the keys answer only a card in view: every box is in view.
  const rect = Element.prototype.getBoundingClientRect;
  beforeEach(() => { Element.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 100, 100); });
  afterEach(() => { Element.prototype.getBoundingClientRect = rect; });

  it('wait at the end of the thread, each with its own card, and keys answer them one after the other', async () => {
    const { core, emit, store } = await open('?s=chat&asks');
    const sent: { id: number }[] = [];
    core('chat_approve', (a: { id: number }) => { sent.push(a); });
    expect(titles()).toEqual(['Allow subagent agent-1 to run a command?', 'Allow subagent agent-2 to write a file?']);
    expect([...document.querySelectorAll('[data-turn], [data-ask]')].at(-1)).toBe(cards()[1]);
    // The keys show on the one they answer.
    expect(cards().map(c => c.querySelectorAll('kbd').length)).toEqual([2, 0]);
    document.getElementById('prompt')!.focus();
    await press('Enter', { ctrlKey: true });
    await settle();
    expect(sent).toEqual([{ id: 21, allow: true }]);
    await emit('chat-approval', { chat: 'c1', turn: 21, ask: null, detached: true });
    expect(titles()).toEqual(['Allow subagent agent-2 to write a file?']);
    expect(cards()[0].querySelectorAll('kbd').length).toBe(2);
    // A new one goes last; the reason being written for the first stays.
    await click(button('Deny and tell Gemini why'));
    await type(cards()[0].querySelector<HTMLInputElement>('form input')!, 'Not yet');
    await emit('chat-approval', { chat: 'c1', turn: 23, ask: ask(23, 'agent-3'), detached: true });
    expect(titles()).toEqual(['Allow subagent agent-2 to write a file?', 'Allow subagent agent-3 to run a command?']);
    expect(cards()[0].querySelector<HTMLInputElement>('form input')!.value).toBe('Not yet');
    await click(button('Deny and tell Gemini'));
    await settle();
    expect(sent.at(-1)).toEqual({ id: 22, allow: false, reason: 'Not yet' });
    expect(store.useApp.getState().live).toBeNull();
  });

  it('count their chat as waiting, also when it is not open, and a read of the chat keeps what is newer', async () => {
    const { core, emit, store } = await open('?s=chat');
    await emit('chat-approval', { chat: 'c4', turn: 31, ask: ask(31, 'agent-1'), detached: true });
    expect(cards()).toHaveLength(0);
    expect(document.querySelector('nav [data-status="you"]'), 'its folded project says so').not.toBeNull();
    expect(document.querySelector('[data-waiting-nav]')!.textContent).toBe('Waiting for you1');
    // Taken away while the chat is being read, so the list read before is out of date.
    let answer!: (chat: unknown) => void;
    core('chat_get', () => new Promise(r => { answer = r; }));
    const chat = { id: 'c4', project: 'p2', title: 'x', updated: 0, messages: [{ role: 'user', text: 'Hi' }, { role: 'gemini', id: 'g', blocks: [{ t: 'p', c: [{ s: 'Hello' }] }] }] };
    void store.selectChat('c4');
    await emit('chat-approval', { chat: 'c4', turn: 31, ask: null, detached: true });
    await emit('chat-approval', { chat: 'c4', turn: 32, ask: ask(32, 'agent-2'), detached: true });
    answer({ ...chat, asks: [31, 33].map(n => ({ chat: 'c4', turn: n, ask: ask(n, `agent-${n}`), detached: true })) });
    await settle();
    expect(store.useApp.getState().asks.c4.map(a => a.id)).toEqual([33, 32]);
    expect(titles()).toEqual(['Allow subagent agent-33 to run a command?', 'Allow subagent agent-2 to run a command?']);
    expect(button(/^Waiting in/)).toBeNull();
  });
});

describe('a step that Gemini did not wait for', () => {
  const step = () => [...document.querySelectorAll<HTMLElement>('[data-step]')].at(-1)!;

  it('keeps its card without an end, and the step says how it went once it ran', async () => {
    const { core, emit } = await open('?s=chat&late');
    expect(card().textContent).toContain('Gemini did not wait for this. When you allow it, Progravity runs it and tells Gemini.');
    expect(card().textContent).not.toContain('Answer within');
    await click(button(/Worked through/));
    expect(step().textContent).toContain('Waits for you');
    expect(step().querySelector('.text-bad')).toBeNull();
    const sent: unknown[] = [];
    core('chat_approve', args => { sent.push(args); });
    await click(button(/^Allow/));
    expect(sent).toEqual([{ id: 41, allow: true }]);
    await emit('chat-approval', { chat: 'c1', turn: 2 ** 40 + 41, ask: null, detached: true });
    await emit('chat-tool-updated', { chat: 'c1', reply: 'rl', waited: 'step-1', tool: { name: 'exec_command', args: { cmd: 'npm install --save-dev csv-parse' }, ok: true, summary: 'exit 0', ms: 900 } });
    expect(document.querySelector('[data-ask]')).toBeNull();
    expect(step().textContent).toContain('exit 0');
  });

  it('never ran when its card is gone, and nothing calls that a failure', async () => {
    const { emit } = await open('?s=chat&late');
    await emit('chat-approval', { chat: 'c1', turn: 2 ** 40 + 41, ask: null, detached: true });
    await click(button(/Worked through/));
    expect(step().textContent).toContain('Not answered, so it did not run');
    expect(workBrief([{ name: 'exec_command', ok: false, waits: 'step-1' }], false)).not.toContain('failed');
  });

  it('takes the reason along that was being written while Gemini still waited', async () => {
    const { emit, store } = await open('?s=ask');
    const ask = store.useApp.getState().live!.ask!, chat = store.useApp.getState().running!;
    store.writeWhy(ask.id, 'Use the fixt');
    await emit('chat-approval', { chat, turn: 2 ** 40 + ask.id, detached: true, ask: { id: ask.id, kind: 'call', tool: ask.tool, args: ask.args, waits: 'step-9' } });
    expect(store.useApp.getState().asks[chat][0].why).toBe('Use the fixt');
  });
});

describe('subagents that go on after the chat\'s own reply', () => {
  const line = () => [...document.querySelectorAll<HTMLElement>('[data-thread-body] > [data-app-note]')].at(-1);

  it('are named at the end of the chat, and one button stops them', async () => {
    const { core, emit, store } = await open('?s=chat&agents&stopped');
    const calls: unknown[] = [];
    core('agents_cancel', a => { calls.push(a); });
    expect(line()?.textContent).toContain('1 subagent is still working, 1 more waits to start.');
    const stop = button('Stop them')!;
    stop.focus();
    await click(stop);
    expect(calls).toEqual([{ chat: 'c1', handle: null }]);
    expect(document.activeElement?.id).toBe('prompt');
    // The core tells of each: stopping, then ended.
    const [, running, queued] = store.useApp.getState().agents;
    await emit('agent', { parent: 'c1', agent: { ...queued, status: 'cancelled' } });
    await emit('agent', { parent: 'c1', agent: { ...running, status: 'stopping' } });
    expect(line()?.textContent).toContain('Stopping 1 subagent.');
    expect(button('Stop it')).toBeNull();
    await emit('agent', { parent: 'c1', agent: { ...running, status: 'cancelled' } });
    expect(line()).toBeUndefined();
  });

  it('are read again when the core says that Stop left them, and stay quiet while a reply runs', async () => {
    const { core, emit, store } = await open('?s=chat');
    expect(line()).toBeUndefined();
    core('agents_list', () => [{ handle: 'agent-1', status: 'running', task: 'Look', steps: 1, chat: 'a1' }, { handle: 'agent-2', status: 'running', task: 'Look', steps: 1, chat: 'a2' }]);
    await emit('chat-agents-left', { chat: 'c1', turn: 1, running: 2, queued: 0 });
    await settle();
    expect(line()?.textContent).toContain('2 subagents are still working.');
    await act(async () => { store.useApp.setState({ running: 'c1' }); });
    expect(line()).toBeUndefined();
  });
});

describe('an answer half written', () => {
  const chosen = () => [...card().querySelectorAll<HTMLInputElement>('input:checked')].map(i => i.closest('label')!.textContent);
  /** Another chat and back, then Settings and back, then the app closed and opened again. */
  const around = async (search: string, check: () => void) => {
    let r = await open(search);
    return {
      ...r,
      go: async () => {
        await r.store.selectChat('c2');
        await settle();
        expect(document.querySelector('[data-ask]')).toBeNull();
        await r.store.selectChat('c1');
        await settle();
        check();
        expect(document.activeElement?.id).toBe('prompt');
        r.store.openSettings('general');
        await settle(400);
        r.unmount();
        r = await open(search);
        check();
        return r;
      },
    };
  };

  it('a question keeps its answers and its place, and drops them once it is answered', async () => {
    const { go } = await around('?s=question', () => {
      expect(card().querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe('Formats');
      expect(chosen()).toEqual(['YAML', '']);
      expect(card().querySelector<HTMLInputElement>('[data-other]')?.value).toBe('XML');
    });
    await click(card().querySelector('input[type="radio"]'));
    await click(button('Next'));
    await click([...card().querySelectorAll('input[type="checkbox"]')][1]);
    await click([...card().querySelectorAll('input[type="checkbox"]')][3]);
    await type(card().querySelector<HTMLInputElement>('[data-other]')!, 'XML');
    const { emit, store } = await go();
    expect(store.kept('ask:c1')).toBeDefined();
    // Answered (or skipped, or withdrawn), also while another chat is open.
    await store.selectChat('c2');
    await emit('chat-input', { chat: 'c1', input: { queue: [], steering: [], paused: null, request: null } });
    expect(store.kept('ask:c1')).toBeUndefined();
  }, 20_000);

  it('a plan keeps the feedback being written', async () => {
    const box = () => card().querySelector<HTMLTextAreaElement>('textarea');
    const { go } = await around('?s=plan', () => expect(box()?.value).toBe('Skip the README'));
    await click(button('Ask for changes'));
    expect(document.activeElement).toBe(box());
    await type(box()!, 'Skip the README');
    await go();
    await press('Escape', {}, box());
    expect(box()).toBeNull();
  }, 20_000);

  it('a plan goes out as the user changed it, and keeps the changes while another chat is open', async () => {
    const { store, core } = await open('?s=plan');
    const sent: { steps?: { text: string; out?: boolean; note?: string }[] }[] = [];
    core('chat_plan_decide', a => { sent.push(a); throw 'Not now.'; });
    const rows = () => [...card().querySelectorAll('ol > li')];
    const was = rows().map(r => r.querySelector('span span')!.textContent);
    // As Gemini wrote it, the plan carries no steps of its own.
    await click(button(/^Approve and continue/));
    expect(sent[0].steps).toBeUndefined();
    await click(button('Edit steps'));
    await click(button('Change step 1'));
    const field = () => card().querySelector<HTMLTextAreaElement>('ol textarea')!;
    await type(field(), 'Read the parser');
    expect(button(/^Approve and continue/)?.hasAttribute('disabled')).toBe(true);
    expect(button('Done')?.hasAttribute('disabled')).toBe(true);
    await press('Enter', {}, field());
    await settle(50);
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Change step 1');
    await click(button('Cross out step 2'));
    await click(button('Add a note to step 3'));
    await type(field(), 'Only the fast ones');
    await click(button('Save'));
    // An empty step is no step.
    await click(button('Change step 3'));
    await type(field(), '  ');
    await press('Enter', {}, field());
    await store.selectChat('c2');
    await settle();
    await store.selectChat('c1');
    await settle();
    expect(rows()[0].textContent).toContain('Read the parser');
    await click(button('Done'));
    expect(button('Change step 1')).toBeNull();
    await click(button(/^Approve with your changes/));
    expect(sent[1].steps!.slice(0, 3)).toEqual([{ text: 'Read the parser' }, { text: expect.any(String), out: true }, { text: expect.any(String), note: 'Only the fast ones' }]);
    expect(sent[1].steps).toHaveLength(was.length);
    await click(button('Edit steps'));
    // Back to Gemini's words, and the last step left cannot be crossed out.
    await click(button('Step 1 as Gemini wrote it'));
    await click(button('Step 3 as Gemini wrote it'));
    await click(button('Put step 2 back'));
    await click(button(/^Approve and continue/));
    expect(sent[2].steps).toBeUndefined();
    for (let i = 1; i < was.length; i++) await click(button(`Cross out step ${i}`));
    expect(button(`Cross out step ${was.length}`)).toBeNull();
  }, 20_000);

  it('a denial keeps its reason while another chat is open, and a new call starts without one', async () => {
    const { store, emit } = await open('?s=ask');
    const field = () => card().querySelector<HTMLInputElement>('form input');
    await click(button('Deny and tell Gemini why'));
    expect(document.activeElement).toBe(field());
    await type(field()!, 'Use the fixture');
    await store.selectChat('c2');
    await settle();
    await store.selectChat('c1');
    await settle();
    expect(field()?.value).toBe('Use the fixture');
    expect(document.activeElement?.id).toBe('prompt');
    const ask = { id: 8, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test' }, left_ms: 40_000 };
    await emit('chat-approval', { chat: 'c1', turn: 1, ask });
    expect(field()).toBeNull();
  });

  it('a change to a research plan stays until it is sent', async () => {
    const { store, core } = await open('?s=chat&chat=c3');
    const field = () => document.querySelector<HTMLInputElement>('[id^="change-"]')!;
    await type(field(), 'also cover video');
    await store.selectChat('c1');
    await settle();
    await store.selectChat('c3');
    await settle();
    expect(field().value).toBe('also cover video');
    core('research_change', () => undefined);
    await click(button('Change'));
    await settle();
    expect(field().value).toBe('');
  });

  it('comments on the changes survive a restart and go with their chat', async () => {
    let r = await open('?s=chat');
    r.store.addComment({ path: 'src/a.ts', line: 3, removed: false, code: '+x', text: 'Name this better' });
    r.unmount();
    r = await open('?s=chat');
    expect(document.querySelector('[aria-label="Comments on the changes"]')?.textContent).toContain('Name this better');
    r.store.addComment({ path: 'src/a.ts', line: 4, removed: false, code: '+y', text: 'And this' });
    expect(new Set(r.store.useApp.getState().comments.map(c => c.id)).size).toBe(2);
    await r.store.deleteChat('c1');
    expect(r.store.useApp.getState().comments).toEqual([]);
  });
});

it('two interrupted chats resumed before Gemini is connected both wait, and say so', async () => {
  const { store } = await open('?interrupted&conn=connecting');
  for (let i = 0; i < 2; i++) { await click(button(/^Continue: /)); await settle(); }
  const list = document.querySelector('[data-interrupted]')!;
  expect(list.textContent!.split('Goes on once Gemini is ready')).toHaveLength(3);
  expect(store.useApp.getState().held).toHaveLength(2);
  expect(document.body.textContent).toContain('your 2 messages go out once it connects');
  await click(button('Take them back'));
  expect(button(/^Continue: /)).not.toBeNull();
});

it('saves a note Gemini offers only on Keep, and says so', async () => {
  const { core } = await open('?s=chat&chat=c2&offers');
  const offer = () => document.querySelector<HTMLElement>('[data-offered-note]');
  expect(offer()!.textContent).toContain('Remember this for this project?');
  core('memory_suggested', () => { throw 'Memory is full (25 KiB per file).'; });
  await click(button('Keep'));
  expect([offer() != null, button('Keep')!.disabled]).toEqual([true, false]);
  expect(document.body.textContent).toContain('Memory is full');
  const sent: unknown[] = [];
  core('memory_suggested', a => { sent.push(a); });
  await click(button('Keep'));
  expect(sent).toEqual([{ chat: 'c2', reply: 'r5', keep: true }]);
  expect(offer()).toBeNull();
  expect(document.body.textContent).toContain('Kept. Gemini reads this note in new chats of this project.');
});

it('a note answered with No leaves nothing behind', async () => {
  const { core } = await open('?s=chat&chat=c2&offers');
  core('memory_suggested', () => {});
  await click(button('No'));
  expect(document.querySelector('[data-offered-note]')).toBeNull();
  expect(document.body.textContent).not.toContain('Kept.');
});

it('Try again on a failed /imagine asks first again, with the words as they were typed', async () => {
  const { store, core } = await open('?s=chat');
  core('chat_get', () => ({ id: 'c2', messages: [
    { role: 'user', text: 'Generate an image with generate_image (with a path if the project needs it):\n\na red fox' },
    { role: 'gemini', id: 'g1', error: 'Gemini did not answer.' },
  ] }));
  const sent: unknown[] = [];
  core('chat_send', a => { sent.push(a); return null; });
  await store.selectChat('c2');
  await settle();
  await click(button('Try again'));
  await settle();
  expect(store.useApp.getState().pendingMediaGen).toMatchObject({ kind: 'image', prompt: 'a red fox', chat: 'c2' });
  expect(sent).toEqual([]);
});

describe('a reply that failed', () => {
  const show = async (reply: object, before: object[] = [{ role: 'user', text: 'Fix it' }]) => {
    const r = await open('?s=chat');
    r.core('chat_get', () => ({ id: 'c2', messages: [...before, { role: 'gemini', id: 'g1', ...reply }] }));
    await r.store.selectChat('c2');
    await settle();
    return r;
  };
  const line = () => [...document.querySelectorAll('[data-error]')].map(x => x.textContent);
  const error = 'The connection to Gemini dropped. Check your internet connection, then press Try again.';
  const work = { blocks: [{ t: 'p', c: [{ s: 'So far.' }] }] };

  it('offers the action its text names: Continue once there is work, Try again before', async () => {
    const { store, core } = await show({ error, ...work });
    expect(line()).toEqual([expect.stringMatching(/^The connection to Gemini dropped\s*Check your internet connection, then press Continue\..*Continue$/)]);
    core('chat_get', () => ({ id: 'c2', messages: [{ role: 'user', text: 'Fix it' }, { role: 'gemini', id: 'g1', error }] }));
    await store.selectChat('c2');
    await settle();
    expect(line()).toEqual([expect.stringMatching(/^The connection to Gemini dropped\s*Check your internet connection, then press Try again\..*Try again$/)]);
  });

  it('one the app closed on keeps its text and reads as cut off, not as a failure', async () => {
    const closed = 'The app closed before Gemini finished this reply.';
    const { store } = await show({ ...work, partial: true, error: closed, tools: [{ name: 'read_file', ok: true, args: { path: 'a.ts' } }] });
    expect(line()).toEqual([]);
    const note = () => [...document.querySelectorAll('[data-turn]')].at(-1)!.querySelector('[data-app-note]')!;
    expect(note().textContent).toMatch(/^The app closed before Gemini finished this reply(?!\.).*Continue$/);
    expect(document.querySelector('[data-fold]')!.textContent).toContain('Cut off after 1 step');
    expect(document.querySelector('[data-turn]')!.textContent).toContain('So far.');
    // Saved before the text was kept: the same words, the same way on.
    await act(async () => { store.useApp.setState(s => ({ messages: [s.messages[0], { role: 'gemini', id: 'g1', tools: s.messages[1].tools }] })); });
    expect(note().textContent).toMatch(/^The app closed before Gemini finished this reply(?!\.).*Continue$/);
  });

  it('an older one, which has no button, names none', async () => {
    await show({ ...work }, [{ role: 'user', text: 'Fix it' }, { role: 'gemini', id: 'g0', error }, { role: 'user', text: 'Again' }]);
    expect(line()).toEqual([expect.stringMatching(/^The connection to Gemini dropped\s*Check your internet connection\.(?!.*(Continue|Try again))/)]);
  });

  it('a message of files alone can be tried again too, once its files are back', async () => {
    const { store } = await show({ error }, [{ role: 'user', files: [{ name: 'a.pdf', size: 10 }] }]);
    await click(button('Try again'));
    await settle();
    expect(store.useApp.getState().notice).toBe('Attach the file again, then send the message.');
    expect(store.useApp.getState().sending).toBe(false);
  });
});

it('puts the question, plan or step Gemini waits for under everything else of its reply', async () => {
  for (const scene of ['?s=question', '?s=plan', '?s=step']) {
    const r = await renderApp(scene);
    await settle(400);
    const card = document.querySelector('[data-ask]')!, changes = [...document.querySelectorAll('[data-turn] button')].find(b => /^Undo$/.test(b.textContent ?? ''))!;
    expect(changes, scene).toBeTruthy();
    expect(changes.compareDocumentPosition(card) & Node.DOCUMENT_POSITION_FOLLOWING, scene).toBeTruthy();
    r.unmount();
  }
});

it('says that the open chat is archived and brings it back from there', async () => {
  const { store } = await open('?s=chat&chat=c2&archived');
  const line = () => [...document.querySelectorAll('[data-app-note]')].find(n => /This chat is archived\./.test(n.textContent ?? ''));
  expect(line()).toBeTruthy();
  await click(button('Unarchive'));
  await settle(200);
  expect(store.useApp.getState().chats.some(c => c.id === 'c2')).toBe(true);
  expect(line()).toBeUndefined();
  expect(document.activeElement?.id).toBe('prompt');
});

it('offers one way on from a failed reply: Continue after its steps, Try again when it did nothing', async () => {
  for (const [scene, way, other] of [['?s=chat&failed', 'Continue', 'Try again'], ['?s=chat&failed=first', 'Try again', 'Continue']]) {
    const r = await renderApp(scene);
    await settle(300);
    const error = document.querySelector('[data-error]')!;
    expect(error.textContent, scene).toMatch(new RegExp(`^There is no connection to Gemini\\s*Check your internet connection, then press ${way}\\.`));
    expect([...error.querySelectorAll('button')].map(b => b.textContent), scene).toEqual([way]);
    expect(error.textContent, scene).not.toContain(other);
    r.unmount();
  }
});

it('says when the recommended choice counts without an answer, and Settings has the switch for it', async () => {
  await open('?s=question');
  expect(card().textContent).toContain('Gemini waits until you answer');
  unmount!();
  await open('?s=away');
  expect(card().textContent).toContain('At 14:32 the recommended choice counts');
  unmount!();
  const { store, core } = await open('?s=settings&section=general');
  const saved: { settings: { awayAnswers?: boolean } }[] = [];
  core('settings_set', a => { saved.push(a as never); });
  const toggle = document.querySelector('[aria-label="Answer for me when I am away"]')!;
  expect(toggle.getAttribute('aria-checked')).toBe('false');
  await click(toggle);
  await settle();
  expect(saved.at(-1)!.settings.awayAnswers).toBe(true);
  expect(store.useApp.getState().core!.settings.awayAnswers).toBe(true);
});

it('says under a long task what it did', async () => {
  const { store } = await open('?s=chat&report');
  const report = () => document.querySelector('[data-report]');
  expect(report()!.querySelector('h3')!.textContent).toBe('This took 7 h 40 min');
  expect(report()!.querySelectorAll('li')).toHaveLength(8);
  expect(report()!.querySelector('code')!.textContent).toBe('npm run lint -- --max-warnings 0');
  // Not while the chat works.
  await act(async () => { store.useApp.setState({ running: 'c1' }); });
  expect(report()).toBeNull();
});
