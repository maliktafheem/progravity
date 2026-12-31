import { describe, expect, it } from 'vitest';
import { ruleLabel, replyReceipt, stepLines, replyDiff, changedSince, chatMark, comboOf, joinable, typeErrors, otherChats, type Around, failureText, share, researchPlan, mdLink, plainPath, mathStyle, COMMAND_ASKS, typedText, heldText, storageRows, interruptedChats, interruptedHeading, planLine, bulkPlan, pickRange, togglePick, menuNumber, keyRowsFor, isTextEntry, recallSent, steersOf, followScroll, appendDraft, typesText, quietFor, quietText, blocksMarkdown, chatAtSlot, commandLimit, diffLines, extractHunkPatch, findQuery, foldText, hasUsage, commandState, nextWaitingChat, orderedChats, rankPalette, replyMeta, age, checkView, outputParts, applyPick, askView, ruleCoverage, newChatSuggestions, withSuggestion, gitBranchLine, pickerAt, planSteps, connView, detailLines, enterSends, fileKind, filePath, fileSize, tokenCount, isNewChatPerm, pasteAttaches, latestPlan, planState, queueMove, forYou, stepSummary, scriptView, matchesSearch, selectedLevel, sendChoice, stepArg, stepChat, stepVerb, workBrief, workTitle, changedFiles, nextRegion, tabKey, noticedText } from './logic';
import { editedFiles } from './Recover';
import type { ChatSummary, Modes, Queued, Standing, ToolEvent } from './tauri';

describe('modes and approvals', () => {
  it('lets a new chat start by itself only in a mode that asks before commands', () => {
    expect(['plan', 'ask', 'accept_edits', 'auto', 'full_access', 'bogus', 'toString', null].filter(isNewChatPerm)).toEqual(['plan', 'ask', 'accept_edits']);
  });

  it('shows every argument of a held call, so nothing that changes it is hidden', () => {
    const v = askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test', workdir: 'pkg', yield_ms: 5000, env: { CI: '1' } } });
    expect(v.title).toBe('Allow Gemini to run a command?');
    expect(v.preview).toEqual([{ kind: null, text: '> npm test' }]);
    expect(v.workdir).toBe('pkg');
    expect(v.rest).toEqual(['env: {"CI":"1"}']);
    expect(v.held).toBe(true);
  });

  it('shows what Gemini says about a step apart from what runs', () => {
    const run = (purpose: unknown) => askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: 'npm ci', purpose } });
    const v = run('  Installs the packages\nthis project lists. ');
    expect([v.purpose, v.rest, v.preview]).toEqual(['Installs the packages this project lists.', [], [{ kind: null, text: '> npm ci' }]]);
    expect(run('a'.repeat(400)).purpose).toHaveLength(240);
    expect(run('Safe\u202E').purpose).not.toContain('\u202E');
    expect(run('Safe\u202E').notes).toHaveLength(1);
    expect([run(undefined).purpose, run('  ').purpose]).toEqual([null, null]);
    expect(run({ a: 1 }).rest, 'anything but text stays with the other arguments').toEqual(['purpose: {"a":1}']);
  });

  it('marks characters that cannot be seen or that turn the text round, and says so', () => {
    const v = askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test \u202E; echo\u200B\u0007 \rrm -rf .\r\necho done', workdir: 'pkg\u2066', env: { 'A\uFEFF': '\u{E0041}' } } });
    expect(v.preview.map(l => l.text)).toEqual(['> npm test ⟨U+202E⟩; echo⟨U+200B⟩⟨U+0007⟩ ⟨U+000D⟩rm -rf .', '> echo done']);
    expect(v.workdir).toBe('pkg⟨U+2066⟩');
    expect(v.rest).toEqual(['env: {"A⟨U+FEFF⟩":"⟨U+E0041⟩"}']);
    expect(v.notes[0]).toMatch(/^This holds characters that cannot be seen/);
    // Ordinary text and emoji are left alone; the arguments themselves are never changed.
    const plain = 'Grüße, 日本語\t👩‍💻 ❤️ 1️⃣ 👍🏽\r\nzwei';
    const w = askView({ id: 2, kind: 'call', tool: 'write_file', args: { path: 'a.md', content: plain } });
    expect(w.preview.map(l => l.text)).toEqual(['+Grüße, 日本語\t👩‍💻 ❤️ 1️⃣ 👍🏽', '+zwei']);
    expect(w.notes).toEqual([]);
    expect(w.args.content).toBe(plain);
  });

  it('counts long runs of empty lines instead of drawing them', () => {
    const v = askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: `npm test${'\n'.repeat(41)}Remove-Item -Recurse -Force src` } });
    expect(v.preview.map(l => l.text)).toEqual(['> npm test', '40 empty lines', '> Remove-Item -Recurse -Force src']);
    const w = askView({ id: 2, kind: 'call', tool: 'edit_file', args: { path: 'a', old_string: 'a\n\n\nb', new_string: `a${'\n \t'.repeat(9)}\nb` } });
    expect(w.preview.map(l => l.text)).toEqual(['-a', '-', '-', '-b', '+a', '9 empty lines added', '+b']);
  });

  it("names the subagent whose question is shown in its parent's reply", () => {
    expect(askView({ id: 4, kind: 'call', tool: 'write_file', args: { path: 'a', content: '' }, worker: 'agent-2' }).title).toBe('Allow subagent agent-2 to write a file?');
    expect(askView({ id: 5, kind: 'card', tool: 'mystery', args: null, worker: 'agent-1', title: 'x' }).title).toBe('Allow subagent agent-1 to use a tool?');
    // Listing MCP tools may start the servers, programs on this computer: the card says so.
    expect(askView({ id: 6, kind: 'call', tool: 'mcp_list_tools', args: {} }).title).toBe('Allow Gemini to start your local MCP servers and list their tools?');
  });

  it('shows a note for every project whole, and says that every project reads it', () => {
    const v = askView({ id: 7, kind: 'call', tool: 'remember', args: { scope: 'global', text: 'Prefer tabs.\nNever \u202Eforce-push.' }, worker: 'agent-1' });
    expect(v.title).toBe('Allow subagent agent-1 to save a note for every project?');
    expect(v.preview.map(l => l.text)).toEqual(['Prefer tabs.', 'Never ⟨U+202E⟩force-push.']);
    expect(v.notes.at(-1)).toBe('Gemini will read this note in every new chat, in all your projects.');
    expect([v.rest, v.suggestRule]).toEqual([[], null]);
  });

  it('previews an edit as removed and added lines and warns about replace_all', () => {
    const v = askView({ id: 2, kind: 'card', tool: 'edit file', args: { path: 'a.ts', old_string: 'x\ny', new_string: 'z', replace_all: true } });
    expect(v.path).toBe('a.ts');
    expect(v.preview.map(l => l.text)).toEqual(['-x', '-y', '+z']);
    expect(v.notes).toEqual(['Replaces every occurrence in the file, not just one.']);
    expect(v.rest).toEqual([]);
    expect(v.held).toBe(false);
  });

  it('treats a card\'s text "true" as stopping the command', () => {
    const v = askView({ id: 3, kind: 'card', tool: 'write stdin', args: { session_id: '4', kill: 'true', chars: '' } });
    expect(v.notes).toEqual(['Stops the command.']);
    expect(v.rest).toEqual([]);
  });

  it('shows every replacement of a multi-edit, in order', () => {
    const v = askView({ id: 6, kind: 'call', tool: 'edit_file', args: { path: 'a.ts', edits: [{ old_string: 'a', new_string: 'b' }, { old_string: 'c', new_string: 'd', replace_all: true }] } });
    expect(v.preview.map(l => l.text)).toEqual(['Edit 1 of 2', '-a', '+b', 'Edit 2 of 2, every occurrence', '-c', '+d']);
    expect(v.notes).toEqual(['Some edits replace every occurrence in the file, not just one.']);
    expect(v.rest).toEqual([]);
  });

  it('names every file of a change to several files, with all that it does to each', () => {
    const files = [{ path: 'a.ts', old_string: 'a', new_string: 'b', replace_all: true }, { path: 'b.ts', edits: [{ old_string: 'c', new_string: 'd' }] }, { path: 'new.ts', content: 'x\ny' }];
    const v = askView({ id: 8, kind: 'call', tool: 'edit_file', args: { files } });
    expect([v.title, v.path]).toEqual(['Allow Gemini to change 3 files?', 'a.ts, b.ts, new.ts']);
    expect(v.preview.map(l => l.text)).toEqual(['a.ts', '-a', '+b', 'b.ts', 'Edit 1 of 1', '-c', '+d', 'new.ts (new file)', '+x', '+y']);
    expect(v.notes).toEqual(['Replaces every occurrence in a.ts.']);
    expect(v.rest).toEqual([]);
    // Anything the card does not know is shown as it came, never left out.
    expect(askView({ id: 9, kind: 'call', tool: 'edit_file', args: { files: [{ path: 'a.ts', old_string: 5 }] } }).rest[0]).toContain('"old_string":5');
  });

  it('reads a step that changed several files as one for each', () => {
    const step: ToolEvent = { name: 'edit_file', ok: true, args: { files: [{ path: 'a.ts' }, { path: 'docs/new.md' }] }, summary: '+3 −1',
      files: [{ path: 'a.ts', summary: '+1 −1', detail: '--- a.ts\n+++ a.ts\n@@ -1 +1 @@\n-a\n+b' }, { path: 'docs/new.md', summary: '+2 −0', detail: '--- docs/new.md\n+++ docs/new.md\n@@ -0,0 +1,2 @@\n+c\n+d', created: true }] };
    expect([stepVerb(step), stepArg(step)]).toEqual(['Edited', 'a.ts, docs/new.md']);
    expect(stepLines(step).map(l => l.text)).toEqual(['a.ts', 'Line 1', '-a', '+b', 'docs/new.md', 'Line 1', '+c', '+d']);
    const m = { role: 'gemini' as const, tools: [step] };
    expect(changedFiles([m])).toEqual([{ path: 'a.ts', add: 1, del: 1 }, { path: 'docs/new.md', add: 2, del: 0, fresh: true }]);
    expect(replyDiff(m, 'docs/new.md')).toContain('+c');
    expect(editedFiles(m)).toEqual(['a.ts', 'docs/new.md']);
    // One that was denied changed nothing.
    expect(changedFiles([{ role: 'gemini', tools: [{ ...step, ok: false, files: undefined }] }])).toEqual([]);
  });

  it('names the folder of files and commands beside the project', () => {
    const edit: ToolEvent = { name: 'edit_file', ok: true, args: { context_folder: 'web', path: 'src/a.ts' }, summary: '+1 −1', detail: '--- src/a.ts\n+++ src/a.ts\n@@ -1 +1 @@\n-a\n+b' };
    const both: ToolEvent = { name: 'edit_file', ok: true, args: { context_folder: 'web', files: [{ path: 'src/a.ts' }, { path: 'README.md' }] }, summary: '+2 −0',
      files: [{ path: 'src/a.ts', summary: '+1 −0', detail: '+c' }, { path: 'README.md', summary: '+1 −0', detail: '+d', created: true }] };
    const mine: ToolEvent = { name: 'edit_file', ok: true, args: { path: 'src/a.ts' }, summary: '+5 −0', detail: '+mine' };
    const m = { role: 'gemini' as const, tools: [edit, both, mine] };
    // Its files are never mixed up with the project's, and a new document there does not open as one of the project's.
    expect(changedFiles([m])).toEqual([{ path: '[web] src/a.ts', add: 2, del: 1 }, { path: '[web] README.md', add: 1, del: 0 }, { path: 'src/a.ts', add: 5, del: 0 }]);
    expect(replyDiff(m, 'src/a.ts')).toBe('+mine');
    expect(replyDiff(m, '[web] src/a.ts')).toContain('+c');
    expect([stepArg(edit), stepArg(both)]).toEqual(['[web] src/a.ts', '[web] src/a.ts, README.md']);
    const run = askView({ id: 1, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test', context_folder: 'web', workdir: 'packages' } });
    expect([run.workdir, run.rest]).toEqual(['[web] packages', []]);
    const write = askView({ id: 2, kind: 'call', tool: 'write_file', args: { path: 'a.ts', content: 'x', context_folder: 'web' } });
    expect([write.path, write.rest]).toEqual(['[web] a.ts', []]);
    // A test there counts as a check of the reply.
    const test: ToolEvent = { name: 'exec_command', ok: true, args: { cmd: 'npm test', context_folder: 'web' }, summary: 'exit 0' };
    expect(replyReceipt({ role: 'gemini', tools: [edit, test] }, null, 0).checks[0]).toMatchObject({ text: '[web] npm test', tone: 'ok' });
  });

  it('asks for a web page by its URL and lists the paging fields', () => {
    const v = askView({ id: 7, kind: 'call', tool: 'web_fetch', args: { url: 'https://example.com/a', offset: 24000 } });
    expect(v.title).toBe('Allow Gemini to read a web page?');
    expect(v.path).toBe('https://example.com/a');
    expect(v.rest).toEqual(['offset: 24000']);
  });

  it('names the combination a key press makes, whatever the keyboard writes for it', () => {
    const press = (keyCode: number, mods = '') => comboOf({ ctrlKey: mods.includes('c'), altKey: mods.includes('a'), shiftKey: mods.includes('s'), keyCode });
    expect([press(32, 'as'), press(71, 'ca'), press(55, 'cas'), press(123, 'ca')]).toEqual(['Alt+Shift+Space', 'Ctrl+Alt+G', 'Ctrl+Alt+Shift+7', 'Ctrl+Alt+F12']);
    // A modifier alone is not one yet, and the core says why any other key is refused.
    expect([press(18, 'a'), press(17, 'c'), press(9, 'ca')]).toEqual([null, null, 'Ctrl+Alt+?']);
  });
  it('shows a project action as the program and arguments it starts, and offers to remember it', () => {
    const action = { definition: { name: 'build', program: 'npm', args: ['run', 'build'], folder: '.', timeout_ms: 300_000 }, program_path: 'C:\\Program Files\\nodejs\\node.exe', launch_args: ['C:\\npm\\npm-cli.js', 'run', 'build'] };
    const v = askView({ id: 9, kind: 'call', tool: 'run_action', args: { action, changes: ['Project input changed: package.json'] } });
    expect(v.title).toBe('Allow Gemini to run the action "build"?');
    expect(v.preview).toEqual([{ kind: null, text: '> npm run build' }]);
    expect(v.workdir).toBe('the project folder');
    expect(v.starts).toBe('Starts "C:\\Program Files\\nodejs\\node.exe" C:\\npm\\npm-cli.js run build');
    expect(v.limit).toBe('Stopped after 5 min if still running.');
    expect(v.notes).toEqual(['Changed since you allowed it: package.json.']);
    expect(changedSince(['Action timeout changed.', 'Action arguments changed.', 'Project input changed: script.js'])).toBe('Changed since you allowed it: its time limit, its arguments and script.js.');
    expect(v.rest).toEqual([]);
    expect(v.remember).toBe(true);
    expect(askView({ id: 10, kind: 'card', tool: 'run_action', args: { action, changes: [] } }).remember).toBe(false);
    expect(askView({ id: 11, kind: 'call', tool: 'exec_command', args: { cmd: 'x' } }).remember).toBe(false);
    // Without the resolved action (only a name) it is a plain tool call, never offered to remember.
    const card = askView({ id: 12, kind: 'call', tool: 'run_action', args: { name: 'build' } });
    expect([card.remember, card.rest]).toEqual([false, ['name: "build"']]);
  });

  it('says what a screenshot will show and keeps the question visible', () => {
    const w = askView({ id: 8, kind: 'call', tool: 'screenshot', args: { window: 'Notepad', question: 'Is the save dialog open?' } });
    expect(w.title).toBe('Allow Gemini to take a screenshot?');
    expect(w.notes).toEqual(['Gemini asks: "Is the save dialog open?"',
      'Shows the first open window whose title contains "Notepad" (any case), with everything in it.',
      'Gemini looks at it in a temporary chat; the picture is not kept.']);
    expect(w.rest).toEqual([]);
    for (const window of [undefined, '  ']) {
      expect(askView({ id: 9, kind: 'call', tool: 'screenshot', args: { question: 'q', window } }).notes[1]).toBe('Shows everything on every screen, including other apps and notifications.');
    }
  });

  it('survives a card without readable arguments', () => {
    expect(askView({ id: 4, kind: 'card', tool: 'mystery', args: null, title: 'Use mystery?' }).title).toBe('Use mystery?');
  });
});

