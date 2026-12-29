// The design rules that can be read from the source: no blur, motion only on
// opacity and transform (never on layout), our own menus instead of <select>, and our own tooltips
// instead of the native title. Layout and colour need the real window.
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const sources = import.meta.glob('./**/*.tsx', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;
// Vitest leaves CSS imports empty, even with ?raw, so the stylesheet is read from disk.
const css = readFileSync(new URL('./styles.css', import.meta.url), 'utf8');
const all = { ...Object.fromEntries(Object.entries(sources).filter(([name]) => !name.includes('.test.'))), './styles.css': css };
const offenders = (test: (src: string) => string[]) => Object.entries(all).flatMap(([name, src]) => test(src).map(hit => `${name}: ${hit}`));
const matches = (re: RegExp) => (src: string) => [...src.matchAll(re)].map(m => m[0].slice(0, 120));

describe('design rules in the source', () => {
  it('reads every component and the stylesheet', () => {
    expect(Object.keys(all).length).toBeGreaterThan(20);
    expect(css).toContain('@media (forced-colors: active)');
  });

  it('draws no blur: the app renders in software', () => {
    expect(offenders(matches(/backdrop-(?:blur|filter)[\w[\]().-]*|filter:\s*[^;]*blur\([^)]*\)|[\s"'`]blur-(?:sm|md|lg|xl|2xl|3xl|\[[^\]]*\])/g))).toEqual([]);
  });

  it('animates opacity and transform only, never layout', () => {
    const layout = /\b(?:all|width|height|min-width|max-width|min-height|max-height|top|left|right|bottom|inset|margin|padding|flex-basis|grid-template[\w-]*)\b/;
    const tailwind = (src: string) => [...src.matchAll(/transition-(?:all|\[[^\]]*\])/g)].map(m => m[0]).filter(t => t === 'transition-all' || layout.test(t));
    const declared = (src: string) => [...src.matchAll(/transition(?:-property)?:\s*([^;}]*)/g)].map(m => m[0]).filter(t => layout.test(t.replace(/cubic-bezier\([^)]*\)/g, '')));
    expect(offenders(src => [...tailwind(src), ...declared(src)])).toEqual([]);
  });

  it('tells states apart by shape, not by colour alone', () => {
    const shapes = [...(sources['./primitives.tsx'] ?? sources['./ui.tsx']).matchAll(/\{status === '(\w+)' && (.*)\}\r?\n/g)];
    expect(shapes.map(m => m[1])).toEqual(['work', 'you', 'ok', 'bad', 'hold', 'todo', 'new']);
    expect(new Set(shapes.map(m => m[2])).size).toBe(7);
  });

  it('uses the sizes of the scale: 12, 13, 14, 16, 20 and 30 px, and 12.5 px for monospace', () => {
    expect(offenders(matches(/\btext-\[(?!12\.5px)[\d.]+(?:px|rem|em)\]|\btext-(?:2xl|3xl|4xl|5xl)\b/g))).toEqual([]);
  });

  it('keeps every text readable on every surface, in both themes', () => {
    const tokens = Object.fromEntries([...css.matchAll(/--([\w-]+): light-dark\((#[0-9a-f]+), (#[0-9a-f]+)\)/g)].map(m => [m[1], [m[2], m[3]]]));
    const rgba = (h: string) => [1, 3, 5, 7].map(i => (i < h.length ? parseInt(h.slice(i, i + 2), 16) / 255 : 1));
    const over = (f: number[], b: number[]) => [0, 1, 2].map(i => f[i] * f[3] + b[i] * (1 - f[3]));
    const light = (c: number[]) => c.slice(0, 3).map(x => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4)).reduce((a, x, i) => a + x * [0.2126, 0.7152, 0.0722][i], 0);
    const contrast = (a: number[], b: number[]) => { const [x, y] = [light(a), light(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
    const low: string[] = [];
    for (const theme of [0, 1]) {
      const c = (name: string, alpha?: number) => { const v = rgba(tokens[name][theme]); if (alpha != null) v[3] = alpha; return v; };
      // The tints as the stylesheet mixes them: a changed line, and the card that waits for an answer.
      const layers: [string, number[] | null][] = [['', null], ['fill', c('fill')], ['nav', c('nav')], ['added', c('ok', 0.13)], ['removed', c('bad', 0.13)], ['ask', c('you', 0.07)]];
      for (const surface of ['frame', 'panel', 'surface', 'raised', 'pop', 'code']) for (const [layer, tint] of layers) {
        const back = tint ? over(tint, c(surface)) : c(surface).slice(0, 3);
        for (const t of ['text', 'text-2', 'muted', 'work', 'accent', 'ok', 'bad', ...(surface === 'code' ? ['hl-key', 'hl-fn', 'hl-str', 'hl-num', 'hl-com'] : [])]) {
          const r = contrast(c(t), back);
          if (r < 4.5) low.push(`${theme ? 'dark' : 'light'} ${t} on ${surface} ${layer}: ${r.toFixed(2)}`);
        }
        if (contrast(c('control'), back) < 3 && !layer) low.push(`${theme ? 'dark' : 'light'} control on ${surface}`);
      }
      if (contrast(c('on-primary'), c('primary')) < 4.5) low.push('on-primary');
      if (contrast([1, 1, 1, 1], c('you')) < 4.5) low.push(`white on you ${theme}`);
    }
    expect(low).toEqual([]);
  });

  it('keeps one unclipped focus ring in contrast themes for the conversation and the fold row', () => {
    // An outline outside the conversation's box is clipped by the rounded chat card; the fold row draws
    // its ring on the row, so the button's own would be a second one (accessibility checklist, §4).
    expect(css).toMatch(/\[data-region="conversation"\]:focus-visible \{ outline-offset: -2px; \}/);
    expect(css).toMatch(/\[data-fold\]:focus-visible \{ outline: none; \}/);
    expect(css).toMatch(/:has\(> \[data-fold\]:focus-visible\) \{[^}]*outline-color: Highlight;/);
  });

  it('puts no middle dots between facts: words and commas join them', () => {
    expect(offenders(matches(/.{0,40}·.{0,40}/g))).toEqual([]);
  });

  it('lets a wrapping group shrink: shrink-0 with flex-wrap overflows narrow windows (accessibility checklist, reflow)', () => {
    expect(offenders(matches(/["'`][^"'`]*(?:\bshrink-0\b[^"'`]*\bflex-wrap\b|\bflex-wrap\b[^"'`]*\bshrink-0\b)[^"'`]*["'`]/g))).toEqual([]);
  });

  it('keeps 12.5 px for monospace: sans text is 12 (meta) or 13 (UI)', () => {
    const lines = (src: string) => src.split('\n').filter(l => l.includes('text-[12.5px]') && !l.includes('font-mono')).map(l => l.trim().slice(0, 120));
    expect(offenders(lines)).toEqual([]);
  });

  it('lets one button have its own size and colour: the shared ones wait in the components layer', () => {
    // Two utilities of one kind on an element are decided by their order in the stylesheet: `text-bad` on a
    // button that also had `text-text` never showed, nor did `h-7` beside `h-8`.
    const layer = /@layer components \{([\s\S]*?)\n\}/.exec(css)![1];
    for (const c of ['btn', 'btn-primary', 'btn-secondary', 'btn-ghost', 'icon-btn']) expect(layer).toContain(`.${c} { @apply `);
    const uiSrc = sources['./primitives.tsx'] ?? sources['./ui.tsx'];
    const body = (name: string) => new RegExp(`export function ${name}\\(([\\s\\S]*?)\\n\\}`).exec(uiSrc)![1];
    expect(body('Button')).toContain("className={cx('btn', `btn-${variant}`, className)}");
    expect(body('IconButton')).toContain("className={cx('icon-btn', className)}");
  });

  it('names only colours the theme has: an unknown one draws nothing', () => {
    const known = new Set(['transparent', 'black', 'white', 'current', 'clip-text', ...[...css.matchAll(/--color-([a-z0-9-]+)/g)].map(m => m[1])]);
    expect(offenders(src => [...src.matchAll(/[\s"'`:]bg-([a-z][a-z0-9-]*)/g)].map(m => m[1]).filter(c => !known.has(c)))).toEqual([]);
  });

  it('lists every shortcut the window handles', () => {
    const list = /const KEYS[^=]*= \[([\s\S]*?)\n\];/.exec(sources['./Shortcuts.tsx'] ?? sources['./Settings.tsx'])![1];
    const listed = [...list.matchAll(/\['([^']+)', '/g)].map(m => m[1].toLowerCase().split(' ').at(-1)!);
    const handler = /function useShortcuts\(\) \{([\s\S]*?)\n\}/.exec(sources['./App.tsx'])![1];
    // As the list writes them; "+" is the same key as "=", and the digits are one row.
    const named: Record<string, string | null> = { escape: 'esc', '-': '−', '+': null, '1': '1–9', '9': '1–9' };
    const handled = [...new Set([...handler.matchAll(/(?:\bk|e\.key) (?:===|>=|<=) '([^']+)'/g)].map(m => m[1].toLowerCase()).map(k => (k in named ? named[k] : k)))].filter(k => k !== null);
    expect(handled.length).toBeGreaterThan(15);
    expect(handled.filter(k => !listed.includes(k))).toEqual([]);
    // The composer's, the approval card's, the queue's and the sidebar's own keys.
    for (const k of ['Tab', 'F2', 'Alt ↑', 'Alt ↓', '@', '/']) expect(list, k).toContain(`['${k}', '`);
    expect(list).toMatch(/\['Ctrl Enter', 'Allow /);
  });

  it('shows by keyboard focus what it shows on hover: a control only the mouse finds is no control', () => {
    const hoverOnly = (src: string) => [...src.matchAll(/["'`]([^"'`\n]*)["'`]/g)].map(m => m[1])
      .filter(c => /(?:^|\s)(?:hidden|invisible|opacity-0)(?=\s|$)/.test(c) && /group-hover(?:\/\w+)?:/.test(c) && !/focus/.test(c));
    expect(offenders(hoverOnly)).toEqual([]);
  });

  it('shows no native <select>: menus and choices are the app\'s own', () => {
    expect(offenders(matches(/<select\b/g))).toEqual([]);
  });

  it('sets no native title tooltip on an element: tooltips are Tip', () => {
    // Opening tags of plain HTML elements; a component's own `title` prop (Group, Need, Dialog.Title) is not a tooltip.
    const titled = (src: string) => [...src.matchAll(/<([a-z][a-z0-9]*)\s((?:=>|[^<>])*?)\/?>/g)].filter(m => /(?:^|\s)title=/.test(m[2])).map(m => m[0].slice(0, 120));
    expect(offenders(titled)).toEqual([]);
  });
});
