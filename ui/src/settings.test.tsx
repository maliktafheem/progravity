// @vitest-environment jsdom
// Settings in the mock: what a page says when something fails, and text that must not be lost.
import { afterEach, describe, expect, it } from 'vitest';
import { act } from 'react';
import type { SettingsSection } from './store';
import { button, click, forget, press, renderApp, settle, type } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string, section?: SettingsSection) => {
  const r = await renderApp(search);
  unmount = r.unmount;
  if (section) { await act(async () => { r.store.openSettings(section); }); await settle(); }
  return r;
};
const page = () => document.querySelector('[data-region="settings-page"]')!;
const said = (role: 'alert' | 'status') => [...page().querySelectorAll(`[role="${role}"]`)].map(x => x.textContent).join(' ');

it('explains a timed-out update check and clears it after a successful retry', async () => {
  const { core } = await open('?s=chat', 'about');
  core('update_check', () => ({ state: 'failed', reason: 'check_timeout' }));
  await click(button('Check now'));
  await settle();
  expect(page().textContent).toContain('GitHub took too long');
  expect(page().textContent).toContain('Could not check for updates');
  core('update_check', () => ({ state: 'current' }));
  await click(button('Try again'));
  await settle();
  expect(page().textContent).toContain('Progravity is up to date');
  expect(page().textContent).not.toContain('GitHub took too long');
});

