// A long paste folds into a mark in the message box, "[Pasted text 1, 42 lines]", so the message stays easy to read.
// The text goes out in its place. Deleting the mark drops it.

export type Pastes = Record<number, string>;

const FOLD_LINES = 12;
const FOLD_LENGTH = 1500;
const MARK = /\[Pasted text (\d+), [\d,]+ (?:lines|characters)\]/g;

export const foldsPaste = (text: string) => text.length > FOLD_LENGTH || text.trimEnd().split('\n').length > FOLD_LINES;

export function pasteMark(n: number, text: string): string {
  const lines = text.trimEnd().split('\n').length;
  return `[Pasted text ${n}, ${lines > 1 ? `${lines} lines` : `${text.length.toLocaleString('en')} characters`}]`;
}

/** The marks in a text whose paste is there, in their order. */
export function marksIn(text: string, pastes: Pastes): { n: number; from: number; to: number; mark: string }[] {
  return [...text.matchAll(MARK)].map(m => ({ n: +m[1], from: m.index, to: m.index + m[0].length, mark: m[0] })).filter(m => pastes[m.n] !== undefined && m.mark === pasteMark(m.n, pastes[m.n]));
}

/** The text with every paste in the place of its mark: what goes out. */
export function unfold(text: string, pastes: Pastes): string {
  return marksIn(text, pastes).reduceRight((out, m) => out.slice(0, m.from) + pastes[m.n] + out.slice(m.to), text);
}

/** A new paste under the lowest free number, and its mark. */
export function foldPaste(pastes: Pastes, text: string): { pastes: Pastes; mark: string } {
  let n = 1;
  while (pastes[n] !== undefined) n++;
  return { pastes: { ...pastes, [n]: text }, mark: pasteMark(n, text) };
}

/** Only the pastes that one of these texts still holds. */
export function usedPastes(pastes: Pastes, texts: string[]): Pastes {
  const used = new Set(texts.flatMap(t => marksIn(t, pastes).map(m => m.n)));
  return Object.fromEntries(Object.entries(pastes).filter(([n]) => used.has(+n)));
}

/** The mark that Backspace (`back`) or Delete at `at` would break: it goes as a whole. */
export const markAt = (text: string, pastes: Pastes, at: number, back: boolean) =>
  marksIn(text, pastes).find(m => (back ? m.from < at && at <= m.to : m.from <= at && at < m.to));
