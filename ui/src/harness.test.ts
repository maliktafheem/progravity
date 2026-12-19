import { describe, expect, it } from 'vitest';
import { harnessEstimate, harnessChats, harnessUsage, harnessUsed, harnessFileDiff, harnessOffered, harnessPanelRuns, harnessShown, harnessStatus, harnessSteps, harnessTask, libraryRuns } from './harness';
import { diffLines } from './logic';
import type { HarnessRecord, HarnessRun, HarnessStage } from './tauri';

const empty: HarnessRecord = { attempts: {}, edits: {}, pool: [], selection: null, reflection: null, adopted: [], attempt: null };
const run = (stage: HarnessStage, record: Partial<HarnessRecord> = {}, more: Partial<HarnessRun> = {}): HarnessRun => ({
  id: 'r', project: 'p', task: 'Add a flag', stage, in_flight: false, chats: [], excluded_paths: [], created_at: 0,
  record: { ...empty, ...record }, ...more,
});
const changed = { kind: 'changed' as const, changes: [{ path: 'AGENTS.md', status: 'changed' as const }] };
const ok = { chat: 'c', same_as: null, delivered: true, error: null };
const states = (r: HarnessRun) => harnessSteps(r).map(s => s.state);

describe('harness run stages', () => {
  it('marks the stage in progress and the ones before it done', () => {
    const r = run({ kind: 'probe' }, { attempts: { base: ok }, edits: { inv: { chat: 'e', outcome: changed, notes: '' }, dom: { chat: 'f', outcome: { kind: 'keep_base' }, notes: '' } } });
    expect(states(r)).toEqual(['done', 'done', 'current', 'todo', 'todo', 'todo', 'todo']);
    expect(harnessSteps(r)[1].detail).toBe('How-it-works edit changed 1 file; Codebase-knowledge edit kept your harness');
    expect(harnessStatus(r, String)).toBe('Working: try the edits.');
    // A step whose prompt cannot start yet says why, in the core's words.
    expect(harnessStatus({ ...r, waiting: 'Waiting for Progravity 2 to connect (Settings → Connection)' }, String))
      .toBe('Working: try the edits. Waiting for Progravity 2 to connect (Settings → Connection).');
  });

  it('shows a paused run at the stage it left, with when it resumes', () => {
    const r = run({ kind: 'paused', reason: 'Your 5-hour window is at 72%', resume_at: 5 }, { attempts: { base: ok } }, { resume: { kind: 'propose' } });
    expect(states(r).slice(0, 3)).toEqual(['done', 'current', 'todo']);
    expect(harnessStatus(r, t => `T${t}`)).toBe('Your 5-hour window is at 72%. Resumes at T5.');
    expect(harnessStatus(run({ kind: 'paused', reason: 'Paused by the owner.', resume_at: null }), String)).toBe('Paused by the owner.');
  });

  it('says which stages a finished run skipped and why', () => {
    const r = run({ kind: 'done' }, {
      attempts: { base: ok, inv: { ...ok, same_as: 'base' }, dom: { ...ok, same_as: 'base' }, final: { ...ok, same_as: 'base' } },
      edits: { inv: { chat: 'e', outcome: { kind: 'keep_base' }, notes: '' }, dom: { chat: 'f', outcome: { kind: 'keep_base' }, notes: '' }, final: { chat: null, outcome: { kind: 'keep_base' }, notes: '' } },
      selection: { choice: 'base', why: '', harness: 'base', chat: null },
      reflection: { edits: '', error: null, experience: { cue: 'c', lesson: 'Read the tests first.', evidence: 'e', confidence: 'low' } },
    });
    expect(states(r)).toEqual(['done', 'done', 'skipped', 'skipped', 'skipped', 'skipped', 'done']);
    expect(harnessSteps(r)[2].detail).toBe('Not needed: neither edit changed the harness');
    expect(harnessSteps(r).at(-1)?.detail).toBe('Read the tests first.');
  });

  it('puts a failure on the first stage the run had not finished', () => {
    const r = run({ kind: 'failed', error: 'The sandbox could not start.' }, { attempts: { base: { ...ok, delivered: false, error: 'The sandbox could not start.' } } });
    expect(states(r)[0]).toBe('failed');
    expect(harnessSteps(r)[0].detail).toBe('The sandbox could not start.');
    expect(harnessStatus(r, String)).toBe('Ended with an error: The sandbox could not start.');
    expect(states(run({ kind: 'stopped' }, { attempts: { base: ok } }))).toEqual(['done', 'todo', 'todo', 'todo', 'todo', 'todo', 'todo']);
  });
});

