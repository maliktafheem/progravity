// @vitest-environment jsdom
// Subagents as cards under the reply that started them, and in the panel (Threads.tsx).
import { act } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { askView, oneReply, standingWord, startedThreads, stepArg, threadState } from './logic';
import type { AgentInfo, Block, Message, PullStanding, ToolEvent } from './tauri';
import { click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return r; };
const cards = () => document.querySelector('[aria-label="Subagents this reply started"]')!;
const rows = (of: ParentNode) => [...of.querySelectorAll('[data-thread]')].map(r => r.textContent!.replace('Continue', ''));

describe('subagents in the window', () => {
  it('are cards under the reply that started them, each with what it does now', async () => {
    const { core, emit } = await open('?s=chat&threads');
    expect(rows(cards())).toEqual(['Fix checkoutDone after 4m 12s', 'Checkout testWorking, ran npm test -- checkout', 'Release notesWorking, read CHANGELOG.md',
      'Update the docsWaiting in line, starts after Checkout test', 'Load testInterrupted, the app closed before it was done']);
    const panel = document.querySelector('[data-region="panel"]')!;
    // The panel puts them in the order of what the user can do.
    expect([...panel.querySelectorAll('ul[aria-labelledby^="subagents-"]')].map(l => [document.getElementById(l.getAttribute('aria-labelledby')!)!.textContent, rows(l).map(r => r.slice(0, 8))])).toEqual([
      ['Needs you 1', ['Load tes']], ['Working 3', ['Checkout', 'Release ', 'Update t']], ['Ready to look at 1', ['Fix chec']]]);
    // What happens there shows at once.
    await emit('agent', { parent: 'c1', agent: { handle: 'agent-2', status: 'done', name: 'Checkout test', task: 'Add a test.', steps: 4, ms: 65_000 } });
    expect(rows(cards())[1]).toBe('Checkout testDone after 1m 05s');
    const sent: unknown[] = [];
    core('agents_go_on', a => { sent.push(a); });
    await click(cards().querySelector<HTMLElement>('[aria-label="Continue Load test"]'));
    expect(sent).toEqual([{ chat: 'c1', handle: 'agent-5' }]);
    // A click opens its own chat beside the thread, under its name.
    await click(cards().querySelector<HTMLElement>('[data-thread="agent-1"] button'));
    expect(panel.querySelector('h2')!.textContent).toBe('Fix checkout');
    expect([...panel.querySelectorAll('button')].some(b => b.textContent === 'Continue')).toBe(false);
    await click(panel.querySelector<HTMLElement>('[data-back]'));
    expect(document.getElementById('subagents-done')!.textContent, 'its answer was opened').toBe('Done 1');
  });

  it('pause after the step they are in, and go on together', async () => {
    await open('?s=chat&threads');
    const panel = document.querySelector('[data-region="panel"]')!;
    const button = (text: string, of: ParentNode = panel) => [...of.querySelectorAll('button')].find(b => b.textContent === text) as HTMLElement;
    await click(button('Pause'));
    expect(rows(cards()).slice(1, 4)).toEqual(['Checkout testPausing, after this step', 'Release notesPausing, after this step', 'Update the docsPaused']);
    const line = () => [...document.querySelectorAll('[role="status"]')].map(e => e.textContent).find(t => /paus/i.test(t ?? ''));
    expect(line()).toBe('Pausing: 2 subagents finish the step they are in.');
    await settle(700);
    expect(rows(cards())[1]).toBe('Checkout testPaused');
    expect(line()).toBe('3 subagents are paused.');
    expect([...cards().querySelectorAll('button')].filter(b => b.textContent === 'Continue').length, 'only the interrupted one goes on alone').toBe(1);
    await click(button('Continue'));
    expect(rows(cards())[1]).toBe('Checkout testWorking, ran npm test -- checkout');
    expect(button('Pause')).toBeTruthy();
  });

  it('say that one needs the user while its question is open', async () => {
    const { store } = await open('?s=chat&threads&asks');
    expect(rows(cards())[2]).toBe('Release notesNeeds you, open the question in this chat');
    expect(document.querySelector('[data-approval] h3')!.textContent).toBe('Allow the subagent Release notes to run a command?');
    store.useApp.setState({ asks: {} });
    await settle();
    expect(rows(cards())[2]).toContain('Working');
  });
});