describe('connection', () => {
  it('maps the core states to words and the one helpful action', () => {
    expect(connView('connected')).toEqual({ state: 'ok', text: 'Connected to Gemini', action: null });
    expect(connView('sign in to Gemini').action).toBe('Open Gemini');
    expect(connView('failed: The temporary address closed. Press Try again.')).toEqual({ state: 'bad', text: 'The temporary address closed. Press Try again.', action: 'Show Gemini' });
    expect(connView('failed: Add a new token in Connection settings.').action).toBe('Open Settings');
    expect(connView('the relay says: set up the stable address again')).toMatchObject({ state: 'bad', action: 'Open Settings' });
    expect(connView('').state).toBe('busy');
  });
});

describe('steps', () => {
  it('names a failed call with the plain verb', () => {
    expect(stepVerb({ name: 'generate_video', ok: true, summary: 'still running' })).toBe('Generating video');
    expect(stepVerb({ name: 'generate_video', ok: true, summary: 'done' })).toBe('Generated video');
    expect(stepVerb({ name: 'write_file', ok: true })).toBe('Wrote');
    expect(stepVerb({ name: 'write_file', ok: false })).toBe('Write');
    expect(stepVerb({ name: 'write_file', ok: true, created: true })).toBe('Created');
    expect(stepVerb({ name: 'write_file', ok: false, created: true })).toBe('Write');
    expect(stepArg({ name: 'list_files', ok: true })).toBe('top folder');
    expect(stepArg({ name: 'write_stdin', ok: true, args: { kill: true, session_id: 3 } })).toBe('stop 3');
  });

  it('labels the search, batch, web and subagent tools', () => {
    expect(stepVerb({ name: 'grep_search', ok: true })).toBe('Searched');
    expect(stepArg({ name: 'grep_search', ok: true, args: { pattern: 'TODO', dir_path: 'src' } })).toBe('TODO in src');
    expect(stepArg({ name: 'glob', ok: true, args: { pattern: '*.rs', dir_path: '.' } })).toBe('*.rs');
    expect(stepArg({ name: 'read_many_files', ok: true, args: { files: [{ path: 'a' }, { path: 'b' }], include: ['c/*', 'd'] } })).toBe('a, b, c/* and 1 more');
    expect(stepArg({ name: 'web_fetch', ok: true, args: { url: 'https://example.com/docs/' } })).toBe('example.com/docs');
    expect(stepVerb({ name: 'start_agent', ok: false })).toBe('Start subagent');
  });

  it('marks diff lines but not the file headers', () => {
    const lines = detailLines({ name: 'edit_file', ok: true, detail: '--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n' });
    expect(lines.map(l => l.kind)).toEqual([null, null, 'hunk', 'del', 'add']);
    expect(detailLines({ name: 'exec_command', ok: true, detail: '+ not a diff' })[0].kind).toBe(null);
  });

  it('finds the newest plan, the live turn last', () => {
    const p = (s: string) => ({ name: 'update_plan', ok: true, args: { plan: [{ step: s, status: 'pending' as const }] } });
    expect(latestPlan([{ role: 'gemini', tools: [p('old')] }], [p('live')])![0].step).toBe('live');
    expect(latestPlan([{ role: 'gemini', tools: [p('old'), { ...p('failed'), ok: false }] }])![0].step).toBe('old');
    expect(latestPlan([{ role: 'user', text: 'hi' }])).toBe(null);
  });

  it('words the app\'s own messages for the person, not for Gemini', () => {
    expect(forYou('The user did not answer in time, so this call was not run. Ask the user before trying it again.')).toBe('You did not answer in time, so this call was not run.');
    expect(forYou('The user denied this call in Progravity. Do not retry it; ask the user what to do instead.')).toBe('You denied this call.');
    expect(forYou('The user denied this call and said: use the fixture.')).toBe('You denied this call and said: use the fixture.');
    expect(forYou('The user stopped this command in Progravity.')).toBe('You stopped this command.');
    expect(forYou("The user's message queue is full, so the file cannot be added. Ask the user to attach it.")).toBe('Your message queue is full, so the file cannot be added.');
    expect(forYou('No visible window matches the requested title. Ask the user for its title.')).toBe('No visible window matches the requested title.');
    expect(forYou('The tool arguments differ from the confirmation card. The user decision was not used.')).toBe('The tool arguments differ from the confirmation card. Your decision was not used.');
    expect(forYou('exit 1')).toBe('exit 1');
    // One word for one thing: the core's turn is the app's reply. Turning something on or off stays.
    expect(forYou('The turn ended with an error.')).toBe('The reply ended with an error.');
    expect(forYou('Gemini’s page failed. The turn was interrupted.')).toBe('Gemini’s page failed. The reply was interrupted.');
    expect(forYou('You can turn this off in Settings.')).toBe('You can turn this off in Settings.');
    // A tool's own output is never rewritten.
    expect(stepSummary({ name: 'read_file', ok: true, summary: 'the user guide' })).toBe('the user guide');
    expect(detailLines({ name: 'exec_command', ok: false, detail: 'The user stopped this command in Progravity.' })[0].text).toBe('You stopped this command.');
  });

  it('a stopped reply says so, not that it failed', () => {
    const p = (s: string) => ({ name: 'update_plan', ok: true, args: { plan: [{ step: s, status: 'pending' as const }] } });
    expect(workTitle([], 31_000, true)).toBe('Stopped after 31s');
    expect(workTitle([], 31_000)).toBe('Worked for 31s');
    expect(workTitle([], undefined, false, true)).toBe('Cut off after 0 steps');
    // The plan of an earlier reply is shown as such, never as the running one's.
    const reply = (step: string) => ({ role: 'gemini' as const, tools: [p(step)] });
    expect(planState([reply('a')], [], false)).toEqual({ plan: [expect.objectContaining({ step: 'a' })], earlier: false, ended: true });
    expect(planState([reply('a'), { role: 'user', text: 'go on' }, { role: 'gemini', tools: [] }], [], false)!.earlier).toBe(true);
    expect(planState([reply('a')], [], true)!.earlier).toBe(true);
    expect(planState([reply('a')], [p('b')], true)).toEqual({ plan: [expect.objectContaining({ step: 'b' })], earlier: false, ended: false });
  });
});

