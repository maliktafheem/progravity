// @vitest-environment jsdom
// Subagents as cards under the reply that started them, and in the panel (Threads.tsx).
import { afterEach, describe, expect, it } from 'vitest';
import { askView, startedThreads, stepArg, threadState } from './logic';
import type { AgentInfo } from './tauri';
import { click, forget, renderApp, settle } from './testing/dom';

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
