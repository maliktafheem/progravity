import { describe, expect, it } from 'vitest';
import { announcement, blocksMarkdown, changedFiles, columnName, documentKind, diffLines, mediaLabel, ownComment, replyDiff, withComments, cleanOutput, commandFolder, commandState, inputWaits, liveSegments, shownChat, spokenOf, waitingChats, type Spoken } from './logic';
import type { ChatSummary, CommandSummary, Input, Message } from './tauri';

const cmd = (c: Partial<CommandSummary>): CommandSummary =>
  ({ id: 1, command: 'npm test', folder: 'C:\\p', started_at: 0, ended_at: 1000, exit_code: 0, stopped: false, expires_at: null, stop_reason: null, output_bytes: 0, ...c });

describe('commandState', () => {
  it('names each state', () => {
    expect(commandState(cmd({ ended_at: null, exit_code: null }))).toEqual({ word: 'Running', tone: 'run' });
    expect(commandState(cmd({ ended_at: null, exit_code: null, stopped: true })).word).toBe('Stopping');
    expect(commandState(cmd({ stopped: true, exit_code: 1 }))).toEqual({ word: 'Stopped', tone: 'muted' });
    expect(commandState(cmd({}))).toEqual({ word: 'Done', tone: 'ok' });
    expect(commandState(cmd({ exit_code: 2 }))).toEqual({ word: 'Exit code 2', tone: 'bad' });
    expect(commandState(cmd({ exit_code: null })).word).toBe('Ended');
  });
});

describe('commandFolder', () => {
  it('hides the project folder and shortens folders inside it', () => {
    expect(commandFolder('C:\\code\\app', 'C:\\code\\app\\')).toBeNull();
    expect(commandFolder('c:\\Code\\App', 'C:\\code\\app')).toBeNull();
    expect(commandFolder('C:\\code\\app\\packages\\cli', 'C:\\code\\app')).toBe('packages\\cli');
    expect(commandFolder('C:\\code\\application', 'C:\\code\\app')).toBe('C:\\code\\application');
    expect(commandFolder('D:\\tmp', undefined)).toBe('D:\\tmp');
  });
});

describe('cleanOutput', () => {
  it('drops colour codes and keeps the last state of a rewritten line', () => {
    expect(cleanOutput('\x1b[32mok\x1b[0m done\r\nnext')).toBe('ok done\nnext');
    expect(cleanOutput('Building\rBuilding 40%\rBuilding done\nwatching')).toBe('Building done\nwatching');
    expect(cleanOutput('trailing\r')).toBe('trailing');
  });
});

const input = (r: Partial<Input>): Input => ({ queue: [], steering: [], paused: null, request: null, ...r });
const config = { mode: '4 Neon', level: 'High', permission: 'ask' as const };

describe('waiting', () => {
  it('counts an undecided question or step, not a decided one', () => {
    expect(inputWaits(null)).toBe(false);
    expect(inputWaits(input({ request: { id: 'q', reply: 'r', config, kind: 'plan', plan: '1. x' } }))).toBe(true);
    expect(inputWaits(input({ request: { id: 'q', reply: 'r', config, kind: 'plan', plan: '1. x', staged: { approve: true } } }))).toBe(false);
    expect(inputWaits(input({ step_request: { id: 's', reply: 'r', config, kind: 'step', folder: 'C:\\p', step: { command: 'x', workdir: '.', expected_files: [] } } }))).toBe(true);
  });

  it('lists waiting chats and the running one while it asks', () => {
    const chats: ChatSummary[] = [
      { id: 'a', project: 'p', title: 'A', updated: 0, waiting: true },
      { id: 'b', project: 'p', title: 'B', updated: 0 },
    ];
    expect(waitingChats(chats, null, null)).toEqual(['a']);
    expect(waitingChats(chats, 'b', { ask: null, offer: null })).toEqual(['a']);
    expect(waitingChats(chats, 'b', { ask: { id: 1 } })).toEqual(['a', 'b']);
    expect(waitingChats(chats, 'a', { ask: { id: 1 } })).toEqual(['a']);
    expect(waitingChats(chats, null, null, { b: [{ id: 1 }], gone: [{ id: 2 }] })).toEqual(['a', 'b']);
    expect(waitingChats(chats, 'b', { offer: { automatic: false } })).toEqual(['a', 'b']);
    expect(waitingChats(chats, 'b', { offer: { automatic: true } })).toEqual(['a']);
    expect(waitingChats(chats, 'b', { offer: { automatic: false, answered: 'stop' } })).toEqual(['a']);
  });
});