describe('a subagent whose task took several replies', () => {
  const p = (s: string): Block => ({ t: 'p', c: [{ s }] });
  const step = (path: string): ToolEvent => ({ name: 'read_file', args: { path }, ok: true, summary: '3 lines' });
  const plan: ToolEvent = { name: 'update_plan', args: { plan: [{ step: 'Find it', status: 'in_progress' }] }, ok: true };
  const reply = (id: string, tools: ToolEvent[], said: string, more: Partial<Message> = {}): Message =>
    ({ id, role: 'gemini', time: 1000, done: 61_000, tools, segments: { work: tools.map((_, tool) => ({ tool })), answer: [p(said)] }, blocks: [p(said)], ...more });
  const messages: Message[] = [{ role: 'user', text: 'Find the slow query.' }, reply('r1', [plan, step('a.ts')], 'I could not finish, the steps ran out.', { segments: undefined }),
    { role: 'user', text: 'Go on with your task' }, reply('r2', [step('b.ts')], 'Half of it is read.', { error: 'No connection.' }),
    { role: 'user', text: 'Go on with your task' }, reply('r3', [step('c.ts')], 'The query in c.ts has no index.', { time: 90_000, done: 121_000 })];
  const replies = messages.filter(m => m.role === 'gemini');

  it('is one reply: only the last one is the answer, and the others fold with the steps', () => {
    const one = oneReply(replies, false, false)!;
    expect([one.id, one.time, one.done, one.blocks, one.segments!.answer]).toEqual(['r3', 1000, 121_000, [p('The query in c.ts has no index.')], [p('The query in c.ts has no index.')]]);
    expect(one.tools!.map(t => t.args?.path)).toEqual([undefined, 'a.ts', 'b.ts', 'c.ts']);
    expect(one.segments!.work).toEqual([{ tool: 0 }, { tool: 1 }, { blocks: [p('I could not finish, the steps ran out.')] }, { tool: 2 }, { blocks: [p('Half of it is read.')] }, { blocks: [p('No connection.')] }, { tool: 3 }]);
    // Between two of them, no words stand as the answer.
    expect(oneReply(replies.slice(0, 1), false, true)!.segments).toEqual({ work: [{ tool: 0 }, { tool: 1 }, { blocks: [p('I could not finish, the steps ran out.')] }], answer: [] });
    // One that never made a plan can have its answer in an earlier reply, as its parent gets it.
    const free = [reply('r1', [], 'Use a queue.'), reply('r2', [], 'That was all.')];
    expect(oneReply(free, false, false)!.segments).toEqual({ work: [], answer: [p('Use a queue.'), p('That was all.')] });
    expect(oneReply([], true, false)).toBeNull();
  });

  it('shows that answer alone in its view, also while it goes on', async () => {
    const { core, emit, store } = await open('?s=chat&threads');
    const view = () => document.querySelector('[data-region="panel"]')!, answers = () => [...view().querySelectorAll('[data-answer]')].map(e => e.textContent);
    let said = messages.slice(0, 2);
    core('chat_get', () => ({ id: 'a2', messages: said }));
    core('agents_looked', () => {});
    const status = (status: string) => emit('agent', { parent: 'c1', agent: { ...store.useApp.getState().agents.find(a => a.handle === 'agent-2')!, status } });
    await act(() => store.openAgent('agent-2'));
    await status('queued');
    await emit('chat', { chat: 'a2', turn: 5, done: true });
    await settle();
    expect([answers(), view().querySelectorAll('[data-turn]').length]).toEqual([[], 1]);
    expect(view().textContent).toContain('I could not finish');
    expect(view().querySelector('[data-fold]')!.textContent).toBe('Worked for 1m 00s2 steps');
    // Its next reply is written: the steps go on in the same one.
    said = messages.slice(0, 3);
    await emit('chat', { chat: 'a2', turn: 5, done: true });
    await status('running');
    await emit('chat', { chat: 'a2', turn: 6, blocks: [p('Now I read')], status: 'Writing', segments: { work: [], answer: [p('Now I read')] } });
    await settle();
    expect([answers(), view().querySelectorAll('[data-turn]').length]).toEqual([[], 1]);
    expect(view().textContent).toContain('Now I read');
    said = messages;
    await emit('chat', { chat: 'a2', turn: 6, done: true });
    await status('done');
    await settle();
    expect(answers()).toEqual(['The query in c.ts has no index.']);
    expect(view().textContent).not.toContain('Half of it is read');
    await click(view().querySelector<HTMLElement>('[data-fold]'));
    expect(view().textContent).toContain('Half of it is read');
  });
});