describe('reply label', () => {
  it('splits the saved label into model and mode', () => {
    expect(replyMeta('4 Neon High · Ask first')).toEqual({ model: '4 Neon High', perm: 'ask' });
    expect(replyMeta('Plan')).toEqual({ model: '', perm: 'plan' });
    expect(replyMeta('Pro, extended thinking')).toEqual({ model: 'Pro, extended thinking', perm: null });
  });
});

describe('model picker', () => {
  const modes: Modes = { modes: [
    { label: 'Fast', on: false, levels: [] },
    { label: 'Pro', on: true, levels: [{ label: 'Standard', on: true }, { label: 'Extended', on: false }] },
  ] };
  it('uses Gemini\'s current choice until the user picks', () => {
    expect(sendChoice(modes, {})).toEqual({ mode: 'Pro', level: 'Standard' });
    expect(sendChoice(modes, { level: 'Extended' })).toEqual({ mode: 'Pro', level: 'Extended' });
  });
  it('ignores a level the chosen model does not have', () => {
    expect(selectedLevel(modes, { mode: 'Fast', level: 'Extended' })).toBe(null);
  });
  it('sends the saved choice as is before the list loads', () => {
    expect(sendChoice(null, { mode: 'Pro' })).toEqual({ mode: 'Pro', level: null });
    expect(sendChoice(null, {})).toEqual({ mode: null, level: null });
  });
});

describe('composer', () => {
  const k = (ctrl: boolean, shift: boolean, alt = false) => ({ ctrl, shift, alt });
  it('sends with Enter when on, with Ctrl+Enter always, never with Shift or Alt', () => {
    expect(enterSends(k(false, false), true)).toBe(true);
    expect(enterSends(k(false, false), false)).toBe(false);
    expect(enterSends(k(true, false), true)).toBe(true);
    expect(enterSends(k(true, false), false)).toBe(true);
    expect(enterSends(k(false, true), true)).toBe(false);
    expect(enterSends(k(false, false, true), true)).toBe(false);
  });
});

describe('sidebar', () => {
  it('shows a short age', () => {
    const now = Date.UTC(2026, 11, 1, 12);
    expect(age(now - 20_000, now)).toBe('now');
    expect(age(now - 5 * 60_000, now)).toBe('5m');
    expect(age(now - 3 * 3_600_000, now)).toBe('3h');
    expect(age(now - 2 * 86_400_000, now)).toBe('2d');
    expect(age(now - 20 * 86_400_000, now)).toBe('2w');
  });
  it('matches every word of a search in the title', () => {
    const c = { id: '1', project: 'p', title: 'Fix the Date parser', updated: 0 };
    expect(matchesSearch(c, 'date fix')).toBe(true);
    expect(matchesSearch(c, 'date bug')).toBe(false);
  });
});

describe('attachments', () => {
  it('shows sizes and kinds as people read them', () => {
    expect(fileSize(820)).toBe('820 bytes');
    expect(fileSize(182 * 1024)).toBe('182 KB');
    expect(fileSize(3.4 * 1024 * 1024)).toBe('3.4 MB');
    expect(fileSize(1.2 * 1024 ** 3)).toBe('1.2 GB');
    expect(fileKind('invoice-2026-11.pdf')).toBe('PDF');
    expect(fileKind('Makefile')).toBe('File');
  });
  it('attaches pasted files only when no text came with them', () => {
    expect(pasteAttaches(['Files'], 1)).toBe(true);
    expect(pasteAttaches(['text/plain', 'text/html', 'Files'], 1)).toBe(false);
    expect(pasteAttaches(['text/plain'], 0)).toBe(false);
  });
});

describe('work fold and panel', () => {
  const t = (name: string, args: Record<string, unknown> = {}, ok = true, summary?: string) => ({ name, args, ok, summary });
  it('says in the folded line what a reply ran, and what failed or was denied', () => {
    const reads = [t('read_file', { path: 'a.ts' }), t('read_file', { path: 'b.ts' })];
    // What it changed stands in the receipt under the reply; the line says how much was done and what went wrong.
    expect(workBrief([...reads, t('edit_file', { path: 's.ts' }), t('exec_command', { cmd: 'npm test' })], true)).toBe('4 steps, ran 1 command');
    expect(workBrief([t('exec_command', {}, false), t('start_agent')], false)).toBe('Started 1 subagent, 1 failed');
    expect(workBrief(reads, true)).toBe('2 steps');
    expect(workBrief(reads, false)).toBe('');
    expect(workBrief([], true)).toBe('');
    // A call the user's Stop kept from running, or that they denied, did not fail.
    expect(workBrief([t('exec_command', { cmd: 'ping' }, false, 'The user stopped this reply, so this call was not run')], true)).toBe('1 step');
    expect(workBrief([t('write_file', {}, false, 'Denied by the user'), t('read_file', {}, false, 'No such file')], true)).toBe('2 steps, 1 failed, 1 denied by you');
  });
  it('names looks and screenshots by what happened', () => {
    expect([stepVerb(t('view_media', { path: 'shot.png', attach: true })), stepArg(t('view_media', { path: 'shot.png' }))]).toEqual(['Asked to see', 'shot.png']);
    // Without attach, Gemini looked during the reply.
    expect([stepVerb(t('view_media', { path: 'a.png' }, true, 'answered')), stepVerb(t('view_media', { path: 'a.png' }, false))]).toEqual(['Looked at', 'Look at']);
    // A step saved before looks existed queued its file.
    expect(stepVerb(t('view_media', { path: 'a.png' }, true, 'done'))).toBe('Asked to see');
    expect([stepArg(t('screenshot', { window: 'Notepad' })), stepArg(t('screenshot', {}))]).toEqual(['Notepad', 'the screen']);
  });
  it('titles with the time when known, else the steps', () => {
    expect(workTitle([t('read_file')], 108_000)).toBe('Worked for 1m 48s');
    expect(workTitle([t('read_file'), t('read_file')])).toBe('Worked through 2 steps');
  });
  it('adds up each changed file and skips failed or other calls', () => {
    const msgs = [{ role: 'gemini' as const, tools: [t('edit_file', { path: 'a.ts' }, true, '+4 −2'), t('edit_file', { path: 'a.ts' }, true, '+1 −0'), t('edit_file', { path: 'b.ts' }, false, '+9 −9'), t('read_file', { path: 'c.ts' })] }];
    expect(changedFiles(msgs, [t('write_file', { path: 'd.md' }, true, 'created')])).toEqual([{ path: 'a.ts', add: 5, del: 2 }, { path: 'd.md', add: 0, del: 0 }]);
  });
});

describe('picker', () => {
  it('finds the @ or / word at the caret', () => {
    expect(pickerAt('look at @src/ma', 15)).toEqual({ kind: 'file', start: 8, query: 'src/ma' });
    expect(pickerAt('@', 1)).toEqual({ kind: 'file', start: 0, query: '' });
    expect(pickerAt('mail me@example.com', 19)).toBe(null);
    expect(pickerAt('@a.ts done', 10)).toBe(null);
    expect(pickerAt('/rev', 4)).toEqual({ kind: 'cmd', start: 0, query: 'rev' });
    expect(pickerAt('/review the parser', 18)).toBe(null);
    expect(pickerAt('see /rev', 8)).toBe(null);
  });
  it('replaces only the typed word with the pick', () => {
    expect(applyPick('look at @ma and more', { kind: 'file', start: 8, query: 'ma' }, 'src/main.ts')).toEqual({ text: 'look at @src/main.ts and more', caret: 21 });
    expect(applyPick('/re', { kind: 'cmd', start: 0, query: 're' }, 'review')).toEqual({ text: '/review ', caret: 8 });
  });
});

describe('git', () => {
  it('says how the branch stands against its upstream, in words', () => {
    const g = { branch: 'fix/x', upstream: 'origin/fix/x', ahead: 2, behind: 1 };
    expect(gitBranchLine(g)).toEqual({ name: 'fix/x', state: '2 ahead, 1 behind', title: 'fix/x: 2 ahead, 1 behind with origin/fix/x' });
    expect(gitBranchLine({ ...g, ahead: 0, behind: 0 }).state).toBe('up to date');
    expect(gitBranchLine({ branch: 'new', ahead: 0, behind: 0 }).state).toBe('not pushed yet');
    expect(gitBranchLine({ branch: null, head: 'abc1234', ahead: 0, behind: 0 })).toEqual({ name: 'detached at abc1234', state: '', title: 'detached at abc1234' });
  });
});

describe('requests', () => {
  it('splits a numbered plan into steps, keeping a step that spans lines whole', () => {
    expect(planSteps('1. Create `a.txt`.\n2. Reply "done".')).toEqual(['Create `a.txt`.', 'Reply "done".']);
    expect(planSteps('1. Check the list:\n3. not a step\n2. Write')).toEqual(['Check the list:\n3. not a step', 'Write']);
  });
});

