import { describe, expect, it } from 'vitest';
import { buildFixPrompt, buildReviewPrompt, diffChecks, extractFindings, reviewFilePath, snapshotCheckBaseline } from './review';
import type { Block, CheckSummary, ReviewBundle } from './tauri';

const makeCheck = (name: string, state: CheckSummary['state']): CheckSummary => ({
  id: `chk-${name}`, name, program: 'npm', args: ['test'], folder: '.',
  started_at: 1, ended_at: 2, exit_code: state === 'passed' ? 0 : 1,
  stop_reason: 'exited', state, output_bytes: 10,
});

describe('review workflow helpers', () => {
  it('flags newly failing checks against a saved baseline', () => {
    const baseline = snapshotCheckBaseline([makeCheck('test', 'passed'), makeCheck('lint', 'failed')]);
    const deltas = diffChecks([makeCheck('test', 'failed'), makeCheck('lint', 'failed'), makeCheck('build', 'passed')], baseline);
    expect(deltas.find(d => d.name === 'test')?.regressed).toBe(true);
    expect(deltas.find(d => d.name === 'lint')?.regressed).toBe(false);
    expect(deltas.find(d => d.name === 'build')?.regressed).toBe(false);
  });

  it('builds a read-only review prompt with files, regressions, and truncation note', () => {
    const bundle: ReviewBundle = {
      scope: 'uncommitted', branch: 'feat/x', base: 'main',
      files: [{ path: 'src/a.ts', status: 'M', added: 4, removed: 1, binary: false }],
      diff: '--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new',
      truncated: true, skipped_hidden: 1,
    };
    const prompt = buildReviewPrompt(bundle, [makeCheck('test', 'failed')], { test: 'passed' });
    expect(prompt).toContain('read-only mode');
    expect(prompt).toContain('[M] src/a.ts (+4 -1)');
    expect(prompt).toContain('1 hidden or secret file was omitted');
    expect(prompt).toContain('NEWLY REGRESSED from passed');
    expect(prompt).toContain('truncated to 24 KiB');
    expect(prompt).toContain('```progravity-findings');
  });

  it('accepts extensionless and spaced relative paths while blocking traversal and absolute paths', () => {
    expect(reviewFilePath('Dockerfile')).toBe('Dockerfile');
    expect(reviewFilePath('build scripts/setup.ps1')).toBe('build scripts/setup.ps1');
    expect(reviewFilePath('./Makefile')).toBe('Makefile');
    expect(reviewFilePath('../etc/passwd')).toBe(null);
    expect(reviewFilePath('C:\\Windows\\win.ini')).toBe(null);
    expect(reviewFilePath('/etc/hosts')).toBe(null);
    expect(reviewFilePath('file.txt:stream')).toBe(null);
  });

  it('extracts and sorts valid findings while rejecting unsafe paths and malformed blocks', () => {
    const blocks: Block[] = [
      { t: 'p', c: [{ s: 'Summary of review.' }] },
      {
        t: 'code', lang: 'progravity-findings', s: JSON.stringify([
          { severity: 'low', file: 'Dockerfile', title: 'Pin base image', detail: 'Avoid floating latest tag.' },
          { severity: 'high', file: 'build scripts/a.ts', line: 42, title: 'Null deref', detail: 'May throw.', fix: 'Guard null.' },
          { severity: 'high', file: '../etc/passwd', title: 'Traversal', detail: 'Must be rejected.' },
          { severity: 'high', file: 'C:\\Windows\\win.ini', title: 'Absolute', detail: 'Must be rejected.' },
        ]),
      },
      { t: 'code', lang: 'progravity-findings', s: 'not valid json {' },
    ];
    const res = extractFindings(blocks);
    expect(res.cleanReview).toBe(false);
    expect(res.findings.map(f => [f.severity, f.file, f.line])).toEqual([
      ['high', 'build scripts/a.ts', 42],
      ['low', 'Dockerfile', undefined],
    ]);
    // Valid findings block is replaced by cards; malformed block stays visible as code.
    expect(res.blocks).toHaveLength(2);
    expect(res.blocks[0].t).toBe('p');
    expect(res.blocks[1].t).toBe('code');
  });

  it('never reports a clean review when all findings in a non-empty array were rejected', () => {
    const blocks: Block[] = [{
      t: 'code', lang: 'progravity-findings',
      s: JSON.stringify([{ severity: 'high', file: '../secret.env', title: 'Bad', detail: 'Rejected.' }]),
    }];
    const res = extractFindings(blocks);
    expect(res.cleanReview).toBe(false);
    expect(res.findings).toEqual([]);
    // Raw block stays visible instead of vanishing into a false "clean review".
    expect(res.blocks).toHaveLength(1);
  });

  it('recognizes an explicitly empty findings array as a clean review', () => {
    const res = extractFindings([{ t: 'code', lang: 'progravity-findings', s: '[]' }]);
    expect(res.cleanReview).toBe(true);
    expect(res.findings).toEqual([]);
    expect(res.blocks).toEqual([]);
  });

  it('builds a focused single-finding fix prompt', () => {
    const prompt = buildFixPrompt({
      severity: 'high', file: 'src/a.ts', line: 42,
      title: 'Null deref', detail: 'Value can be null on startup.', fix: 'Add optional chaining.',
    });
    expect(prompt).toContain('`src/a.ts:42`');
    expect(prompt).toContain('**Null deref** (high severity)');
    expect(prompt).toContain('Suggested approach: Add optional chaining.');
  });
});