it('takes what the user writes to a subagent, and shows it where it was read', async () => {
  const { core, emit, store } = await open('?s=chat&threads');
  const p = (s: string): Block => ({ t: 'p', c: [{ s }] });
  const reply = (id: string, said: string): Message => ({ id, role: 'gemini', time: 1000, done: 2000, tools: [], blocks: [p(said)], segments: { work: [], answer: [p(said)] } });
  let messages: Message[] = [{ role: 'user', text: 'Find the callers.' }, reply('r1', 'There are three.')];
  core('chat_get', () => ({ id: 'a2', messages }));
  const agent = () => store.useApp.getState().agents.find(a => a.handle === 'agent-2')!;
  await emit('agent', { parent: 'c1', agent: { ...agent(), status: 'done', looked: true } });
  await act(() => store.openAgent('agent-2'));
  const view = () => document.querySelector('[data-region="panel"]')!, box = () => view().querySelector<HTMLTextAreaElement>('#to-agent')!;
  expect(box().placeholder).toBe('Write to it. It goes on with this');
  const sent: unknown[] = [];
  let refuses = true;
  core('agents_write', a => { sent.push(a); if (refuses) throw 'This chat already has 8 subagents.'; });
  await type(box(), 'Which one is slow?');
  await press('Enter', {}, box());
  await settle();
  expect([sent, box().value]).toEqual([[{ chat: 'c1', handle: 'agent-2', text: 'Which one is slow?' }], 'Which one is slow?']);
  refuses = false;
  await press('Enter', {}, box());
  await settle();
  expect([sent.length, box().value]).toEqual([2, '']);
  await emit('agent', { parent: 'c1', agent: { ...agent(), status: 'queued', said: [{ id: 'w1', text: 'Which one is slow?' }] } });
  expect(view().querySelector('[aria-label="Not read yet"]')!.textContent).toContain('Which one is slow?');
  const back: unknown[] = [];
  core('agents_unwrite', a => { back.push(a); });
  await click(view().querySelector('[aria-label="Take it back"]'));
  expect(back).toEqual([{ chat: 'c1', handle: 'agent-2', id: 'w1' }]);
  // Its next turn starts with it.
  messages = [...messages, { role: 'user', text: 'Which one is slow?', said: true }, { id: 'r2', role: 'gemini', blocks: [] }];
  const { said: _, ...rest } = agent();
  await emit('agent', { parent: 'c1', agent: { ...rest, status: 'running' } });
  await settle();
  expect(view().querySelector('[aria-label="Not read yet"]')).toBeNull();
  expect([...view().querySelectorAll('[data-said]')].map(e => e.textContent)).toEqual(['Which one is slow?']);
  messages = [...messages.slice(0, 3), reply('r2', 'The one in b.ts.')];
  await emit('chat', { chat: 'a2', turn: 7, done: true });
  await emit('agent', { parent: 'c1', agent: { ...rest, status: 'done' } });
  await settle();
  expect([...view().querySelectorAll('[data-answer]')].map(e => e.textContent)).toEqual(['There are three.', 'The one in b.ts.']);
});

it('shows the pull request of a subagent on its card, and how it stands once GitHub may be asked', async () => {
  const { core, store } = await open('?s=chat&threads&pulls');
  const asked: string[] = [];
  core('pr_states', ({ links }: { links: { number: number }[] }) => { asked.push(links.map(l => l.number).join()); return links.map(l => ({ repo: 'acme/shop', number: l.number, title: l.number === 18 ? 'Ask once' : 'Test it', state: l.number === 18 ? 'merged' : 'open', checks: l.number === 18 ? null : 'failed', conflicts: false })); });
  const badges = () => [...document.querySelectorAll('[aria-label="Subagents this reply started"] [data-pulls]')].map(b => b.getAttribute('aria-label'));
  act(() => store.useApp.setState({ github: false, standings: {} }));
  await settle(100);
  expect([badges(), asked]).toEqual([['Pull request #18', '2 pull requests', 'Pull request #19'], []]);
  act(() => store.useApp.setState({ github: true }));
  await settle(150);
  // Two cards and the panel's list name the same ones: GitHub hears it once.
  expect([badges(), asked]).toEqual([['Pull request #18, Merged', '2 pull requests, Checks fail', 'Pull request #19, Checks fail'], ['18,19']]);
  await click(document.querySelectorAll('[aria-label="Subagents this reply started"] [data-pulls]')[1]);
  await settle(50);
  expect([...document.querySelectorAll('[aria-label="Pull requests"] li')].map(l => l.textContent)).toEqual(['#19 Test itChecks fail, opens on GitHub', '#18 Ask onceMerged, opens on GitHub']);
});

