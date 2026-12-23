// @vitest-environment jsdom
// What Gemini's own Google Search gave an answer (live 2026-12-20): the cited pages under it, a
// numbered mark after each claim they back, and the searches with the pages they found.
import { afterEach, expect, it } from 'vitest';
import { blocksMarkdown } from './logic';
import { click, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; });

it('numbers the cited pages under the answer and marks each claim with its pages', async () => {
  const r = await renderApp('?s=chat&chat=c3'); unmount = r.unmount;
  await settle(300);
  const links = [...document.querySelectorAll('ol[aria-label="Sources"] a')] as HTMLAnchorElement[];
  expect(links.map(a => a.getAttribute('href'))).toEqual(['https://en.wikipedia.org/wiki/Rounding', 'https://taxation-customs.ec.europa.eu/taxation/vat/vat-directive/vat-rates_en']);
  expect(links[1].textContent).toBe('2European CommissionVAT rates');
  // The marks: after the first sentence pages 1 and 2, after the list item page 2, each a link to its page.
  const marks = [...document.querySelectorAll('[data-answer] a.cite')] as HTMLAnchorElement[];
  expect(marks.map(a => a.textContent)).toEqual(['1', '2', '2']);
  expect(marks[0].getAttribute('aria-label')).toBe('Source 1: Wikipedia, Rounding');
  expect(marks[2].getAttribute('href')).toBe(links[1].getAttribute('href'));
  // Two searches, three pages found (one not cited), folded until opened.
  const searched = document.querySelector('[data-searched]') as HTMLDetailsElement;
  expect(searched.querySelector('summary')!.textContent).toBe('Searched the web 2 times3 pages');
  expect([...searched.querySelectorAll('a')].map(a => a.textContent)).toContain('GOV.UKVAT guide (VAT Notice 700)');
  expect(searched.open).toBe(false);
  // A reply without search shows neither.
  unmount?.();
  const r2 = await renderApp('?s=chat&chat=c2'); unmount = r2.unmount;
  await settle(300);
  expect(document.querySelector('ol[aria-label="Sources"]')).toBeNull();
  expect(document.querySelector('[data-searched]')).toBeNull();
}, 15_000); // two full app renders: ~4.6 s alone, more when the suite runs in parallel

it('an address in an answer is a link, also in code style and when its label reads like a file', async () => {
  const r = await renderApp('?s=chat'); unmount = r.unmount;
  const opened: string[] = [], read: string[] = [];
  r.core('open_link', ({ url }: { url: string }) => { opened.push(url); });
  r.core('files_read', ({ path }: { path: string }) => { read.push(path); return { text: '', truncated: false, size: 0 }; });
  r.core('chat_get', () => ({ id: 'c2', messages: [{ role: 'user', text: 'Hi' }, { role: 'gemini', id: 'g', blocks: [
    { t: 'p', c: [{ s: 'See ' }, { s: 'https://example.com/a?b=1', href: 'https://example.com/a?b=1' }, { s: ', ' },
      { s: 'http://localhost:5180/', code: true, href: 'http://localhost:5180/' }, { s: ' and ' }, { s: 'src/app.ts', code: true, href: 'https://example.com/src/app.ts' }, { s: '; the file is ' }, { s: 'src/app.ts', code: true }] },
    { t: 'table', rows: [['Where'], ['https://example.com/t']], cells: [[[{ s: 'Where' }]], [[{ s: 'https://example.com/t', href: 'https://example.com/t' }]]] },
  ] }] }));
  await r.store.selectChat('c2');
  await settle();
  const links = [...document.querySelectorAll<HTMLAnchorElement>('[data-answer] a')];
  expect(links.map(a => a.getAttribute('href'))).toEqual(['https://example.com/a?b=1', 'http://localhost:5180/', 'https://example.com/src/app.ts', 'https://example.com/t']);
  expect(links[1].querySelector('code')?.textContent).toBe('http://localhost:5180/');
  for (const a of links) await click(a);
  await settle();
  expect(opened).toEqual(links.map(a => a.getAttribute('href')));
  expect(read).toEqual([]);
  // Only the code without an address opens the project's file.
  const files = [...document.querySelectorAll<HTMLElement>('[data-answer] .file-link')];
  expect(files).toHaveLength(1);
  await click(files[0]);
  await settle();
  expect(read).toEqual(['src/app.ts']);
});

it('copies the marks as [n] next to the numbered sources', () => {
  expect(blocksMarkdown([{ t: 'p', c: [{ s: 'Rounded half up.' }, { s: '', cite: [1, 2] }, { s: ' Then summed.' }] }]))
    .toBe('Rounded half up.[1][2] Then summed.');
});
