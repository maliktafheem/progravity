// @vitest-environment jsdom
// The activity panel in the mock: a look at a diff, a file or Settings must not cost what was typed or opened.
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  await settle(300);
  return r;
};
const panel = () => document.querySelector<HTMLElement>('[data-region="panel"]')!;
const message = () => panel().querySelector<HTMLTextAreaElement>('#commit-message');

it('the commit message, the Git tab, open folders and the place survive a look at a diff and at Settings', async () => {
  const { store } = await open('?s=chat&git');
  await type(message()!, 'Add the JSON flag');
  const expanded = () => [...panel().querySelectorAll('[aria-expanded="true"]')].map(b => b.textContent);
  await click(button('Files'));
  await settle();
  await click([...panel().querySelectorAll('[aria-expanded]')].find(b => b.textContent === 'src')!);
  await settle();
  expect(expanded()).toEqual(['Files', 'src']);
  await click([...panel().querySelectorAll('[role="tab"]')].find(t => t.textContent === 'vs main')!);
  const lists = () => panel().querySelector<HTMLElement>('[data-panel-lists]')!;
  lists().scrollTop = 40;
  lists().dispatchEvent(new Event('scroll'));

  const same = () => {
    expect(message()?.value).toBe('Add the JSON flag');
    expect(expanded()).toEqual(['Files', 'src']);
    expect(panel().querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe('vs main');
    expect(lists().scrollTop).toBe(40);
  };
  await store.openDiff('src/commands/export.ts');
  await settle();
  expect(message()).toBeNull();
  await store.openDiff(null);
  await settle();
  same();
  store.openSettings('general');
  await settle();
  store.closeSettings();
  await settle();
  same();

  // Committed: the next message starts empty.
  await click(button('Commit (1)'));
  await settle();
  expect(message()?.value).toBe('');
});

it('a diff of a file that is not UTF-8 has no hunk buttons, and says why', async () => {
  const { store, core } = await open('?s=chat&git');
  await store.openDiff('src/commands/export.ts', 'unstaged');
  await settle();
  expect(button('Stage hunk')).not.toBeNull();
  core('git_diff', () => ({ text: '@@ -1 +1 @@\n-Stra\uFFFDe\n+Strasse\n', truncated: false, lossy: true }));
  await store.openDiff('src/legacy.txt', 'unstaged');
  await settle();
  expect(button('Stage hunk')).toBeNull();
  expect(button('Stage file')).not.toBeNull();
  expect(panel().textContent).toContain('This file is not UTF-8 text, so some characters may look wrong here, and it can only be staged whole.');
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
  let fail = (_: string) => {};
  const calls: string[] = [];
  core('git_commit', () => new Promise((_, reject) => { fail = reject; }));
  core('git_commit_stop', () => { calls.push('stop'); fail('The commit was stopped, with the hooks it ran.'); });
  await type(message()!, 'Add the JSON flag');
  await click(button('Commit (1)'));
  expect(button('Committing…')!.disabled).toBe(true);
  expect(button('Stop')).toBeNull(); // a quick commit shows no button that is gone again at once
  await settle(1100);
  expect(panel().querySelector('[role="status"]')?.textContent).toBe('Still committing. Hooks or signing can take a while.');
  await click(button('Stop'));
  await settle();
  expect(calls).toEqual(['stop']);
  expect(button('Stop')).toBeNull();
  expect(button('Commit (1)')!.disabled).toBe(false);
  expect(message()!.value).toBe('Add the JSON flag');
  expect([...document.querySelectorAll('[role="status"]')].some(x => x.textContent === 'The commit was stopped, with the hooks it ran.')).toBe(true);
  expect(document.querySelector('[role="alert"]')).toBeNull();
});

it('counts the files of a folder shown as one line, and offers no diff or stage button for it', async () => {
  await open('?s=chat&git&big');
  expect(panel().textContent).toContain('Commit includes all 4,220 files, new ones too.');
  await click(button('Commit & push'));
  expect(panel().textContent).toContain('Commit all 4,221 files and push');
  const row = [...panel().querySelectorAll('li')].find(li => li.textContent!.includes('data/fixtures/'))!;
  expect(row.textContent).toContain('4,218 files');
  expect(row.querySelector('button')).toBeNull();
  expect(button('Stage test/export-json.test.ts')).not.toBeNull();
  expect(panel().textContent).toContain("This repository's own Git filter does not run here (nbstripout), so files that use it may show as changed.");
});