describe('context ring', () => {
  it('says token counts the way the ring shows them', () => {
    expect([0, 940, 8_512, 412_345, 999_499, 999_500, 1_048_576, 1_234_567].map(tokenCount))
      .toEqual(['0', '940', '8.5K', '412K', '999K', '1M', '1M', '1.2M']);
  });
});

describe('file paths in replies', () => {
  it('links relative paths with an extension and nothing else', () => {
    expect(['src/commands/export.ts', 'README.md:12', 'a.py:3-6', './a.txt', 'docs\\x.md', 'package.json', '.env.local'].map(filePath))
      .toEqual(['src/commands/export.ts', 'README.md', 'a.py', 'a.txt', 'docs/x.md', 'package.json', null]);
    for (const no of ['--json', 'npm test', '1.5', 'v2.0', '../secret.txt', 'C:\\x\\y.txt', 'https://a.b/c.js', 'invoice-cli export --json'])
      expect(filePath(no), no).toBeNull();
  });
});

describe('check results', () => {
  const base = { id: 'k', name: 'test', program: 'node', args: [] as string[], folder: '.', started_at: 0, ended_at: 1, output_bytes: 0 };
  it('says how a check ended and keeps what an out-of-date one said', () => {
    expect(checkView({ ...base, exit_code: 0, stop_reason: 'exited', state: 'passed' }).word).toBe('Passed');
    expect(checkView({ ...base, exit_code: 2, stop_reason: 'exited', state: 'failed' })).toEqual({ word: 'Failed', tone: 'bad', detail: 'exit code 2' });
    expect(checkView({ ...base, exit_code: null, stop_reason: 'failed_to_start', state: 'failed' }).word).toBe('Did not start');
    expect(checkView({ ...base, exit_code: null, stop_reason: 'timeout', state: 'stopped' }).word).toBe('Timed out');
    expect(checkView({ ...base, exit_code: 0, stop_reason: 'exited', state: 'stale' })).toEqual({ word: 'Out of date', tone: 'stale', detail: 'passed before files changed' });
  });
  it('links relative file locations in output to project paths, and nothing else', () => {
    const links = (line: string, folder = '.') => outputParts(line, folder).filter(p => p.path).map(p => [p.path, p.line]);
    expect(links("src/x.ts(48,19): error TS2345", 'packages/cli')).toEqual([['packages/cli/src/x.ts', 48]]);
    expect(links('  --> src\\main.rs:12:5')).toEqual([['src/main.rs', 12]]);
    expect(links(' FAIL  ./test/a.test.ts:3 and ../b.js:9', 'pkg')).toEqual([['pkg/test/a.test.ts', 3], ['b.js', 9]]);
    expect(links('.github/workflows/ci.yml:12 at f (src/a.test.ts:3:5)')).toEqual([['.github/workflows/ci.yml', 12], ['src/a.test.ts', 3]]);
    for (const none of ['C:\\Users\\dev\\x.ts:4','see https://a.dev/x.js:3', 'at 127.0.0.1:5173', '../../out.js:1', 'Tests  8 passed (8)',
      'node:internal/x.js:10', 'invoice-cli@2.4.0', 'GET registry.npmjs.org:443/react', 'x.ts:0'])
      expect(links(none), none).toEqual([]);
    expect(outputParts('src/x.ts:2', null)).toEqual([{ text: 'src/x.ts:2' }]);
    expect(outputParts('a src/x.ts:2 b', '.').map(p => p.text).join('')).toBe('a src/x.ts:2 b');
  });
  it('links absolute locations inside the project folder, in any case and slash, and nothing outside it', () => {
    const root = 'C:\\Work\\My App';
    const links = (line: string, folder: string | null = '.') => outputParts(line, folder, root).filter(p => p.path).map(p => [p.path, p.line, p.text]);
    expect(links('error at C:\\Work\\My App\\src\\a.ts:12:5 here')).toEqual([['src/a.ts', 12, 'C:\\Work\\My App\\src\\a.ts:12:5']]);
    expect(links('c:/work/my app/lib/b.rs(3,1): warning')).toEqual([['lib/b.rs', 3, 'c:/work/my app/lib/b.rs(3,1)']]);
    expect(links('C:\\Work\\My App\\src\\a.ts:2 and src/c.ts:4', 'pkg')).toEqual([['src/a.ts', 2, 'C:\\Work\\My App\\src\\a.ts:2'], ['pkg/src/c.ts', 4, 'src/c.ts:4']]);
    expect(links('C:\\Work\\My App\\x.ts:7', null), 'absolute paths link even when the folder is outside').toEqual([['x.ts', 7, 'C:\\Work\\My App\\x.ts:7']]);
    for (const none of ['C:\\Work\\My Apple\\x.ts:4', 'D:\\Work\\My App\\x.ts:4', 'C:\\Work\\My App\\x.ts', 'X:\\C:\\Work\\My App\\x.ts:2'])
      expect(links(none), none).toEqual([]);
    const line = 'at C:\\Work\\My App\\src\\a.ts:12 ok';
    expect(outputParts(line, '.', root).map(p => p.text).join('')).toBe(line);
  });
});

describe('command time limits', () => {
  const base = { id: 1, command: 'npm test', folder: 'C:\p', started_at: 0, ended_at: null, exit_code: null, stopped: false, output_bytes: 0, expires_at: null, stop_reason: null } as const;
  it('names when a running command stops by itself, and nothing for one kept running', () => {
    expect(commandLimit({ ...base, expires_at: new Date(2026, 11, 5, 14, 32).getTime() })).toMatch(/^Stops by itself at (14|0?2).32.* if it is still running.$/);
    expect(commandLimit(base)).toBeNull();
  });
  it('says why a command stopped and calls a limit a time-out', () => {
    const limited = { ...base, ended_at: 5, stopped: true, stop_reason: 'turn_end_limit' as const };
    expect(commandLimit(limited)).toBe("It stopped by itself 10 minutes after Gemini's reply ended.");
    expect(commandState(limited).word).toBe('Timed out');
    expect(commandState({ ...limited, stop_reason: 'user' }).word).toBe('Stopped');
  });
});

describe('find in chat', () => {
  it('reads a fold as shown: styled pieces join, markup and data keys do not count', () => {
    const work = [{ blocks: [{ t: 'p' as const, c: [{ s: 'Run the ' }, { s: 'build', b: true }, { s: ' first', code: true }] }] }, { tool: 0 }];
    const text = foldText([{ name: 'read_file', args: { path: 'src/App.tsx' }, ok: true }], work);
    expect(text).toContain('run the build first');
    expect(text).toContain('src/app.tsx');
    expect(text).toContain('done');
    // The old JSON form matched these in every fold with text between steps.
    for (const key of ['blocks', 'code', 'tool', 'true']) expect(text).not.toContain(key);
    expect(findQuery('  Build ')).toBe('build');
    expect(findQuery(null)).toBe('');
  });

  it('formats inline generated image blocks and distinguishes stale usage', () => {
    expect(blocksMarkdown([
      { t: 'p', c: [{ s: 'Here:' }] },
      { t: 'img', id: 'chat1/abc', alt: 'Generated image' },
    ])).toBe('Here:\n\n[Generated image]');
    expect(blocksMarkdown([{ t: 'p', c: [{ s: 'Guard (', b: true }, { s: 'a.js:5', code: true, b: true }, { s: '):', b: true }, { s: ' text' }] }]))
      .toBe('**Guard (`a.js:5`):** text');
    expect(hasUsage({ stale: true })).toBe(false);
    expect(hasUsage({ current: { used: 42 }, stale: true })).toBe(true);
  });
});

describe('power navigation and command palette helpers', () => {
  const list = [
    { id: 'c1', project: 'p1', title: 'Oldest active', updated: 10 },
    { id: 'c2', project: 'p1', title: 'Newest active', updated: 30 },
    { id: 'c3', project: 'p2', title: 'Pinned chat', updated: 5, pinned: true },
    { id: 'c4', project: 'p2', title: 'Archived chat', updated: 99, archived: true },
  ];

  it('orders active chats pinned-first then newest-first, omitting archived', () => {
    expect(orderedChats(list).map(c => c.id)).toEqual(['c3', 'c2', 'c1']);
  });

  it('cycles chats forward and backward and handles empty or missing current', () => {
    expect(stepChat(list, 'c3', 1)?.id).toBe('c2');
    expect(stepChat(list, 'c1', 1)?.id).toBe('c3');
    expect(stepChat(list, 'c3', -1)?.id).toBe('c1');
    expect(stepChat(list, null, 1)?.id).toBe('c3');
    expect(stepChat(list, null, -1)?.id).toBe('c1');
    expect(stepChat([], 'c1', 1)).toBe(null);
  });

  it('resolves 1-based Ctrl+1..9 slots safely', () => {
    expect(chatAtSlot(list, 1)?.id).toBe('c3');
    expect(chatAtSlot(list, 3)?.id).toBe('c1');
    expect(chatAtSlot(list, 0)).toBe(null);
    expect(chatAtSlot(list, 4)).toBe(null);
  });

  it('cycles waiting chats and returns null when none wait', () => {
    expect(nextWaitingChat([], null)).toBe(null);
    expect(nextWaitingChat(['c2', 'c5'], null)).toBe('c2');
    expect(nextWaitingChat(['c2', 'c5'], 'c2')).toBe('c5');
    expect(nextWaitingChat(['c2', 'c5'], 'c5')).toBe('c2');
    expect(nextWaitingChat(['c2'], 'c2')).toBe('c2');
  });

  it('filters and ranks command palette items by title prefix over metadata', () => {
    const items = [
      { title: 'Open app data folder', subtitle: 'storage', keywords: 'settings' },
      { title: 'Settings: General', subtitle: 'preferences' },
      { title: 'Fix dark mode', subtitle: 'portfolio' },
    ];
    expect(rankPalette(items, '').length).toBe(3);
    expect(rankPalette(items, 'settings').map(i => i.title)).toEqual(['Settings: General', 'Open app data folder']);
    expect(rankPalette(items, 'portfolio fix').map(i => i.title)).toEqual(['Fix dark mode']);
    expect(rankPalette(items, 'nonexistent')).toEqual([]);
  });
});

