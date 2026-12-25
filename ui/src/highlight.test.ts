import { describe, expect, it } from 'vitest';
import { highlightCode, highlightLine, langFromPath, normalizeLang } from './highlight';
import { extractAllHunkPatches, inlineDiffRange } from './logic';

describe('syntax highlighter', () => {
  it('normalizes language names and file paths', () => {
    expect(normalizeLang('language-ts')).toBe('js');
    expect(normalizeLang('Rust')).toBe('rust');
    expect(normalizeLang('unknown')).toBeNull();
    expect(langFromPath('src/main.rs')).toBe('rust');
    expect(langFromPath('Dockerfile')).toBe('sh');
    expect(langFromPath('Cargo.toml')).toBe('kv');
    expect(langFromPath('notes.txt')).toBeNull();
  });

  it('tokenizes keywords, strings, numbers, comments, and functions without losing text', () => {
    const src = 'const count = 42; // answer\nconsole.log("hi");';
    const tokens = highlightCode(src, 'ts')!;
    expect(tokens.map(t => t.s).join('')).toBe(src);
    expect(tokens.some(t => t.s === 'const' && t.c === 'tk-key')).toBe(true);
    expect(tokens.some(t => t.s === '42' && t.c === 'tk-num')).toBe(true);
    expect(tokens.some(t => t.s === '// answer' && t.c === 'tk-com')).toBe(true);
    expect(tokens.some(t => t.s === '"hi"' && t.c === 'tk-str')).toBe(true);
    expect(tokens.some(t => t.s === 'log' && t.c === 'tk-fn')).toBe(true);
  });

  it('returns null for oversized inputs or unknown languages', () => {
    expect(highlightCode('x'.repeat(80_001), 'ts')).toBeNull();
    expect(highlightLine('x'.repeat(2_001), 'a.ts')).toBeNull();
    expect(highlightLine('hello', 'README.txt')).toBeNull();
  });
});

describe('diff helpers', () => {
  it('extracts all single-hunk patches in one scan', () => {
    const diff = [
      '--- a/foo.ts',
      '+++ b/foo.ts',
      '@@ -1,3 +1,3 @@',
      ' a',
      '-b',
      '+B',
      ' c',
      '@@ -10,3 +10,3 @@',
      ' x',
      '-y',
      '+Y',
      ' z',
    ].join('\n');
    const patches = extractAllHunkPatches('foo.ts', diff);
    expect(patches.size).toBe(2);
    expect(patches.get(0)).toContain('-b\n+B');
    expect(patches.get(1)).toContain('-y\n+Y');
  });

  it('computes intra-line diff spans for paired edits and skips unrelated lines', () => {
    expect(inlineDiffRange('const port = 3000;', 'const port = 8081;')).toEqual({ del: [13, 17], add: [13, 17] });
    expect(inlineDiffRange('const port = 3000;', 'const port = 8080;')).toEqual({ del: [13, 16], add: [13, 16] });
    expect(inlineDiffRange('abcdef', 'uvwxyz')).toBeNull();
    expect(inlineDiffRange('same', 'same')).toBeNull();
  });
});
