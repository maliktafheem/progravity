// What a search in the messages compares, here and in the core (chat/search.rs, chat/letters.txt).
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { answerText, COMMAND_ASKS, dayText, foldHolds, plainPlaces, plainText, searchable, searchWords } from './logic';

const core = (file: string) => readFileSync(new URL(`../../src-tauri/src/chat/${file}`, import.meta.url), 'utf8');

describe('what search compares', () => {
  it('has the same plain letters as the core', () => {
    const forms = new Map<string, string>();
    for (const line of core('letters.txt').split(/\r?\n/)) {
      const [base, ...rest] = [...line].filter(c => c !== ' ');
      for (const form of rest) forms.set(form, base);
    }
    expect(forms.size).toBeGreaterThan(400);
    const other: string[] = [];
    for (let i = 0; i < 0x3000; i++) {
      const letter = String.fromCodePoint(i), [small] = letter.toLowerCase();
      const there = small >= '\u0300' && small <= '\u036f' ? '' : forms.get(small) ?? small;
      if (plainText(letter) !== there) other.push(`${i.toString(16)}: ${plainText(letter)} here, ${there} in the core`);
    }
    expect(other).toEqual([]);
  });

  it('drops the instructions of the app\u2019s own commands as the core does', () => {
    const source = core('search.rs');
    for (const [command, ask] of Object.values(COMMAND_ASKS)) expect(source).toContain(`("${ask.replaceAll('\n', '\\n')}", "/${command} ")`);
  });

  it('keeps where each letter stands, and knows its words and days', () => {
    expect(plainPlaces('ABC')).toEqual({ text: 'abc', at: null });
    expect(plainPlaces('cafe\u0301 \u{1F600}Ł')).toEqual({ text: 'cafe \u{1F600}l', at: [0, 1, 2, 3, 5, 6, 6, 8] });
    expect(searchWords(' Żółw  zolw TEST ')).toEqual(['zolw', 'test']);
    expect(['', ' ', 'a', ' a '].map(searchable)).toEqual([false, false, false, false]);
    expect(['ab', '東'].map(searchable)).toEqual([true, true]);
    const noon = new Date(2026, 11, 22, 12).getTime(), day = 86_400_000;
    expect([noon - 11 * 3_600_000, noon - 13 * 3_600_000].map(t => dayText(t, noon))).toEqual(['Today', 'Yesterday']);
    expect(dayText(noon - 30 * day, noon)).not.toMatch(/2026/);
    expect(dayText(noon - 400 * day, noon)).toMatch(/2025/);
  });

  it('opens a fold for words that are all in the reply, with one of them in the fold', () => {
    const fold = () => 'read src/dates.rs', answer = () => answerText([{ t: 'p', c: [{ s: 'It fails on Leap days.' }] }]);
    expect(foldHolds(['dates'], fold, answer)).toBe(true);
    expect(foldHolds(['leap', 'dates'], fold, answer)).toBe(true);
    expect(foldHolds(['leap', 'fails'], fold, answer), 'both show already').toBe(false);
    expect(foldHolds(['dates', 'nowhere'], fold, answer)).toBe(false);
    expect(foldHolds([''], fold, answer)).toBe(false);
  });
});