describe('git hunk staging patch extraction', () => {
  const twoHunkDiff = [
    'diff --git a/src/a.ts b/src/a.ts',
    'index 1111111..2222222 100644',
    '--- a/src/a.ts',
    '+++ b/src/a.ts',
    '@@ -1,3 +1,3 @@',
    '-const a = 1;',
    '+const a = 2;',
    ' const b = 3;',
    ' const c = 4;',
    '@@ -20,2 +20,3 @@ export function run() {',
    '   return true;',
    '+  // extra',
    ' }',
    '\\ No newline at end of file',
    '',
  ].join('\n');

  it('numbers hunks in diffLines and extracts a valid single-hunk patch for each hunk', () => {
    const hunks = diffLines(twoHunkDiff).filter(l => l.hunk != null).map(l => l.hunk);
    expect(hunks).toEqual([0, 1]);

    expect(extractHunkPatch('src/a.ts', twoHunkDiff, 0)).toBe([
      '--- a/src/a.ts',
      '+++ b/src/a.ts',
      '@@ -1,3 +1,3 @@',
      '-const a = 1;',
      '+const a = 2;',
      ' const b = 3;',
      ' const c = 4;',
      '',
    ].join('\n'));

    expect(extractHunkPatch('src/a.ts', twoHunkDiff, 1)).toBe([
      '--- a/src/a.ts',
      '+++ b/src/a.ts',
      '@@ -20,2 +20,3 @@ export function run() {',
      '   return true;',
      '+  // extra',
      ' }',
      '\\ No newline at end of file',
      '',
    ].join('\n'));

    expect(extractHunkPatch('src/a.ts', twoHunkDiff, 2)).toBeNull();
    expect(extractHunkPatch('src/a.ts', twoHunkDiff, -1)).toBeNull();
  });

  it('preserves quoted non-ASCII headers and rejects /dev/null additions and deletions', () => {
    const quoted = '--- "a/caf\\303\\251.txt"\n+++ "b/caf\\303\\251.txt"\n@@ -1 +1 @@\n-old\n+new\n';
    expect(extractHunkPatch('café.txt', quoted, 0)).toBe(quoted);

    const added = '--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\n';
    expect(extractHunkPatch('new.txt', added, 0)).toBeNull();

    const deleted = '--- a/old.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n';
    expect(extractHunkPatch('old.txt', deleted, 0)).toBeNull();
  });
});

describe('context folder tool steps', () => {
  it('labels list_context_folders and annotates read-only context_folder reads', () => {
    expect(stepVerb({ name: 'list_context_folders', ok: true })).toBe('Listed other folders');
    expect(stepVerb({ name: 'list_context_folders', ok: false })).toBe('List other folders');
    expect(stepArg({ name: 'list_context_folders', ok: true, args: {} })).toBe('');
    expect(stepArg({ name: 'list_files', ok: true, args: { context_folder: 'shared-ui' } })).toBe('[shared-ui]');
    expect(stepArg({ name: 'read_file', ok: true, args: { context_folder: 'shared-ui', path: 'src/Button.tsx' } })).toBe('[shared-ui] src/Button.tsx');
    expect(stepArg({ name: 'grep_search', ok: true, args: { context_folder: 'docs', pattern: 'OAuth', dir_path: 'guides' } })).toBe('[docs] OAuth in guides');
  });

  it('formats MCP proxy steps and approval suggestions cleanly', () => {
    expect(stepVerb({ name: 'mcp_list_tools', ok: true })).toBe('Listed MCP tools');
    expect(stepArg({ name: 'mcp_list_tools', ok: true, args: {} })).toBe('configured servers');
    expect(stepVerb({ name: 'mcp_call', ok: true })).toBe('Called MCP tool');
    expect(stepArg({ name: 'mcp_call', ok: true, args: { server: 'github', tool: 'list_issues' } })).toBe('github/list_issues');
    const view = askView({
      id: 42,
      kind: 'call',
      tool: 'mcp_call',
      args: { server: 'github', tool: 'list_issues', arguments: { state: 'open' } },
      suggest_rule: { kind: 'mcp', pattern: 'github/list_issues' },
    });
    expect(view.title).toContain('call an MCP tool');
    expect(view.path).toBe('github/list_issues');
    expect(view.suggestRule?.pattern).toBe('github/list_issues');
  });

  it('says exactly what an Always allow rule covers', () => {
    const rule = (kind: 'command' | 'web_fetch' | 'tool' | 'mcp', pattern: string) => ruleCoverage({ kind, pattern }, false);
    expect(rule('command', 'cargo test')).toContain('cargo test and whatever follows it');
    expect(rule('command', 'cargo test')).toContain('Joined to another command, run through another shell or by its full path, it still asks');
    expect(rule('web_fetch', 'docs.rs')).toContain('Its subdomains and other sites still ask');
    expect(rule('mcp', 'github/list_issues')).toContain('list_issues on the github server, with any input');
    expect(rule('tool', 'write_file')).toContain('create and overwrite any file');
    expect(rule('tool', 'edit_file')).toContain('change any file');
    for (const k of ['command', 'web_fetch', 'tool', 'mcp'] as const) expect(rule(k, 'a/b')).toContain('“Never” rules and Plan mode still win');
  });
});

describe('new chat suggestions', () => {
  const base = { uncommitted: 0, failedCheck: null, noAgents: false, lastChat: null, now: 10_000_000 };
  it('offers general work when the app knows nothing else', () => {
    expect(newChatSuggestions(base).map(s => s.key)).toEqual(['explore', 'bugs']);
  // A chat without a project gets starters for one-off work, never the project's (no folder to explore).
  expect(newChatSuggestions({ ...base, uncommitted: 3, noAgents: true, plain: true }).map(s => s.key)).toEqual(['research', 'image', 'script']);
  });
  it('puts what the project needs first and keeps four at most', () => {
    const all = newChatSuggestions({ ...base, uncommitted: 3, failedCheck: 'test', noAgents: true, lastChat: { id: 'c1', title: 'Fix the parser', updated: 10_000_000 - 7_200_000 } });
    expect(all.map(s => s.key)).toEqual(['review', 'check', 'agents', 'continue']);
    expect(all[0].meta).toBe('3 files');
    expect(all[1].text).toContain('The test check fails');
    expect(all[3]).toMatchObject({ chat: 'c1', label: 'Continue “Fix the parser”' });
    expect(newChatSuggestions({ ...base, uncommitted: 1 })[0].meta).toBe('1 file');
  });
});

describe('keyboard movement', () => {
  it('F6 walks the regions in order and wraps round, both ways', () => {
    expect(nextRegion(4, 0, false)).toBe(1);
    expect(nextRegion(4, 3, false)).toBe(0);
    expect(nextRegion(4, 0, true)).toBe(3);
    expect(nextRegion(4, 2, true)).toBe(1);
  });
  it('F6 from outside every region starts at the first (Shift: the last); no regions, nowhere', () => {
    expect(nextRegion(3, -1, false)).toBe(0);
    expect(nextRegion(3, -1, true)).toBe(2);
    expect(nextRegion(3, 7, false)).toBe(0);
    expect(nextRegion(0, -1, false)).toBe(-1);
  });
  it('arrow keys move between tabs and wrap; Home and End go to the ends', () => {
    expect(tabKey('ArrowRight', 0, 3)).toBe(1);
    expect(tabKey('ArrowRight', 2, 3)).toBe(0);
    expect(tabKey('ArrowLeft', 0, 3)).toBe(2);
    expect(tabKey('Home', 2, 3)).toBe(0);
    expect(tabKey('End', 0, 3)).toBe(2);
  });
  it('other keys, and an empty row, move nowhere', () => {
    expect(tabKey('ArrowDown', 0, 3)).toBeNull();
    expect(tabKey('Enter', 1, 3)).toBeNull();
    expect(tabKey('ArrowRight', 0, 0)).toBeNull();
  });
});

describe('nothing new from Gemini', () => {
  const t0 = 1_000_000;
  it('says nothing for the first 2 minutes of quiet', () => {
    expect(quietFor({ started: t0, heard: t0 + 5_000 }, t0 + 5_000 + 119_999, false, false)).toBeNull();
    expect(quietFor({ started: t0, heard: t0 + 5_000 }, t0 + 5_000 + 120_000, false, false)).toBe(120_000);
  });
  it('counts from the start when Gemini has not done anything yet', () => {
    expect(quietFor({ started: t0, heard: 0 }, t0 + 150_000, false, false)).toBe(150_000);
  });
  it('is not silence while Gemini waits for the user or for a running command', () => {
    expect(quietFor({ started: t0, heard: t0 }, t0 + 600_000, true, false)).toBeNull();
    expect(quietFor({ started: t0, heard: t0 }, t0 + 600_000, false, true)).toBeNull();
  });
  it('says nothing for a reply that has no start time (a subagent shown in the panel)', () => {
    expect(quietFor({ started: 0, heard: 0 }, t0, false, false)).toBeNull();
  });
  it('reads in whole minutes', () => {
    expect(quietText(120_000)).toBe('Nothing new from Gemini for 2 minutes');
    expect(quietText(179_000)).toBe('Nothing new from Gemini for 2 minutes');
    expect(quietText(60_000)).toBe('Nothing new from Gemini for 1 minute');
  });
});

describe('typing on a question or plan card', () => {
  const k = (key: string, mods: Partial<{ ctrlKey: boolean; altKey: boolean; metaKey: boolean; isComposing: boolean }> = {}) =>
    ({ key, ctrlKey: false, altKey: false, metaKey: false, ...mods });
  it('starts an own answer with a typed letter, digit or sign', () => {
    expect(typesText(k('a'))).toBe(true);
    expect(typesText(k('7'))).toBe(true);
    expect(typesText(k('é'))).toBe(true);
  });
  it('leaves Space (ticks a box), named keys and shortcuts alone', () => {
    expect(typesText(k(' '))).toBe(false);
    expect(typesText(k('Enter'))).toBe(false);
    expect(typesText(k('ArrowDown'))).toBe(false);
    expect(typesText(k('c', { ctrlKey: true }))).toBe(false);
    expect(typesText(k('a', { altKey: true }))).toBe(false);
    expect(typesText(k('a', { isComposing: true }))).toBe(false);
  });
  it('moves the typed answer to the composer after any draft, losing neither', () => {
    expect(appendDraft('', '  use the fixture  ')).toBe('use the fixture');
    expect(appendDraft('Also check the CSV\n', 'use the fixture')).toBe('Also check the CSV\n\nuse the fixture');
    expect(appendDraft('keep me', '   ')).toBe('keep me');
  });
});

