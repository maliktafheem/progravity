// @vitest-environment jsdom
// What a reply leaves behind, seen in the app: the rows under the reply, and each kind of file in the panel.
import { act } from 'react';
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(300); return r; };

const row = (name: string) => [...[...document.querySelectorAll<HTMLElement>('[aria-label="Files this reply changed"]')].at(-1)!
  .querySelectorAll('li')].find(li => li.textContent!.includes(name))!;
const panel = () => document.querySelector<HTMLElement>('[data-region="panel"]') ?? document.body;

it('lists the documents that a command left, and opens each as what it is', async () => {
  const { store, core } = await open('?s=chat&made');
  expect(['summary.md', 'november.xlsx', 'november.pdf', 'revenue.svg'].map(n => row(n).textContent!)).toEqual(
    ['summary.mdreportsdocument', 'november.xlsxreportsspreadsheet', 'november.pdfreportsPDF', 'revenue.svgreportspicture']);
  await click(row('november.xlsx').querySelector('button')!);
  const table = panel().querySelector('table')!;
  expect([...table.querySelectorAll('thead th')].map(c => c.textContent)).toEqual(['Row', 'A', 'B', 'C', 'D', 'E']);
  expect(table.querySelectorAll('tbody tr')[1].textContent).toBe('2Harbor Bikes14$18,450.0038.3%2026-11-28');
  expect([...table.querySelectorAll('tbody tr')[1].querySelectorAll('td')].map(c => c.className.includes('text-right'))).toEqual([false, true, true, true, false]);
  expect(panel().textContent).toContain('worked out when Excel opens the file');
  await click([...panel().querySelectorAll<HTMLElement>('[role="tab"]')].find(t => t.textContent === 'By week')!);
  expect(panel().querySelectorAll('tbody tr')).toHaveLength(5);
  const sent: unknown[] = [];
  core('files_open', a => { sent.push(a); });
  await click(button('Open in its own program')!);
  await click(button('Show in its folder')!);
  expect(sent).toEqual([false, true].map(folder => ({ project: 'p1', path: 'reports/november.xlsx', folder })));
  // From the row itself, without opening it here first.
  await click(button('Open november.pdf in its own program')!);
  expect(sent[2]).toMatchObject({ path: 'reports/november.pdf', folder: false });
  await act(() => store.openFile('reports/deck.pptx'));
  expect(panel().textContent).toContain('Progravity does not show this kind of file.');
});

it('shows a report formatted, with its source one click away, and as lines when a line is asked for', async () => {
  const { store } = await open('?s=chat&made');
  await act(() => store.openFile('reports/summary.md'));
  expect(panel().querySelector('.prose h2')!.textContent).toBe('What stood out');
  await click(button('Source')!);
  expect(panel().querySelector('.prose h2')).toBeNull();
  expect(panel().querySelector('[role="group"][aria-label="reports/summary.md"]')!.textContent).toContain('# November');
  await act(() => store.openFile('reports/summary.md', 3));
  expect(panel().textContent).toContain('line 3');
  expect(button('Source')).toBeNull();
});

it('takes a comment on any line of an open file along with the next message', async () => {
  const { store } = await open('?s=chat&made');
  await act(() => store.openFile('reports/summary.md', 3));
  const line = panel().querySelector<HTMLElement>('[aria-label="Comment on line 3"]')!;
  expect(line.tabIndex).toBe(0);
  await click(line);
  await type(panel().querySelector('textarea')!, 'Say this shorter');
  await click(button('Add comment'));
  const [comment] = store.useApp.getState().comments;
  expect(comment).toMatchObject({ path: 'reports/summary.md', line: 3, removed: false, file: true, text: 'Say this shorter' });
  expect(document.querySelector('[aria-label="Your comments"]')!.textContent).toContain('Say this shorter');
});

it('adds what a reply left once the app has looked', async () => {
  const { store, emit } = await open('?s=chat');
  const last = store.useApp.getState().messages.findLast(m => m.role === 'gemini')!;
  await emit('chat-made', { chat: 'other', reply: last.id!, files: ['a.pdf'] });
  expect(store.useApp.getState().messages.some(m => m.made)).toBe(false);
  await emit('chat-made', { chat: 'c1', reply: last.id!, files: ['out/plan.docx'] });
  expect(row('plan.docx').textContent).toContain('Word document');
});
