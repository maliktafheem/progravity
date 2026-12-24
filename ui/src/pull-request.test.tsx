// @vitest-environment jsdom
// The pull request in the activity panel, in the mock: nothing asks GitHub, pushes or posts before a button that says so.
import { afterEach, describe, expect, it } from 'vitest';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';
import { checksText, conversations } from './PullRequest';
import type { PrCheck, PrComment, Pulls } from './tauri';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(300);
  return r;
};
const section = () => document.querySelector<HTMLElement>('section[aria-label="Pull request"]');
const toggleOf = (label: string) => section()!.querySelector<HTMLElement>(`[role="switch"][aria-label="${label}"]`)!;
const field = (label: string) => [...section()!.querySelectorAll<HTMLInputElement>('input, textarea')].find(f => document.querySelector(`label[for="${f.id}"]`)?.textContent === label)!;
const calls = (core: (cmd: string, answer: (args: never) => unknown) => void, cmd: string, answer: unknown = undefined) => {
  const seen: Record<string, unknown>[] = [];
  core(cmd, (args: Record<string, unknown>) => { seen.push(args); if (answer instanceof Error) throw answer.message; return answer; });
  return seen;
};
const check = (name: string, state: PrCheck['state']): PrCheck => ({ name, state, url: null });
const note = (id: number, more: Partial<PrComment> = {}): PrComment => ({ id, kind: 'line', author: 'a', member: true, mine: false, text: 't', cut: false, path: 'a.ts', line: 1, at: '2026-12-23T10:00:00Z', answers: null, resolved: null, ...more });

describe('what it says', () => {
  it.each([
    [[], 'No checks yet'],
    [[check('a', 'skipped')], 'All checks were skipped'],
    [[check('a', 'passed')], 'The check passed'],
    [[check('a', 'passed'), check('b', 'passed'), check('c', 'skipped')], 'All 2 checks passed'],
    [[check('a', 'passed'), check('b', 'running')], '1 of 2 checks done'],
    [[check('a', 'failed'), check('b', 'running'), check('c', 'passed')], '1 of 3 checks failed, 1 running'],
    [[check('a', 'failed')], '1 of 1 check failed'],
    [[check('a', 'cancelled'), check('b', 'passed')], '1 of 2 checks cancelled'],
  ] as [PrCheck[], string][])('%j: %s', (checks, text) => { expect(checksText(checks)).toBe(text); });

  it('an answer stays with its comment, and settled conversations are apart', () => {
    const { open: now, settled } = conversations([note(1, { resolved: true }), note(2), note(3, { answers: 1, resolved: true }), note(4, { answers: 2 })]);
    expect([now, settled].map(lists => lists.map(l => l.map(c => c.id)))).toEqual([[[2, 4]], [[1, 3]]]);
  });
});

it('GitHub is asked once the user says so, and not any more after Not now', async () => {
  const { core, store } = await open('?s=chat&git&pr=off');
  const asked: boolean[] = [];
  let answer: Pulls = { state: 'off', repo: 'acme/shop' };
  core('pr_status', ({ look }: { look: boolean }) => { asked.push(look); return look ? answer : { state: 'off', repo: 'acme/shop' }; });
  await store.loadPulls(true);
  await settle();
  expect(asked).toEqual([false]);
  answer = { state: 'no_tool' };
  await click(button('Show'));
  await settle();
  expect(section()!.textContent).toContain('is not on this computer. Install it, then sign in with gh auth login.');
  answer = { state: 'signed_out' };
  await click(button('Look again'));
  await settle();
  expect(section()!.textContent).toContain('gh is not signed in to GitHub.');
  await click(button('Not now'));
  await settle();
  expect(button('Show')).not.toBeNull();
  expect(asked).toEqual([false, true, true, false]);
});

it('a project that is not on GitHub shows nothing', async () => {
  await open('?s=chat&git');
  expect(section()).toBeNull();
});