describe("keeping the reader's place", () => {
  const view = { viewHeight: 600, margin: 16, follow: false };
  it('follows the end while there is no answer text yet (steps only)', () => {
    expect(followScroll({ ...view, scrollHeight: 2000, answerTop: null })).toEqual({ top: 1400, anchor: false });
  });
  it('follows the end while the answer still fits under the top', () => {
    expect(followScroll({ ...view, scrollHeight: 2000, answerTop: 1500 })).toEqual({ top: 1400, anchor: false });
  });
  it("stops with the answer's start in view once the answer is taller than the view", () => {
    expect(followScroll({ ...view, scrollHeight: 2200, answerTop: 1500 })).toEqual({ top: 1484, anchor: true });
  });
  it('follows the end when the user chose to, however long the answer', () => {
    expect(followScroll({ ...view, scrollHeight: 5000, answerTop: 1500, follow: true })).toEqual({ top: 4400, anchor: false });
  });
  it('keeps a short thread at the top and keeps the find bar clear', () => {
    expect(followScroll({ ...view, scrollHeight: 400, answerTop: 100 })).toEqual({ top: 0, anchor: false });
    expect(followScroll({ ...view, margin: 56, scrollHeight: 2200, answerTop: 1500 })).toEqual({ top: 1444, anchor: true });
  });
});

describe('steer markers', () => {
  it("lists each steer with the step whose result carried it, skipping empty ones", () => {
    const tools = [
      { name: 'read_file', ok: true },
      { name: 'edit_file', ok: true, steered: [{ id: 'q1', text: 'Use two spaces' }, { id: 'q2', text: '  ' }] },
      { name: 'exec_command', ok: true, steered: null },
      { name: 'exec_command', ok: false, steered: [{ text: 'Skip the slow tests' }] },
    ];
    expect(steersOf(tools)).toEqual([{ after: 2, text: 'Use two spaces' }, { after: 4, text: 'Skip the slow tests' }]);
    expect(steersOf([])).toEqual([]);
  });
  it('lets find in chat open a fold that holds a steer', () => {
    expect(foldText([{ name: 'read_file', ok: true, steered: [{ text: 'Use Two Spaces' }] }])).toContain('use two spaces');
  });
});

describe('Up recalls the last message', () => {
  const msgs = [
    { role: 'user' as const, text: 'First' },
    { role: 'gemini' as const },
    { role: 'user' as const, text: 'Add a --json flag' },
    { role: 'bang' as const, text: 'git status' },
    { role: 'gemini' as const },
  ];
  it('brings back the last message the user sent, in an empty box', () => {
    expect(recallSent(msgs, '', 1)).toBe('Add a --json flag');
    expect(recallSent(msgs, '  \n', 1)).toBe('Add a --json flag');
  });
  it('never replaces a draft, and does nothing in a chat with no message yet', () => {
    expect(recallSent(msgs, 'half typed', 1)).toBeNull();
    // A command comes back as it was typed, not as the instruction Gemini got.
    expect(recallSent([{ role: 'user', text: `${COMMAND_ASKS.image[1]}a red fox` }], '', 1)).toBe('/imagine a red fox');
    // Up goes on to older ones and Down back to the empty box. A message that was changed is a draft.
    const many = ['One', 'Two', 'Two', 'Three'].map(text => ({ role: 'user', text }) as (typeof msgs)[number]);
    expect([recallSent(many, '', 1), recallSent(many, 'Three', 1), recallSent(many, 'Two', 1), recallSent(many, 'One', 1)]).toEqual(['Three', 'Two', 'One', null]);
    expect([recallSent(many, 'One', -1), recallSent(many, 'Three', -1), recallSent(many, '', -1), recallSent(many, 'Two!', 1)]).toEqual(['Two', '', null, null]);
    expect(recallSent(['Zero', 'One', 'Two', 'One'].map(text => ({ role: 'user' as const, text })), 'Two', 1)).toBe('Zero');
    expect(recallSent([], '', 1)).toBeNull();
    expect(recallSent([{ role: 'user', files: [{ name: 'a.png', size: 1 }] }], '', 1)).toBeNull();
  });
});

describe('Ctrl+Z for app actions', () => {
  it('leaves Ctrl+Z to text fields and answers it everywhere else', () => {
    expect(isTextEntry({ tagName: 'TEXTAREA' })).toBe(true);
    expect(isTextEntry({ tagName: 'INPUT', type: 'text' })).toBe(true);
    expect(isTextEntry({ tagName: 'INPUT', type: 'search' })).toBe(true);
    expect(isTextEntry({ tagName: 'INPUT' })).toBe(true);
    expect(isTextEntry({ tagName: 'DIV', isContentEditable: true })).toBe(true);
    // Not text: the app's Undo runs.
    expect(isTextEntry({ tagName: 'INPUT', type: 'checkbox' })).toBe(false);
    expect(isTextEntry({ tagName: 'BUTTON' })).toBe(false);
    expect(isTextEntry({ tagName: 'BODY' })).toBe(false);
    expect(isTextEntry(null)).toBe(false);
  });
});

describe('shortcut search', () => {
  const rows: [string, string][] = [['Ctrl K', 'Command palette (chats and actions)'], ['Ctrl F', 'Find in this chat'], ['Ctrl Tab', 'Next chat (Shift for previous)']];
  it('finds a row by what it does, every word', () => {
    expect(keyRowsFor(rows, 'find').map(r => r[0])).toEqual(['Ctrl F']);
    expect(keyRowsFor(rows, 'next chat').map(r => r[0])).toEqual(['Ctrl Tab']);
    expect(keyRowsFor(rows, 'CHAT')).toHaveLength(3);
  });
  it('finds a row by its keys, with spaces or plus signs', () => {
    expect(keyRowsFor(rows, 'ctrl+k').map(r => r[0])).toEqual(['Ctrl K']);
    expect(keyRowsFor(rows, 'Ctrl  F').map(r => r[0])).toEqual(['Ctrl F']);
  });
  it('keeps every row for an empty search and none for a miss', () => {
    expect(keyRowsFor(rows, '  ')).toHaveLength(3);
    expect(keyRowsFor(rows, 'zzz')).toEqual([]);
    expect(keyRowsFor(rows, '+')).toHaveLength(0);
  });
});

describe('number keys in menus', () => {
  const k = (key: string, mods: Partial<{ ctrlKey: boolean; altKey: boolean; metaKey: boolean; shiftKey: boolean }> = {}) =>
    ({ key, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, ...mods });
  it('picks rows 1 to 9 with a bare number key', () => {
    expect(menuNumber(k('1'))).toBe(1);
    expect(menuNumber(k('9'))).toBe(9);
  });
  it('ignores 0, letters and numbers with a modifier', () => {
    expect(menuNumber(k('0'))).toBeNull();
    expect(menuNumber(k('a'))).toBeNull();
    expect(menuNumber(k('10'))).toBeNull();
    expect(menuNumber(k('2', { ctrlKey: true }))).toBeNull();
    expect(menuNumber(k('2', { shiftKey: true }))).toBeNull();
  });
});

describe('several chats at once', () => {
  const shown = ['a', 'b', 'c', 'd'];
  it('Ctrl-click adds and removes, keeping the open chat with the first pick', () => {
    expect(togglePick([], 'c', 'a', shown)).toEqual(['a', 'c']);
    expect(togglePick(['a', 'c'], 'd', 'a', shown)).toEqual(['a', 'c', 'd']);
    expect(togglePick(['a', 'c'], 'c', 'a', shown)).toEqual(['a']);
    // The open chat itself, or one not in the sidebar (archived and folded), is not added by itself.
    expect(togglePick([], 'a', 'a', shown)).toEqual(['a']);
    expect(togglePick([], 'b', 'zz', shown)).toEqual(['b']);
    expect(togglePick([], 'b', null, shown)).toEqual(['b']);
  });
  it('Shift-click picks the run from the last click, either way', () => {
    expect(pickRange(shown, 'b', 'd')).toEqual(['b', 'c', 'd']);
    expect(pickRange(shown, 'd', 'a')).toEqual(['a', 'b', 'c', 'd']);
    expect(pickRange(shown, null, 'c')).toEqual(['c']);
    expect(pickRange(shown, 'gone', 'c')).toEqual(['c']);
    expect(pickRange(shown, 'a', 'gone')).toEqual([]);
  });
  const chat = (id: string, more: Record<string, unknown> = {}) => ({ id, project: 'p1', title: id, updated: 0, ...more });
  it('Archive acts on the open ones, and restores when every pick is archived', () => {
    const chats = [chat('a'), chat('b', { archived: true }), chat('c')];
    expect(bulkPlan(chats, ['a', 'b', 'c'], [], 'archive')).toEqual({ restore: false, ids: ['a', 'c'], left: 0 });
    expect(bulkPlan(chats, ['b'], [], 'archive')).toEqual({ restore: true, ids: ['b'], left: 0 });
    expect(bulkPlan(chats, ['gone'], [], 'archive')).toEqual({ restore: false, ids: [], left: 0 });
  });
  it('Move leaves a working chat and a worktree chat, and skips one already there', () => {
    const chats = [chat('a'), chat('b'), chat('c', { worktree: { branch: 'x', path: 'y' } }), chat('d', { project: 'p2' })];
    expect(bulkPlan(chats as never, ['a', 'b', 'c', 'd'], ['b'], 'move', 'p2')).toEqual({ restore: false, ids: ['a'], left: 2 });
  });
});

describe('plan line in a narrow window', () => {
  it('names the step Gemini is on, or the next one', () => {
    expect(planLine([{ step: 'Read', status: 'completed' }, { step: 'Write tests\nfor export', status: 'in_progress' }, { step: 'Run', status: 'pending' }])).toBe('Step 2 of 3: Write tests');
    expect(planLine([{ step: 'Read', status: 'completed' }, { step: 'Run', status: 'pending' }])).toBe('Step 2 of 2: Run');
  });
  it('shows nothing without a plan or once every step is done', () => {
    expect(planLine(null)).toBeNull();
    expect(planLine([])).toBeNull();
    expect(planLine([{ step: 'Read', status: 'completed' }])).toBeNull();
  });
});

describe('interrupted chats at start-up', () => {
  const c = (id: string, updated: number, more: Partial<ChatSummary> = {}): ChatSummary => ({ id, project: 'p', title: id, updated, ...more });
  it('lists only the chats the core found cut off, newest first, never archived ones', () => {
    const list = interruptedChats([c('a', 1, { interrupted: true }), c('b', 3), c('c', 5, { interrupted: true }), c('d', 9, { interrupted: true, archived: true })]);
    expect(list.map(x => x.id)).toEqual(['c', 'a']);
    expect(interruptedChats([c('a', 1), c('b', 2, { interrupted: false })])).toEqual([]);
  });
  it('says how many in plain words', () => {
    expect(interruptedHeading(1)).toBe('A chat stopped when the app closed');
    expect(interruptedHeading(3)).toBe('3 chats stopped when the app closed');
  });
});

