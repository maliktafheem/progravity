// @vitest-environment jsdom
// The rules behind what the interface claims: what a reply did, what was checked, and when.
import { describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { changedFiles, clock, commitWords, deniedStep, isCheckCommand, isUndone, moment, replyReceipt, settingsFor, stepLines, stepVerb, workTitle, type SettingEntry } from './logic';
import type { CheckSummary, Message, ToolEvent } from './tauri';

// These two live with their screens, which read the window's width as they load.
vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
const { uncommittedItems } = await import('./Changes');
const { rewindText } = await import('./RewindDialog');

const ran = (cmd: string, summary = 'exit 0', ok = true): ToolEvent => ({ name: 'exec_command', ok, args: { cmd }, summary });
const edit = (path = 'src/a.ts'): ToolEvent => ({ name: 'edit_file', ok: true, args: { path }, summary: '+3 −1' });
const receipt = (...tools: ToolEvent[]) => replyReceipt({ role: 'gemini', tools } as Message, null, Date.now());

describe('what a reply did and what was checked', () => {
  it('says passed only when the exit code is the check\'s own and nothing was edited after it', () => {
    const says = (...tools: ToolEvent[]) => receipt(...tools).checks.map(c => [c.tone, c.said, !!c.unfinished]);
    expect(says(edit(), ran('npm test'))).toEqual([['ok', 'passed, after the last edit', false]]);
    expect(says(ran('npm test'), edit())).toEqual([['hold', 'passed, before the last edit', false]]);
    expect(says(edit(), ran('npm test', 'exit 1'))).toEqual([['bad', 'failed, exit code 1, after the last edit', false]]);
    expect(says(ran('npm run build', 'running'))).toEqual([['hold', 'was still running when the reply ended', true]]);
    for (const cmd of ['npm test || true', 'npm test | tee log.txt', 'npm test; echo done', 'npm test &', 'npm test\necho done'])
      expect(says(edit(), ran(cmd)), cmd).toEqual([['hold', 'ended with exit code 0, after the last edit', false]]);
    expect(says(edit(), ran('cd app && npm test 2>&1'))[0][0], 'every part of an && chain had to work').toBe('ok');
  });

  it('counts only what really ran, and the last run of a check', () => {
    expect(receipt(ran('npm test', 'The user denied this', false)).checks).toEqual([]);
    expect(receipt(edit(), ran('npm test', 'exit 1'), edit(), ran('npm test')).checks.map(c => c.said)).toEqual(['passed, after the last edit']);
    expect(receipt(edit()).unchecked, 'code changed and nothing ran').toBe(true);
    expect([ran('git status'), ran('cd app && ls'), ran('npm test -- --help'), ran('python app.py')].map(t => receipt(edit(), t).unchecked), 'looking is no check').toEqual([true, true, true, false]);
    const same = { ...edit(), summary: '+0 −0' };
    expect([receipt(same).files.length, receipt(same).unchecked, receipt({ ...same, name: 'write_file', created: true }).files.length], 'an edit that changed nothing').toEqual([0, false, 1]);
    expect(receipt(edit('notes.md')).unchecked, 'a document needs no test').toBe(false);
    const r = receipt(edit(), edit(), ran('git push'));
    expect([r.files.length, r.add, r.del, r.ran.map(x => x.text)]).toEqual([1, 6, 2, ['git push']]);
  });

  it('reads how a check ended from the step that read it, and when it ran from the clock', () => {
    const at = (t: ToolEvent, time: number, ms = 1): ToolEvent => ({ ...t, time, ms });
    const says = (...tools: ToolEvent[]) => receipt(...tools).checks.map(c => c.said);
    const long = { ...ran('npm test', 'still running'), recall_output: 'c1' };
    const read = (summary: string, args = {}): ToolEvent => ({ name: 'write_stdin', ok: true, args: { session_id: 1, ...args }, summary, recall_output: 'c1' });
    expect(says(edit(), long, read('still running'), read('exit 1'))).toEqual(['failed, exit code 1, after the last edit']);
    expect(says(edit(), long, read('exit 1', { kill: true }))).toEqual(['was stopped']);
    // Allowed late: it stands before the edit in the reply and ran after it.
    expect(says(at(ran('npm test'), 900, 100), at(edit(), 500))).toEqual(['passed, after the last edit']);
    expect(says(at(edit(), 500), at(ran('npm test'), 900, 600)), 'the edit came while it ran').toEqual(['passed, before the last edit']);
    // A project action opens its own result, never a later one of the same name.
    const check = (id: string, state: string) => ({ id, name: 'Test', state, started_at: 1, ended_at: 2 }) as unknown as CheckSummary;
    const action = (id?: string): ToolEvent => ({ name: 'run_action', ok: true, args: { name: 'Test' }, summary: 'exit 0', check: id });
    const of = (t: ToolEvent) => replyReceipt({ role: 'gemini', tools: [t] } as Message, [check('new', 'failed'), check('old', 'passed')], Date.now()).checks[0];
    expect([of(action('old')).tone, of(action('old')).check, of(action('gone')).check]).toEqual(['ok', 'old', undefined]);
  });

  it('says how the check after edits stands, in the place of Gemini\'s own run of it', () => {
    const auto = (auto_check: Message['auto_check'], tools: ToolEvent[] = []) => { const r = replyReceipt({ role: 'gemini', tools, auto_check } as Message, [{ id: 'k', name: 'test', state: 'passed', started_at: 1, ended_at: 2 } as unknown as CheckSummary], Date.now()); return r.checks.map(c => `${c.text} ${c.tone} ${c.said}`); };
    expect(auto({ name: 'test', state: 'failed', id: 'x', why: 'exit code 1', fix: 2 })).toEqual(['test bad exit code 1. Gemini goes on to fix it (2 of 3)']);
    expect(auto({ name: 'test', state: 'failed', why: 'exit code 1' })[0]).toContain('hears of it with your next message');
    expect(auto({ name: 'test', state: 'refused', why: 'Action arguments changed.\nProject input changed: package.json' })).toEqual(['test hold did not run. Changed since you allowed it: its arguments and package.json.']);
    expect(auto({ name: 'test', state: 'refused', why: 'That executable was not found on PATH.' })[0]).toContain('not found on PATH.');
    expect(auto({ name: 'test', state: 'passed', id: 'gone' })[0]).toContain('test hold');
    expect(auto({ name: 'test', state: 'passed', id: 'k' })[0]).toMatch(/^test ok passed, after the last edit/);
  });

  it('says an edit was undone, everywhere it is counted', () => {
    const tools = [edit('src/a.ts'), { ...edit('src/b.ts'), args: { path: '.\\Src\\b.ts' } }, ran('npm test')];
    const first = { id: 'r1', role: 'gemini', tools } as Message, after = { id: 'r2', role: 'gemini', tools: [edit('src/a.ts')] } as Message;
    const seen = (m: Message) => { const r = replyReceipt(m, null, Date.now()); return [r.files.map(x => !!x.undone), r.add, r.unchecked, r.checks[0].tone, r.checks[0].said]; };
    expect(seen(first)).toEqual([[false, false], 6, false, 'ok', 'passed, after the last edit']);
    const part = { ...first, undone: { 'src/b.ts': 'r1' } }, all = { ...first, undone: { 'src/b.ts': 'r1', 'src/a.ts': 'r1' } };
    expect(seen(part)).toEqual([[false, true], 3, false, 'hold', 'passed, before the undo']);
    expect(seen(all)).toEqual([[true, true], 0, false, 'hold', 'passed, before the undo']);
    // The chat's list holds what still stands: a later reply changed one of them again.
    expect([changedFiles([all]).length, changedFiles([all, after]).map(x => [x.path, x.add])]).toEqual([0, [['src/a.ts', 3]]]);
    expect(isUndone(all, 'C:\\Work\\app\\src\\a.ts')).toBe(true);
    expect([isUndone(all, 'a.ts'), isUndone(all, 'lib/src/a.ts'), isUndone(first, 'src/a.ts')]).toEqual([false, false, false]);
  });

  it('knows a check by its command', () => {
    expect(['npm test', 'pnpm run lint', 'cargo test --workspace', 'npx tsc --noEmit', 'python -m pytest -q', 'cd ui && npx vitest run', './gradlew build', 'python test_numbers.py', 'py -3 tests/test_a.py', 'node --test', 'node src/a.test.js', 'python tests.py', 'cd app\nnpm test'].filter(c => !isCheckCommand(c))).toEqual([]);
    expect(['npm install', 'git push', 'echo test', 'node scripts/notify.mjs', 'cat test/a.ts', 'npm run dev', 'python latest.py', 'node contest.js', 'python scripts/board_report.py --test', 'npx tsc --version', 'pytest --help'].filter(isCheckCommand)).toEqual([]);
  });

  it('has a word for every tool, done or not', () => {
    const names = ['tools.rs', 'agents.rs'].flatMap(f => [...readFileSync(`../src-tauri/src/${f}`, 'utf8').matchAll(/"name": "([a-z_]+)",\r?\n?\s*"(?:title|description|annotations|inputSchema)"/g)].map(m => m[1]));
    expect(names.length).toBeGreaterThan(30);
    expect(names.filter(name => [true, false].some(ok => stepVerb({ name, ok } as ToolEvent) === name))).toEqual([]);
  });

  it('a refusal is no failure, and a cut off reply says after how long', () => {
    expect([{ summary: 'Denied by the user' }, { denialReason: 'Use the fixture' }, { summary: 'exit 1' }].map(t => deniedStep({ name: 'exec_command', ok: false, ...t } as ToolEvent))).toEqual([true, true, false]);
    expect(workTitle([], 180_000, false, true)).toBe('Cut off after 3m 00s');
  });

  it('an edit shows its lines, without the names and counts of a patch', () => {
    const lines = stepLines({ name: 'edit_file', ok: true, detail: '--- a/x.ts\n+++ b/x.ts\n@@ -4,2 +5,3 @@\n a\n-b\n+c' });
    expect(lines).toEqual([{ kind: 'hunk', text: 'Line 5' }, { kind: null, text: ' a' }, { kind: 'del', text: '-b' }, { kind: 'add', text: '+c' }]);
  });
});

describe('times, settings, commits and going back', () => {
  it('says a moment one way', () => {
    const now = new Date(2026, 11, 24, 12).getTime(), at = (d: number, h = 9) => new Date(2026, 11, 24 + d, h, 5).getTime();
    expect([moment(at(0, 18), now), moment(at(1), now), moment(at(-1), now)]).toEqual(['today at 18:05', 'tomorrow at 09:05', 'yesterday at 09:05']);
    expect(moment(at(-12), now)).toMatch(/12.* at 09:05$/);
    expect(moment(at(20), now), 'another year is named').toContain('2027');
    expect(clock(at(0, 0))).toBe('00:05');
  });

  it('finds a setting by its name first, then by other words for it', () => {
    const all: SettingEntry[] = [['a', 'Usage', 'limit quota'], ['a', 'Limit switches', ''], ['b', 'Theme', 'dark light']];
    const find = (q: string) => settingsFor(all, q, s => (s === 'b' ? 'General' : 'Accounts'))?.map(e => e[1]);
    expect([find(''), find('limit'), find('general dark'), find('zzz')]).toEqual([undefined, ['Limit switches', 'Usage'], ['Theme'], []]);
  });

  it('names a commit after its files, and ticks a file that is partly in it', () => {
    expect(commitWords([])).toBe('');
    expect(commitWords([{ path: 'src/b.ts', status: 'M' }, { path: 'src/a.ts', status: 'A' }])).toBe('Update a.ts and 1 more file');
    expect([commitWords([{ path: 'x/n.ts', status: '?' }]), commitWords([{ path: 'n.ts', status: 'D' }])]).toEqual(['Add n.ts', 'Remove n.ts']);
    const f = (path: string) => ({ path, status: 'M', added: 1, removed: 0 });
    const items = uncommittedItems({ uncommitted: [f('all'), f('part'), f('none')], staged: [f('all'), f('part')], unstaged: [f('part'), f('none')] } as unknown as Parameters<typeof uncommittedItems>[0]);
    expect(items.map(i => [i.path, i.ticked])).toEqual([['all', 'all'], ['part', 'part'], ['none', 'none']]);
  });

  it('says what going back does before it does it', () => {
    expect(rewindText('both', 2, 1)).toBe('2 replies after this point leave this chat, and 1 file goes back to how it was then.');
    expect(rewindText('code_only', 1, 0)).toBe('No file was changed after it. The chat stays as it is.');
    expect(rewindText('conversation_only', 1, 3)).toBe('The reply after this point leaves this chat. Your files stay as they are.');
    expect(rewindText('fork', 3, 3)).toContain('stay as they are');
  });
});
