// @vitest-environment jsdom
// A project's main chat: its row, the way there, and the goal above it (MainChat.tsx, Sidebar.tsx).
import { afterEach, describe, expect, it } from 'vitest';
import { click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return r; };
const button = (text: string, of: ParentNode = document) => [...of.querySelectorAll('button')].find(b => b.textContent === text) as HTMLElement;
const sidebar = () => document.querySelector('[data-region="sidebar"]')!;
const goal = () => document.querySelector('[data-project-goal]');

describe('the main chat of a project', () => {
  it('is made by the first click on the project, and opened by every later one', async () => {
    const { store } = await open('?s=chat');
    const state = store.useApp.getState;
    expect([...sidebar().querySelectorAll('[data-main-row]')].map(r => r.textContent)).toEqual(['Main chat', 'Main chat']);
    expect(goal(), 'an ordinary chat has none').toBeNull();
    await click(button('portfolio-site', sidebar()));
    await settle(100);
    expect([state().project, state().chat]).toEqual(['p2', 'main-p2']);
    expect(document.querySelector('h1')!.textContent).toBe('What do you want to reach in portfolio-site?');
    const rows = () => [...sidebar().querySelectorAll<HTMLElement>('[data-chat-row]')].map(r => r.dataset.chatRow);
    const p2 = rows().filter(id => ['main-p2', 'c4', 'c5'].includes(id!));
    expect(p2, 'it stands first and only once').toEqual(['main-p2', 'c4', 'c5']);
    await store.selectChat('c4');
    await click(button('portfolio-site', sidebar()));
    expect(state().chat).toBe('main-p2');
    // The arrow folds the list and opens nothing.
    const arrow = sidebar().querySelector<HTMLElement>('[aria-label="Chats of portfolio-site"]')!;
    await click(arrow);
    expect([arrow.getAttribute('aria-expanded'), rows().includes('c4'), state().chat]).toEqual(['false', false, 'main-p2']);
    await click(button('portfolio-site', sidebar()));
    expect(arrow.getAttribute('aria-expanded'), 'opening the project shows its chats again').toBe('true');
  });

  it('shows the goal of the project on top, and lets the user change it', async () => {
    const { core } = await open('?s=chat&main');
    expect(goal()!.textContent).toBe('Project goalGet the shop ready for launch');
    const sent: unknown[] = [];
    core('project_goal', a => { sent.push(a); return { id: 'p1', name: 'invoice-cli', path: 'x', main_chat: 'c1', goal: 'Sell the first hundred' }; });
    const change = () => click(goal()!.querySelector<HTMLElement>('[aria-label="Change the goal"]'));
    const field = () => goal()!.querySelector<HTMLInputElement>('input');
    await change();
    await type(field()!, 'Something else');
    await press('Escape', {}, field());
    expect([field(), sent.length], 'Escape keeps the old one').toEqual([null, 0]);
    await change();
    await type(field()!, 'Sell the first hundred');
    await press('Enter', {}, field());
    await settle(50);
    expect(sent).toEqual([{ project: 'p1', goal: 'Sell the first hundred' }]);
    expect(goal()!.textContent).toBe('Project goalSell the first hundred');
    // What the core refuses is said, and the words stay.
    core('project_goal', () => Promise.reject('Keep the goal within 300 characters.'));
    await change();
    await type(field()!, 'Too long');
    await press('Enter', {}, field());
    await settle(50);
    expect([field()!.value, goal()!.querySelector('[role="alert"]')!.textContent]).toEqual(['Too long', 'Keep the goal within 300 characters.']);
  });

  it('asks for a goal in an empty one, and a chat can take or give up the place', async () => {
    const { store } = await open('?s=chat&main=empty&chat=c0');
    expect(goal()!.textContent).toBe('Set a goal for invoice-cli');
    await store.setMain('p1', 'c2');
    await settle(50);
    expect(goal(), 'the open chat is an ordinary one now').toBeNull();
    const first = () => sidebar().querySelector<HTMLElement>('[data-chat-row]')!.dataset.chatRow;
    expect(first()).toBe('c2');
    await store.setMain('p1', null);
    await settle(50);
    expect(sidebar().querySelectorAll('[data-main-row="p1"]').length).toBe(1);
  });
});