it('says how a pull request stands in a word', () => {
  const word = (more: Partial<PullStanding>) => standingWord({ repo: 'a/b', number: 1, title: '', state: 'open', checks: null, conflicts: false, ...more });
  expect([word({}).word, word({ checks: 'passed' }).word, word({ checks: 'running' }).word, word({ state: 'draft', checks: 'passed' }).word, word({ checks: 'cancelled' }).word, word({ conflicts: true, checks: 'passed' }).word, word({ state: 'closed', checks: 'failed' }).word])
    .toEqual(['Open', 'Checks passed', 'Checks run', 'Draft', 'Checks fail', 'Has conflicts', 'Closed']);
});

it('reads a subagent from its record', () => {
  const a = (more: Partial<AgentInfo>): AgentInfo => ({ handle: 'agent-1', status: 'queued', task: 't', steps: 0, ...more });
  expect(threadState(a({ waiting: 'Waiting for Gemini to connect.' }), false).line).toBe('for Gemini to connect');
  expect(threadState(a({ waiting: "Waiting for Gemini's usage limit to reset." }), false).line).toBe('until the usage limit resets');
  expect(threadState(a({ waiting: 'Waiting: Another chat is running in a different project. Wait for it or stop it first.' }), false).line).toContain('another chat is running');
  expect(threadState(a({ status: 'failed', error: 'Gemini did not answer.' }), false)).toEqual({ tone: 'bad', word: 'Failed', line: 'Gemini did not answer.' });
  expect(threadState(a({ status: 'running', recent_steps: ['odd'] }), false).line).toBe('');
  const step = (summary: string, ok = true) => ({ name: 'start_agent', ok, summary, args: { brief: 'b', name: 'Fix checkout' } });
  expect(startedThreads([step('agent-1 queued'), step('agent-1 (already started)'), step('agent-12 queued'), step('Shorten it', false)])).toEqual(['agent-1', 'agent-12']);
  expect(stepArg(step('agent-1 queued'))).toBe('Fix checkout');
  expect(askView({ id: 1, kind: 'call', tool: 'write_file', args: { path: 'a', content: '' }, worker: 'agent-2' }, 'Fix checkout').title).toBe('Allow the subagent Fix checkout to write a file?');
});

it('a list for a big job starts what the user kept, and shows it under the reply', async () => {
  await open('?s=chat&list');
  const card = () => document.querySelector('[aria-label="Subagents to start"]');
  const names = () => [...card()!.querySelectorAll('li p:first-child')].map(p => p.textContent);
  const start = () => [...card()!.querySelectorAll('button')].find(b => b.textContent!.startsWith('Start')) as HTMLButtonElement;
  expect(card()!.querySelector('h3')!.textContent).toBe('Start these 4 subagents?');
  expect(names()).toEqual(['Fix checkout', 'Checkout testafter Fix checkout', 'Mobile layout', 'Release notesafter Fix checkout and Mobile layout']);
  expect(start().textContent).toBe('Start all 4');
  const box = (i: number) => card()!.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')[i];
  await click(box(2));
  expect([names()[3], start().textContent], 'what it builds on is named').toEqual(['Release notesafter Fix checkoutwithout Mobile layout', 'Start 3']);
  for (const i of [0, 1, 3]) await click(box(i));
  expect(start().disabled, 'nothing is left to start').toBe(true);
  for (const i of [0, 1, 3]) await click(box(i));
  await click(start());
  await settle(100);
  expect(card()).toBeNull();
  expect(rows(cards())).toEqual(['Fix checkoutWorking', 'Checkout testWaiting in line', 'Release notesWaiting in line']);
});

it('a list the user turns down starts nothing', async () => {
  const { core } = await open('?s=chat&list');
  const sent: unknown[] = [];
  core('chat_agents_decide', a => { sent.push(a); });
  await click([...document.querySelectorAll('[aria-label="Subagents to start"] button')].find(b => b.textContent === 'Not now')!);
  expect(sent).toEqual([{ chat: 'c1', requestId: 'l1', keep: null }]);
});

