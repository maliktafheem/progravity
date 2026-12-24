// @vitest-environment jsdom
// The activity panel in the mock: a look at a diff, a file or Settings must not cost what was typed or opened.
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, renderApp, settle, type } from './testing/dom';
import type { GitStatus } from './tauri';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(300);
  return r;
};
const panel = () => document.querySelector<HTMLElement>('[data-region="panel"]')!;
/** One of the panel's tabs. */
const tab = async (name: string) => { await click([...panel().querySelectorAll('[role="tab"]')].find(t => t.textContent!.startsWith(name))!); await settle(); };
const message = () => panel().querySelector<HTMLTextAreaElement>('#commit-message');

it('the commit message, the open tab, open folders and the place survive a look at a diff and at Settings', async () => {
  const { store } = await open('?s=chat&git');
  await tab('Files');
  await click([...panel().querySelectorAll('[aria-expanded]')].find(b => b.textContent === 'src')!);
  await settle();
  const folders = () => [...panel().querySelectorAll('[aria-expanded="true"]')].map(b => b.textContent);
  expect(folders()).toEqual(['src']);
  const lists = () => panel().querySelector<HTMLElement>('[data-panel-lists]')!;
  lists().scrollTop = 40;
  lists().dispatchEvent(new Event('scroll'));
  await tab('Changes');
  await type(message()!, 'Add the JSON flag');

  await store.openDiff('src/commands/export.ts');
  await settle();
  await store.openDiff(null);
  await settle();
  expect(message()?.value).toBe('Add the JSON flag');
  store.openSettings('general');
  await settle();
  store.closeSettings();
  await settle();
  expect(panel().querySelector('[role="tab"][aria-selected="true"]')?.textContent).toMatch(/^Changes/);
  expect(message()?.value).toBe('Add the JSON flag');
  await tab('Files');
  expect(folders()).toEqual(['src']);
  expect(lists().scrollTop).toBe(40);

  // Committed: the next message starts empty.
  await tab('Changes');
  await click(button('Commit 1 file'));
  await settle();
  expect(message()?.value).toBe('');
});

it('a diff of a file that is not UTF-8 has no hunk buttons, and says why', async () => {
  const { store, core } = await open('?s=chat&git');
  await store.openDiff('src/commands/export.ts', 'unstaged');
  await settle();
  expect(button('Put this part in the commit')).not.toBeNull();
  core('git_diff', () => ({ text: '@@ -1 +1 @@\n-Stra\uFFFDe\n+Strasse\n', truncated: false, lossy: true }));
  await store.openDiff('src/commands/export.ts', 'unstaged');
  await settle();
  expect(button('Put this part in the commit')).toBeNull();
  expect(panel().querySelector('[aria-label$=" in the commit"]')).not.toBeNull();
  expect(panel().textContent).toContain('This file is not UTF-8 text, so some characters may look wrong here, and it can only go into the commit whole.');
});

it('says why Git could not be read, and reads it again on request', async () => {
  const { store, core } = await open('?s=chat&git');
  core('git_status', () => { throw 'Git took more than 30 seconds.'; });
  await store.loadGit();
  await settle();
  expect(message()).toBeNull();
  expect(panel().querySelector('section[aria-label="Git"]')?.textContent).toContain('Git could not be read. Git took more than 30 seconds.');
  core('git_status', () => ({ repo: false }));
  await click(button('Try again'));
  await settle();
  expect(panel().querySelector('section[aria-label="Git"]')).toBeNull();
  core('git_status', () => { throw 'Could not start Git: program not found'; });
  await store.loadGit();
  await settle();
  expect(panel().textContent).toContain('Git was not found on this computer, so changes are not shown here.');
});

it('a commit that runs its hooks can be stopped, and its message stays', async () => {
  const { core } = await open('?s=chat&git');
  await tab('Changes');
  let fail = (_: string) => {};
  const calls: string[] = [];
  core('git_commit', () => new Promise((_, reject) => { fail = reject; }));
  core('git_commit_stop', () => { calls.push('stop'); fail('The commit was stopped, with the hooks it ran.'); });
  await type(message()!, 'Add the JSON flag');
  await click(button('Commit 1 file'));
  expect(button('Committing…')!.disabled).toBe(true);
  expect(button('Stop')).toBeNull(); // a quick commit shows no button that is gone again at once
  await settle(1100);
  expect(panel().querySelector('[role="status"]')?.textContent).toBe('Still committing. Hooks or signing can take a while.');
  await click(button('Stop'));
  await settle();
  expect(calls).toEqual(['stop']);
  expect(button('Stop')).toBeNull();
  expect(button('Commit 1 file')!.disabled).toBe(false);
  expect(message()!.value).toBe('Add the JSON flag');
  expect([...document.querySelectorAll('[role="status"]')].some(x => x.textContent === 'The commit was stopped, with the hooks it ran.')).toBe(true);
  expect(document.querySelector('[role="alert"]')).toBeNull();
});

it('pushes only what the question named, and asks again when that has changed', async () => {
  const { store, core } = await open('?s=chat&git');
  await tab('Changes');
  const git = store.useApp.getState().git as Extract<GitStatus, { repo: true }>;
  const set = async (more: Partial<typeof git>) => { core('git_status', () => ({ ...git, uncommitted: [], staged: [], unstaged: [], ...more })); await store.loadGit(); await settle(); };
  const pushes: unknown[] = [], commits: unknown[] = [];
  core('git_push', a => { pushes.push(a); return { output: '' }; });
  core('git_commit', a => { commits.push(a); return { sha: 'new', summary: '' }; });
  await set({ commit: 'one' });
  await click(button('Push 1 commit…'));
  await set({ commit: 'two' });
  expect(button('Push'), 'the question was about the commit before').toBeNull();
  await click(button('Push 1 commit…'));
  await click(button('Push'));
  expect(commits).toEqual([]);
  expect(pushes).toMatchObject([{ shown: { branch: git.branch, commit: 'two', upstream: git.upstream } }]);
});

it('counts the files of a folder shown as one line, and offers no diff or stage button for it', async () => {
  await open('?s=chat&git&big');
  await tab('Changes');
  expect(panel().textContent).toContain('Nothing is ticked, so everything goes in, new files too.');
  await click(button('Commit and push…'));
  expect(panel().textContent).toContain('Commit all 4,221 files and push');
  const row = [...panel().querySelectorAll('li')].find(li => li.textContent!.includes('data/fixtures/'))!;
  expect(row.textContent).toContain('4,218 files');
  expect(row.querySelector('button')).toBeNull();
  expect(row.querySelector('input')).toBeNull();
  expect(panel().querySelector('[aria-label="test/export-json.test.ts in the commit"]')).not.toBeNull();
  expect(panel().textContent).toContain("This repository's own Git filter does not run here (nbstripout), so files that use it may show as changed.");
});
