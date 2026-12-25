import { expect, it } from 'vitest';
import { foldPaste, foldsPaste, markAt, marksIn, unfold, usedPastes, type Pastes } from './pastes';

const log = Array.from({ length: 42 }, (_, i) => `line ${i + 1}`).join('\n');

it('folds only a long paste', () => {
  expect([foldsPaste('one\ntwo'), foldsPaste(log), foldsPaste('x'.repeat(1501)), foldsPaste(Array(12).fill('a').join('\n') + '\n')]).toEqual([false, true, true, false]);
});

it('sends the text in the place of its mark, and other brackets as they are', () => {
  let pastes: Pastes = {};
  const first = foldPaste(pastes, log);
  pastes = first.pastes;
  const second = foldPaste(pastes, 'y'.repeat(2000));
  pastes = second.pastes;
  expect([first.mark, second.mark]).toEqual(['[Pasted text 1, 42 lines]', '[Pasted text 2, 2,000 characters]']);
  const draft = `Why?\n${first.mark}\nand ${second.mark} [Pasted text 9, 3 lines]`;
  expect(unfold(draft, pastes)).toBe(`Why?\n${log}\nand ${'y'.repeat(2000)} [Pasted text 9, 3 lines]`);
  // A paste that holds a mark itself is not opened again.
  const nested = foldPaste({}, `${'z'.repeat(1600)} [Pasted text 1, 42 lines]`);
  expect(unfold(nested.mark, nested.pastes)).toContain('[Pasted text 1, 42 lines]');
});

it('drops a mark as a whole, and the pastes that no draft holds', () => {
  const { pastes, mark } = foldPaste({}, log);
  const draft = `a ${mark} b`;
  const [m] = marksIn(draft, pastes);
  expect([markAt(draft, pastes, m.to, true)?.n, markAt(draft, pastes, m.to + 1, true), markAt(draft, pastes, m.from, false)?.n, markAt(draft, pastes, m.from, true)]).toEqual([1, undefined, 1, undefined]);
  expect(usedPastes({ ...pastes, 2: 'gone' }, ['nothing', draft])).toEqual(pastes);
  expect(foldPaste({ 2: 'x' }, log).mark).toContain('text 1,');
});