describe('shownChat', () => {
  it('is the open chat only while the user can see it', () => {
    const s = { view: 'chat' as const, launched: true, startup: { steps: [], ready: true, started_ms: 0 }, chat: 'c1' };
    expect(shownChat(s)).toBe('c1');
    expect(shownChat({ ...s, view: 'settings' })).toBe(null);
    expect(shownChat({ ...s, launched: false })).toBe(null);
    expect(shownChat({ ...s, startup: { ...s.startup, fatal: { title: 't', detail: 'd', reason: 'main_window_failed', action: 'restart' } } })).toBe(null);
    // A sign-in step covers the workspace even after launch.
    expect(shownChat({ ...s, startup: { ...s.startup, steps: [{ id: 'signin', status: 'needs_user', action: 'sign_in', reason: 'sign_in_required', detail: 'Sign in to Google.' }] } })).toBe(null);
    expect(shownChat({ ...s, chat: null })).toBe(null);
  });
});

describe('liveSegments', () => {
  const p = { t: 'p' as const, c: [{ s: 'x' }] };
  it('places text only when it names the first steps shown, in order', () => {
    const seg = { work: [{ blocks: [p] }, { tool: 0 }, { tool: 1 }], answer: [p] };
    const pending = { work: [...seg.work, { blocks: [p] }], answer: [] };
    expect(liveSegments(seg, 2)).toEqual(pending);
    expect(liveSegments(pending, 2)).toBe(pending);
    expect(seg.answer).toEqual([p]); // The saved split still owns the final answer.
    const plain = { work: [], answer: [p] };
    expect(liveSegments(plain, 0)).toEqual({ work: [{ blocks: [p] }], answer: [] });
    expect(liveSegments(seg, 1)).toBeNull();
    // A step that arrived before the text caught up: the text so far is text between steps.
    expect(liveSegments(seg, 3)).toEqual({ work: [...seg.work, { blocks: [p] }, { tool: 2 }], answer: [] });
    expect(liveSegments({ work: [{ tool: 1 }, { tool: 0 }], answer: [] }, 2)).toBeNull();
    expect(liveSegments(null, 0)).toBeNull();
  });
});

describe('announcement', () => {
  const s = (o: Partial<Spoken>): Spoken => ({ chat: 'a', turn: null, running: false, asks: 0, waits: false, error: null, ...o });
  it('speaks start, decisions and the end, never for another chat', () => {
    expect(announcement(s({}), s({ turn: 1, running: true }))).toBe('Gemini started.');
    // A new chat's first message: the chat gets its id as the turn starts.
    expect(announcement(s({ chat: null }), s({ turn: 1, running: true }))).toBe('Gemini started.');
    const on = { turn: 1, running: true };
    expect(announcement(s(on), s({ ...on, asks: 1 }))).toBe('Gemini needs your approval.');
    expect(announcement(s({ asks: 1 }), s({ asks: 2 }))).toBe('Gemini needs your approval.');
    expect(announcement(s({ asks: 2 }), s({ asks: 1 }))).toBeNull();
    expect(announcement(s(on), s({ turn: null }))).toBe('Gemini finished.');
    expect(announcement(s(on), s({ error: 'No network' }))).toBe('Gemini failed: No network');
    expect(announcement(s(on), s({ waits: true }))).toBe('Gemini finished. Gemini is waiting for your answer.');
    expect(announcement(s(on), s(on))).toBeNull();
    // Opening a chat that is already running says nothing.
    expect(announcement(s({ chat: 'b', ...on }), s(on))).toBeNull();
    expect(announcement(s({ chat: 'b' }), s({ turn: 1 }))).toBeNull();
  });
});