describe('when the panel shows a run', () => {
  const day = 24 * 60 * 60 * 1000;
  const finished = (record: Partial<HarnessRecord>, more: Partial<HarnessRun> = {}) => run({ kind: 'done' }, {
    edits: { final: { chat: 'x', outcome: { kind: 'changed', changes: [{ path: 'AGENTS.md', status: 'changed' }, { path: '.agents/rules/a.md', status: 'added' }] }, notes: '' } },
    selection: { choice: 'final', why: '', harness: 'final', chat: 'y' }, ...record,
  }, more);
  it('keeps a finished run until the attempt is decided and the offered files are adopted', () => {
    expect(harnessOffered(finished({}))).toEqual(['AGENTS.md', '.agents/rules/a.md']);
    expect(harnessShown(finished({}), 30 * day)).toBe(true);
    expect(harnessShown(finished({ attempt: 'applied', adopted: ['AGENTS.md'] }), day)).toBe(true);
    expect(harnessShown(finished({ attempt: 'applied', adopted: ['AGENTS.md', '.agents/rules/a.md'] }), day)).toBe(false);
    expect(harnessShown(finished({ attempt: 'discarded' }), 8 * day)).toBe(false);
  });
  it('never lets a newer run hide an older result that waits for a decision (PR #11 finding 3)', () => {
    const older = finished({}, { id: 'old' });
    const stopped = run({ kind: 'stopped' }, {}, { id: 'new' });
    expect(harnessPanelRuns([stopped, older], day)).toEqual({ run: older, waiting: [] });
    const running = run({ kind: 'probe' }, {}, { id: 'now' });
    expect(harnessPanelRuns([running, stopped, older], day)).toEqual({ run: running, waiting: [older] });
    expect(harnessPanelRuns([stopped], day)).toEqual({ run: null, waiting: [] });
  });
  it('drops a stopped run at once and a failed one after a day', () => {
    expect(harnessShown(run({ kind: 'stopped' }), 0)).toBe(false);
    expect(harnessShown(run({ kind: 'failed', error: 'x' }), day - 1)).toBe(true);
    expect(harnessShown(run({ kind: 'failed', error: 'x' }), day)).toBe(false);
    expect(harnessShown(run({ kind: 'base' }), 99 * day)).toBe(true);
  });
  it('offers no files when the pick kept your harness', () => {
    expect(harnessOffered(finished({ selection: { choice: 'base', why: '', harness: 'base', chat: null } }))).toEqual([]);
  });
});

describe('starting a run', () => {
  it('states the cost and the current usage, and warns when the run will wait', () => {
    const calm = harnessEstimate({ current: { used: 22 }, weekly: { used: 40 } });
    expect(calm.waits).toBe(false);
    expect(calm.text).toContain('A full run usually sends 4 to 9 Helium High prompts, and one more each time an answer is sent back to be fixed or an unfinished turn is continued.');
    expect(calm.text).toContain('the run shows the usage it saw');
    expect(harnessEstimate(null, 90, 95, 'Neon Medium').text).toContain('4 to 9 Neon Medium prompts');
    expect(calm.text).toContain('Your 5-hour window is at 22% and this week at 40%.');
    // Defaults (owner, 2026-12-12): 90 % of the window, 95 % of the week.
    expect(harnessEstimate({ current: { used: 89 } }).waits).toBe(false);
    expect(harnessEstimate({ current: { used: 90 } }).waits).toBe(true);
    expect(harnessEstimate({ current: { used: 10 }, weekly: { used: 95 } }).waits).toBe(true);
    expect(harnessEstimate({ current: { used: 10 }, weekly: { used: 85 } }, 70, 80).waits).toBe(true);
    expect(harnessEstimate({ current: { used: 75 } }, 90, 90).waits).toBe(false);
    expect(harnessEstimate(null).text).toContain('Usage has not been read yet');
  });
  it("takes the chat's last message of yours as the task", () => {
    expect(harnessTask([{ role: 'user', text: ' first ' }, { role: 'gemini', text: 'ok' }, { role: 'user', text: '  second  ' }, { role: 'gemini' }])).toBe('second');
    expect(harnessTask([{ role: 'user', text: '   ' }, { role: 'user' }])).toBe('');
    expect(harnessTask([])).toBe('');
  });
});