it('opening one pushes only with the button that says what goes where', async () => {
  const { core } = await open('?s=chat&git&pr=offer');
  const opened = calls(core, 'pr_open', new Error('GitHub: No commits between main and feat/json-export.'));
  await click(button('Open a pull request…'));
  expect(document.activeElement).toBe(field('Title'));
  expect([field('Title').value, field('Description').value, field('Into').value]).toEqual(['Json export', '- Add a --json flag to export\n- Test the JSON writer', 'main']);
  expect(section()!.textContent).toContain('Pushes feat/json-export to acme/invoice-cli on GitHub and opens the pull request there, under your name. People with access to the repository can see it. The 3 files you have not committed stay here.');
  await type(field('Title'), 'Add a JSON export');
  await click(button('Cancel'));
  await settle(50);
  expect(document.activeElement).toBe(button('Open a pull request…'));
  expect(opened).toEqual([]);
  // What was typed is still there, and a refusal keeps it.
  await click(button('Open a pull request…'));
  await click(toggleOf('Open it as a draft'));
  await click(button('Push and open'));
  await settle();
  expect(opened).toEqual([{ project: 'p1', approved: { repo: 'acme/invoice-cli', into: 'acme/invoice-cli', public: false, branch: 'feat/json-export', head: 'abc1234' }, title: 'Add a JSON export', body: '- Add a --json flag to export\n- Test the JSON writer', base: 'main', draft: true }]);
  expect(field('Title').value).toBe('Add a JSON export');
  expect(document.body.textContent).toContain('GitHub: No commits between main and feat/json-export.');
});

it('on the main branch it starts with a branch of its own', async () => {
  const { core } = await open('?s=chat&git&pr=main');
  const made = calls(core, 'git_branch_create');
  await click(button('New branch'));
  await type(field('Name of the new branch'), ' fix/login ');
  await click(button('Make the branch'));
  await settle();
  expect(made).toEqual([{ project: 'p1', name: 'fix/login' }]);
  await click(button('New branch'));
  await press('Escape');
  expect(field('Name of the new branch')).toBeUndefined();
});

it('failed checks go to Gemini with their logs, and the draft in the message box stays', async () => {
  const { core, store } = await open('?s=chat&git&pr=open');
  expect(section()!.textContent).toContain('1 of 4 checks failed, 1 running');
  expect(section()!.textContent).not.toContain('linux');
  await click(button(/^1 of 4 checks failed/));
  expect(section()!.textContent).toContain('linux');
  const box = document.getElementById('prompt') as HTMLTextAreaElement;
  await type(box, 'My own words');
  const chat = store.useApp.getState().chat!;
  const collected = calls(core, 'pr_collect', { chat, entry: { id: 'x' } }), sent = calls(core, 'chat_send', { chat, queued: 'q1' });
  await click(button('Fix with Gemini'));
  await settle();
  expect(collected).toEqual([{ project: 'p1', seenIn: chat, repo: 'acme/invoice-cli', number: 18, comments: [] }]);
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ chat, project: 'p1', text: 'Checks fail on pull request #18. Find out why, fix it here, and run the same check if you can. Leave commit and push to me.' });
  expect(box.value).toBe('My own words');
});

it('a log that cannot be read sends nothing', async () => {
  const { core } = await open('?s=chat&git&pr=open');
  calls(core, 'pr_collect', new Error('No check fails now. Read the pull request again.'));
  const sent = calls(core, 'chat_send');
  await click(button('Fix with Gemini'));
  await settle();
  expect(sent).toEqual([]);
  expect(document.body.textContent).toContain('No check fails now.');
  expect(button('Fix with Gemini')!.disabled).toBe(false);
});

it('a comment can be fixed or answered, and says who is from outside', async () => {
  const { core } = await open('?s=chat&git&pr=open');
  const item = () => [...section()!.querySelectorAll('ul[aria-label="Comments"] > li')];
  expect(item()).toHaveLength(2);
  expect(item()[1].textContent).toContain('drive-by-danfrom outside');
  expect(item()[1].textContent).not.toContain('Answer');
  const posted = calls(core, 'pr_comment', new Error('GitHub: Must have push access.'));
  await click([...item()[0].querySelectorAll('button')].find(b => b.textContent === 'Answer')!);
  const box = field('Answer mara-lind');
  expect(item()[0].textContent).toContain('Goes to acme/invoice-cli #18 under your name.');
  await type(box, 'It takes rows now.');
  expect(posted).toEqual([]);
  await click(button('Post on GitHub'));
  await settle();
  expect(posted).toEqual([{ project: 'p1', repo: 'acme/invoice-cli', number: 18, text: 'It takes rows now.', answers: 3 }]);
  expect(field('Answer mara-lind').value).toBe('It takes rows now.');
  await click(button(/^Show 1 more conversation, 1 settled/));
  expect(item()).toHaveLength(3);
  expect(item()[0].textContent).toContain('Renamed.');
  const collected = calls(core, 'pr_collect', new Error('gone'));
  await click([...item()[0].querySelectorAll('button')].find(b => b.textContent === 'Fix with Gemini')!);
  await settle();
  expect(collected[0]).toMatchObject({ comments: [1] });
});