it('shows release notes as text with headings, lists and links, not as raw Markdown', async () => {
  const { core } = await open('?s=chat&update=available');
  const asked: unknown[] = [];
  const blocks = [{ t: 'h', l: 3, c: [{ s: 'Fixed' }] }, { t: 'ul', items: [[{ s: 'Long tasks', b: true }, { s: ' go on by themselves.' }]] }];
  core('update_notes', a => { asked.push(a); return blocks; });
  const { store } = await import('./store').then(m => ({ store: m }));
  await act(async () => { store.openSettings('about'); });
  await settle();
  const notes = page().querySelector('[data-release-notes]')!;
  expect(asked.length).toBeGreaterThan(0);
  expect(notes.querySelector('li')?.textContent).toBe('Long tasks go on by themselves.');
  expect(notes.querySelector('h1,h2,h3,h4')?.textContent).toBe('Fixed');
  expect(notes.textContent).not.toMatch(/\*\*|###/);
});

it('says once that a new version is out, and never over a problem', async () => {
  const { store, emit } = await open('?s=chat');
  const notice = () => { const { notice, noticeOk } = store.useApp.getState(); return [notice, noticeOk]; };
  const out = (version: string) => emit('update-status', { state: 'available', version, notes: null, date: null });
  await act(async () => { store.showNotice('The chat could not be saved.'); });
  await out('2.0.0');
  expect(notice()).toEqual(['The chat could not be saved.', false]);
  await act(async () => { store.showNotice(''); });
  await out('2.0.0');
  expect(notice()).toEqual(['Progravity 2.0.0 is out. Press Update at the top to install it.', true]);
  await act(async () => { store.showNotice(''); });
  // The next check finds the same one.
  await out('2.0.0');
  expect(notice()[0]).toBe('');
  expect(button('Update')).not.toBeNull();
  await out('2.1.0');
  expect(notice()[0]).toContain('2.1.0');
});

describe('notices in Settings', () => {
  it('show on the page they belong to, good news and problems apart, and are gone in the chat', async () => {
    const { store, core } = await open('?s=chat', 'storage');
    await click(button('Remove leftovers'));
    await settle();
    expect(said('status')).toMatch(/^Freed /);
    expect(said('alert')).toBe('');
    core('storage_clean', () => { throw 'A reply is still running.'; });
    await click(button('Remove leftovers'));
    await settle();
    expect(said('alert')).toContain('A reply is still running.');
    store.closeSettings();
    await settle();
    expect(document.body.textContent).not.toContain('A reply is still running.');
  });

  it('leave a notice of the chat to the chat', async () => {
    const { store } = await open('?s=chat');
    store.showNotice('The chat could not be moved.');
    store.openSettings('general');
    await settle();
    expect(said('alert')).toBe('');
    store.closeSettings();
    await settle();
    expect(document.body.textContent).toContain('The chat could not be moved.');
  });

  it('a switch that could not be saved says so', async () => {
    const { core } = await open('?s=chat', 'general');
    core('settings_set', () => { throw 'The settings file could not be written.'; });
    await click(document.querySelector('[role="switch"][aria-label="Keep running when the window is closed"]'));
    await settle();
    expect(said('alert')).toContain('The settings file could not be written.');
  });

  it('a schedule that could not be paused says so', async () => {
    const { core, store } = await open('?s=chat', 'schedules');
    core('schedules_list', () => [{ id: 's1', project: 'p1', name: 'Nightly', prompt: 'Run tests', permission: 'plan', cadence: { type: 'interval', minutes: 60 }, enabled: true, last_run_at: null, next_run_at: null, last_chat: null, last_status: null, history: [] }]);
    core('schedule_toggle', () => { throw 'The schedule could not be saved.'; });
    await store.loadSchedules();
    await settle();
    await click(document.querySelector('[role="switch"][aria-label="Enable Nightly"]'));
    await settle();
    expect(said('alert')).toContain('The schedule could not be saved.');
  });
});

describe('unsaved text in Settings', () => {
  const field = (name: string) => [...page().querySelectorAll<HTMLTextAreaElement>('textarea')].find(t => t.placeholder.startsWith(name))!;

  it('Esc in a text field leaves only the field; the next one closes Settings', async () => {
    const { store } = await open('?s=chat', 'instructions');
    const box = field('How Gemini should work for you');
    box.focus();
    await type(box, 'Always answer in French.');
    await press('Escape');
    expect(store.useApp.getState().view).toBe('settings');
    expect(document.activeElement).toBe(page());
    expect(box.value).toBe('Always answer in French.');
    await press('Escape');
    expect(store.useApp.getState().view).toBe('chat');
  });

  it('comes back with the page, and says when the file changed meanwhile', async () => {
    const { store, core } = await open('?s=chat', 'instructions');
    await type(field('How Gemini should work for you'), 'Mine');
    await click(button('New command'));
    await type(page().querySelector<HTMLTextAreaElement>('[aria-label="Command text"]')!, 'Summarise $ARGUMENTS');
    store.closeSettings();
    await settle();
    store.openSettings('instructions');
    await settle();
    expect(field('How Gemini should work for you').value).toBe('Mine');
    expect(page().querySelector<HTMLTextAreaElement>('[aria-label="Command text"]')!.value).toBe('Summarise $ARGUMENTS');
    expect(page().textContent).not.toContain('This file changed');

    core('instructions_get_global', () => ({ text: 'Written elsewhere', path: 'C:/AGENTS.md', version: 'v9' }));
    store.openSettings('general');
    await settle();
    store.openSettings('instructions');
    await settle();
    expect(field('How Gemini should work for you').value).toBe('Mine');
    expect(page().textContent).toContain('This file changed after you began editing it here, so');
    await click(button('Load the newer version'));
    expect(field('How Gemini should work for you').value).toBe('Written elsewhere');
    // Taken back or cancelled, nothing is kept.
    await click([...page().querySelectorAll('button')].filter(b => b.textContent === 'Cancel').at(-1)!);
    expect(store.kept('file:global')).toBeUndefined();
    expect(store.kept('settings:command')).toBeUndefined();
  });

  it('a schedule and an action being written stay open and filled', async () => {
    const { store } = await open('?s=chat', 'schedules');
    await click(button('New schedule'));
    await type(page().querySelector<HTMLInputElement>('#sched-name')!, 'Nightly');
    store.openSettings('actions');
    await settle();
    await click(button('New action'));
    await type(page().querySelector<HTMLInputElement>('form input')!, 'lint');
    store.openSettings('schedules');
    await settle();
    expect(page().querySelector<HTMLInputElement>('#sched-name')?.value).toBe('Nightly');
    store.openSettings('actions');
    await settle();
    expect(page().querySelector<HTMLInputElement>('form input')?.value).toBe('lint');
  });
});

it('a memory file that changed since it was opened is not saved over: the text stays, and the newer one is a click away', async () => {
  const { core, store } = await open('?s=chat');
  let file = { text: '- uses pnpm\n', path: '', version: 'v1' };
  const changed = (text: string) => { file = { text, path: '', version: `${file.version}+` }; return file.version; };
  core('memory_get', () => file);
  core('memory_set', ({ text, version }: { text: string; version: string }) => {
    if (version !== file.version) throw 'This file changed after it was opened.';
    return changed(text);
  });
  store.openSettings('instructions');
  await settle();
  const box = () => [...page().querySelectorAll('textarea')].find(t => t.placeholder.startsWith('Nothing remembered'))!;
  const save = async () => { await click([...box().parentElement!.querySelectorAll('button')].find(b => b.textContent === 'Save')!); await settle(); };
  await type(box(), 'Mine');
  await save();
  expect(file.text).toBe('Mine');
  // The next save is over the version the first one made.
  await type(box(), 'Mine 2');
  await save();
  expect(file.text).toBe('Mine 2');
  changed('Mine 2\n- Gemini noted this');
  await type(box(), 'Mine 3');
  await save();
  expect(file.text).toBe('Mine 2\n- Gemini noted this');
  expect(box().value).toBe('Mine 3');
  expect(said('alert')).toContain('This file changed after you began editing it here, so your text is not saved yet.');
  expect(store.kept('file:memory:global')).toEqual({ text: 'Mine 3', base: file.text });
  await click(button('Load the newer version'));
  expect(box().value).toBe(file.text);
  expect(said('alert')).toBe('');
  // Or saved over it, once that was said.
  changed('Again');
  await type(box(), 'Mine 4');
  await save();
  expect(file.text).toBe('Again');
  await save();
  expect(file.text).toBe('Mine 4');
  expect(said('alert')).toBe('');
});

it('an instructions file that cannot be read stays closed, with the reason and Try again', async () => {
  const { store, core } = await open('?s=chat');
  core('instructions_get_global', () => { throw 'The file is used by another program.'; });
  store.openSettings('instructions');
  await settle();
  const box = () => [...page().querySelectorAll('textarea')].find(t => t.placeholder.startsWith('How Gemini'));
  expect(box()).toBeUndefined();
  expect(said('alert')).toContain('This file could not be read. The file is used by another program.');
  core('instructions_get_global', () => ({ text: 'My rules', path: 'C:/AGENTS.md', version: 'v9' }));
  await click(button('Try again'));
  await settle();
  expect(box()?.value).toBe('My rules');
  expect(said('alert')).toBe('');
});

describe('the programs Auto remembers', () => {
  const programs = () => [...page().querySelectorAll('button[aria-label^="Forget "]')].map(b => b.getAttribute('aria-label'));

  it('are listed for the project, and Forget takes one away and keeps the focus in the list', async () => {
    await open('?s=chat&rules', 'permissions');
    expect(page().textContent).toContain('Programs Auto knows in invoice-cli');
    expect(programs()).toEqual(['Forget ffmpeg', 'Forget gifsicle', 'Forget pandoc']);
    await click(button('Forget gifsicle'));
    await settle(50);
    expect(programs()).toEqual(['Forget ffmpeg', 'Forget pandoc']);
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Forget pandoc');
    await click(button('Forget pandoc'));
    await settle(50);
    await click(button('Forget ffmpeg'));
    await settle(50);
    expect(document.activeElement?.textContent).toBe('None yet.');
  });

  it('stay, with the reason, when one could not be forgotten', async () => {
    const { core } = await open('?s=chat&rules', 'permissions');
    const asked: unknown[] = [];
    core('permission_program_forget', args => { asked.push(args); throw 'Progravity could not save your chats.'; });
    await click(button('Forget ffmpeg'));
    await settle(50);
    expect(asked).toEqual([{ project: 'p1', program: 'ffmpeg' }]);
    expect(said('alert')).toContain('Progravity could not save your chats.');
    expect(programs()).toHaveLength(3);
  });
});

describe('approving a project\'s own hooks', () => {
  it('shows characters that cannot be seen', async () => {
    const { core, store } = await open('?s=chat', 'instructions');
    const none = Object.fromEntries(['SessionStart', 'UserPromptSubmit', 'PreToolUse', 'PostToolUse', 'PostToolUseFailure', 'Stop', 'SubagentStart', 'SubagentStop', 'Notification'].map(key => [key, []]));
    core('hooks_status', () => ({ global_path: '', project_path: 'x', project_enabled: true, errors: [], global: none, project: none,
      project_trust: { state: 'new', sha256: 'a', text: '{ "command": "echo ok \u202E\u200B" }' } }));
    await store.loadHooksStatus();
    await settle();
    expect(document.querySelector('[aria-label="Contents of .agents/hooks.json"]')?.textContent).toBe('{ "command": "echo ok ⟨U+202E⟩⟨U+200B⟩" }');
    core('hooks_status', () => ({ global_path: '', project_path: 'x', project_enabled: true, errors: [], project_trust: { state: 'absent' }, project: none,
      global: { ...none, Stop: [{ matcher: null, command_label: 'Global hooks.json #1', timeout_ms: 5000 }] } }));
    await store.loadHooksStatus();
    await settle();
    expect(document.body.textContent).toContain('1 hook');
    expect([...document.querySelectorAll('li')].some(li => li.textContent === 'When a reply endsGlobal hooks.json #1at most 5 s')).toBe(true);
  });
});

describe('signing in to Cloudflare in place of a token', () => {
  it('is not offered in a version that cannot do it', async () => {
    await open('?s=chat&norelay', 'connection');
    expect(button('Sign in with Cloudflare')).toBeNull();
    expect(document.querySelector('#relay-token')).not.toBeNull();
  });

  it('waits for the browser, can be cancelled, and says what comes next', async () => {
    const { core, emit } = await open('?s=chat&norelay&signin', 'connection');
    await click(button('Sign in with Cloudflare'));
    await settle();
    expect(said('status')).toContain('Allow Progravity on the Cloudflare page');
    expect((button('Sign in with Cloudflare') as HTMLButtonElement).disabled).toBe(true);
    await click(button('Cancel'));
    await settle();
    expect(said('status')).toContain('was cancelled');
    expect(button('Cancel')).toBeNull();

    let done = () => {};
    core('relay_sign_in', () => new Promise<void>(yes => { done = yes; }));
    await click(button('Sign in with Cloudflare'));
    await emit('relay-signed-in', null);
    expect(said('status')).toContain('Setting up the relay');
    expect(button('Cancel')).toBeNull();
    await act(async () => done());
    await settle();
    expect(said('status')).toContain('link Gemini at the stable address');
  });

  it('keeps the token as the other way, closed until it is asked for', async () => {
    const { core } = await open('?s=chat&norelay&signin', 'connection');
    const sent: unknown[] = [];
    core('relay_setup', a => { sent.push(a); });
    const other = [...page().querySelectorAll('details')].find(d => d.textContent!.includes('Use a token instead'))!;
    expect(other.open).toBe(false);
    await click(other.querySelector('summary')!);
    await type(document.querySelector<HTMLInputElement>('#relay-token')!, ' tok ');
    await click(button('Set up'));
    await settle();
    expect(sent).toEqual([{ token: 'tok' }]);
  });
});