describe('harness file diff', () => {
  it('marks kept, removed and added lines in order', () => {
    const d = harnessFileDiff('AGENTS.md', 'a\nb\nc\n', 'a\nx\nc\nd\n');
    expect(d.split('\n')).toEqual(['--- a/AGENTS.md', '+++ b/AGENTS.md', '@@ -1,3 +1,4 @@', ' a', '-b', '+x', ' c', '+d']);
    expect(diffLines(d).filter(l => l.kind === 'add').map(l => l.next)).toEqual([2, 4]);
  });
  it('shows a new file and a removed file whole', () => {
    expect(harnessFileDiff('n.md', null, 'one\ntwo').split('\n').slice(2)).toEqual(['@@ -0,0 +1,2 @@', '+one', '+two']);
    expect(harnessFileDiff('o.md', 'gone', null).split('\n')).toEqual(['--- a/o.md', '+++ /dev/null', '@@ -1,1 +0,0 @@', '-gone']);
  });
  it('falls back to old-then-new past the size limit', () => {
    const big = Array.from({ length: 1500 }, (_, i) => `l${i}`).join('\n');
    const d = harnessFileDiff('big.md', big, `${big}\nmore`).split('\n');
    expect(d[3]).toBe('-l0');
    expect(d.at(-1)).toBe('+more');
  });
});

describe('libraryRuns', () => {
  const index = '- 2026-12-09 run 7f3a: chose `base`; 0 harness file(s) offered; lesson: none\n'
    + '- 2026-12-10 run a1: chose `inv`; 1 harness file(s) offered; lesson: reflection failed\n'
    + '- 2026-12-11 run run1: chose `final`; 2 harness file(s) offered; lesson: A task adds an output format\n'
    + '- an older line in another shape\n';
  const runs = libraryRuns(index, day => `on ${day}`);
  it('reads each run in plain words, newest first', () => {
    expect(runs).toEqual([
      { day: '', lesson: 'an older line in another shape', meta: '' },
      { day: '2026-12-11', lesson: 'A task adds an output format', meta: 'on 2026-12-11: picked the combined edit, 2 harness files offered.' },
      { day: '2026-12-10', lesson: 'The lesson could not be written.', meta: 'on 2026-12-10: picked the how-it-works edit, 1 harness file offered.' },
      { day: '2026-12-09', lesson: 'This run wrote no lesson.', meta: 'on 2026-12-09: picked your current harness, no harness files offered.' },
    ]);
  });
  it('reads an empty library as no runs', () => expect(libraryRuns('', d => d)).toEqual([]));
});

describe('harness usage', () => {
  it('adds up the readings across a reset', () => {
    const p = (current: number, weekly: number) => ({ at: 0, current, weekly });
    // 20 → 31 → 35, a reset, then 4 → 9: 11 + 4 + 4 + 5 points; the week only grows.
    const points = [p(20, 40), p(31, 42), p(35, 43), p(4, 43), p(9, 44)];
    expect(harnessUsed(points)).toBe(24);
    expect(harnessUsed(points, true)).toBe(4);
    expect(harnessUsed(undefined)).toBe(0);
    expect(harnessUsage(run({ kind: 'select' }, {}, { usage: points }))).toBe('Gemini usage rose about 24% of the 5-hour window and 4% of the week during this run. Other chats at the same time count too.');
    expect(harnessUsage(run({ kind: 'select' }, {}, { usage: points, model: { model: 'Helium', level: 'High' } }))).toContain('during this run on Helium High.');
    expect(harnessUsage(run({ kind: 'base' }, {}, { usage: [p(20, 40)] }))).toBe('');
  });
});

describe('harnessChats', () => {
  it('counts chats opened but not yet answered apart from finished ones (PR #11 finding 6)', () => {
    const paused = run({ kind: 'paused', reason: 'x', resume_at: null }, { attempts: { base: ok } }, { chats: ['c', 'e1', 'e2'] });
    expect(harnessChats(paused)).toBe('1 of 3 Gemini chats finished');
    const both = run({ kind: 'probe' }, { attempts: { base: ok }, edits: { inv: { chat: 'e1', outcome: { kind: 'keep_base' }, notes: '' }, dom: { chat: 'e2', outcome: { kind: 'keep_base' }, notes: '' } } }, { chats: ['c', 'e1', 'e2'] });
    expect(harnessChats(both)).toBe('3 Gemini chats');
    expect(harnessChats(run({ kind: 'done' }, {}, { chats: ['a', 'b', 'c', 'd'] }))).toBe('4 Gemini chats');
    expect(harnessChats(run({ kind: 'base' }))).toBe('');
  });
});