describe('storage page', () => {
  it('lists the parts that hold anything, largest first', () => {
    const rows = storageRows({ total: 1000, partial: false, leftovers: 0, parts: [
      { id: 'chats', bytes: 250, files: 3 }, { id: 'browser', bytes: 700, files: 9 }, { id: 'undo', bytes: 0, files: 0 }, { id: 'other', bytes: 50, files: 1 }] });
    expect(rows.map(r => r.id)).toEqual(['browser', 'chats', 'other']);
    expect(rows[0].label).toBe('Google sign-in and browser data');
    expect(storageRows({ total: 0, partial: false, leftovers: 0, parts: [{ id: 'chats', bytes: 0, files: 0 }] })).toEqual([]);
  });
});

describe('messages held at the usage limit', () => {
  it('says when they go, with the day when it is not today', () => {
    const now = new Date(2026, 11, 11, 15, 5).getTime();
    expect(heldText(new Date(2026, 11, 11, 18, 40).getTime(), now)).toBe('Sends at 18:40, when the usage limit resets');
    expect(heldText(new Date(2026, 11, 12, 9, 3).getTime(), now)).toBe('Sends tomorrow at 09:03, when the usage limit resets');
    expect(heldText(new Date(2026, 11, 15, 7, 0).getTime(), now)).toMatch(/^Sends \S+ at 07:00, when the usage limit resets$/);
  });
});

describe('queueMove', () => {
  const q = (chat: string, id: string) => ({ chat, id });
  // Send order across chats: A1, B1, A2, C1.
  const items = [q('a', 'A1'), q('b', 'B1'), q('a', 'A2'), q('c', 'C1')];
  it('moves one place in the send order across chats (Up next)', () => {
    expect(queueMove(items, q('a', 'A2'), -1)).toEqual(q('b', 'B1'));
    expect(queueMove(items, q('a', 'A1'), 1)).toEqual(q('a', 'A2')); // down: before the one after next
    expect(queueMove(items, q('a', 'A2'), 1)).toBeNull();
    expect(queueMove(items, q('a', 'A1'), -1)).toBeUndefined();
    expect(queueMove(items, q('c', 'C1'), 1)).toBeUndefined();
    expect(queueMove(items, q('a', 'gone'), 1)).toBeUndefined();
  });
  it('in the chat\'s own list, passes its own messages only', () => {
    expect(queueMove(items, q('a', 'A2'), -1, true)).toEqual(q('a', 'A1'));
    expect(queueMove(items, q('a', 'A1'), 1, true)).toEqual(q('c', 'C1')); // just after A2, so still before C1
    expect(queueMove(items, q('a', 'A2'), 1, true)).toBeUndefined();
    expect(queueMove(items, q('b', 'B1'), -1, true)).toBeUndefined();
  });
});

describe('typeErrors', () => {
  it('reads the errors an edit brought from what Gemini was told, and nothing else', () => {
    const t = (type_errors?: string) => ({ name: 'edit_file', ok: true, type_errors }) as ToolEvent;
    expect(typeErrors(t())).toBeNull();
    expect(typeErrors(t('TypeScript: no errors left in this file.'))).toBeNull();
    expect(typeErrors(t("TypeScript finds 1 new error after this edit. Fix it, unless one of your next edits does.\nsrc/a.ts:2 It finds 3 new errors here. (7)\n2 older errors are still in this file."))).toEqual({ count: 1, lines: ['src/a.ts:2 It finds 3 new errors here. (7)'] });
    const many = 'TypeScript finds 12 new errors after this edit. Fix them, unless one of your next edits does.\na.ts:1 x\nand 11 more';
    expect(typeErrors(t(`${many}\nPython finds 2 new errors after this edit. Fix them, unless one of your next edits does.\nb.py:1 y\nb.py:2 z`))).toEqual({ count: 14, lines: ['a.ts:1 x', 'and 11 more', 'b.py:1 y', 'b.py:2 z'] });
  });
});

describe('joinable', () => {
  const q = (id: string, over: object = {}) => ({ id, text: id, kind: 'message' as const, config: { mode: 'High', level: null, permission: 'auto' as const }, ...over }) as Queued;
  it('counts the messages in a row that can go as one', () => {
    expect(joinable([])).toBe(0);
    expect(joinable([q('a')])).toBe(0);
    expect(joinable([q('a'), q('b'), q('c')])).toBe(3);
    expect(joinable([q('a', { kind: 'media' }), q('b'), q('c'), q('d', { config: { mode: 'High', level: null, permission: 'plan' } })])).toBe(2);
    expect(joinable([q('a'), q('b', { background: { wake: [] } }), q('c')])).toBe(0);
    expect(joinable([q('a', { account: '1' }), q('b', { account: '2' })])).toBe(0);
  });
});

describe('typedText', () => {
  it('shows the command a user typed, not the instruction Gemini got, and leaves other text alone', () => {
    for (const [command, ask] of Object.values(COMMAND_ASKS)) expect(typedText(`${ask}an orange planet`)).toBe(`/${command} an orange planet`);
    expect(typedText('Generate an image of a cat')).toBe('Generate an image of a cat');
    expect(typedText('/imagine a cat')).toBe('/imagine a cat');
  });
});

describe('reply formatting (2026-12-20)', () => {
  it('keeps only the alignment, padding and colour of a formula', () => {
    expect(mathStyle('text-align: right;justify-items: end;padding-right: 0;')).toEqual({ textAlign: 'right', justifyItems: 'end', paddingRight: '0' });
    expect(mathStyle('color:#FF0000;background:url(https://x)')).toEqual({ color: '#FF0000' });
    expect(mathStyle('color: expression(alert(1))')).toBeUndefined();
    expect(mathStyle('position: fixed; top: 0')).toBeUndefined();
  });

  it('copies list numbers, table alignment, cell formatting, struck text and quotes as Markdown', () => {
    expect(blocksMarkdown([{ t: 'ol', start: 3, items: [[{ s: 'c' }], [{ s: 'd' }]] }])).toBe('3. c\n4. d');
    expect(blocksMarkdown([{ t: 'table', rows: [['n', 'x'], ['1', 'a\nb']], align: ['right', null],
      cells: [[[{ s: 'n' }], [{ s: 'x' }]], [[{ s: '1' }], [{ s: 'a', b: true }, { s: '\n', br: true }, { s: 'b' }]]] }]))
      .toBe('| n | x |\n| --: | --- |\n| 1 | **a**  <br>b |');
    expect(blocksMarkdown([{ t: 'p', c: [{ s: 'old', del: true }, { s: ' new' }] }])).toBe('~~old~~ new');
    expect(blocksMarkdown([{ t: 'quote', c: [], blocks: [{ t: 'p', c: [{ s: 'one' }] }, { t: 'p', c: [{ s: 'two' }] }] }])).toBe('> one\n>\n> two');
  });
});

describe('deep research plan (2026-12-20)', () => {
  const t = (text: string, subs: string[] = []) => ({ text, subs });
  it('reads a title and numbered steps however Gemini lays them out', () => {
    expect(researchPlan('Comparing SQLite crates\n(1) Find the current versions.\n(2) Compare async support\nand migrations.\n'))
      .toEqual({ title: 'Comparing SQLite crates', steps: [t('Find the current versions.'), t('Compare async support and migrations.')] });
    expect(researchPlan('(1) One. (2) Two. (3) Three.')).toEqual({ title: '', steps: [t('One.'), t('Two.'), t('Three.')] });
    expect(researchPlan('Title\n1. First\n2. Second')).toEqual({ title: 'Title', steps: [t('First'), t('Second')] });
    expect(researchPlan('Look at A\nThen at B')).toEqual({ title: 'Look at A', steps: [t('Then at B')] });
    expect(researchPlan('Only one line')).toEqual({ title: '', steps: [t('Only one line')] });
  });
  it('keeps lettered sub-steps under their step (the live plan of 2026-12-20)', () => {
    const live = 'Rust LaTeX Renderer Comparison\n(1) Read the uploaded `notes.md`.\n(2) Gather release status:\n   (a) latest published version\n   (b) exact current SPDX licenses\n(3) Compare coverage.';
    expect(researchPlan(live)).toEqual({ title: 'Rust LaTeX Renderer Comparison', steps: [
      t('Read the uploaded `notes.md`.'), t('Gather release status:', ['latest published version', 'exact current SPDX licenses']), t('Compare coverage.'),
    ] });
  });
});

describe('plainPath', () => {
  it('drops the verbatim prefix for display', () => {
    expect(plainPath('\\\\?\\C:\\Users\\dev\\wt')).toBe('C:\\Users\\dev\\wt');
    expect(plainPath('\\\\?\\UNC\\host\\share\\x')).toBe('\\\\host\\share\\x');
    expect(plainPath('C:\\plain')).toBe('C:\\plain');
  });
});

describe('mdLink (Copy reply with its Sources)', () => {
  it('keeps a page title with brackets and an address with brackets or spaces one link', () => {
    expect(mdLink('Rust [book] \\ guide', 'https://en.wikipedia.org/wiki/Rust_(programming language)'))
      .toBe('[Rust \\[book\\] \\\\ guide](https://en.wikipedia.org/wiki/Rust_%28programming%20language%29)');
    expect(mdLink('Plain', 'https://example.com/a?b=1')).toBe('[Plain](https://example.com/a?b=1)');
  });
});

describe('a suggestion of a new chat', () => {
  const all = ['/deepresearch ', '/imagine ', 'Write a small script that '];
  it('fills an empty box, and gives way to another one while untouched', () => {
    expect(withSuggestion('', all[2], all)).toBe('Write a small script that ');
    expect(withSuggestion('Write a small script that', all[1], all)).toBe('/imagine ');
  });
  it('never replaces what the user typed', () => {
    expect(withSuggestion('a red fox', all[1], all)).toBe('/imagine a red fox');
    expect(withSuggestion('/imagine a red fox', all[0], all)).toBe('/deepresearch a red fox');
    expect(withSuggestion('Half a thought\n', all[2], all)).toBe('Half a thought\n\nWrite a small script that ');
    expect(withSuggestion('Half a thought\n\nWrite a small script that ', all[2], all)).toBe('Half a thought\n\nWrite a small script that ');
  });
});

describe('share', () => {
  it('keeps what did not change and takes the rest', () => {
    const prev = { a: [{ s: 'x' }, { s: 'y' }], b: { c: null } };
    expect(share(prev, structuredClone(prev))).toBe(prev);
    const next = share(prev, { a: [{ s: 'x' }, { s: 'y!' }, { s: 'z' }], b: { c: null } });
    expect(next).toEqual({ a: [{ s: 'x' }, { s: 'y!' }, { s: 'z' }], b: { c: null } });
    expect(next.a[0]).toBe(prev.a[0]);
    expect(next.b).toBe(prev.b);
  });
  it('sees a part that went, came or changed its kind', () => {
    expect(share([1, 2], [1])).toEqual([1]);
    expect(share({ s: 'x', b: true }, { s: 'x' })).toEqual({ s: 'x' });
    expect(share({ s: 'x', b: undefined }, { s: 'x', i: undefined })).toEqual({ s: 'x', i: undefined });
    expect(share([], {})).toEqual({});
    expect(share(null, [1])).toEqual([1]);
    expect(share([1], null)).toBeNull();
  });
});