describe('spokenOf', () => {
  const plan = input({ request: { id: 'q', reply: 'r', config, kind: 'plan', plan: '1. x' } });
  const said: Message[] = [{ role: 'user', text: 'Hi' }, { role: 'gemini', blocks: [] }];
  const st = (o: Partial<Parameters<typeof spokenOf>[0]>) => spokenOf({ chat: 'a', turn: null, running: null, input: null, messages: said, live: null, asks: {}, ...o });
  it('says nothing when an opened chat loads a waiting question, but speaks one that arrives later', () => {
    // selectChat clears the messages and the input, then reads both together.
    const opening = st({ chat: 'b', messages: [] });
    expect(announcement(st({}), opening)).toBeNull();
    expect(announcement(opening, st({ chat: 'b', input: plan }))).toBeNull();
    expect(announcement(st({ chat: 'b' }), st({ chat: 'b', input: plan }))).toBe('Gemini is waiting for your answer.');
  });
  it('says that the user stopped a reply, not that Gemini failed', () => {
    const stopped: Message[] = [said[0], { role: 'gemini', blocks: [], error: 'The user stopped this reply, so this call was not run.' }];
    expect(announcement(st({ running: 'a', turn: 1, live: {} }), st({ messages: stopped }))).toBe('You stopped this reply.');
    const failed: Message[] = [said[0], { role: 'gemini', blocks: [], error: 'No network.' }];
    expect(announcement(st({ running: 'a', turn: 1, live: {} }), st({ messages: failed }))).toBe('Gemini failed: No network.');
    const unsure: Message[] = [said[0], { role: 'gemini', blocks: [], error: 'Delivery uncertain. Gemini may have received this message.' }];
    expect(announcement(st({ running: 'a', turn: 1, live: {} }), st({ messages: unsure }))).toBe('Delivery uncertain. Gemini may have received this message.');
  });
  it('speaks the start of the first turn in a new chat once', () => {
    const fresh = st({ chat: null, messages: [] });
    const started = st({ chat: 'n', messages: [], running: 'n', turn: 4, live: {} });
    expect(announcement(fresh, started)).toBe('Gemini started.');
    expect(announcement(started, st({ chat: 'n', running: 'n', turn: 4, live: {} }))).toBeNull();
  });
});

describe('blocksMarkdown', () => {
  it('writes each block the way it would be pasted', () => {
    expect(blocksMarkdown([
      { t: 'h', l: 2, c: [{ s: 'Fix' }] },
      { t: 'p', c: [{ s: 'Run ' }, { s: 'npm test', code: true }, { s: ' now', b: true }, { s: 'docs', href: 'https://x.dev' }, { s: 'x^2', m: ['math', {}] }] },
      { t: 'ul', items: [[{ s: 'a' }], [{ s: 'b' }]], subs: [[{ t: 'ol', items: [[{ s: 'c' }]] }], null] },
      { t: 'code', lang: 'ts', s: 'let a = 1;\nlet b = 2;\n' },
      { t: 'table', rows: [['k', 'v'], ['1', '2']] },
    ])).toBe('## Fix\n\nRun `npm test` **now**[docs](https://x.dev)$x^2$\n\n- a\n  1. c\n- b\n\n```ts\nlet a = 1;\nlet b = 2;\n```\n\n| k | v |\n| --- | --- |\n| 1 | 2 |');
  });
});

describe('links in blocksMarkdown', () => {
  const md = (c: object[]) => blocksMarkdown([{ t: 'p', c: c as never }]);
  it('one around code or a formula is a link, over all its pieces', () => {
    expect(md([{ s: 'See ' }, { s: 'fetch()', code: true, href: 'https://x.test/a' }, { s: ', ' },
      { s: 'the ', href: 'https://x.test/b' }, { s: 'x^2', m: ['math', {}], href: 'https://x.test/b' }, { s: ' page', b: true, href: 'https://x.test/b' }, { s: '.' }]))
      .toBe('See [`fetch()`](https://x.test/a), [the $x^2$ **page**](https://x.test/b).');
  });
  it('a bare address is written once', () => {
    expect(md([{ s: 'Open ' }, { s: 'http://localhost:5173', href: 'http://localhost:5173' }, { s: ' or ' }, { s: 'http://a.test', b: true, href: 'http://a.test' }, { s: '.' }]))
      .toBe('Open http://localhost:5173 or **http://a.test**.');
    expect(md([{ s: 'a.test', href: 'http://a.test' }])).toBe('[a.test](http://a.test)');
  });
});

