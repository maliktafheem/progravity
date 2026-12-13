// The design rules that can be read from the source (docs/design.md, Rules): no blur, motion only on
// opacity and transform (never on layout), our own menus instead of <select>, and our own tooltips
// instead of the native title. Layout and colour need the real window: see accessibility-checklist.md.
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const sources = import.meta.glob('./*.tsx', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;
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

  it('draws no blur: the app renders in software (ADR 0005)', () => {
    expect(offenders(matches(/backdrop-(?:blur|filter)[\w[\]().-]*|filter:\s*[^;]*blur\([^)]*\)|[\s"'`]blur-(?:sm|md|lg|xl|2xl|3xl|\[[^\]]*\])/g))).toEqual([]);
  });

  it('animates opacity and transform only, never layout', () => {
    const layout = /\b(?:all|width|height|min-width|max-width|min-height|max-height|top|left|right|bottom|inset|margin|padding|flex-basis|grid-template[\w-]*)\b/;
    const tailwind = (src: string) => [...src.matchAll(/transition-(?:all|\[[^\]]*\])/g)].map(m => m[0]).filter(t => t === 'transition-all' || layout.test(t));
    const declared = (src: string) => [...src.matchAll(/transition(?:-property)?:\s*([^;}]*)/g)].map(m => m[0]).filter(t => layout.test(t.replace(/cubic-bezier\([^)]*\)/g, '')));
    expect(offenders(src => [...tailwind(src), ...declared(src)])).toEqual([]);
  });

  it('tells status dots apart by shape in contrast themes: a new reply is a ring', () => {
    expect(css).toMatch(/\[data-dot="unread"\] \{[^}]*border: 1\.5px solid CanvasText/);
  });

  it('keeps one unclipped focus ring in contrast themes for the conversation and the fold row', () => {
    // An outline outside the conversation's box is clipped by the rounded chat card; the fold row draws
    // its ring on the row, so the button's own would be a second one (accessibility checklist, §4).
    expect(css).toMatch(/\[data-region="conversation"\]:focus-visible \{ outline-offset: -2px; \}/);
    expect(css).toMatch(/\[data-fold\]:focus-visible \{ outline: none; \}/);
    expect(css).toMatch(/:has\(> \[data-fold\]:focus-visible\) \{ outline-color: Highlight; \}/);
  });

  it('puts no middle dots between facts: words and commas join them (design.md, Rules)', () => {
    expect(offenders(matches(/.{0,40}·.{0,40}/g))).toEqual([]);
  });

  it('lets a wrapping group shrink: shrink-0 with flex-wrap overflows narrow windows (accessibility checklist, reflow)', () => {
    expect(offenders(matches(/["'`][^"'`]*(?:\bshrink-0\b[^"'`]*\bflex-wrap\b|\bflex-wrap\b[^"'`]*\bshrink-0\b)[^"'`]*["'`]/g))).toEqual([]);
  });

  it('keeps 12.5 px for monospace: sans text is 12 (meta) or 13 (UI)', () => {
    const lines = (src: string) => src.split('\n').filter(l => l.includes('text-[12.5px]') && !l.includes('font-mono')).map(l => l.trim().slice(0, 120));
    expect(offenders(lines)).toEqual([]);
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