describe('the copy a subagent works in', () => {
  const view = () => document.querySelector('[data-region="panel"]')!, row = () => view().querySelector('[data-copy]');
  const button = (text: string) => [...view().querySelectorAll('button')].find(b => b.textContent === text) ?? null;

  it('says where its changes are', async () => {
    const { emit, store } = await open('?s=chat&agents&copy=works');
    const agent = () => store.useApp.getState().agents.find(a => a.handle === 'agent-2')!;
    await act(() => store.openAgent('agent-2'));
    expect(row()!.textContent).toBe('It works in its own copy of the project. Its changes come back when it is done.');
    const now = async (copy?: AgentInfo['copy']) => { await emit('agent', { parent: 'c1', agent: { ...agent(), copy } }); return row()?.textContent; };
    expect(await now({ state: 'works', settles: ['a.ts', 'b.ts', 'c.ts', 'd.ts'] })).toBe('Its changes clash with the project in a.ts, b.ts and 2 more. It settles that in its own copy.');
    expect(await now({ state: 'back', files: ['a.ts'], left: ['AGENTS.md'] })).toBe('Its changes are in the project: a.tsLeft out, because only you change such files: AGENTS.md');
    expect(await now({ state: 'back', files: [], left: [] })).toContain('changed nothing');
    expect(await now({ state: 'branch', branch: 'fix' })).toContain('Its commits are on the branch fix');
    expect(await now({ state: 'shared', why: 'Git returned an unknown answer.' })).toBe('It works in the project folder beside the others, because git returned an unknown answer.');
    // An event without one takes it away.
    expect(await now()).toBeUndefined();
  });

  it('waits for the user when its changes did not come back', async () => {
    const { core, emit, store } = await open('?s=chat&agents&copy=kept');
    const line = () => rows(view())[0];
    expect(line()).toBe('Test coverageDone, its changes are not in the project');
    expect(document.getElementById('subagents-needs-you')?.textContent ?? view().textContent).toContain('Needs you 1');
    await act(() => store.openAgent('agent-1'));
    expect(row()!.textContent).toContain('They clash with the project in src/report.ts.');
    // Deleting asks first.
    const sent: unknown[] = [];
    core('agents_drop_copy', a => { sent.push(a); });
    await click(button('Delete the copy'));
    expect([sent, row()!.textContent!.startsWith('Delete its copy, with every change in it?')]).toEqual([[], true]);
    await click(button('Keep it'));
    expect(sent).toEqual([]);
    await click(button('Delete the copy'));
    await click(button('Delete the copy'));
    expect(sent).toEqual([{ chat: 'c1', handle: 'agent-1' }]);
    const opened: unknown[] = [];
    core('project_open', a => { opened.push(a); });
    await click(button('Open its folder'));
    expect(opened).toEqual([{ id: store.useApp.getState().project, chat: 'a1' }]);
    // The core refuses, says that it clashes, then brings them back.
    let answer: () => boolean = () => { throw 'This subagent still works. Stop it first.'; };
    core('agents_bring_back', () => answer());
    await click(button('Bring them back'));
    expect(document.body.textContent).toContain('This subagent still works. Stop it first.');
    answer = () => true;
    await click(button('Bring them back'));
    expect(document.body.textContent).toContain('the subagent goes on and settles that first');
    await emit('agent', { parent: 'c1', agent: { ...store.useApp.getState().agents[0], copy: { state: 'back', files: ['src/report.ts'], left: [] } } });
    expect([row()!.textContent, button('Bring them back')]).toEqual(['Its changes are in the project: src/report.ts', null]);
  });

  it('can be switched off', async () => {
    const { core, store } = await open('?s=settings&agents');
    act(() => store.openSettings('general'));
    await settle();
    const saved: { settings: { ownCopies?: boolean } }[] = [];
    core('settings_set', a => { saved.push(a as never); return (a as { settings: unknown }).settings; });
    const toggle = document.querySelector('[aria-label="Own copies for subagents"]')!;
    expect(toggle.getAttribute('aria-checked')).toBe('true');
    await click(toggle);
    expect(saved.at(-1)!.settings.ownCopies).toBe(false);
  });
});