describe('replyDiff', () => {
  it('joins one file\'s own edits in order and leaves out failed ones and other files', () => {
    const m = { role: 'gemini' as const, tools: [
      { name: 'edit_file', ok: true, args: { path: 'a.ts' }, summary: '+1 −0', detail: '@@ -1 +1,2 @@\n x\n+y\n' },
      { name: 'edit_file', ok: false, args: { path: 'a.ts' }, detail: '@@ bad' },
      { name: 'write_file', ok: true, args: { path: 'b.ts' }, summary: '+1 −0', detail: '+new' },
      { name: 'edit_file', ok: true, args: { path: 'a.ts' }, summary: '+0 −1', detail: '@@ -3 +3 @@\n-z' },
    ] };
    expect(replyDiff(m, 'a.ts')).toBe('@@ -1 +1,2 @@\n x\n+y\n@@ -3 +3 @@\n-z');
    expect(replyDiff(m, 'c.ts')).toBe('');
    expect(changedFiles([m])).toEqual([{ path: 'a.ts', add: 1, del: 1 }, { path: 'b.ts', add: 1, del: 0 }]);
  });

  it('lists an image Gemini saved at the path it went to, as an image', () => {
    const m = { role: 'gemini' as const, tools: [
      { name: 'generate_image', ok: true, args: { prompt: 'a cube', path: 'assets/cube.png' }, saved: 'assets/cube-2.jpg' },
      { name: 'generate_image', ok: true, args: { prompt: 'only shown' } },
      { name: 'save_image', ok: false, args: { path: 'x.png' } },
    ] };
    expect(changedFiles([m])).toEqual([{ path: 'assets/cube-2.jpg', add: 0, del: 0, image: true }]);
  });

  it('lists a deep_research report where it was saved, as a new report', () => {
    const m = { role: 'gemini' as const, tools: [
      { name: 'deep_research', ok: true, args: { question: 'q', path: 'docs/r.md' }, saved: 'docs/r-2.md' },
      { name: 'deep_research', ok: true, args: { question: 'still running', path: 'docs/s.md' } },
    ] };
    expect(changedFiles([m])).toEqual([{ path: 'docs/r-2.md', add: 0, del: 0, image: true }]);
    expect(mediaLabel('docs/r-2.md')).toBe('new report');
    expect(mediaLabel('assets/theme.mp3')).toBe('new track');
  });

  it('has the documents that no step names, once, and knows a new document from an edited one', () => {
    const tools = [{ name: 'write_file', ok: true, args: { path: 'new.md' }, summary: '+4 −0' }, { name: 'edit_file', ok: true, args: { path: 'README.md' }, summary: '+1 −0' },
      { name: 'write_file', ok: true, args: { path: 'main.rs' }, summary: '+9 −0' }];
    const m = { role: 'gemini' as const, tools, made: ['new.md', 'out/a.xlsx'] };
    expect(changedFiles([m, { role: 'gemini' as const, made: ['out/a.xlsx'] }]).map(f => [f.path, f.fresh ?? f.made])).toEqual(
      [['new.md', true], ['README.md', undefined], ['main.rs', undefined], ['out/a.xlsx', true]]);
    expect([documentKind('A.XLSX')?.word, documentKind('x/plan.pdf')?.word, documentKind('a.ts'), documentKind('Makefile')]).toEqual(['spreadsheet', 'PDF', null, null]);
    expect([0, 25, 26, 51, 52].map(columnName)).toEqual(['A', 'Z', 'AA', 'AZ', 'BA']);
  });
});

describe('diff comments', () => {
  it('numbers lines from each hunk header', () => {
    const d = diffLines('--- a/x.ts\n+++ b/x.ts\n@@ -10,3 +10,3 @@\n keep\n-old\n+new\n same\n@@ -40 +40,2 @@\n+added');
    expect(d.map(l => [l.prev, l.next])).toEqual([[null, null], [null, null], [null, null], [10, 10], [11, null], [null, 11], [12, 12], [null, null], [null, 40]]);
    // A new file's content without a hunk header starts at line 1.
    expect(diffLines('+a\n+b').map(l => l.next)).toEqual([1, 2]);
  });

  it('belong to one chat of one project, also a new chat that has no id yet', () => {
    const c = { id: 1, project: 'p1', chat: null, path: 'a.ts', line: 1, removed: false, code: '+a', text: 'x' };
    expect(ownComment(c, { project: 'p1', chat: null })).toBe(true);
    // Another project's new chat is also null: its comments must not show or go here.
    expect(ownComment(c, { project: 'p2', chat: null })).toBe(false);
    expect(ownComment(c, { project: 'p1', chat: 'c1' })).toBe(false);
    expect(ownComment({ ...c, chat: 'c1' }, { project: 'p1', chat: 'c1' })).toBe(true);
  });

  it('adds the comments after the message', () => {
    const c = { id: 1, project: 'p', chat: 'c', path: 'src/x.ts', line: 11, removed: false, code: '+  return a + b;', text: ' Use the helper here. ' };
    expect(withComments('Fix these.', [c, { ...c, id: 2, line: 11, removed: true, code: '-old', text: 'Why remove this?' }]))
      .toBe('Fix these.\n\nMy comments on the changes:\n- `src/x.ts` line 11 (`return a + b;`): Use the helper here.\n- `src/x.ts` removed line 11 (`old`): Why remove this?');
    expect(withComments('', [c])).toBe('My comments on the changes:\n- `src/x.ts` line 11 (`return a + b;`): Use the helper here.');
    // On a line of the file as it stands, its own first letter stays.
    expect(withComments('', [{ ...c, file: true, code: '- a list item' }])).toBe('My comments:\n- `src/x.ts` line 11 (`- a list item`): Use the helper here.');
    expect(withComments('Hi', [])).toBe('Hi');
  });
});