it('the switch hands failing checks to the open chat in its mode, and says where another chat does it', async () => {
  const { core, store, emit } = await open('?s=chat&git&pr=open');
  const chat = store.useApp.getState().chat!;
  const watched = calls(core, 'pr_watch');
  const before = await store.useApp.getState().pulls as Extract<Pulls, { state: 'ready' }>;
  let watch: NonNullable<typeof before.pr>['watch'] = { chat, on: true, phase: 'told', trouble: null };
  core('pr_status', () => ({ ...before, pr: { ...before.pr!, watch } }));
  const toggle = () => toggleOf('Gemini keeps fixing failing checks');
  expect(toggle().getAttribute('aria-checked')).toBe('false');
  await click(toggle());
  await settle();
  expect(watched[0]).toMatchObject({ project: 'p1', chat, repo: 'acme/invoice-cli', number: 18, on: true, permission: 'ask' });
  expect(toggle().getAttribute('aria-checked')).toBe('true');
  expect(section()!.textContent).toContain('What failed goes to Gemini. Look at its change, then push it.');
  expect(button('Fix with Gemini')?.closest('li')).not.toBeNull(); // only the comments' own buttons are left
  watch = { chat: 'c2', on: true, phase: 'looking', trouble: 'GitHub could not be reached. Check the internet connection.' };
  await emit('pr-changed', chat);
  await settle();
  expect(section()!.textContent).toMatch(/Waits for the checks\. GitHub could not be reached\. Check the internet connection\. In Why does the date parser/);
});

it('without a check that fails or runs there is nothing to keep fixing', async () => {
  await open('?s=chat&git&pr=passed');
  expect(section()!.textContent).toContain('All 3 checks passed');
  expect(toggleOf('Gemini keeps fixing failing checks')).toBeNull();
});

it('a merged one says so and offers nothing', async () => {
  await open('?s=chat&git&pr=merged');
  expect(section()!.textContent).toContain('Merged into main.');
  expect(button('Fix with Gemini') ?? button('Write a comment')).toBeNull();
});

it('a lost connection keeps what was read, and says so', async () => {
  const { core, store } = await open('?s=chat&git&pr=passed');
  core('pr_status', () => { throw 'GitHub could not be reached. Check the internet connection.'; });
  await store.loadPulls(true);
  await settle();
  expect(section()!.textContent).toContain('Not up to date. GitHub could not be reached.');
  expect(section()!.textContent).toContain('All 3 checks passed');
});

it('what Gemini got from GitHub is shown as that, not as a command of yours', async () => {
  const { core, store } = await open('?s=chat&git&pr=open');
  const chat = store.useApp.getState().chat!;
  const entry = { id: 'pr1', exit_code: null, output: 'Failed on commit 4ee4aed: windows', truncated: false, duration_ms: 900, page: 'https://github.com/acme/invoice-cli/pull/18' };
  const saved = await (await import('./tauri')).bridge.invoke('chat_get', { id: chat } as never) as { messages: unknown[] };
  core('chat_get', () => ({ ...saved, messages: [...saved.messages, { role: 'bang', text: 'Failed checks of pull request #18', time: 1, blocks: entry }],
    pending_bangs: [{ ...entry, command: 'Failed checks of pull request #18', time: 1, included: true }] }));
  const opened = calls(core, 'open_link');
  await store.selectChat(null);
  await store.selectChat(chat);
  await settle();
  const shown = document.querySelector('section[aria-label="From GitHub"]')!;
  expect(shown.textContent).toContain('Failed on commit 4ee4aed: windows');
  expect(shown.textContent).not.toMatch(/timed out|! Failed/);
  await click(shown.querySelector('button'));
  expect(opened).toEqual([{ url: 'https://github.com/acme/invoice-cli/pull/18' }]);
  expect(document.querySelector('section[aria-label="Attached outputs"]')!.textContent).toContain('1 attached text goes with your next message');
});