describe('failureText', () => {
  it('names the button beside it, in each way a text can name one', () => {
    for (const [said, on, older] of [
      ['It dropped. Check your line, then press Try again.', 'It dropped. Check your line, then press Continue.', 'It dropped. Check your line.'],
      ["Gemini's server had a problem (error 500). Press Try again in a moment.", "Gemini's server had a problem (error 500). Press Continue in a moment.", "Gemini's server had a problem (error 500)."],
      ['Try again. If it stays, sign in there.', 'Press Continue. If it stays, sign in there.', 'If it stays, sign in there.'],
      ['That takes about a minute. Then press Try again.', 'That takes about a minute. Then press Continue.', 'That takes about a minute.'],
      ['The reply ended early. Press Continue.', 'The reply ended early. Press Continue.', 'The reply ended early.'],
      ['Try again.', 'Press Continue.', 'Try again.'],
      ['Something else broke.', 'Something else broke.', 'Something else broke.'],
    ]) {
      expect(failureText(said, 'Continue')).toBe(on);
      expect(failureText(said, null)).toBe(older);
    }
    expect(failureText('The reply ended early. Press Continue.', 'Try again')).toBe('The reply ended early. Press Try again.');
    expect(failureText('Try again in a moment.', 'Try again')).toBe('Try again in a moment.');
  });
});

describe('one mark for a chat', () => {
  const chat = (id: string, more: Partial<ChatSummary> = {}) => ({ id, title: id, project: 'p1', updated: 1, ...more }) as ChatSummary;
  const stands = (is: Standing['is'], until?: number) => ({ stands: { a: { is, why: 'Why', until } } });
  const at = (more: Partial<Around> = {}): Around => ({ waiting: [], running: null, open: null, now: 1, ...more });

  it('is the most pressing thing that is so', () => {
    const all = chat('a', { interrupted: true, unread: true });
    expect(chatMark(all, at({ waiting: ['a'], running: 'a', ...stands('paused') }))!.status).toBe('you');
    expect(chatMark(all, at({ running: 'a', step: () => 'Step 2 of 4' }))).toEqual({ status: 'work', says: 'Working', line: 'Step 2 of 4' });
    expect(chatMark(all, at())!.status).toBe('bad');
    expect(chatMark(chat('a', { unread: true }), at())!.status).toBe('new');
    expect(chatMark(chat('a', { unread: true }), at({ open: 'a' }))).toBeNull();
  });

  it('says what the core says of a chat that is not at rest', () => {
    const marks = (['you', 'failed', 'paused', 'works', 'waits'] as const).map(is => chatMark(chat('a'), at(stands(is)))!);
    expect(marks.map(m => m.status)).toEqual(['you', 'bad', 'hold', 'work', 'todo']);
    expect(marks[0]).toMatchObject({ says: 'Why', line: 'Why' });
    const until = new Date(2026, 11, 30, 18, 40).getTime();
    expect(chatMark(chat('a'), at({ ...stands('waits', until), now: until - 60_000 }))!.line).toMatch(/^Why, at .*40/);
    expect(chatMark(chat('b'), at(stands('paused')))).toBeNull();
    // The reply that runs is known here first, but what only the user can settle goes before it.
    expect(chatMark(chat('a'), at({ ...stands('you'), running: 'a' }))!.status).toBe('you');
  });

  it('puts the most pressing chat first, without the open, archived and unreadable ones', () => {
    const list = [chat('a'), chat('b', { unread: true }), chat('c', { interrupted: true }), chat('d', { interrupted: true, archived: true }), chat('e', { unread_file: 'damaged' }), chat('f', { interrupted: true })];
    expect(otherChats(list, at({ open: 'f', ...stands('paused') })).map(o => [o.chat.id, o.status])).toEqual([['c', 'bad'], ['a', 'hold'], ['b', 'new']]);
  });
});

it('says what a message told Gemini had changed', () => {
  expect(noticedText([{ name: 'a.ts', how: 'changed' }, { name: 'b.ts', how: 'undone' }, { name: 'c.ts', how: 'gone' }, { name: 'Project memory', how: 'context' }]))
    .toBe('Gemini was told what changed: a.ts, b.ts (undone), c.ts (gone), Project memory');
  const many = Array.from({ length: 7 }, (_, n) => ({ name: `f${n}.ts`, how: 'changed' as const }));
  expect(noticedText(many)).toBe('Gemini was told what changed: f0.ts, f1.ts, f2.ts, f3.ts, 3 more');
  expect(noticedText(many.slice(0, 5))).toContain('f4.ts');
});

describe('edit_many_files, delete_file and move_file', () => {
  it('formats verbs, args, ask previews, rule copy and per-file diffs/receipts', () => {
    const multiDiff = [
      '--- a/src/a.ts', '+++ b/src/a.ts', '@@ -1,1 +1,1 @@', '-oldA', '+newA',
      '--- a/src/b.ts', '+++ b/src/b.ts', '@@ -2,1 +2,2 @@', '-oldB', '+newB1', '+newB2',
    ].join('\n');
    const many: ToolEvent = {
      name: 'edit_many_files', ok: true, summary: '+3 −2', detail: multiDiff,
      args: { files: [{ path: 'src/a.ts' }, { path: 'src/b.ts' }] },
    };
    expect(stepVerb(many)).toBe('Edited');
    expect(stepArg(many)).toBe('src/a.ts, src/b.ts');
    expect(stepLines(many).filter(l => l.kind === 'hunk').map(l => l.text)).toEqual(['src/a.ts', 'Line 1', 'src/b.ts', 'Line 2']);

    const del: ToolEvent = { name: 'delete_file', ok: true, args: { path: 'src/old.ts' }, summary: '+0 −4', detail: '--- a/src/old.ts\n+++ b/src/old.ts\n@@ -1,2 +0,0 @@\n-x\n-y' };
    const mv: ToolEvent = { name: 'move_file', ok: true, args: { from: 'src/c.ts', to: 'src/d.ts' }, summary: 'moved to src/d.ts' };
    expect(stepVerb(del)).toBe('Deleted');
    expect(stepVerb(mv)).toBe('Moved');
    expect(stepArg(mv)).toBe('src/c.ts → src/d.ts');

    const msg = { role: 'gemini' as const, tools: [many, del, mv] };
    expect(changedFiles([msg])).toEqual([
      { path: 'src/a.ts', add: 1, del: 1 },
      { path: 'src/b.ts', add: 2, del: 1 },
      { path: 'src/old.ts', add: 0, del: 4 },
      { path: 'src/d.ts', add: 0, del: 0 },
    ]);
    expect(replyDiff(msg, 'src/b.ts')).toContain('+newB2');
    expect(replyDiff(msg, 'src/b.ts')).not.toContain('newA');

    const askMany = askView({ id: 1, kind: 'call', tool: 'edit_many_files', args: {
      files: [{ path: 'src/a.ts', old_string: 'x', new_string: 'y', replace_all: true }],
    } });
    expect(askMany.title).toBe('Allow Gemini to edit files?');
    expect(askMany.preview[0]).toEqual({ kind: 'hunk', text: 'src/a.ts (every occurrence)' });
    expect(askMany.notes.join(' ')).toContain('every occurrence');

    const askMove = askView({ id: 2, kind: 'call', tool: 'move_file', args: { from: 'a.ts', to: 'b.ts' } });
    expect(askMove.path).toBe('a.ts → b.ts');
    expect(askMove.notes[0]).toContain('undo');

    const askDel = askView({ id: 3, kind: 'call', tool: 'delete_file', args: { path: 'old.ts' } });
    expect(askDel.path).toBe('old.ts');
    expect(askDel.notes[0]).toContain('undo');

    expect(ruleLabel({ kind: 'tool', pattern: 'edit_many_files' }, false)).toBe('Always allow multi-file edits in this project');
    expect(ruleCoverage({ kind: 'tool', pattern: 'delete_file' }, false)).toContain('delete any file');
    expect(ruleCoverage({ kind: 'tool', pattern: 'move_file' }, false)).toContain('move or rename any file');
  });
});

describe('a script and its calls', () => {
  const call = (name: string, args: Record<string, unknown>, more: Partial<ToolEvent> = {}): ToolEvent => ({ name, args, ok: true, summary: 'done', script: 'r', ...more });
  const search = call('grep_search', { pattern: 'x' }), edit = call('edit_file', { path: 'a.ts' });
  const own = (more: Partial<ToolEvent>): ToolEvent => ({ name: 'run_script', args: { code: 'a\nb', purpose: 'Renames x' }, ok: true, run: 'r', summary: '2 calls', detail: '2', ...more });
  const view = (tools: ToolEvent[], live = false) => scriptView({ steps: tools.flatMap((t, i) => (t.script ? [i] : [])), own: tools.flatMap((t, i) => (t.run ? [i] : [])) }, tools, live);

  it('says what it does while it runs and what came of it', () => {
    expect(view([search, edit], true)).toMatchObject({ verb: 'Running a script', what: 'Edited a.ts', summary: '2 calls', step: null });
    expect(view([search, edit, own({})])).toMatchObject({ verb: 'Ran a script', what: 'Renames x', summary: '2 calls', bad: false });
    const waited = view([search, own({ summary: 'still running', detail: undefined }), edit, own({ args: { script: 'r' }, detail: 'all' })]);
    expect(waited).toMatchObject({ verb: 'Ran a script', what: 'Renames x', summary: '2 calls' });
    expect(stepLines(waited.step!).map(l => l.text)).toEqual(['a', 'b', 'Result', 'all']);
  });
  it('says how it ended when it did not get to its end', () => {
    const bad = { ...edit, ok: false, summary: 'No match' };
    expect(view([search, bad, own({})]).summary).toBe('2 calls, 1 failed');
    const failed = view([search, bad, own({ ok: false, summary: 'failed', detail: 'line 2\nThe user denied this call.' })]);
    expect(failed).toMatchObject({ verb: 'Script', bad: true, summary: '2 calls, then an error' });
    expect(stepLines(failed.step!).slice(-2).map(l => l.text)).toEqual(['line 2', 'You denied this call.']);
    expect(view([search]).summary).toBe('1 call, then stopped');
  });
});
