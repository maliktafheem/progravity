// A stand-in for the Rust core, used only by `npm run dev` outside the app (never in a build), to
// render every state for design review: ?s=welcome|new|chat|live|ask|question|plan|queue|settings[&section=…]&theme=light|dark
// ?harness=running|paused|failed|done|result|start: a Harness² run in the panel, its result, or the start dialog (&data=worst: long paths).
import type { Aside, AppState, Standing, AgentInfo, Bridge, FileShown, Chat, ChatSummary, CheckResult, CoreSettings, OpenAsk, HarnessRun, HooksConfigView, Input, Modes, PermissionRulesSnapshot, ProjectAction, PromptInfo, Queued, ToolEvent, BinEntry, FoundMessage, FoundMessages, ImportCheck, ImportChoices, Imported, CommandSummary, PrCheck, PrComment, PrWatch, PullLink, PullStanding, Pulls, Wakes } from './tauri';
import { COMMAND_ASKS, joinable, plainText, searchWords, stepArg, typedText } from './logic';

const MIN = 60_000;
const now = Date.now();
const params = new URLSearchParams(location.search);
// The picker's folders, plus any made with New folder in this session (by parent path).
const MOCK_DIRS = ['code', 'Desktop', 'Documents', 'Downloads', 'invoice-cli', 'Pictures', 'Screenshots', 'old projects with a long name'];
const madeDirs: Record<string, string[]> = {};
const scene = params.get('s') ?? 'chat';
// ?data=worst: realistic worst-case data for break-ui reviews (unbreakable names, CJK, emoji, a one-letter
// project, an empty title, deep paths, a long branch and account, 30 more chats). ?data=demo shows the switch only; &bare hides it for screenshots.
const worst = params.get('data') === 'worst';
const pick = <T>(demo: T, bad: T): T => (worst ? bad : demo);
const longFile = 'src/features/notifications/settings/__tests__/Benachrichtigungseinstellungen.migration.integration.test.tsx';
const removedFile = {
  chat: 'c1', reply: 'r1', id: 'removed1', path: pick('src/new.txt', longFile), size: 0,
  sha256: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
  removed_at: Date.now(),
};
// ?removed: a file Undo deleted is already kept (the panel lists it); ?undo=removed: the next Undo deletes one.
let hasRemovedFile = params.has('removed');
const NO_HOOKS: HooksConfigView = { SessionStart: [], UserPromptSubmit: [], PreToolUse: [], PostToolUse: [], PostToolUseFailure: [], Stop: [], SubagentStart: [], SubagentStop: [], Notification: [] };
const trustReview = (name: 'hooks.json' | 'mcp.json') => name === 'hooks.json'
  ? { state: 'new' as const, sha256: 'a1'.repeat(32), text: JSON.stringify({ PreToolUse: [{ matcher: 'write_file|edit_file', command: 'npm run lint --silent', timeout_ms: 10000 }], Stop: [{ command: 'node scripts/notify.mjs' }] }, null, 2) }
  : { state: 'changed' as const, sha256: 'b2'.repeat(32), text: JSON.stringify({ mcpServers: { docs: { command: 'node', args: ['tools/docs-server.mjs'] } } }, null, 2) };

const projects = pick([
  { id: 'p1', name: 'invoice-cli', path: 'C:\\Users\\dev\\code\\invoice-cli',
    // ?folders: two folders beside the project, one of them open for changes
    ...(params.has('folders') ? { context_folders: [{ id: 'cf1', name: 'invoice-web', path: 'C:\\Users\\dev\\code\\invoice-web', write: true }, { id: 'cf2', name: 'design-notes', path: 'C:\\Users\\dev\\Documents\\design-notes' }] } : {}) },
  { id: 'p2', name: 'portfolio-site', path: 'C:\\Users\\dev\\code\\portfolio-site' },
], [
  { id: 'p1', name: 'benachrichtigungseinstellungen-migrationswerkzeug', path: 'C:\\Users\\Aleksandra Wiśniewska-Kowalczyk\\OneDrive - Northwind Industries Holdings\\Documents\\GitHub\\benachrichtigungseinstellungen-migrationswerkzeug' },
  { id: 'p2', name: 'jo', path: 'D:\\jo' },
]);
// ?goal: the chat works toward a goal; &goal=paused|met|spent: it rests; &goal=claim: whether it is met is looked at.
const goalState = params.get('goal') ?? '';
const MOCK_GOAL = {
  objective: pick('The export command has --json, and every test passes', 'bartholomew.fitzgerald@northwind-industries-holdings.example.com gets every invoice exactly once, whatever the queue does, and the migration in src/features/notifications/settings/__tests__/ runs twice without a change'),
  most: 5, used: goalState === 'spent' ? 5 : 2, check: params.has('nocheck') ? null : 'test', state: ['paused', 'met', 'spent'].includes(goalState) ? goalState : 'active', claim: goalState === 'claim',
  why: ({ paused: 'You stopped it.', met: 'The check test passed. All 48 tests pass, and --json prints valid JSON.', spent: 'Used all its replies (5). The check test failed.' } as Record<string, string>)[goalState] ?? '',
  steps: [{ reply: 'r1', said: 'Write the tests for --json.' }, { reply: 'r2', said: 'The new tests pass. The check test failed.' }],
};
// ?main: the first project has a main chat and a goal (&main=empty: nothing said in it yet, and no goal).
if (params.has('main')) Object.assign(projects[0], { main_chat: params.get('main') === 'empty' ? 'c0' : 'c1', ...(params.get('main') !== 'empty' ? { goal: 'Get the shop ready for launch' } : {}) });
// The built-in home of chats without a project (store.rs PLAIN), always there.
const plainProject = { id: 'chats', name: 'Chats', path: 'C:\\Users\\dev\\.progravity\\chats', plain: true };
const chats: ChatSummary[] = [
  { id: 'c1', project: 'p1', title: pick('Add a --json flag to the export command', 'Fix bartholomew.fitzgerald@northwind-industries-holdings.example.com getting duplicate invoices after the Q3 migration'), updated: now - 3 * MIN, waiting: ['question', 'away', 'plan', 'step'].includes(scene) || params.has('list') },
  { id: 'c2', project: 'p1', title: pick('Why does the date parser fail on 29 Feb?', 'Hi'), updated: now - 5 * 60 * MIN, interrupted: params.has('interrupted'), archived: params.has('archived') }, // ?chat=c2&archived: an archived chat, open
  { id: 'c3', project: 'p1', title: pick('Explain the tax rounding rules', '为什么二月二十九日的发票导出会失败'), updated: now - 2 * 24 * 60 * MIN, pinned: params.has('organize') },
  { id: 'c4', project: 'p2', title: pick('Make the gallery load lazily', '<script>alert(1)</script> shows up in the PDF preview'), updated: now - 9 * 24 * 60 * MIN, waiting: params.has('waiting'), interrupted: params.has('interrupted'), unread: params.has('unread') },
  { id: 'c5', project: 'p2', title: pick('Fix the dark mode contrast on buttons', ''), updated: now - 40 * 24 * 60 * MIN },
  { id: 'c6', project: 'chats', title: pick('Best way to store passwords in 2026?', 'Сравнение библиотек для работы с часовыми поясами в Rust, Go и Python с учётом високосных секунд'), updated: now - 20 * MIN },
  ...(worst ? Array.from({ length: 30 }, (_, i) => ({ id: `cw${i}`, project: 'p2', title: `Spike ${i + 1}: 👩🏽‍💻 try the ${['canvas', 'WebGL', 'SVG'][i % 3]} renderer`, updated: now - (60 + i) * 24 * 60 * MIN })) : []),
];

if (params.get('main')) chats.unshift({ id: 'c0', project: 'p1', title: 'Main chat', updated: now });
else if (params.has('main')) chats[0].title = 'Main chat';
// ?app: the open chat is one that T3 Code works in.
if (params.has('app')) chats[0].app = 'T3 Code';

// ?unreadable: the file of c3 is damaged, so the chat is listed and cannot be opened.
if (params.has('unreadable')) Object.assign(chats[2], { unread_file: `The chat "${chats[2].title}" could not be read: its file is damaged, and there is no good copy of it. The file was left as it is: C:\\Users\\Sam\\.progravity\\history\\chats\\Qm7TxPz4LkVa.json` });
const unreadable = (id: string): Promise<never> | undefined => { const why = chats.find(c => c.id === id)?.unread_file; return why ? Promise.reject(why) : undefined; };

// ?modes: each chat in a mode of its own; Auto and Full access are marked in the sidebar.
if (params.has('modes')) (['auto', 'plan', 'ask', 'full_access', 'accept_edits', 'auto'] as const).forEach((permission, i) => { chats[i].permission = permission; });

// The bin (Settings, Storage): chats deleted lately, one from a worktree.
const DAY = 24 * 60 * MIN;
const binEntry = (id: string, title: string, project: string | null, days: number, more: Partial<BinEntry> = {}): BinEntry =>
  ({ id, title, project, deleted_at: now - days * DAY, goes_at: now + (30 - days) * DAY, messages: 12, subagents: 0, bytes: 240_000, subagent: false, ...more });
let binned: BinEntry[] = params.get('bin') === 'empty' ? [] : [
  binEntry('b1', pick('Compare CSV libraries for large files', 'Q3'), pick('invoice-cli', projects[0].name), 0.1, { bytes: 1_900_000, subagents: 2 }),
  binEntry('b2', 'Try the new export format on its own branch', 'portfolio-site', 1.2),
  binEntry('b3', 'Trip plan for Lisbon', null, 12, { bytes: 8_300_000 }),
  binEntry('b4', 'Old notes about the tax rules', pick('invoice-cli', projects[0].name), 29.6),
  ...(params.get('bin') === 'many' ? Array.from({ length: 30 }, (_, i) => binEntry(`bm${i}`, `Find the slow query, part ${i + 1}`, 'portfolio-site', i / 2 + 1, { subagent: true })) : []),
];
const toBin = (c: ChatSummary) => { binned = [binEntry(c.id, c.title, projects.find(p => p.id === c.project)?.name ?? null, 0), ...binned]; };

const plan = (n: number) => ['Read the export command and its tests', 'Add the --json flag and a JSON writer', 'Cover the flag with a test', 'Run the test suite']
  .map((step, i) => ({ step, status: (i < n ? 'completed' : i === n ? 'in_progress' : 'pending') as 'completed' | 'in_progress' | 'pending' }));

const tools: ToolEvent[] = [
  { name: 'update_plan', ok: true, args: { explanation: 'Four steps', plan: plan(0) }, summary: '4 steps' },
  { name: 'list_files', ok: true, args: { path: 'src' }, summary: '14 entries' },
  { name: 'read_file', ok: true, args: { path: 'src/commands/export.ts' }, summary: '182 lines' },
  // &steer: a message typed while Gemini worked, delivered with this step's result.
  { name: 'read_file', ok: true, args: { path: 'test/export.test.ts' }, summary: '64 lines', ...(params.has('steer') ? { steered: [{ id: 'q9', text: 'Pretty-print the JSON with two spaces.' }] } : {}) },
  {
    name: 'edit_file', ok: true, args: { path: pick('src/commands/export.ts', longFile) }, summary: pick('+9 −2', '+1284 −1009'),
    // ?types: the edit brought two type errors
    ...(params.has('types') ? { type_errors: "TypeScript finds 2 new errors after this edit. Fix them, unless one of your next edits does.\nsrc/commands/export.ts:14 Property 'json' does not exist on type 'ExportOptions'. (2339)\nsrc/cli.ts:31 Expected 2 arguments, but got 1. (2554)\n1 older error is still in this file." } : {}),
    detail: '--- a/src/commands/export.ts\n+++ b/src/commands/export.ts\n@@ -41,8 +41,15 @@\n   .option(\'--from <date>\', \'first invoice date\')\n-  .action(async (opts) => {\n-    await writeCsv(await load(opts), process.stdout);\n+  .option(\'--json\', \'write JSON instead of CSV\')\n+  .action(async (opts) => {\n+    const rows = await load(opts);\n+    if (opts.json) {\n+      process.stdout.write(JSON.stringify(rows, null, 2) + \'\\n\');\n+      return;\n+    }\n+    await writeCsv(rows, process.stdout);\n   });\n',
  },
  // ?several: one edit across three files
  ...(params.has('several') ? [{ name: 'edit_file', ok: true, args: { files: [{ path: 'src/format.ts' }, { path: 'src/cli.ts' }, { path: 'src/json.ts' }] }, summary: '+7 −2', files: [
    { path: 'src/format.ts', summary: '+1 −1', detail: '--- src/format.ts\n+++ src/format.ts\n@@ -3,1 +3,1 @@\n-export type Format = \'csv\';\n+export type Format = \'csv\' | \'json\';\n' },
    { path: 'src/cli.ts', summary: '+2 −1', detail: '--- src/cli.ts\n+++ src/cli.ts\n@@ -12,1 +12,2 @@\n-import { toCsv } from \'./csv\';\n+import { toCsv } from \'./csv\';\n+import { toJson } from \'./json\';\n' },
    { path: 'src/json.ts', summary: '+4 −0', created: true, detail: '--- src/json.ts\n+++ src/json.ts\n@@ -0,0 +1,4 @@\n+/** Rows as JSON, one line each. */\n+export function toJson(rows: Row[]): string {\n+  return rows.map(r => JSON.stringify(r)).join(\'\\n\');\n+}\n' },
  ] }] : []),
  { name: 'update_plan', ok: true, args: { plan: plan(2) }, summary: '2 of 4' },
  { name: 'write_file', ok: false, args: { path: 'test/export-json.test.ts' }, summary: 'denied' },
  { name: 'view_media', ok: true, args: { path: 'docs/export-dialog.png', question: 'Which formats does the export dialog offer?' }, summary: 'answered',
    detail: 'The dialog lists three formats: CSV (selected), JSON and PDF.' },
  { name: 'screenshot', ok: true, args: { window: 'invoice-cli preview', question: 'Does the preview show the JSON option?' }, summary: 'answered',
    detail: 'Yes. The format menu is open and shows CSV, JSON and PDF; JSON is highlighted.' },
  { name: 'exec_command', ok: true, args: { cmd: 'npm test -- export' }, summary: 'exit 0', detail: '> invoice-cli@2.3.0 test\n> vitest run export\n\n ✓ test/export.test.ts (6 tests) 41ms\n\n Test Files  1 passed (1)\n      Tests  6 passed (6)\n' },
];

const answer: Chat['messages'][number] = {
  id: 'r1', role: 'gemini', mode: 'Neon High', tools, time: Date.now() - 180_000, done: Date.now() - 77_000,
  blocks: [
    { t: 'p', c: [{ s: 'The export command now takes ' }, { s: '--json', code: true }, { s: '. With the flag it writes the loaded rows as indented JSON and skips the CSV writer; without it nothing changes.' }] },
    { t: 'h', l: 3, c: [{ s: 'What changed' }] },
    { t: 'ul', items: [[{ s: 'src/commands/export.ts', code: true }, { s: ': the new option and an early return for JSON.' }], [{ s: 'You denied the new test file, so the flag has ' }, { s: 'no test yet', b: true }, { s: '. The existing six tests pass.' }]] },
    { t: 'code', lang: 'shell', s: 'invoice-cli export --from 2026-11-01 --json > november.json' },
    { t: 'p', c: [{ s: 'Want me to add the test in ' }, { s: 'test/export.test.ts', code: true }, { s: ' instead of a new file?' }] },
  ],
};

const messages: Record<string, Chat['messages']> = {
  c1: [{ role: 'user', text: pick('Add a --json flag to the export command so I can pipe invoices into other tools. Keep CSV as the default and cover the flag with a test.',
    'Customers get two invoices since the migration, see https://example.com/workspaces/northwind/projects/q3-launch/issues/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f?tab=comments&filter=unresolved') }, answer],
  c2: [{ role: 'user', text: 'Why does the date parser fail on 29 Feb?' }, { id: 'r2', role: 'gemini', blocks: [{ t: 'p', c: [{ s: 'It builds the date from the year of the previous invoice.' }] }] }],
  // Every reply format chat.js extracts: maths, coloured code, a nested list and a table with formatted cells.
  c3: [{ role: 'user', text: 'Explain the tax rounding rules' }, { id: 'r3', role: 'gemini', mode: 'Neon', sources: [
    { url: 'https://en.wikipedia.org/wiki/Rounding', title: 'Rounding', site: 'Wikipedia', quote: 'Round half up: values exactly halfway between two candidates are rounded up.' },
    { url: 'https://taxation-customs.ec.europa.eu/taxation/vat/vat-directive/vat-rates_en', title: 'VAT rates', site: 'European Commission', quote: 'VAT is charged on the total of the invoice, rounded to the nearest cent.' },
  ], searches: 2, searched: [
    { url: 'https://en.wikipedia.org/wiki/Rounding', title: 'Rounding', site: 'Wikipedia' },
    { url: 'https://taxation-customs.ec.europa.eu/taxation/vat/vat-directive/vat-rates_en', title: 'VAT rates', site: 'European Commission' },
    { url: 'https://www.gov.uk/guidance/vat-guide-notice-700', title: 'VAT guide (VAT Notice 700)', site: 'GOV.UK' },
  ], blocks: [
    { t: 'p', c: [{ s: 'Tax is rounded half up to the cent, once per invoice.' }, { s: '', cite: [1, 2] }, { s: ' For an amount ' }, { s: 'a', m: ['math', {}, ['mi', {}, 'a']] }, { s: ' in euros:' }] },
    { t: 'math', s: 'r = \\frac{\\lfloor 100a + 0.5 \\rfloor}{100}', m: ['math', { display: 'block' }, ['mrow', {}, ['mi', {}, 'r'], ['mo', {}, '='],
      ['mfrac', {}, ['mrow', {}, ['mo', {}, '⌊'], ['mn', {}, '100'], ['mi', {}, 'a'], ['mo', {}, '+'], ['mn', {}, '0.5'], ['mo', {}, '⌋']], ['mn', {}, '100']]]] },
    { t: 'ul', items: [[{ s: 'Lines are summed first', b: true }, { s: ', then rounded.' }, { s: '', cite: [2] }], [{ s: 'Credit notes use the same rule.' }]],
      subs: [[{ t: 'ul', items: [[{ s: 'So ' }, { s: '3 × 0.333', code: true }, { s: ' gives 1.00, not 0.99.' }]] }], null] },
    { t: 'table', rows: [['Amount', 'Rounded'], ['0.125', '0.13'], ['2.344', '2.34']],
      cells: [[[{ s: 'Amount' }], [{ s: 'Rounded' }]], [[{ s: '0.125', code: true }], [{ s: '0.13', b: true }]], [[{ s: '2.344', code: true }], [{ s: '2.34', b: true }]]] },
    { t: 'code', lang: 'python', s: 'def round_tax(a):\n    # half up, to the cent\n    return math.floor(a * 100 + 0.5) / 100',
      tok: [{ s: 'def', k: 'keyword' }, { s: ' ' }, { s: 'round_tax', k: 'title' }, { s: '(a):\n    ' }, { s: '# half up, to the cent', k: 'comment' },
        { s: '\n    ' }, { s: 'return', k: 'keyword' }, { s: ' math.floor(a * ' }, { s: '100', k: 'number' }, { s: ' + ' }, { s: '0.5', k: 'number' }, { s: ') / ' }, { s: '100', k: 'number' }] },
  ] }],
};

// A research answer as Gemini writes them (?chat=c3, second reply): maths in $…$ and $$…$$, a numbered list
// that goes on after a formula, aligned equations, a table with bold, italics, <br> and maths in its cells, a quote,
// a task list and struck text. The blocks are src-tauri's own parser output (gemini/blocks.rs) for that Markdown.
messages.c3 = [...messages.c3, { role: 'user', text: 'Review the forecast section and what changed since.' }, { id: 'r3b', role: 'gemini', mode: 'Neon', blocks: [{"c": [{"s": "1. What the method does"}], "l": 2, "t": "h"}, {"c": [{"s": "The solver alternates two steps on the forecast "}, {"m": ["math", {}, ["mi", {}, "x"]], "s": "x"}, {"s": ": a "}, {"b": true, "s": "fitting step"}, {"s": " that solves "}, {"m": ["math", {}, ["mi", {}, "P"], ["mi", {}, "z"], ["mo", {}, "="], ["mi", {}, "q"]], "s": "Pz = q"}, {"s": ", where "}, {"m": ["math", {}, ["mi", {}, "P"], ["mo", {}, "="], ["mfrac", {}, ["mrow", {}, ["msup", {}, ["mi", {}, "H"], ["mi", {}, "T"]], ["mi", {}, "H"]], ["msup", {}, ["mi", {}, "σ"], ["mn", {}, "2"]]], ["mo", {}, "+"], ["mi", {}, "λ"], ["mi", {}, "I"]], "s": "P = \\frac{H^T H}{\\sigma^2} + \\lambda I"}, {"s": ", and a "}, {"b": true, "s": "smoothing step"}, {"s": " "}, {"m": ["math", {}, ["mi", {}, "f"], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "x"], ["mo", {"stretchy": "false"}, ")"]], "s": "f(x)"}, {"s": "."}], "t": "p"}, {"items": [[{"b": true, "s": "Step-size limit:"}, {"s": " The iterations converge only if "}, {"m": ["math", {}, ["mi", {}, "μ"], ["mo", {}, "<"], ["mfrac", {}, ["mn", {}, "2"], ["mrow", {}, ["msub", {}, ["mi", {}, "λ"], ["mrow", {}, ["mspace", {}], ["mi", {}, "max"]]], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "P"], ["mo", {"stretchy": "false"}, ")"]]]], "s": "\\mu < \\frac{2}{\\lambda_{\\max}(P)}"}, {"s": ". With "}, {"m": ["math", {}, ["msup", {}, ["mi", {}, "σ"], ["mn", {}, "2"]], ["mo", {}, "="], ["mn", {}, "4"]], "s": "\\sigma^2 = 4"}, {"s": " and "}, {"m": ["math", {}, ["mi", {}, "λ"], ["mo", {}, "="], ["mn", {}, "0.02"]], "s": "\\lambda = 0.02"}, {"s": ", the bound is:"}]], "t": "ol"}, {"m": ["math", {"display": "block"}, ["msub", {}, ["mi", {}, "μ"], ["mrow", {}, ["mspace", {}], ["mi", {}, "max"]]], ["mo", {}, "="], ["mfrac", {}, ["mn", {}, "2"], ["mn", {}, "0.27"]], ["mo", {}, "≈"], ["mn", {}, "7.41"]], "s": "\\mu_{\\max} = \\frac{2}{0.27} \\approx 7.41", "t": "math"}, {"items": [[{"b": true, "s": "Why runs diverged:"}, {"s": " dropping "}, {"m": ["math", {}, ["msup", {}, ["mi", {}, "σ"], ["mn", {}, "2"]]], "s": "\\sigma^2"}, {"s": " from "}, {"m": ["math", {}, ["mn", {}, "4"]], "s": "4"}, {"s": " to "}, {"m": ["math", {}, ["mn", {}, "3.85"]], "s": "3.85"}, {"s": " lowers the bound below "}, {"m": ["math", {}, ["mi", {}, "μ"], ["mo", {}, "="], ["mn", {}, "7.25"]], "s": "\\mu = 7.25"}, {"s": ", so the run diverges."}], [{"b": true, "s": "A better solver:"}, {"s": " for a pattern that repeats "}, {"m": ["math", {}, ["mi", {}, "H"]], "s": "H"}, {"s": ", solve "}, {"m": ["math", {}, ["mi", {}, "P"], ["mi", {}, "z"], ["mo", {}, "="], ["mi", {}, "q"]], "s": "Pz = q"}, {"s": " in one step with the 2-D FFT, in "}, {"m": ["math", {}, ["mi", {}, "O"], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "N"], ["mspace", {"width": "0.1667em"}], ["mrow", {}, ["mrow", {}, ["mspace", {}], ["mi", {}, "log"]], ["mo", {"lspace": "0.1667em"}, "⁡"], ["mi", {}, "N"]], ["mo", {"stretchy": "false"}, ")"]], "s": "O(N \\log N)"}, {"s": "."}]], "start": 2, "t": "ol"}, {"c": [{"s": "The update is"}], "t": "p"}, {"m": ["math", {"display": "block"}, ["mtable", {"displaystyle": "true", "scriptlevel": "0"}, ["mtr", {}, ["mtd", {"style": "text-align: right;justify-items: end;padding-right: 0;"}, ["msub", {}, ["mi", {}, "z"], ["mi", {}, "k"]]], ["mtd", {"style": "text-align: left;justify-items: start;padding-left: 0;"}, ["mo", {}, "="], ["msub", {}, ["mi", {}, "z"], ["mrow", {}, ["mi", {}, "k"], ["mo", {"lspace": "0", "rspace": "0"}, "−"], ["mn", {}, "1"]]], ["mo", {}, "−"], ["mi", {}, "μ"], ["mspace", {"width": "0.16666667em"}], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "P"], ["msub", {}, ["mi", {}, "z"], ["mrow", {}, ["mi", {}, "k"], ["mo", {"lspace": "0", "rspace": "0"}, "−"], ["mn", {}, "1"]]], ["mo", {}, "−"], ["mi", {}, "q"], ["mo", {"stretchy": "false"}, ")"]]], ["mtr", {}, ["mtd", {"style": "text-align: right;justify-items: end;padding-right: 0;"}, ["msub", {}, ["mi", {}, "x"], ["mrow", {}, ["mi", {}, "k"], ["mo", {"lspace": "0", "rspace": "0"}, "+"], ["mn", {}, "1"]]]], ["mtd", {"style": "text-align: left;justify-items: start;padding-left: 0;"}, ["mo", {}, "="], ["mrow", {}, ["mrow", {}, ["mspace", {}], ["mi", {}, "arg"]], ["mo", {"lspace": "0.1667em"}, "⁡"], ["mrow", {}, ["munder", {}, ["mrow", {}, ["mspace", {}], ["mi", {}, "min"]], ["mi", {}, "x"]], ["mo", {"lspace": "0.1667em"}, "⁡"], ["mfrac", {"displaystyle": "false"}, ["mn", {}, "1"], ["mn", {}, "2"]]]], ["mo", {"lspace": "0", "rspace": "0", "stretchy": "false"}, "‖"], ["mi", {}, "x"], ["mo", {}, "−"], ["msub", {}, ["mi", {}, "z"], ["mi", {}, "k"]], ["msubsup", {}, ["mo", {"lspace": "0", "rspace": "0", "stretchy": "false"}, "‖"], ["mn", {}, "2"], ["mn", {}, "2"]], ["mo", {}, "+"], ["mi", {}, "λ"], ["mspace", {"width": "0.16666667em"}], ["mi", {}, "r"], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "x"], ["mo", {"stretchy": "false"}, ")"]]]]], "s": "\\begin{aligned}\nz_k &= z_{k-1} - \\mu\\,(P z_{k-1} - q) \\\\\nx_{k+1} &= \\arg\\min_x \\tfrac{1}{2}\\|x - z_k\\|_2^2 + \\lambda\\, r(x)\n\\end{aligned}", "t": "math"}, {"t": "hr"}, {"c": [{"s": "What changed since 2021"}], "l": 3, "t": "h"}, {"cells": [[[{"s": "Axis"}], [{"s": "Key work"}], [{"s": "What it means here"}]], [[{"b": true, "s": "Proven limits"}], [{"s": "• "}, {"b": true, "s": "Fixed step"}, {"s": " (Smith et al., "}, {"i": true, "s": "Journal A"}, {"s": " 2021)"}, {"br": true, "s": "\n"}, {"s": "• "}, {"b": true, "s": "Line search"}, {"s": " (Lee et al., "}, {"i": true, "s": "Conference B"}, {"s": " 2022)"}], [{"s": "Defines "}, {"m": ["math", {}, ["msub", {}, ["mi", {}, "D"], ["mi", {}, "σ"]], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "x"], ["mo", {"stretchy": "false"}, ")"], ["mo", {}, "="], ["mi", {}, "x"], ["mo", {}, "−"], ["mo", {}, "∇"], ["msub", {}, ["mi", {}, "g"], ["mi", {}, "σ"]], ["mo", {"stretchy": "false"}, "("], ["mi", {}, "x"], ["mo", {"stretchy": "false"}, ")"]], "s": "D_\\sigma(x) = x - \\nabla g_\\sigma(x)"}, {"s": ", so convergence holds."}]], [[{"b": true, "s": "Learned models"}], [{"s": "• "}, {"b": true, "s": "Model one"}, {"s": " ("}, {"i": true, "s": "Conference C"}, {"s": " 2023)"}, {"br": true, "s": "\n"}, {"s": "• "}, {"b": true, "s": "Model two"}, {"s": " ("}, {"i": true, "s": "Conference B"}, {"s": " 2024)"}], [{"s": "Closer results, but can invent values where nothing was measured by "}, {"m": ["math", {}, ["mi", {}, "H"]], "s": "H"}, {"s": "."}]]], "rows": [["Axis", "Key work", "What it means here"], ["Proven limits", "• RED-PRO (Smith et al., Journal A 2021)\n• Prox-PnP (Lee et al., Conference B 2022)", "Defines D_\\sigma(x) = x - \\nabla g_\\sigma(x), so convergence holds."], ["Learned models", "• DiffPIR (Conference C 2023)\n• RED-diff (Conference B 2024)", "Closer results, but can invent values where nothing was measured by H."]], "t": "table"}, {"c": [{"b": true, "s": "Note:"}, {"s": " report the last round, not the best one; picking the best needs the right answer."}], "t": "quote"}, {"items": [[{"s": "☑ Read the paper"}], [{"s": "☐ Re-run the results table on the standard benchmark"}]], "t": "ul"}, {"c": [{"s": "Run the check with "}, {"code": true, "s": "python eval.py --year 2025"}, {"s": ", then compare against "}, {"del": true, "s": "29.93 %"}, {"s": " "}, {"b": true, "s": "30.00 %"}, {"s": "."}], "t": "p"}] }];

// Deep research (2026-12-20): one finished, then a /deepresearch plan waiting for Start, Change or Cancel.
const researchQuestion = 'What changed in electronic invoicing in Europe since 2021, for a small tool that exports invoices? Compare the formats, the countries that require one and the free validators; for each, what the tool would need.';
messages.c3 = [...messages.c3,
  { role: 'user', text: `${COMMAND_ASKS.research[1]}Tax rounding rules by country since 2022` },
  { id: 'r3c', role: 'gemini', mode: 'Neon', blocks: [{ t: 'p', c: [{ s: 'The research is done: the report is saved with its sources.' }] }],
    tools: [{ name: 'deep_research', args: { question: 'Tax rounding rules by country since 2022', path: 'docs/research/tax-rounding.md' }, ok: true,
      summary: 'Report saved, 41 sources', saved: 'docs/research/tax-rounding.md',
      research: { id: 'rs0', state: 'done', sources: 41, question: 'Tax rounding rules by country since 2022',
        plan: 'Tax rounding rules since 2022\n(1) List the countries that set a rounding rule.\n(2) Compare rounding by line and by total.\n(3) Note what changed and when.' } }] },
  { role: 'user', text: `${COMMAND_ASKS.research[1]}What changed in electronic invoicing since 2021` },
  { id: 'r3d', role: 'gemini', mode: 'Neon', blocks: [{ t: 'p', c: [{ s: 'Gemini drafted a research plan. Start it, or change it first.' }] }],
    tools: [{ name: 'deep_research', args: { question: researchQuestion, path: 'docs/research/e-invoicing-since-2021.md', files: ['formats.pdf'] }, ok: true,
      summary: 'Research plan ready',
      research: { id: 'rs1', state: 'plan', question: researchQuestion, files: ['formats.pdf'], changes: ['also cover credit notes'],
        plan: 'Electronic invoicing in Europe since 2021\n(1) Find the invoice formats in use, such as UBL and Factur-X, and what each one requires.\n(2) Survey the countries that require electronic invoices, with the dates and the kinds of business.\n(3) Look into credit notes and corrections in each format.\n(4) Compare the free validators and what they check.\n(5) Identify the smallest set of fields an export from a small tool would need.' } }] },
];

// A chat that moved to a fresh Gemini conversation (?chat=c2), with text between a reply's steps.
messages.c2 = [
  ...messages.c2,
  { role: 'user', text: 'Now fix it and add a regression test for 29 Feb 2028.',
    handoff: { reason: 'auto', tokens: 402_118, preamble_tokens: 6_240, previous: '/app/0f3c9a1b2d4e5f60',
      preamble: 'You are continuing a coding chat in a fresh conversation. Summary so far:\n- The user asked why the date parser fails on 29 Feb.\n- Cause: parseDate builds the date from the previous invoice year.\n\nFiles read: src/dates.ts, test/dates.test.ts.' } },
  { id: 'r5', role: 'gemini', mode: 'Neon High · Ask first', tools: [tools[2], tools[4], tools[9], ...(params.has('offers') ? [{ name: 'remember', ok: true, summary: 'Suggested a note', args: { scope: 'project', suggest: true, text: 'Dates in this project are always UTC. Never use the local time zone in a test.' } }] : [])],
    // &autocheck=running, passed, failed, stopped or refused
    auto_check: params.has('autocheck') ? ({ running: { name: 'test', state: 'running' }, passed: { name: 'test', state: 'passed', id: 'k1' }, failed: { name: 'test', state: 'failed', id: 'k2', why: 'exit code 1', fix: 1 },
      stopped: { name: 'test', state: 'stopped', why: 'a new message went out' }, refused: { name: 'test', state: 'refused', why: 'Project input changed: package.json' } } as const)[params.get('autocheck') as 'running'] : undefined,
    noticed: params.has('noticed') ? [{ name: 'src/dates.ts', how: 'changed' }, { name: 'src/export.ts', how: 'undone' }, { name: 'AGENTS.md', how: 'gone' }, { name: 'Project memory', how: 'context' }] : undefined,
    account_note: params.has('moved') ? 'Continued on Sam (work). The limit on Sam Taylor resets at 18:40.' : undefined,
    blocks: [
      { t: 'p', c: [{ s: 'The parser takes the year from the previous invoice, so I will read the export command first.' }] },
      { t: 'p', c: [{ s: 'Found it: ' }, { s: 'parseDate', code: true }, { s: ' reuses ' }, { s: 'prev.year', code: true }, { s: '. Fixing that now.' }] },
      { t: 'p', c: [{ s: 'Fixed. ' }, { s: 'parseDate', code: true }, { s: ' now uses the invoice’s own year, and the new test covers 29 Feb 2028.' }] },
    ],
    segments: { work: [
      { blocks: [{ t: 'p', c: [{ s: 'The parser takes the year from the previous invoice, so I will read the export command first.' }] }] },
      { tool: 0 },
      { blocks: [{ t: 'p', c: [{ s: 'Found it: ' }, { s: 'parseDate', code: true }, { s: ' reuses ' }, { s: 'prev.year', code: true }, { s: '. Fixing that now.' }] }] },
      { tool: 1 }, { tool: 2 },
    ], answer: [{ t: 'p', c: [{ s: 'Fixed. ' }, { s: 'parseDate', code: true }, { s: ' now uses the invoice’s own year, and the new test covers 29 Feb 2028.' }] }] } },
];

// Google accounts (?accounts=1|2|3): the first has a name; the third has not signed in yet.
const people = [
  { id: 'default', label: 'Account 1', googleName: pick('Sam Taylor', 'Christopher Alexander Montgomery III'), googleEmail: pick('sam.taylor@example.com', 'bartholomew.fitzgerald@northwind-industries-holdings.example.com'), createdAt: 0, lastUsedAt: now, usage: { current: { used: pick(64, 99), resets: '18:40' } }, linked: true },
  { id: 'a2', label: 'Account 2', googleName: pick('Sam (work)', '🦊 Fox'), googleEmail: pick('sam@work.example.com', 'a@b.test'), createdAt: now - 9e6, lastUsedAt: now - 9e6, usage: { current: { used: 12 } }, linked: true },
  { id: 'a3', label: 'Account 3', googleName: null, googleEmail: null, createdAt: now - 1e6, lastUsedAt: now - 1e6, usage: null, linked: false },
];
const accounts = { activeId: 'default', accounts: people.slice(0, Number(params.get('accounts') ?? 2)) };

// The live menu of a Google AI Pro account on 2026-12-19, in the app's order (Gemini's own list
// reversed, protocol.rs sort_models); the levels and hints are Gemini's own labels.
const levels = (on: string) => [['Low', 'Fast and efficient'], ['Medium', 'Balanced depth'], ['High', 'Extra thorough']]
  .map(([label, hint]) => ({ label, hint, on: label === on }));
const modes: Modes = {
  modes: [
    { label: 'Neon', hint: 'Deeper analysis', on: true, levels: levels('High') },
    { label: 'Helium', hint: 'Everyday help', on: false, levels: levels('Low') },
    { label: 'Auto', hint: 'Adapts to your needs', on: false, levels: [] },
  ],
};

// Design review of the activity panel's subagents (?agents): one per state that reads differently. With
// ?stopped the chat's own reply was stopped while they go on, and a message goes out beside them.
const agents: AgentInfo[] = [
  { handle: 'agent-1', status: 'done', name: 'Test coverage', task: 'Check which tests cover the CSV writer', steps: 5, ms: 252_000, model: 'Neon High', chat: 'a1', result: 'Only export.test.ts covers it; the JSON path has no test yet.' },
  { handle: 'agent-2', status: 'running', name: 'Callers of formatRow', task: 'Find other callers of formatRow', steps: 3, model: 'Neon High', chat: 'a2', recent_steps: ['read_file src/report.ts: 88 lines'] },
  { handle: 'agent-3', status: 'queued', name: 'Changelog entry', task: 'Draft the changelog entry', steps: 0, waiting: 'Waiting for Gemini to connect.' },
];
// &copy=works|clash|back|branch|kept|shared: how the second or, once done, the first one stands with its own copy of the project.
const copies: Record<string, NonNullable<AgentInfo['copy']>> = {
  works: { state: 'works', settles: [] }, clash: { state: 'works', settles: ['src/report.ts'] }, shared: { state: 'shared', why: 'the project is not in a Git repository' },
  back: { state: 'back', files: ['src/report.ts', 'src/commands/export.ts', 'test/export.test.ts', 'package-lock.json'], left: ['.env.example'] }, branch: { state: 'branch', branch: 'json-flag' },
  kept: { state: 'kept', why: 'They clash with the project in src/report.ts.' },
};
// &apart=works|clash|kept|back|branch|commits: the open chat worked in such a copy because another chat worked in the folder.
{ const a = params.get('apart') ?? '', last = messages.c1[messages.c1.length - 1];
  if (['works', 'clash', 'kept'].includes(a)) chats[0].copy = { settles: a === 'clash' ? ['src/report.ts'] : [], why: a === 'kept' ? 'They clash with the project in src/report.ts.' : null };
  else if (a) last.apart = a === 'commits' ? { state: 'back', files: ['src/report.ts'], left: [], commits: 'progravity/c1' } : copies[a]; }
{ const c = params.get('copy') ?? ''; if (copies[c]) agents[['works', 'clash', 'shared'].includes(c) ? 1 : 0].copy = copies[c]; }
messages.a2 = [
  { role: 'user', text: 'Find every caller of formatRow and say which would break if it returned JSON. Read only; change nothing.' },
  { role: 'gemini', mode: 'Neon High · Ask first', tools: [
    { name: 'list_files', ok: true, args: { path: 'src' }, summary: '14 entries' },
    { name: 'read_file', ok: true, args: { path: 'src/report.ts' }, summary: '96 lines' },
  ] },
];
messages.a1 = [
  { role: 'user', text: 'Check which tests cover the CSV writer.' },
  { role: 'gemini', mode: 'Neon High · Ask first', tools: [{ name: 'read_file', ok: true, args: { path: 'test/export.test.ts' }, summary: '64 lines' }],
    blocks: [{ t: 'p', c: [{ s: 'Only ' }, { s: 'export.test.ts', code: true }, { s: ' covers it; the JSON path has no test yet.' }] }] },
];

let rules: PermissionRulesSnapshot = params.has('rules') ? {
  project: [{ id: 'r1', effect: 'allow', kind: 'command', pattern: 'cargo test' }], global: [{ id: 'r2', effect: 'deny', kind: 'command', pattern: 'git push --force' }],
  programs: ['ffmpeg', 'gifsicle', pick('pandoc', 'C:/Users/bartholomew.fitzgerald/AppData/Local/Microsoft/WinGet/Packages/Northwind.InvoiceRenderer_Microsoft.Winget.Source_8wekyb3d8bbwe/render-invoices.exe')],
} : { project: [], global: [], programs: [] };

// Design review of what Gemini waits for (?s=question|plan) and of the queue (?s=queue).
const config = { mode: 'Neon', level: 'High', permission: 'ask' as const };
// ?upnext[=paused|held]: messages waiting across chats (Gemini works in c2), in the panel's Up next. Move reorders it.
let upnext: { id: string; chat: string; title: string; project: string; kind: 'message'; preview: string; position: number; config: typeof config; attachment_names: string[] }[] | null = null;
const inputs: Record<string, Input> = {
  question: { queue: [], steering: [], paused: null, request: { id: 'q1', reply: 'r1', config, kind: 'question', questions: [
    { header: 'Test file', question: 'Where should the test for the --json flag go?', options: [
      { label: 'In test/export.test.ts', description: 'Next to the six existing export tests.' },
      { label: 'In a new test/export-json.test.ts', description: 'You denied this file once; it would ask again.' },
    ] },
    { header: 'Formats', question: 'Which other formats should the export take?', multiSelect: true, options: [{ label: 'NDJSON' }, { label: 'YAML' }, { label: 'None for now' }] },
  ] } },
  // Away answers are on: every question has a choice Gemini recommends.
  away: { queue: [], steering: [], paused: null, request: { id: 'q2', reply: 'r1', config, kind: 'question', away_at: new Date(2026, 11, 31, 14, 32).getTime(), questions: [
    { header: 'Database', question: 'Which database should the app use?', options: [{ label: 'SQLite (Recommended)', description: 'One file, nothing to install.' }, { label: 'Postgres' }] },
  ] } },
  plan: { queue: [], steering: [], paused: null, request: { id: 'p1', reply: 'r1', config, kind: 'plan',
    plan: ['Read `src/commands/export.ts` and `test/export.test.ts`.', 'Add a `--json` option that writes the rows as indented JSON.',
      'Add two tests to `test/export.test.ts`: with and without the flag.', 'Run `npm test -- export` and fix what fails.'].map((s, i) => `${i + 1}. ${s}`).join('\n') } },
  step: { queue: [], steering: [], paused: null, request: null, step_request: { id: 'm1', reply: 'r1', config, kind: 'step', folder: 'C:\\Users\\sam\\code\\invoice-cli',
    step: { command: 'npx playwright install chromium', workdir: 'packages/cli', expected_files: ['node_modules/.cache/ms-playwright/chromium-1187'] } } },
  queue: { request: null, paused: 'The turn ended with an error.', steering: [
    { id: 's1', kind: 'steer', text: 'Use the existing writeJson helper instead of JSON.stringify', config },
  ], queue: [
    { id: 'v1', kind: 'media', text: 'Here are the files you asked to see with view_media: docs/export-dialog.png, docs/spec.pdf. Continue the task.', files: ['docs/export-dialog.png', 'docs/spec.pdf'], config },
    { id: 'm1', kind: 'message', text: 'Then update the README section on exports', config },
    { id: 'm2', kind: 'message', text: 'And bump the minor version in package.json once the tests pass, with a changelog line that names the new flag', config },
  ] },
};

// ?asks: two subagents ask while the chat's own reply has ended; the cards wait at the end of the thread.
const detachedAsks: OpenAsk[] = [
  { chat: 'c1', turn: 21, detached: true, ask: { id: 21, kind: 'call', tool: 'exec_command', args: { cmd: 'npm test -- report', yield_ms: 10000 }, left_ms: 95_000, worker: 'agent-1' } },
  { chat: 'c1', turn: 22, detached: true, ask: { id: 22, kind: 'call', tool: 'write_file', args: { path: 'CHANGELOG.md', content: '## Unreleased\n\n- `export --json`\n' }, left_ms: 110_000, worker: 'agent-2' } },
];
if (params.has('threads')) detachedAsks.splice(0, 2, { chat: 'c1', turn: 31, detached: true, ask: { id: 31, kind: 'call', tool: 'exec_command', stays: true, args: { cmd: 'npx tsx scripts/release-notes.ts --write', purpose: 'Writes the draft of the release notes.' }, left_ms: 95_000, worker: 'agent-3' } });

if (params.has('several')) detachedAsks.splice(0, 2, { chat: 'c1', turn: 51, detached: true, ask: { id: 51, kind: 'call', tool: 'edit_file', left_ms: 95_000, args: { files: [
  { path: 'src/format.ts', old_string: "export type Format = 'csv';", new_string: "export type Format = 'csv' | 'json';" },
  { path: 'src/cli.ts', edits: [{ old_string: "import { toCsv } from './csv';", new_string: "import { toCsv } from './csv';\nimport { toJson } from './json';" }, { old_string: 'toCsv(rows)', new_string: "format === 'json' ? toJson(rows) : toCsv(rows)", replace_all: true }] },
  { path: 'src/json.ts', content: '/** Rows as JSON, one line each. */\nexport function toJson(rows: Row[]): string {\n  return rows.map(r => JSON.stringify(r)).join(\'\\n\');\n}\n' },
] } } });

// ?late: the user was away, so Gemini ended its reply without an answer to one step, which still waits.
if (params.has('late')) {
  const waits = { name: 'exec_command', args: { cmd: 'npm install --save-dev csv-parse' }, ok: false, summary: 'Waits for you', waits: 'step-1', ms: 45_000 };
  messages.c1 = [...messages.c1, { role: 'user', text: 'Read the old exports back in as well.' },
    { id: 'rl', role: 'gemini', tools: [{ name: 'read_file', args: { path: 'package.json' }, ok: true, summary: '41 lines', ms: 40 }, waits],
      blocks: [{ t: 'p', c: [{ s: 'Reading them back needs the package csv-parse. Installing it waits for your permission.' }] }], mode: '4 Hydrogen Low · Ask first', done: now }];
  detachedAsks.splice(0, 2, { chat: 'c1', turn: 2 ** 40 + 41, detached: true, ask: { id: 41, kind: 'call', tool: 'exec_command', args: waits.args, waits: 'step-1' } });
}

// ?earlier[=N]: chat c1 is long, and 74 (or N) older messages are kept outside it.
const OLDER = params.has('earlier') ? Number(params.get('earlier')) || 74 : 0;
const older = (i: number): Chat['messages'][number] => (i % 2
  ? { role: 'gemini', blocks: [{ t: 'p', c: [{ s: `Earlier answer ${i}` }] }] } : { role: 'user', text: `Earlier question ${i}` });

/** The lines of a message, as chat/search.rs reads them. */
function saidIn(m: Chat['messages'][number]): string[] {
  const lines = [typedText(m.text ?? '')];
  const walk = (v: unknown): void => {
    if (!Array.isArray(v)) return;
    if (v.length && v.every(x => typeof x?.s === 'string' && !x.t)) { lines.push(v.map(x => x.s).join('')); return; }
    for (const b of v) if (Array.isArray(b)) walk(b); else if (b) { if (b.s) lines.push(...String(b.s).split('\n')); [b.c, b.items, b.subs, b.blocks].forEach(walk); if (b.rows) lines.push(...b.rows.map((r: string[]) => r.join('  '))); }
  };
  walk(m.segments?.answer ?? m.blocks);
  lines.push(...(m.tools ?? []).map(stepArg));
  return lines.flatMap(l => l.split('\n')).filter(l => l.trim());
}

/** The messages that hold every word, the newest of each chat. ?found=busy|older|none|error shows a state of the search. */
const wait = (ms: number) => new Promise(done => setTimeout(done, ms));
let prNow = params.has('pr') ? params.get('pr') || 'open' : 'none';
let prWatch: PrWatch | null = null;
const prNote = (id: number, more: Partial<PrComment>): PrComment => ({
  id, kind: 'line', author: 'mara-lind', member: true, mine: false, text: '', cut: false, path: 'src/commands/export.ts', line: 48,
  at: new Date(Date.now() - (40 - id) * 3_600_000).toISOString(), answers: null, resolved: false, ...more,
});
const PR_COMMENTS: PrComment[] = [
  prNote(1, { text: 'Name this `writeRows`, please.', line: 12, resolved: true }),
  prNote(2, { text: 'Renamed.', author: 'you', mine: true, line: 12, answers: 1, resolved: true }),
  prNote(3, { text: 'This reads the whole table before it writes the first row. With the 2 GB sample from the docs it needs 6 GB of memory here.\n\nCould the writer take rows as they come, like `csv.ts` does?' }),
  prNote(4, { kind: 'talk', path: null, line: null, resolved: null, author: 'drive-by-dan', member: false, text: 'Nice! Would love this in the next release.' }),
];
/** What GitHub says of the branch in the scene `?pr=…`. */
function mockPulls(look: boolean): Pulls {
  if (prNow === 'none') return { state: 'none' };
  if (prNow === 'off' && !look) return { state: 'off', repo: 'acme/invoice-cli' };
  if (prNow === 'notool') return { state: 'no_tool' };
  if (prNow === 'signedout') return { state: 'signed_out' };
  if (prNow === 'noaccess') return { state: 'no_access', repo: 'acme/invoice-cli' };
  const at = { state: 'ready' as const, repo: 'acme/invoice-cli', public: false, into: 'acme/invoice-cli', base: 'main', branch: 'feat/json-export', head: 'abc1234' };
  if (prNow === 'main') return { ...at, branch: 'main', pr: null, offer: null };
  if (prNow === 'offer') return { ...at, pr: null, offer: { title: 'Json export', body: '- Add a --json flag to export\n- Test the JSON writer', commits: 2 } };
  const check = (name: string, state: PrCheck['state']): PrCheck => ({ name, state, url: 'https://github.com/acme/invoice-cli/actions/runs/7/job/1' });
  const checks = prNow === 'draft' ? [] : prNow === 'passed' || prNow === 'merged' ? [check('lint', 'passed'), check('linux', 'passed'), check('windows', 'passed')]
    : [check('windows', 'failed'), check('macos', 'running'), check('lint', 'passed'), check('linux', 'passed'), check('docs', 'skipped')];
  return { ...at, offer: null, pr: {
    number: 18, title: 'Add a JSON export', url: 'https://github.com/acme/invoice-cli/pull/18', state: prNow === 'merged' ? 'merged' : prNow === 'draft' ? 'draft' : 'open', base: 'main',
    conflicts: prNow === 'draft' ? null : false, here: prNow === 'open' ? 'ahead' : 'same', checks, comments: prNow === 'draft' ? [] : [...PR_COMMENTS], more_comments: false,
    approved: prNow === 'passed' ? ['mara-lind'] : [], changes_asked: prNow === 'open' ? ['mara-lind'] : [], watch: prWatch,
  } };
}
function findMessages(query: string): FoundMessages | Promise<never> {
  const how = params.get('found'), words = searchWords(query);
  if (how === 'busy') return new Promise<never>(() => {});
  if (how === 'error') throw 'The search failed.';
  const count = (l: string) => words.filter(w => plainText(l).includes(w)).length;
  const hits = how === 'none' ? [] : chats.flatMap((chat): FoundMessage[] => {
    const before = chat.id === 'c1' ? OLDER : 0, all = [...Array.from({ length: before }, (_, i) => older(i)), ...(messages[chat.id] ?? [])];
    const has = all.map(m => count(saidIn(m).join('\n'))), most = Math.max(0, ...has), message = has.lastIndexOf(most);
    // No message has them all: the chat counts when it has the others elsewhere, but not when its title has them all.
    if (!most || count([chat.title, ...all.flatMap(saidIn)].join('\n')) < words.length || (most < words.length && count(chat.title) === words.length)) return [];
    const there = plainText(saidIn(all[message]).join('\n'));
    const line = saidIn(all[message]).reduce((a, b) => (count(b) > count(a) ? b : a)), plain = plainText(line);
    // As the core cuts it: from a word shortly before the first match.
    const first = Math.min(...words.map(w => plain.indexOf(w)).filter(i => i >= 0)), from = first > 14 ? line.indexOf(' ', first - 14) + 1 : 0;
    const excerpt: [string, boolean][] = from ? [['…', false]] : [];
    for (let i = from; i < Math.min(line.length, from + 180); i++) {
      const hit = words.some(w => { const at = plain.lastIndexOf(w, i); return at >= 0 && i < at + w.length; }), last = excerpt.at(-1);
      if (last && last[1] === hit) last[0] += line[i]; else excerpt.push([line[i], hit]);
    }
    return [{ chat, message, time: message < before ? now - 40 * DAY : chat.updated, excerpt, ...(most < words.length ? { words: words.filter(w => there.includes(w)).join(' ') } : {}) }];
  });
  return { hits: hits.sort((a, b) => Number(!!a.words) - Number(!!b.words) || b.time - a.time), more: how === 'older' };
}

let stopSignIn = () => {};
/** ?connected: Settings, Connection with other apps on. */
const otherApps = { enabled: params.has('connected'), allow_full_access: false, ask_here: false, running: params.has('connected'), pipe_name: '\\\\.\\pipe\\progravity-bridge-mock',
  connected_clients: params.has('connected') ? 1 : 0, program: 'C:\\Users\\sam\\AppData\\Local\\Progravity\\progravity-cli.exe' };

const resets = () => new Date(new Date().setHours(18, 40, 0, 0)).getTime();
/** ?upnext: messages wait in some chats. &stands: other chats in each of the ways a chat can stand. */
const stands = (): Record<string, Standing> => {
  const how = params.get('upnext'), all: Record<string, Standing> = {};
  if (how != null) for (const id of ['c1', 'c4', 'c3']) all[id] = how === 'paused' ? { is: 'paused', why: 'A message waits here until you press Continue' }
    : how === 'held' ? { is: 'waits', why: 'A message goes out when the usage limit resets', until: resets() } : { is: 'waits', why: 'A message goes out when Gemini is free' };
  if (params.has('stands')) Object.assign(all, {
    c2: { is: 'you', why: 'Gemini made no progress in its last replies. Continue lets it go on' }, c3: { is: 'works', why: 'A command runs: python train.py --epochs 40 --out runs/ranking' },
    c4: { is: 'failed', why: 'Gemini stopped before it was done' }, c5: { is: 'waits', why: 'Goes on when the usage limit resets', until: resets() },
  } satisfies Record<string, Standing>);
  for (const c of chats) if (c.waiting) all[c.id] = { is: 'you', why: 'Waits for your answer' };
  return all;
};

/** As the real core's answers arrive: a copy, without what is undefined, and null for nothing. */
export const asSent = (v: unknown) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));

export async function mockBridge(): Promise<Bridge> {
  const state: AppState = {
    projects: scene === 'welcome' ? [plainProject] : [...projects, plainProject],
    chats: scene === 'welcome' ? [] : chats,
    connection: params.get('conn') ?? 'connected',
    relay: params.has('norelay') || params.has('cloudflare') ? null : 'https://progravity-relay.example.workers.dev',
    relayNotice: null,
    tokenKept: true, signIn: params.has('signin'),
    // &elsewhere, &nametaken, &allowance: what Settings, Connection says about the relay.
    relayNotes: { elsewhere: params.has('elsewhere'), nameTaken: params.has('nametaken'), allowance: params.has('allowance') ? 84 : null },
    // UI scenes show Harness²; ?dev=0 shows the app as users see it.
    developer: params.get('dev') !== '0',
  };
  // ?stopped: you stopped the last reply partway (its note and Continue); &notes: Gemini writes its handoff notes.
if (params.has('stopped')) {
  const last = messages.c1[messages.c1.length - 1];
  messages.c1 = [...messages.c1.slice(0, -1), { ...last, blocks: Array.isArray(last.blocks) ? last.blocks.slice(0, 1) : last.blocks, error: 'The user stopped this reply, so this call was not run.',
    // The call the Stop kept from running: plain, not counted as failed.
    tools: [...(last.tools ?? []), { name: 'exec_command', args: { cmd: 'npm test' }, ok: false, summary: 'The user stopped this reply, so this call was not run' }] }];
}
// ?failed: the last reply ended with an error after some steps (Continue); ?failed=first: before any (Try again).
if (params.has('failed')) {
  const last = messages.c1[messages.c1.length - 1], first = params.get('failed') === 'first';
  messages.c1 = [...messages.c1.slice(0, -1), { ...last, blocks: [], sources: undefined, segments: undefined, done: undefined, ...(first ? { id: 'rf', tools: [] } : {}),
    error: 'There is no connection to Gemini. Check your internet connection, then press Try again.' }];
}
// ?updated: the good-news notice after an update installed.
if (params.has('updated')) setTimeout(() => store.showNotice("Progravity updated to 1.0.7. What's new is in Settings, About.", true), 400);
if (params.has('notes')) setTimeout(() => store.useApp.setState({ snapshots: { c1: 7 } }), 400);
  // ?s=uncertain: the last message may not have reached Gemini (Delivery uncertain card).
if (scene === 'uncertain') {
  messages.c1 = [{ role: 'user', text: messages.c1[0].text, files: [{ name: 'invoice-2026-11.pdf', size: 248_000 }] },
    { id: 'r1', role: 'gemini', mode: 'Neon High · Ask first', tools: tools.slice(0, 2), blocks: [],
      error: 'Delivery uncertain. Gemini may have received this message. Check the conversation before sending it again.',
      receipt: { mode: 'ask', input_sha256: 'x', delivery: 'uncertain', attempts: [] } }];
}

// ?background: a build in the background and a reply that the end of another one started. =queued: its message
// still waits for another chat. =row|failed|account: the result waits for the user, and why.
const background = params.get('background');
if (background != null) {
  const news = [
    { text: pick('npm run build ended after 4 min, exit code 1.', 'npx playwright test --project=chromium --grep "Benachrichtigungseinstellungen" … ended after 1 h 5 min, exit code 1.'),
      output: "src/commands/export.ts(48,19): error TS2345: Argument of type 'string | undefined' is not assignable to parameter of type 'string'.\n\nFound 1 error in src/commands/export.ts:48\n" },
    ...(worst ? [{ text: 'npm run deploy:preview was stopped after 1 h, its time limit.', output: 'Uploading 412 of 9,120 files\n'.repeat(40) }, { text: 'git fetch --all ended after 12 s, exit code 0.' }] : []),
  ];
  messages.c1 = [...messages.c1, { role: 'user', text: 'Run the whole build too and fix what breaks.' },
    { id: 'rb', role: 'gemini', mode: 'Neon High · Ask first', time: now - 9 * MIN, done: now - 9 * MIN + 14_000, blocks: [{ t: 'p', c: [{ s: 'The build runs in the background. I go on when it ends.' }] }],
      tools: [{ name: 'exec_command', args: { cmd: 'npm run build', background: true }, ok: true, summary: 'still running' }] },
    ...(background ? [] : [{ role: 'user' as const, text: 'From the app', wake: news },
      { id: 'rw', role: 'gemini' as const, mode: 'Neon High · Ask first', time: now - 5 * MIN, done: now - 5 * MIN + 41_000, tools: tools.slice(0, 2),
        blocks: [{ t: 'p' as const, c: [{ s: 'The build failed on one type error in ' }, { s: 'export.ts', code: true }, { s: '. I fixed it and started the build again.' }] }] }])];
  if (background === 'queued') inputs[scene] = { queue: [{ id: 'w1', kind: 'message', text: 'From the app', config, background: { wake: news } },
    { id: 'm1', kind: 'message', text: 'Then update the README section on exports', config }], steering: [], paused: null, request: null };
}

// ?limit: the usage limit cut the last reply off, and it goes on at 18:40.
if (params.has('limit') && scene === 'chat') {
  messages.c1 = [...messages.c1, { role: 'user', text: 'Now do the same for the import command, with tests.' },
    { id: 'rz', role: 'gemini', mode: '4 Hydrogen Low · Ask first', time: now - 9 * MIN, done: now - 6 * MIN, tools: tools.slice(0, 3), blocks: [], error: "Gemini usage limit: You've reached your usage limit. Limit resets at 6:40 PM." }];
  inputs[scene] = { queue: [{ id: 'z1', kind: 'message', text: 'From the app', config, background: { wake: [{ text: 'The usage limit cut the last reply off.', limit: true }] } }], steering: [], paused: null, request: null };
}

// ?list: Gemini proposes four subagents for a big job, and nothing runs before Start.
if (params.has('list')) {
  const planned = [
    { name: 'Fix checkout', brief: 'Find out why checkout is slow and fix it.\nMeasure it before and after with scripts/bench.mjs, and keep the prices exact.', model: 'Neon', level: 'High' },
    { name: 'Checkout test', brief: 'Add a test that fails when checkout asks for a price twice.', after: [0], model: 'Neon', level: 'High' },
    { name: 'Mobile layout', brief: 'Make the shop work on a phone from 360 px, starting with the cart.', model: 'Neon', level: 'High' },
    { name: 'Release notes', brief: 'Draft the release notes from the last tag and what the other three changed.', after: [0, 2], model: 'Hydrogen', level: 'Low' }];
  messages.c1 = [...messages.c1, { role: 'user', text: 'Get the shop ready for launch on Friday.' },
    { id: 'rl', role: 'gemini', mode: 'Neon High · Ask first', time: now - 3 * MIN, done: now - 2 * MIN,
      tools: [tools[0], { name: 'propose_agents', args: { agents: planned }, ok: true, summary: '4 subagents proposed', requestId: 'l1' }],
      blocks: [{ t: 'p', c: [{ s: 'Four things stand between the shop and Friday. Checkout comes first, because it loses orders today.' }] }] }];
  inputs[scene] = { queue: [], steering: [], paused: null, request: { id: 'l1', reply: 'rl', config, kind: 'agents', agents: planned } };
}

// ?threads: a reply that started five subagents, one in each state, and the report of the first.
if (params.has('threads')) {
  const start = (n: number, name: string, brief: string): ToolEvent => ({ name: 'start_agent', args: { name, brief }, ok: true, summary: `agent-${n} queued` });
  messages.c1 = [...messages.c1, { role: 'user', text: 'Checkout feels slow. Fix it, add a test, and get the release notes ready too.' },
    { id: 'rq', role: 'gemini', mode: 'Neon High · Ask first', time: now - 9 * MIN, done: now - 8 * MIN,
      tools: [start(1, 'Fix checkout', 'Find out why checkout is slow and fix it.'), start(2, 'Checkout test', 'Add a test.'), start(3, 'Release notes', 'Draft the notes.'), start(4, 'Update the docs', 'Update the docs.'), start(5, 'Load test', 'Measure checkout under load.')],
      blocks: [{ t: 'p', c: [{ s: 'On it. The cart asks for every price twice, so I start with that. You can go on writing here.' }] }] },
    { role: 'user', text: 'From the app', wake: [{ text: 'Fix checkout is done after 4 min.' }] },
    { id: 'rw', role: 'gemini', mode: 'Neon High · Ask first', time: now - 4 * MIN, done: now - 4 * MIN + 12_000,
      blocks: [{ t: 'p', c: [{ s: 'Checkout is fast again: 340 ms instead of 2.1 s. The change is in ' }, { s: 'src/cart.ts', code: true }, { s: '. The test is next.' }] }] }];
  agents.splice(0, 3,
    { handle: 'agent-1', status: 'done', name: 'Fix checkout', task: 'Find out why checkout is slow and fix it.', steps: 12, ms: 252_000, model: 'Neon High', chat: 'a1', result: 'The cart asked for every price twice.' },
    { handle: 'agent-2', status: 'running', name: 'Checkout test', task: 'Add a test.', steps: 3, model: 'Neon High', chat: 'a2', recent_steps: ['exec_command npm test -- checkout: exit 0'] },
    { handle: 'agent-3', status: 'running', name: 'Release notes', task: 'Draft the notes.', steps: 2, model: 'Neon High', chat: 'a2', recent_steps: ['read_file CHANGELOG.md: 210 lines'] },
    { handle: 'agent-4', status: 'queued', name: 'Update the docs', task: 'Update the docs.', steps: 0, waiting: 'Starts after Checkout test.' },
    { handle: 'agent-5', status: 'interrupted', name: 'Load test', task: 'Measure checkout under load.', steps: 4, chat: 'a1', error: 'The app closed while this subagent worked, so it stopped there. It goes on after the user pressed Continue.' });
  // &pulls: two of them worked on pull requests.
  if (params.has('pulls')) {
    agents[0].pulls = [{ repo: 'acme/shop', number: 18 }];
    agents[1].pulls = [{ repo: 'acme/shop', number: 19 }, { repo: 'acme/shop', number: 18 }];
    agents[2].pulls = [{ repo: 'acme/shop', number: 19 }];
  }
}

// ?script: Gemini wrote a script that called its tools. &script=failed: a call in it was refused.
if (params.has('script')) {
  const failed = params.get('script') === 'failed', run = 'run-1', call = (t: Partial<ToolEvent> & { name: string }): ToolEvent => ({ ok: true, summary: 'done', script: run, ...t });
  const code = "const changed = [];\nfor (const { path } of (await grep_search({ pattern: 'timeout: 30', include_pattern: '*.ts' })).matches) {\n  await edit_file({ path, old_string: 'timeout: 30', new_string: 'timeout: 60' });\n  changed.push(path);\n}\nconst { exit_code } = await exec_command({ cmd: 'npm test' });\n({ changed, tests: exit_code })";
  messages.c1 = [...messages.c1, { role: 'user', text: 'Double every request timeout and run the tests.' },
    { id: 'rs', role: 'gemini', mode: 'Neon High · Accept edits', time: now - 4 * MIN, done: now - 3 * MIN,
      tools: [call({ name: 'grep_search', args: { pattern: 'timeout: 30', include_pattern: '*.ts' }, summary: '4 matches' }),
        ...['src/api/client.ts', 'src/api/upload.ts', 'src/sync/pull.ts', 'src/sync/push.ts'].map((path, i) => call({ name: 'edit_file', args: { path }, summary: '+1 −1', detail: `--- a/${path}\n+++ b/${path}\n@@ -12 +12 @@\n-  timeout: 30,\n+  timeout: 60,`, ...(failed && i === 3 && { ok: false, summary: 'The user denied this call.', detail: undefined }) })),
        ...(failed ? [] : [call({ name: 'exec_command', args: { cmd: 'npm test' }, summary: 'exit 0', detail: '48 tests pass' })]),
        { name: 'run_script', args: { code, purpose: 'Doubles every request timeout and runs the tests' }, ok: !failed, run, summary: failed ? 'failed' : '6 calls',
          detail: failed ? 'The script failed.\nError: The user denied this call.\n  at <anonymous> (script.js:3:9)\nIt had made 5 calls, 1 of them failed. What the others did stays done.' : '{\n  "changed": [\n    "src/api/client.ts",\n    "src/api/upload.ts",\n    "src/sync/pull.ts",\n    "src/sync/push.ts"\n  ],\n  "tests": 0\n}' }],
      blocks: [{ t: 'p', c: [{ s: failed ? 'Three files wait up to 60 seconds now. You kept the fourth as it was.' : 'All four requests wait up to 60 seconds now, and the tests pass.' }] }] }];
}

// ?made: a script left a spreadsheet, a PDF and a chart; Gemini wrote a report. &file=<path> opens one.
if (params.has('made')) messages.c1 = [...messages.c1, { role: 'user', text: 'Turn the November invoices into something for the board: the numbers, a chart and a short report.' },
  { id: 'rm', role: 'gemini', mode: 'Neon High · Accept edits', time: now - 9 * MIN, done: now - 6 * MIN, made: ['reports/november.xlsx', 'reports/november.pdf', 'reports/revenue.svg'],
    tools: [{ name: 'exec_command', args: { cmd: 'python scripts/board_report.py --month 2026-11' }, ok: true, summary: 'exit 0', ms: 4_100 },
      { name: 'write_file', args: { path: 'reports/summary.md' }, ok: true, summary: '+14 −0', detail: '--- a/reports/summary.md\n+++ b/reports/summary.md\n@@ -0,0 +1 @@\n+# November' }],
    blocks: [{ t: 'p', c: [{ s: 'Revenue grew 12 % to $48,200. The numbers, the chart and a one-page report are ready.' }] }] }];
const board = {
  sheets: [
    { name: 'By customer', more: false, formulas: true, drawings: true, rows: [['Customer', 'Invoices', 'Revenue', 'Share', 'Last invoice'],
      ['Harbor Bikes', '14', '$18,450.00', '38.3%', '2026-11-28'], ['Nordlicht Studio', '9', '$12,900.50', '26.8%', '2026-11-30'], ['Kite & Co', '21', '$9,120.00', '18.9%', '2026-11-19'],
      ['Tern Travel', '6', '$7,729.50', '16.0%', '2026-11-25'], [], ['Total', '=SUM(B2:B5)', '=SUM(C2:C5)']] },
    { name: 'By week', more: false, formulas: false, drawings: false, rows: [['Week', 'Revenue'], ['45', '$9,800.00'], ['46', '$11,250.00'], ['47', '$12,400.00'], ['48', '$14,750.00']] }],
  blocks: [{ t: 'h' as const, l: 1, c: [{ s: 'November' }] }, { t: 'p' as const, c: [{ s: 'Revenue grew ' }, { s: '12 %', b: true }, { s: ' to $48,200, the best month of the year.' }] },
    { t: 'h' as const, l: 2, c: [{ s: 'What stood out' }] }, { t: 'ul' as const, items: [[{ s: 'Harbor Bikes ordered twice as often as in October.' }], [{ s: 'Two invoices are more than 30 days late.' }]] },
    { t: 'table' as const, rows: [['Month', 'Revenue'], ['October', '$43,000'], ['November', '$48,200']] }],
  chart: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360" font-family="sans-serif" font-size="14"><rect width="640" height="360" fill="#fff"/><text x="40" y="36" font-size="18">Revenue by week</text>${
    [98, 112, 124, 148].map((h, i) => `<rect x="${70 + i * 140}" y="${310 - h * 1.6}" width="80" height="${h * 1.6}" rx="4" fill="#4477cc"/><text x="${110 + i * 140}" y="332" text-anchor="middle" fill="#555">Week ${45 + i}</text>`).join('')}</svg>`,
};
const SOURCE = "import { load } from '../load';\nimport { writeCsv } from '../writers/csv';\n\nexport function register(cli) {\n  cli.command('export')\n    .option('--json', 'write JSON instead of CSV')\n    .action(async (opts) => { /* … */ });\n}\n";
/** A project file as the core shows it (files/show.rs). */
function shownFile(path: string): FileShown {
  const file = { text: '', truncated: false, size: 18_400, opens: true };
  if (path.endsWith('.xlsx')) return { ...file, kind: 'table', sheets: board.sheets };
  if (path.endsWith('.pdf')) return { ...file, kind: 'pdf', pages: 3, size: 240_000 };
  if (path.endsWith('.svg')) return { ...file, kind: 'image' };
  if (path.endsWith('summary.md')) return { ...file, kind: 'rich', text: '# November\n\nRevenue grew **12 %** to $48,200, the best month of the year.\n', blocks: board.blocks };
  if (path.endsWith('.pptx')) return { ...file, kind: 'other', note: 'Progravity does not show this kind of file.' };
  return { ...file, opens: false, kind: 'text', size: 5_400, text: SOURCE };
}
async function pdfPage(page: number): Promise<ArrayBuffer> {
  const c = document.createElement('canvas'), g = c.getContext?.('2d');
  if (!g) return new ArrayBuffer(0);
  [c.width, c.height] = [700, 990];
  g.fillStyle = '#fff'; g.fillRect(0, 0, 700, 990); g.fillStyle = '#222';
  g.font = '28px sans-serif'; g.fillText(['November for the board', 'By customer', 'Late invoices'][page] ?? '', 70, 110);
  g.fillStyle = '#ccc'; for (let i = 0; i < 18; i++) g.fillRect(70, 160 + i * 34, 420 + (i * 97) % 140, 10);
  return new Promise(done => c.toBlob(b => void b!.arrayBuffer().then(done), 'image/jpeg'));
}

// ?watch: a dev server that Gemini watches, and a reply that a line of it started.
// ?suggest: the last reply ends with next messages that Gemini suggests.
if (params.has('suggest')) messages.c1 = [...messages.c1, { role: 'user', text: 'Is it ready to release?' }, { id: 'rs', role: 'gemini', mode: 'Neon High', blocks: [{ t: 'p', c: [{ s: 'Nearly. The flag works and is tested, and two things are left.' }] },
  { t: 'next', message: 'What should I do first?', items: [{ label: 'Write the changelog entry', query: 'Write the changelog entry for the --json flag.' }, { label: pick('Show how large exports behave', 'Vergleiche das Verhalten beim Export von mehr als hunderttausend Rechnungen mit der alten Fassung und schreibe die Messwerte in docs/performance.md'), query: 'Measure the export of 100,000 invoices and show me the numbers.' }] }] }];
if (params.has('watch')) messages.c1 = [...messages.c1, { role: 'user', text: 'Start the dev server and tell me if it throws while I click around.' },
  { id: 'rs', role: 'gemini', mode: 'Neon High · Ask first', time: now - 12 * MIN, done: now - 12 * MIN + 9_000, blocks: [{ t: 'p', c: [{ s: 'The server runs on port 5180. I look at each error it prints.' }] }],
    tools: [{ name: 'exec_command', args: { cmd: 'npm run dev -- --port 5180', keep_running: true, watch: 'error' }, ok: true, summary: 'still running' }] },
  { role: 'user', text: 'From the app', wake: [{ text: 'npm run dev -- --port 5180: 2 lines matched "error".', output: '12:41:52 [vite] Internal server error: Failed to resolve import "./csv"\n12:41:52 [vite] error at src/commands/export.ts:3:21' }] },
  { id: 'rt', role: 'gemini', mode: 'Neon High · Ask first', time: now - 4 * MIN, done: now - 4 * MIN + 22_000, tools: tools.slice(0, 1),
    blocks: [{ t: 'p', c: [{ s: 'The import of ' }, { s: './csv', code: true }, { s: ' was wrong after the rename. I corrected it, and the page loads again.' }] }] }];

// ?commands: the chat's commands in the panel (&cmd=<id> opens one with its output).
const SEC = 1000;
const commandList: CommandSummary[] = [
  ...(background != null && background !== 'queued' ? [{ id: 15, command: 'npm run build', folder: 'C:\\Users\\dev\\code\\invoice-cli', started_at: now - 4 * MIN, ended_at: null, exit_code: null, stopped: false, expires_at: now + 56 * MIN, stop_reason: null, output_bytes: 5_120, background: true, last_line: 'transforming (412) src/report/table.tsx' }] : []),
  ...(params.has('watch') ? [{ id: 16, command: 'npm run dev -- --port 5180', folder: 'C:\\Users\\dev\\code\\invoice-cli', started_at: now - 12 * MIN, ended_at: null, exit_code: null, stopped: false, expires_at: null, stop_reason: null, output_bytes: 9_300,
    watch: { text: pick('"error"', '/(?:unhandled|uncaught) (?:exception|rejection).*Benachrichtigungseinstellungen(?:Migration|Import)?/i'), until: now + 6 * MIN } }] : []),
  { id: 14, command: 'npm run dev -- --port 5180', folder: 'C:\\Users\\dev\\code\\invoice-cli', started_at: now - 95 * SEC, ended_at: null, exit_code: null, stopped: false, expires_at: null, stop_reason: null, output_bytes: 2_400 },
  { id: 13, command: 'npx tsc --noEmit -p packages\\cli', folder: 'C:\\Users\\dev\\code\\invoice-cli\\packages\\cli', started_at: now - 4 * MIN, ended_at: now - 4 * MIN + 6_300, exit_code: 2, stopped: false, expires_at: null, stop_reason: null, output_bytes: 412 },
  { id: 12, command: 'npm test -- export', folder: 'C:\\Users\\dev\\code\\invoice-cli', started_at: now - 6 * MIN, ended_at: now - 6 * MIN + 4_200, exit_code: 0, stopped: false, expires_at: null, stop_reason: null, output_bytes: 1_020 },
  { id: 11, command: 'npm run watch:css', folder: 'C:\\Users\\dev\\code\\invoice-cli', started_at: now - 9 * MIN, ended_at: now - 7 * MIN, exit_code: 1, stopped: true, expires_at: null, stop_reason: 'user', output_bytes: 88_000 },
];
const commandOutput: Record<number, { output: string; dropped_bytes: number }> = {
  14: { output: '\x1b[32m> invoice-cli@2.4.0 dev\x1b[0m\n> vite --port 5180\n\n  VITE v6.3.5  ready in 412 ms\n\n  ->  Local:   http://localhost:5180/\n  ->  press h + enter to show help\n\n12:41:07 [vite] page reload src/commands/export.ts\n12:41:52 [vite] hmr update /src/App.tsx\n', dropped_bytes: 0 },
  13: { output: "packages/cli/src/commands/export.ts(48,19): error TS2345: Argument of type 'string | undefined' is not assignable to parameter of type 'string'.\n  Type 'undefined' is not assignable to type 'string'.\n\nFound 1 error in packages/cli/src/commands/export.ts:48\n", dropped_bytes: 0 },
  12: { output: '\n> invoice-cli@2.4.0 test\n> vitest run export\n\n RUN  v3.2.4 C:/Users/dev/code/invoice-cli\n\n \u2713 test/export.test.ts (8 tests) 41ms\n\n Test Files  1 passed (1)\n      Tests  8 passed (8)\n   Duration  1.18s\n', dropped_bytes: 0 },
  11: { output: 'Rebuilding...\rRebuilding... 40%\rRebuilding... done\nwatching for changes\n'.repeat(3), dropped_bytes: 23_552 },
};

// ?checks: the latest result of three actions in invoice-cli, and r1 ran two of them.
const cliDir = 'C:\\Users\\dev\\code\\invoice-cli\\packages\\cli';
const mockChecks: CheckResult[] = [
  { id: 'k3', name: 'typecheck', program: 'C:\\Program Files\\nodejs\\node.exe', args: ['node_modules/typescript/bin/tsc', '--noEmit'], folder: cliDir,
    started_at: now - 3 * MIN - 6_200, ended_at: now - 3 * MIN, exit_code: 2, stop_reason: 'exited', state: 'failed', output_bytes: 231,
    tested: { action_fingerprint: 'f', workspace: { kind: 'git', head: '4ee4aed9c1b07f5f3d5e2d1a0b9c8d7e6f5a4b3c', fingerprint: 'w' } },
    output_tail: "src/commands/export.ts(48,19): error TS2345: Argument of type 'string | undefined' is not assignable to parameter of type 'string'.\n  Type 'undefined' is not assignable to type 'string'.\n\nFound 1 error in src/commands/export.ts:48\n", error: null },
  { id: 'k2', name: 'test', program: 'C:\\Program Files\\nodejs\\node.exe', args: ['C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js', 'run', 'test'], folder: cliDir,
    started_at: now - 9 * MIN - 1_400, ended_at: now - 9 * MIN, exit_code: 0, stop_reason: 'exited', state: 'stale', output_bytes: 133,
    tested: { action_fingerprint: 'f', workspace: { kind: 'git', head: '4ee4aed9c1b07f5f3d5e2d1a0b9c8d7e6f5a4b3c', fingerprint: 'v' } },
    output_tail: '\n> invoice-cli@2.4.0 test\n> vitest run\n\n \u2713 test/export.test.ts (8 tests) 41ms\n\n Test Files  1 passed (1)\n      Tests  8 passed (8)\n', error: null },
  { id: 'k1', name: 'lint', program: 'C:\\Program Files\\nodejs\\node.exe', args: ['node_modules/eslint/bin/eslint.js', 'src'], folder: cliDir,
    started_at: now - 2 * 60 * MIN - 2_000, ended_at: now - 2 * 60 * MIN, exit_code: 0, stop_reason: 'exited', state: 'passed', output_bytes: 0,
    tested: { action_fingerprint: 'f', workspace: { kind: 'git', head: '170eccb2d4f1a0b9c8d7e6f5a4b3c2d1e0f9a8b7', fingerprint: 'u' } },
    output_tail: '', error: null },
];
if (params.has('checks')) tools.push({ name: 'run_action', ok: true, args: { name: 'test' }, summary: 'exit 0' }, { name: 'run_action', ok: true, args: { name: 'typecheck' }, summary: 'exit 2' });

const projectActions = new Map<string, ProjectAction[]>(params.has('actions') ? [['p1', [
  { definition: { name: 'test', program: 'npm', args: ['run', 'test'], folder: 'packages/cli' }, program_path: 'C:\\Program Files\\nodejs\\node.exe', launch_args: ['C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js', 'run', 'test'], fingerprint: 'shown-1', grant_state: 'granted', changes: [] },
  { definition: { name: 'build', program: 'npm', args: ['run', 'build'], folder: '.', timeout_ms: 300_000 }, program_path: 'C:\\Program Files\\nodejs\\node.exe', launch_args: ['C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js', 'run', 'build'], fingerprint: 'shown-2', grant_state: 'changed', changes: ['Project input changed: package.json'] },
  { definition: { name: 'lint', program: 'eslint', args: ['src'], folder: '.' }, program_path: 'eslint', launch_args: ['src'], grant_state: 'unavailable', changes: ['That executable was not found on PATH.'] },
  { definition: { name: 'typecheck', program: 'node', args: ['node_modules/typescript/bin/tsc', '--noEmit'], folder: '.' }, program_path: 'C:\\Program Files\\nodejs\\node.exe', launch_args: ['node_modules/typescript/bin/tsc', '--noEmit'], fingerprint: 'shown-3', grant_state: 'ungranted', changes: [] },
]]] : []);
let asides: Aside[] = [];
let ownStyles: PromptInfo[] = [
  { name: 'explaining', description: 'Does the work and explains its choices', scope: 'builtin' },
  ...(params.has('ownstyle') ? [{ name: 'diagram-first', description: 'A small diagram, then the words', scope: 'global' as const, text: 'Start with a diagram.' }] : []),
  { name: 'short', description: 'The result first, and no more than you need', scope: 'builtin' },
  { name: 'teaching', description: 'Explains, and leaves you a small part to write yourself', scope: 'builtin' },
];
let askShortcut = { on: true, shortcut: 'Alt+Shift+Space', problem: params.has('taken') ? 'Another program uses this combination. Choose another one.' : null as string | null };
let coreSettings: CoreSettings = {
  hardwareAcceleration: params.get('gpu') === 'on', subagents: 1,
  notifications: { replies: 'background', approvals: true, questions: true },
  keepAwake: true, awakeAfter: null, compactAt: 900_000, compactSnapshot: true,
  autoSwitchAccount: params.has('auto'), closeToTray: true, privacyAccepted: !params.has('privacy'), connectionChosen: !params.has('cloudflare'),
};

// ?harness=…: one run of project p1 at the stage the scene names.
const harnessScene = params.get('harness');
const harnessRun = (): HarnessRun => {
  const done = harnessScene === 'done' || harnessScene === 'result';
  const changed = { kind: 'changed' as const, changes: [{ path: 'AGENTS.md', status: 'changed' as const }, { path: '.agents/skills/export-check/SKILL.md', status: 'added' as const }] };
  return {
    id: 'run1', project: 'p1', created_at: now - 95 * MIN, in_flight: false, excluded_paths: ['.env'],
    task: pick('Add a --json flag to the export command that prints the rows as JSON instead of CSV, and cover it with a test.', `Make ${longFile} pass on Windows again; it fails at C:\\Users\\aleksandra.wisniewska-kowalczyk\\code\\invoice-cli\\node_modules\\.vite\\deps_temp_9f3a1c2b\\chunk-ZK4QF7LM.js:1`),
    chats: done ? ['h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'h7', 'h8'] : ['h1', 'h2', 'h3', 'h4'],
    stage: harnessScene === 'paused' ? { kind: 'paused', reason: 'Your 5-hour window is at 72%', resume_at: now + 48 * MIN }
      : harnessScene === 'failed' ? { kind: 'failed', error: pick('The sandbox could not start: CreateProcessSecurityEnvironment returned 0x80070005.', 'The sandbox could not start: C:\\Users\\aleksandra.wisniewska-kowalczyk\\.progravity\\harness\\run1\\workspace\\psec-launcher-stderr.log says CreateProcessSecurityEnvironment returned 0x80070005.') }
      : done ? { kind: 'done' } : { kind: 'probe' },
    resume: harnessScene === 'paused' ? { kind: 'probe' } : null,
    record: {
      attempts: {
        base: { chat: 'h1', same_as: null, delivered: true, error: null },
        ...(harnessScene === 'failed' ? {} : { dom: { chat: 'h4', same_as: null, delivered: true, error: null } }),
        ...(done ? { inv: { chat: 'h5', same_as: null, delivered: true, error: null }, final: { chat: 'h7', same_as: null, delivered: true, error: null } } : {}),
      },
      edits: {
        inv: { chat: 'h2', outcome: changed, notes: '' },
        dom: { chat: 'h3', outcome: { kind: 'keep_base' }, notes: '' },
        ...(done ? { final: { chat: 'h6', outcome: changed, notes: 'Kept the INV edit: a short checklist in AGENTS.md to run the export tests before replying, and an on-demand skill that explains the CSV and JSON writers. DOM proposed no change.' } } : {}),
      },
      pool: done ? [{ id: 'A', labels: ['final'] }, { id: 'B', labels: ['base'] }, { id: 'C', labels: ['inv'] }] : [],
      selection: done ? { choice: 'final', why: 'It is the only output whose test covers an empty export, and its JSON matches the CSV columns.', harness: 'final', chat: 'h8' } : null,
      reflection: done ? { edits: '', error: null, experience: { cue: 'A task adds an output format to an existing command', lesson: 'Point the agent at the existing writer tests before it starts; it then extends them instead of writing new fixtures.', evidence: pick('Base wrote a new fixture and missed the empty case; Final extended export.test.ts and caught it.', `Base wrote a new fixture in ${longFile} and missed the empty case.`), confidence: 'medium' } } : null,
      adopted: [],
      attempt: null,
    },
  };
};
const harnessDiff = `diff --git a/src/commands/export.ts b/src/commands/export.ts
--- a/src/commands/export.ts
+++ b/src/commands/export.ts
@@ -40,6 +40,10 @@ export async function exportRows(opts: ExportOptions) {
   const rows = await loadRows(opts);
+  if (opts.json) {
+    process.stdout.write(JSON.stringify(rows, null, 2) + '\\n');
+    return;
+  }
   writeCsv(rows, process.stdout);
 }
`;
// &big: a folder of thousands of new files on one line, nothing staged, and a filter of the repository that is off.
const bigFolder = params.has('big') ? [{ path: 'data/fixtures/', status: '?', added: 0, removed: 0, binary: false, files: 4218 }] : [];
// &slowcommit: the commit runs its hooks until Stop.
let endCommit: ((why: string) => void) | null = null;
const handlers: Record<string, (args: never) => unknown> = {
  actions_list: ({ project }: { project: string }) => projectActions.get(project) ?? [],
  checks_list: ({ project }: { project: string }) => (params.has('checks') && project === 'p1' ? mockChecks.map(({ tested: _t, output_tail: _o, error: _e, ...c }) => c) : []),
  check_get: ({ id }: { id: string }) => {
    const c = mockChecks.find(c => c.id === id);
    if (!c) throw new Error('That check result is no longer available in this project.');
    return c;
  },
  actions_suggest: () => [{ name: 'test', program: 'npm', args: ['run', 'test'], folder: '.' }, { name: 'dev', program: 'npm', args: ['run', 'dev'], folder: '.' }, { name: 'format', program: 'npm', args: ['run', 'format'], folder: '.' }],
  action_add: ({ project, definition }: { project: string; definition: ProjectAction['definition'] }) => {
    const items = projectActions.get(project) ?? [];
    if (items.some(item => item.definition.name === definition.name)) throw new Error('An action with this name already exists.');
    items.push({ definition, program_path: definition.program, launch_args: definition.args, fingerprint: 'shown-new', grant_state: 'ungranted', changes: [] });
    projectActions.set(project, items);
  },
  action_edit: ({ project, name, definition }: { project: string; name: string; definition: ProjectAction['definition'] }) => {
    const items = projectActions.get(project) ?? [];
    const item = items.find(item => item.definition.name === name);
    if (!item) throw new Error('That action no longer exists.');
    if (name !== definition.name && items.some(item => item.definition.name === definition.name)) throw new Error('An action with this name already exists.');
    if (item.grant_state === 'granted') {
      item.grant_state = 'changed';
      item.changes = ['Action definition changed.'];
    }
    Object.assign(item, { definition, program_path: definition.program, launch_args: definition.args });
  },
  action_delete: ({ project, name }: { project: string; name: string }) => {
    projectActions.set(project, (projectActions.get(project) ?? []).filter(item => item.definition.name !== name));
  },
  action_revoke: ({ project, name }: { project: string; name: string }) => {
    const item = projectActions.get(project)?.find(item => item.definition.name === name);
    if (!item) throw new Error('That action no longer exists.');
    item.grant_state = 'ungranted';
    item.changes = [];
  },
  command_list: ({ chat }: { chat: string }) => (chat !== 'c1' ? [] : params.has('commands') ? commandList : background != null ? commandList.filter(c => c.background) : params.has('watch') ? commandList.filter(c => c.watch) : []),
  command_output: ({ id }: { id: number }) => commandOutput[id] ?? { output: '', dropped_bytes: 0 },
  command_watch_end: ({ id }: { id: number }) => { const c = commandList.find(x => x.id === id); if (c) c.watch = null; },
  command_stop: ({ id }: { id: number }) => { const c = commandList.find(x => x.id === id); if (c) c.stopped = true; },
  // ?undo (on the default chat): r1's edits have a checkpoint; the first undo meets a later save.
  chat_checkpoints: ({ chat }: { chat: string }) => (chat === 'c1' && scene !== 'uncertain' ? ['r1'] : []),
  chat_undo_edits: ({ chat, reply, replace }: { chat: string; reply: string; replace?: string[] }) => {
    const gone = (paths: string[]) => emit('chat-undone', { chat, replies: { [reply]: Object.fromEntries(paths.map(p => [p, reply])) } });
    gone(['src/lib/write-json.ts', 'README.md', ...(replace ?? [])]);
    if (replace) return replace.map(path => ({ path, status: 'restored' }));
    const rows = [
      { path: 'src/commands/export.ts', status: 'conflict' },
      { path: 'src/lib/write-json.ts', status: 'restored' },
      { path: 'README.md', status: 'unchanged' },
    ];
    if (params.get('undo') !== 'removed' || hasRemovedFile) return rows;
    hasRemovedFile = true;
    return [...rows, { path: removedFile.path, status: 'removed', kept: removedFile.id }];
  },
  chat_removed_list: ({ chat }: { chat: string }) => hasRemovedFile && chat === removedFile.chat ? [removedFile] : [],
  chat_restore_removed: ({ chat, id }: { chat: string; id: string }) => {
    if (!hasRemovedFile || chat !== removedFile.chat || id !== removedFile.id) {
      throw new Error('This removed file is no longer available.');
    }
    hasRemovedFile = false;
    return removedFile.path;
  },
  chat_check_delivery: () => false,
    state_get: () => ({ ...state, chats: state.chats.filter(c => !c.archived), stands: stands() }),
    // &signin: a version that can offer the sign-in with Cloudflare.
    relay_sign_in: () => new Promise<void>((_, no) => { stopSignIn = () => no('The Cloudflare sign-in was cancelled.'); }),
    relay_sign_in_cancel: () => stopSignIn(),
    relay_link_again: () => { emit('relay-info', { relay: state.relay, relayNotice: null, tokenKept: state.tokenKept, relayNotes: { elsewhere: false, nameTaken: false, allowance: null } }); },
    relay_forget_token: () => {
      state.tokenKept = false;
      emit('relay-info', { relay: state.relay, relayNotice: state.relayNotice, tokenKept: false });
    },
    chat_seen: ({ chat }: { chat: string | null }) => {
      const viewed = chats.find(c => c.id === chat);
      if (viewed?.unread) {
        viewed.unread = false;
        emit('chat-organized', viewed);
      }
    },
    // ?report: the open chat's task took a night.
    chat_report: () => (params.has('report') ? { took: '7 h 40 min', lines: [
      'It is finished. 14 replies.', 'You were away, so the recommended choice counted: SQLite (Recommended).',
      '31 commands. The last run failed: `npm run lint -- --max-warnings 0` (exit 1).',
      'In the background: python train.py --epochs 40 ended after 2 h 5 min, exit code 0.',
      '14 files changed: `src/commands/export.ts`, `test/export.test.ts`, `README.md` and 11 more.', 'The check `test` passed.',
      'It waited 3 h 10 min for the usage limit and 2 h 5 min for commands and subagents.', 'Gemini broke off 2 times, and the work went on by itself.',
    ] } : null),
    chat_get: ({ id }: { id: string }) => unreadable(id) ?? ({ ...(chats.find(c => c.id === id) ?? { id, project: 'p1', title: id, updated: now }), messages: messages[id] ?? [], ...(id === 'c1' && OLDER ? { recall_archived: OLDER } : {}), input: id === 'c1' ? inputs[scene] : undefined, ...(id === 'c1' && (params.has('asks') || params.has('late')) ? { asks: detachedAsks } : {}),
      ...(id === 'c1' && params.has('goal') ? { aim: MOCK_GOAL } : {}),
      ...(id === 'c1' && params.has('limit') ? { wakes: { chat: 'c1', pending: true, held: null, row: 5, limit: true } } : {}),
      ...(id === 'c1' && background ? { wakes: { chat: 'c1', pending: true, held: background === 'queued' ? null : background as Wakes['held'], row: 5 } } : {}) }),
    chat_earlier: ({ before = OLDER, after = 0 }: { before?: number; after?: number }) => {
      const from = Math.max(after, before - 50);
      return { from, messages: Array.from({ length: before - from }, (_, i) => older(from + i)) };
    },
    chat_context: () => ({ tokens: 412_300, window: 1_048_576, unseen: 10_000, estimated: false }),
    usage_get: () => ({ current: { used: 64, resets: '18:40' }, weekly: { used: 31, resets: '7 Dec' } }),
    // ?nomodels: Gemini's model list cannot be read (&modelmenu opens the menu).
    models_get: () => { if (params.has('nomodels')) throw 'Gemini\u2019s model list could not be read. Try again in a moment.'; return modes; },
    // ?launch=steps|signin|robot|setup|line|failed|fatal|damaged: startup progress, an action, or a fatal error.
  startup_get: () => {
    const l = params.get('launch');
    if (!l) return null;
    const at = l === 'signin' || l === 'robot' ? 2 : l === 'setup' || l === 'failed' ? 3 : l === 'line' ? 4 : 3;
    const ids = ['connection', 'engine', 'signin', 'tools', 'models'] as const;
    return {
      ready: false, started_ms: l === 'line' ? Date.now() - 10_000 : Date.now() + 600_000,
      ...(l === 'fatal' ? { fatal: { title: 'Could not restart Progravity', detail: 'The browser from the last start is still closing. Wait a moment, then restart Progravity.', reason: 'previous_browser_running' as const, action: 'restart' as const } } : {}),
      ...(l === 'damaged' ? { fatal: { title: 'Could not load connection.json', detail: 'A Progravity data file is damaged. Keep it, put a good copy in its place, then restart Progravity.', reason: 'saved_state_corrupt' as const, action: 'restart' as const, file: 'connection.json' as const } } : {}),
      steps: ids.map((id, i) => i < at ? { id, status: 'done' } : i > at ? { id, status: 'waiting' }
        : l === 'signin' ? { id, status: 'needs_user', action: 'sign_in', reason: 'sign_in_required', detail: 'Gemini needs your Google sign-in. Sign in in Gemini’s window.' }
        : l === 'robot' ? { id, status: 'needs_user', action: 'robot_check', reason: 'robot_check', detail: 'Google wants to check you are not a robot. Answer it in Gemini’s window.' }
        : l === 'setup' ? { id, status: 'needs_user', action: 'setup', reason: 'cloudflared_missing', detail: 'The program for the temporary address is missing. Reinstall Progravity, or set up a stable address in Connection settings.' }
        : l === 'failed' ? { id, status: 'failed', action: 'retry', reason: 'tunnel_unavailable', detail: 'The temporary address could not be reached. Check your internet connection, then press Try again.' }
        : { id, status: 'running' }),
    };
  },
    startup_quit: () => undefined,
    diagnostic_report: () => 'Progravity (preview)\nConnection: temporary address\nAccounts: 1\n',
    startup_restart: () => undefined,
    startup_without_file: () => undefined,
    startup_retry: () => undefined,
    accounts_get: () => accounts,
    // ?organize: a pinned chat and an archived one (the chat menu: rename, pin, move, archive).
    // ?interrupted: c2 and c4 were cut off when the app closed (the start-up list); Keep paused takes them off.
    chat_keep_paused: ({ ids }: { ids: string[] }) => { for (const c of chats) if (ids.includes(c.id)) c.interrupted = false; return null; },
    chat_choose_permission: ({ chat, permission }: { chat: string; permission: ChatSummary['permission'] }) => { const c = chats.find(c => c.id === chat); if (c) { c.permission = permission; emit('chat-organized', c); } return c; },
    chat_archive: ({ id, archived }: { id: string; archived: boolean }) => { const c = chats.find(c => c.id === id); if (c) { c.archived = archived; emit('chat-organized', c); } return c; },
    // ?scene=settings&section=storage
    storage_report: () => ({ folders: params.has('copies') ? [
      { kind: 'copies', project: 'p1', chat: 'c1', path: 'C:\\Users\\dev\\.progravity\\copies\\p1\\c1', bytes: 48_200_000, changed: true },
      { kind: 'worktrees', project: 'p1', chat: null, path: 'C:\\Users\\dev\\.progravity\\worktrees\\p1\\export-json', bytes: 212_000_000, changed: false }] : [], total: 412_000_000 + 9_400_000 + 6_100_000 + 2_300_000 + 880_000 + 41_000, partial: false, leftovers: 120_000, parts: [
      { id: 'chats', bytes: 9_400_000, files: 214 }, { id: 'bin', bytes: binned.reduce((n, e) => n + e.bytes, 0), files: binned.length * 4 }, { id: 'browser', bytes: 412_000_000, files: 3810 }, { id: 'undo', bytes: 6_100_000, files: 96 },
      { id: 'checks', bytes: 880_000, files: 7 }, { id: 'looks', bytes: 2_300_000, files: 31 }, { id: 'attachments', bytes: 0, files: 0 },
      { id: 'worktrees', bytes: 0, files: 0 }, { id: 'harness', bytes: 0, files: 0 }, { id: 'other', bytes: 41_000, files: 12 }] }),
    storage_clean: () => 120_000,
    // ?s=settings&section=storage&bin=empty|many: nothing deleted, or more than the first rows show.
    bin_list: () => binned,
    bin_restore: ({ ids }: { ids: string[] }) => {
      const back = binned.filter(e => ids.includes(e.id)).map(e => ({ id: e.id, project: projects.find(p => p.name === e.project)?.id ?? 'chats', title: e.title, updated: e.deleted_at - 5 * MIN }));
      binned = binned.filter(e => !ids.includes(e.id));
      chats.push(...back);
      return { chats: back, notes: ids.includes('b2') ? ["Its worktree was removed with it, so it works in the project's own folder now."] : [], failed: null };
    },
    bin_delete: ({ ids }: { ids: string[] }) => { binned = binned.filter(e => !ids.includes(e.id)); },
    // ?s=settings&section=storage: Export… and Import…. ?import=damaged|same: a file that cannot be read, or one that
    // was imported before.
    export_save: ({ folder }: { folder: string }) => ({ path: `${folder}\\Progravity export 2026-12-22.json`, bytes: 48_200_000, chats: 34, notes: worst ? ['The memory notes of invoice-cli are not in the file: File must be UTF-8 text.'] : [] }),
    import_check: (): ImportCheck => {
      const kind = params.get('import');
      if (kind === 'damaged') throw new Error('This file is damaged, so nothing was imported.');
      const found = (id: string, name: string, path: string, folder: ImportCheck['projects'][0]['folder'], chats: number) => ({ id, name, path, folder, chats });
      return { app: '1.0.13', at: now - 2 * DAY, new: kind === 'same' ? 0 : 34, same: kind === 'same' ? 46 : 12, settings: true, schedules: 2, instructions: true, memory: true,
        projects: kind === 'same' ? [found('i1', 'invoice-cli', 'C:\\Users\\Sam\\code\\invoice-cli', 'here', 0)] : [
          found('i1', pick('invoice-cli', projects[0].name), pick('C:\\Users\\Sam\\code\\invoice-cli', projects[0].path), 'here', 3),
          found('i2', 'portfolio-site', 'C:\\Users\\Sam\\code\\portfolio-site', 'found', 9),
          found('i3', 'thesis', 'D:\\university\\thesis', 'missing', 21),
          ...(worst ? [found('i4', 'shared-drive-tools', '\\\\fileserver01\\engineering\\shared\\tools', 'none', 1)] : [])] };
    },
    import_run: ({ choices }: { choices: ImportChoices }): Imported => ({ chats: 34, same: 12, projects: 2, schedules: choices.schedules ? 2 : 0,
      look: { theme: 'dark', zoom: 1, enterSends: true }, notes: choices.instructions ? ['The global instructions were left out: you have your own here.'] : [] }),
    chat_delete: ({ id }: { id: string }) => { const at = chats.findIndex(c => c.id === id); if (at >= 0) toBin(chats.splice(at, 1)[0]); },
    project_remove: ({ id }: { id: string }) => {
      const own = chats.filter(c => c.project === id);
      for (const c of own) { chats.splice(chats.indexOf(c), 1); toBin(c); }
      projects.splice(projects.findIndex(p => p.id === id), 1);
      return own.map(c => c.id);
    },
    checkpoints_clear: () => 42,
    chat_find: ({ query }: { query: string }) => findMessages(query),
    chat_search: () => [...chats, ...(params.has('organize') ? [{ id: 'c9', project: 'p2', title: 'Old spike: canvas charts', updated: now - 60 * 24 * 60 * MIN, archived: true }] : [])],
    account_switch: ({ id }: { id: string }) => ({ ...accounts, activeId: (accounts.activeId = id) }),
    account_limit_reply: () => undefined, chat_compact: () => undefined,
    // As the core does: Skip takes the request away, Remove and Steer now take the queued message away.
    chat_agents_decide: ({ chat, requestId, keep }: { chat: string; requestId: string; keep: number[] | null }) => {
      const input = store.useApp.getState().input, list = input?.request?.kind === 'agents' ? input.request.agents : [];
      const started = (keep ?? []).map((i, n) => ({ handle: `agent-${n + 1}`, status: n ? 'queued' : 'running', name: list[i].name, task: list[i].brief, steps: 0 }) as typeof agents[number]);
      agents.splice(0, agents.length, ...started);
      for (const agent of started) emit('agent', { parent: chat, agent });
      const last = messages.c1.at(-1)!, step = { ...last.tools!.at(-1)!, summary: keep ? `${started.map(a => a.handle).join(', ')} started` : 'Not started', requestId };
      emit('chat-tool-updated', { chat, reply: last.id!, tool: step });
      emit('chat-input', { chat, input: { ...input!, request: null } });
    },
    chat_request_dismiss: () => { const i = store.useApp.getState().input; if (i) store.useApp.setState({ input: { ...i, request: null } }); },
    chat_queue_edit: ({ id, text }: { id: string; text: string | null }) => {
      const i = store.useApp.getState().input; if (!i) return;
      const edit = (qs: Queued[]) => text === null ? qs.filter(q => q.id !== id) : qs.map(q => (q.id === id ? { ...q, text } : q));
      store.useApp.setState({ input: { ...i, queue: edit(i.queue), steering: edit(i.steering) } });
    },
    chat_steer: ({ queuedId }: { queuedId?: string }) => { const i = store.useApp.getState().input; if (i && queuedId) store.useApp.setState({ input: { ...i, queue: i.queue.filter(q => q.id !== queuedId) } }); },
    chat_handoff_preview: () => ({ tokens: 412_300, preamble: 'Context handoff from the previous Gemini conversation.\n\nOriginal goal:\nAdd a --json flag to the export command.', preamble_tokens: 48, has_snapshot: false }),
    chat_fork: ({ title }: { title?: string | null }) => ({ id: `fork-${Date.now()}`, project: 'p1', title: title || 'Forked chat', updated: Date.now() }),
    // ?upnext=held: Gemini's usage limit holds them until 18:40 today; ?upnext=paused: the queue is paused.
    queue_list: () => {
      if (params.has('upnext')) upnext ??= [
        { id: 'g1', chat: 'c1', title: chats[0].title, project: 'p1', kind: 'message', preview: 'Then update the README section on exports', position: 1, config, attachment_names: [] },
        { id: 'g2', chat: 'c4', title: chats[3].title, project: 'p2', kind: 'message', preview: 'Check the gallery on a slow 3G profile and list what still loads eagerly', position: 2, config, attachment_names: ['network-profile.json'] },
        { id: 'g3', chat: 'c3', title: chats[2].title, project: 'p1', kind: 'message', preview: 'Add a worked example for half-cent rounding', position: 3, config, attachment_names: [] },
        { id: 'g4', chat: 'c1', title: chats[0].title, project: 'p1', kind: 'message', preview: 'And add the flag to the --help text', position: 4, config, attachment_names: [] },
      ];
      // Without ?upnext the open chat's own queue is the whole queue (the ?s=queue scene), so its move
      // buttons work too.
      const open = store.useApp.getState();
      const items = upnext ?? (open.input?.queue ?? []).map(q => ({ id: q.id, chat: open.chat ?? 'c1', title: 'Export command', project: 'p1', kind: q.kind,
        preview: q.text, position: 0, config, attachment_names: q.files ?? [] }));
      return {
        paused: params.get('upnext') === 'paused' ? 'The app restarted. Press Continue to send what waits.' : null,
        held: params.get('upnext') === 'held' || params.has('limit'), held_until: params.get('upnext') === 'held' || params.has('limit') ? resets() : null,
        items: items.map((q, i) => ({ ...q, position: i + 1 })),
        // &two=held says what holds up the message that waits here.
        holds: (params.get('two') === 'held' ? { c1: 'Works in its own copy, because "Fix the login" is changing auth.rs.' } : {}) as Record<string, string>,
      };
    },
    chat_queue_join: () => {
      const i = store.useApp.getState().input; if (!i) return;
      const n = joinable(i.queue);
      store.useApp.setState({ input: { ...i, queue: [{ ...i.queue[0], text: i.queue.slice(0, n).map(q => q.text).join('\n\n') }, ...i.queue.slice(n)] } });
    },
    // As the core does: the message goes just before `before` (any chat) or to the end, and the queue is read again.
    chat_queue_move: ({ chat, id, before }: { chat: string; id: string; before: { chat: string; id: string } | null }) => {
      const move = <T extends { id: string; chat?: string }>(list: T[]) => {
        const from = list.findIndex(q => q.id === id && (q.chat ?? chat) === chat);
        if (from < 0) throw 'That message is no longer waiting: it is being sent or was removed.';
        const [item] = list.splice(from, 1);
        const to = before ? list.findIndex(q => q.id === before.id && (q.chat ?? before.chat) === before.chat) : list.length;
        list.splice(to < 0 ? list.length : to, 0, item);
        return list;
      };
      if (upnext) move(upnext);
      else { const i = store.useApp.getState().input; if (i) store.useApp.setState({ input: { ...i, queue: move([...i.queue]) } }); }
      emit('queue-changed', null);
    },
    ask_state: () => ({ projects: projects.filter(p => p.id !== 'chats').map(p => ({ id: p.id, name: p.name })) }),
    ask_send: () => ({ chat: 'c1', waits: params.has('waits'), tells: true }),
    ask_shortcut_get: () => askShortcut,
    ask_shortcut_set: ({ on, shortcut }: { on: boolean; shortcut: string }) => {
      if (shortcut === 'Ctrl+Alt+G') throw 'Another program uses this combination. Choose another one.';
      return (askShortcut = { on, shortcut, problem: null });
    },
    tray_chats: () => Object.entries(stands()).map(([chat, at]) => ({ chat, title: chats.find(c => c.id === chat)?.title ?? '', ...at })),
  // ?update: a newer version waits; ?update=failed: the last check failed; ?update=busy: Restart is refused.
  update_status: () => params.get('update') === 'failed' ? { state: 'failed', reason: 'offline' }
    : params.has('update') ? { state: 'available', version: '1.2.0', notes: 'A small version about long tasks.\n\n### Better\n\n- **Commands** that outlive their turn now stop by themselves.', date: '2026-12-12T09:00:00Z' }
    : { state: 'current' },
  update_check: () => ({ state: 'current' }),
  update_notes: () => [
    { t: 'p', c: [{ s: 'A small version about long tasks.' }] },
    { t: 'h', l: 3, c: [{ s: 'Better' }] },
    { t: 'ul', items: [[{ s: 'Commands', b: true }, { s: ' that outlive their turn now stop by themselves.' }], [{ s: 'Narrow windows keep the Send button in view.' }], [{ s: 'Everything that changed is in the ' }, { s: 'changelog', href: 'https://github.com/maliktafheem/progravity/blob/main/CHANGELOG.md' }, { s: '.' }]] },
  ],
  update_install: () => {
    if (params.get('update') === 'busy') throw 'busy';
    let percent = 0;
    const tick = setInterval(() => { percent += 20; emit('update-status', percent > 100 ? { state: 'ready' } : { state: 'downloading', percent }); if (percent > 100) clearInterval(tick); }, 400);
  },
    settings_get: () => ({ settings: coreSettings, gpuNow: false, subagentsAvailable: params.has('agents') || params.has('threads') }),
    settings_set: ({ settings }: { settings: CoreSettings }) => { coreSettings = { ...settings, closeToTray: settings.closeToTray ?? true }; },
    data_folder_open: () => {},
    // &term=busy: a dev server still printing (closing asks first); &term=exited: the shell ended, with Restart.
    terminal_open: ({ project, chat, restart }: { project: string; chat?: string; restart?: boolean }) => {
      const term = restart ? null : params.get('term');
      const prompt = 'PS C:\\Users\\dev\\code\\invoice-cli> ';
      const buffer = term === 'busy' ? `${prompt}npm run dev\r\n\r\n  \x1b[32mVITE v6.0.3\x1b[0m  ready in 412 ms\r\n  Local: http://localhost:5173/\r\n`
        : term === 'exited' ? `${prompt}exit 1\r\n` : prompt;
      return { id: 1, project, chat: chat ?? null, running: term !== 'exited', buffer, dropped_bytes: 0, exit_code: term === 'exited' ? 1 : null };
    },
    terminal_write: () => {},
    terminal_resize: () => {},
    terminal_clear: () => {},
    // &term=busy: the shell's job runs a program; &term=guess: the core cannot tell, so the output decides.
    terminal_busy: () => params.get('term') === 'guess' ? null : params.get('term') === 'busy',
    terminal_close: () => {},
    project_main: ({ project }: { project: string }) => {
      const p = state.projects.find(x => x.id === project)!;
      const found = chats.find(c => c.id === p.main_chat);
      if (found) return found;
      const created = { id: `main-${project}`, project, title: 'Main chat', updated: Date.now() };
      chats.unshift(created);
      p.main_chat = created.id;
      return created;
    },
    project_main_set: ({ project, chat }: { project: string; chat: string | null }) => {
      const p = state.projects.find(x => x.id === project)!;
      p.main_chat = chat ?? undefined;
      return { ...p };
    },
    project_goal: ({ project, goal }: { project: string; goal: string }) => {
      const p = state.projects.find(x => x.id === project)!;
      p.goal = goal.trim() || undefined;
      return { ...p };
    },
    goal_start: ({ chat }: { chat: string | null }) => ({ chat: chat ?? 'c1', turn: 9, reply: 'r9' }),
    goal_change: () => {},
    // ?types: this project's languages; &types=none: it has none.
    type_errors_state: () => (params.get('types') === 'none' ? [] : [
      { name: 'TypeScript', state: params.get('types') === 'changed' ? 'changed' : 'found', program: 'node_modules/@typescript/typescript-win32-x64/lib/tsc.exe', get: '' },
      { name: 'Rust', state: 'missing', program: null, get: 'Needs rust-analyzer: rustup component add rust-analyzer' },
    ]),
    project_type_errors: ({ project, on }: { project: string; on: boolean }) => {
      const p = state.projects.find(x => x.id === project)!;
      p.type_errors = on ? {} : undefined;
      return { ...p };
    },
    project_auto_check: ({ project, name }: { project: string; name: string | null }) => {
      const p = state.projects.find(x => x.id === project)!;
      p.auto_check = name ?? undefined;
      return { ...p };
    },
    project_context_folder_add: ({ project, path }: { project: string; path: string }) => {
      const p = state.projects.find(x => x.id === project);
      if (!p) throw new Error('That project no longer exists.');
      const next = { id: `cf-${Date.now()}`, name: path.split(/[\\/]/).filter(Boolean).pop() ?? 'folder', path };
      p.context_folders = [...(p.context_folders ?? []), next];
      return { ...p, context_folders: [...p.context_folders] };
    },
    project_context_folder_remove: ({ project, id }: { project: string; id: string }) => {
      const p = state.projects.find(x => x.id === project);
      if (!p) throw new Error('That project no longer exists.');
      p.context_folders = (p.context_folders ?? []).filter(f => f.id !== id);
      return { ...p, context_folders: [...p.context_folders] };
    },
    project_context_folder_write: ({ project, id, write }: { project: string; id: string; write: boolean }) => {
      const p = state.projects.find(x => x.id === project)!;
      p.context_folders = (p.context_folders ?? []).map(f => (f.id === id ? { ...f, write } : f));
      return { ...p };
    },
    project_context_folder_open: () => {},
    // ?s=settings&section=permissions&rules: some rules, and programs Auto remembers.
    permission_rules_list: () => rules,
    permission_rule_add: () => rules,
    permission_rule_remove: () => rules,
    permission_program_forget: ({ program }: { program: string }) => (rules = { ...rules, programs: rules.programs.filter(p => p !== program) }),
    // ?rewind: the dialog over a chat of 24 turns, some with edited files, over two weeks.
    chat_rewind_preview: () => ({ running: false, turns: !params.has('rewind') ? [] : Array.from({ length: 24 }, (_, i) => ({
      index: i, reply_id: `t${i}`, time: now - (24 - i) * 14 * 60 * MIN, has_checkpoint: i % 3 === 2,
      user_preview: ['Add a --json flag to the export command', 'Now cover it with a test', 'Rename formatRow and update its callers'][i % 3],
      checkpoint_files: i % 3 === 2 ? ['src/commands/export.ts', `src/report-${i}.ts`] : [],
      unrestorable: i === 22 ? ['src/old-format.ts'] : [], restore_point: i >= 22 })) }),
    restore_reply_files: ({ confirm }: { confirm?: string }) => ({ files: ['dist/invoice.js', 'package-lock.json', 'src/commands/export.ts'], skipped: ['.env', 'node_modules'], preview: 'p1', applied: !!confirm }),
    chat_rewind: () => ({ ok: true, applied: true, files: [], rolled_back_replies: 0, new_chat: null, message: null }),
    hooks_status: () => ({
      global_path: 'C:\\Users\\dev\\.progravity\\hooks.json',
      project_path: 'C:\\Users\\dev\\code\\invoice-cli\\.agents\\hooks.json',
      project_enabled: true,
      // ?s=settings&section=instructions&trust shows a project file waiting for approval.
      project_trust: params.has('trust') ? trustReview('hooks.json') : { state: 'absent' },
      global: { ...NO_HOOKS, UserPromptSubmit: params.has('hooks') ? [{ matcher: null, command_label: 'Global hooks.json #1', timeout_ms: 5_000 }] : [] },
      project: { ...NO_HOOKS, Stop: params.has('hooks') ? [{ matcher: null, command_label: 'Project hooks.json #1', timeout_ms: 30_000 }] : [] },
      errors: [],
    }),
    project_config_trust: () => null,
    chat_bang_run: ({ chat, command }: { chat?: string; command: string }) => ({
      chat: chat ?? 'c1',
      entry: { id: `bang-${Date.now()}`, command, exit_code: 0, output: 'Mock command output\n', truncated: false, duration_ms: 42, time: Date.now(), included: true, ...(chat && store.useApp.getState().running === chat ? { later: true } : {}) },
    }),
    chat_bang_toggle: ({ id, included }: { id: string; included: boolean }) => store.useApp.getState().pendingBangs.map(b => (b.id === id ? { ...b, included } : b)),
    mcp_servers_list: () => ({
      global_path: 'C:\\Users\\dev\\.progravity\\mcp.json',
      project_path: 'C:\\Users\\dev\\code\\invoice-cli\\.agents\\mcp.json',
      project_enabled: true,
      project_trust: params.has('trust') ? trustReview('mcp.json') : { state: 'absent' },
      servers: [],
      errors: [],
    }),
    mcp_server_refresh: ({ name }: { name: string }) => ({ name, source: 'global', enabled: true, running: false, tools: [], error: null }),
    // ?schedules: one that runs daily with its last runs, one paused.
    schedules_list: () => (!params.has('schedules') ? [] : [
      { id: 's1', project: 'p1', name: 'Morning test sweep', prompt: 'Run the tests and the type check. Tell me what broke since yesterday, with the commit that did it, and change nothing.', kind: 'turn', permission: 'plan', cadence: { type: 'daily', hour: 9, minute: 0 }, enabled: true, last_run_at: now - 5 * 60 * MIN, next_run_at: now + 19 * 60 * MIN, last_chat: 'c2', last_status: 'finished',
        history: [{ at: now - 53 * 60 * MIN, chat: null, status: 'skipped', error: 'Gemini was not connected.' }, { at: now - 29 * 60 * MIN, chat: 'c2', status: 'failed', error: 'The usage limit was reached.' }, { at: now - 5 * 60 * MIN, chat: 'c2', status: 'finished', error: null }] },
      { id: 's2', project: 'p2', name: 'Weekly dependency look', prompt: 'List outdated dependencies and what each update would change.', kind: 'turn', permission: 'ask', cadence: { type: 'weekly', weekday: 1, hour: 8, minute: 30 }, enabled: false, last_run_at: null, next_run_at: null, last_chat: null, last_status: null, history: [] },
    ]) as never,
    // &older adds an earlier finished run still waiting for a decision (PR #11 finding 3).
    harness_run_list: () => harnessScene && harnessScene !== 'start' ? [harnessRun(), ...(params.has('older') ? [{
      ...harnessRun(), id: 'run0', task: 'Fix the date parser so ISO week numbers round-trip', created_at: now - 2 * 24 * 60 * MIN,
      stage: { kind: 'done' as const }, record: { ...harnessRun().record!, attempt: null, adopted: [] },
    }] : [])] : [],
    harness_run_start: ({ task }: { task: string }) => ({ ...harnessRun(), task, stage: { kind: 'base' }, chats: [], record: { attempts: {}, edits: {}, pool: [], selection: null, reflection: null, adopted: [], attempt: null } }),
    harness_run_pause: () => ({ ...harnessRun(), stage: { kind: 'paused', reason: 'Paused by the owner.', resume_at: null } }),
    harness_run_resume: () => harnessRun(),
    harness_run_stop: () => ({ ...harnessRun(), stage: { kind: 'stopped' } }),
    harness_run_result: () => ({
      run: harnessRun(), attempt_diff: harnessDiff, attempt_parts: params.has('parts') ? 3 : 1,
      reply: 'Added `--json` to `export`. It prints the rows as pretty JSON and skips the CSV writer. `npm test` passes, including a new case for an empty export.',
      notes: harnessRun().record!.edits.final!.notes,
      files: [
        { path: 'AGENTS.md', status: 'changed', adopted: false, before: '# invoice-cli\n\nUse pnpm.\nKeep functions small.\n', after: '# invoice-cli\n\nUse pnpm.\nKeep functions small.\n\n## Before you reply\n\n- Run `pnpm test -- export` after changing the export command.\n' },
        { path: '.agents/skills/export-check/SKILL.md', status: 'added', adopted: false, before: null, after: '---\nname: export-check\ndescription: How the CSV and JSON writers are tested.\n---\n\nThe writers share fixtures in test/fixtures/rows.ts.\n' },
      ],
    }),
    harness_attempt_part: ({ part }: { part: number }) => `diff --git a/src/rows-${part}.ts b/src/rows-${part}.ts\n--- a/src/rows-${part}.ts\n+++ b/src/rows-${part}.ts\n@@ -1,1 +1,2 @@\n export const rows = [];\n+export const part = ${part};\n`,
    harness_apply_attempt: () => ['src/commands/export.ts', 'test/export.test.ts'],
    harness_discard_attempt: () => harnessRun(),
    harness_adopt_file: ({ path }: { path: string }) => ({ ...harnessRun(), record: { ...harnessRun().record!, adopted: [path] } }),
    harness_library_get: () => harnessScene ? {
      index: '- 2026-12-09 run 7f3a: chose `base`; 0 harness file(s) offered; lesson: A question about the tax rules\n- 2026-12-11 run run1: chose `final`; 2 harness file(s) offered; lesson: A task adds an output format to an existing command\n',
      experience: '\n## 2026-12-11 run run1\n\ncue: A task adds an output format to an existing command\nlesson: Point the agent at the existing writer tests before it starts.\nevidence: Base wrote a new fixture and missed the empty case.\nconfidence: medium\n',
    } : { index: '', experience: '' },
    schedule_upsert: ({ input }: { input: Record<string, unknown> }) => ({ ...input, id: `sched-${Date.now()}`, last_run_at: null, next_run_at: Date.now() + 900_000, last_chat: null, last_status: null, history: [] }),
    schedule_delete: () => null,
    schedule_toggle: () => ({ id: 'sched', project: 'p1', name: 'Check', prompt: 'Run tests', permission: 'plan', cadence: { type: 'interval', minutes: 60 }, enabled: false, last_run_at: null, next_run_at: null, last_chat: null, last_status: null, history: [] }),
    schedule_run_now: () => ({ id: 'sched', project: 'p1', name: 'Check', prompt: 'Run tests', permission: 'plan', cadence: { type: 'interval', minutes: 60 }, enabled: true, last_run_at: Date.now(), next_run_at: Date.now() + 3_600_000, last_chat: 'c1', last_status: 'queued', history: [] }),
    local_bridge_status: () => ({ ...otherApps }),
    local_bridge_set: ({ enabled, allowFullAccess, askHere }: { enabled: boolean; allowFullAccess?: boolean; askHere?: boolean }) => Object.assign(otherApps, { enabled, running: enabled }, allowFullAccess == null ? {} : { allow_full_access: allowFullAccess }, askHere == null ? {} : { ask_here: askHere }) && { ...otherApps },
    git_review_bundle: ({ scope }: { scope: 'uncommitted' | 'base' }) => ({
      scope,
      branch: 'feat/export-json',
      base: 'main',
      files: [{ path: 'src/commands/export.ts', status: 'M', added: 9, removed: 2, binary: false }],
      diff: '--- a/src/commands/export.ts\n+++ b/src/commands/export.ts\n@@ -1,2 +1,3 @@\n+export const json = true;\n',
      truncated: false,
      skipped_hidden: 0,
    }),
    attach_pick: ({ paths }: { paths: string[] }) => ({ files: paths.map((p, i) => ({ id: `f${Date.now()}${i}`, name: p.split(/[\\/]/).pop()!, size: 248_000, image: /\.(png|jpe?g)$/i.test(p) })), refused: [] }),
    spell_suggest: ({ word }: { word: string }) => (word === 'recieve' ? ['receive', 'relieve', 'reprieve'] : []),
    project_add: ({ path }: { path: string }) => ({ id: 'p9', name: path.split(/[\\/]/).pop()!, path }),
    // The app's own folder and file picker (Add project, or + in the composer).
    browse_places: () => [
      { name: 'Home', path: 'C:\\Users\\dev', kind: 'home' }, { name: 'Desktop', path: 'C:\\Users\\dev\\Desktop', kind: 'desktop' },
      { name: 'Documents', path: 'C:\\Users\\dev\\Documents', kind: 'documents' }, { name: 'Downloads', path: 'C:\\Users\\dev\\Downloads', kind: 'downloads' },
      { name: 'Pictures', path: 'C:\\Users\\dev\\Pictures', kind: 'pictures' },
      { name: 'invoice-cli', path: 'C:\\Users\\dev\\code\\invoice-cli', kind: 'project' },
      { name: 'Local Disk (C:)', path: 'C:\\', kind: 'drive' }, { name: 'Data (D:)', path: 'D:\\', kind: 'drive' },
    ],
    browse_list: ({ path, files }: { path: string; files: boolean }) => {
      if (path.endsWith('nope')) throw new Error('This folder could not be opened.');
      const parts = path.replace(/\\$/, '').split('\\');
      const dirs = [...MOCK_DIRS, ...(madeDirs[path] ?? [])].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' }));
      const docs = [['Quarterly report 2026.pdf', 1_248_000], ['Screenshot 2026-12-04 101422.png', 182_000], ['notes.txt', 2_100], ['budget.xlsx', 48_300], ['Progravity export 2026-12-20.json', 48_200_000]] as const;
      return {
        path, parent: parts.length > 1 ? (parts.length === 2 ? `${parts[0]}\\` : parts.slice(0, -1).join('\\')) : null,
        entries: [...dirs.map(name => ({ name, dir: true, size: null, modified: now - 86_400_000 * 3 })),
          ...(files ? docs.map(([name, size], i) => ({ name, dir: false, size, modified: now - 3_600_000 * (i + 1) * 7 })) : [])],
      };
    },
    browse_create_dir: ({ parent, name }: { parent: string; name: string }) => {
      const n = name.trim();
      if (!n) throw new Error('Type a name for the new folder.');
      if (/[\\/:*?"<>|]/.test(n)) throw new Error('A folder name cannot contain \\ / : * ? " < > | or control characters.');
      if ([...MOCK_DIRS, ...(madeDirs[parent] ?? [])].some(d => d.toLowerCase() === n.toLowerCase())) throw new Error('A folder with that name already exists.');
      (madeDirs[parent] ??= []).push(n);
      return `${parent.replace(/\\$/, '')}\\${n}`;
    },
    attach_add: ({ paths }: { paths: string[] }) => ({ files: paths.map((p, i) => ({ id: `d${Date.now()}${i}`, name: p.split(/[\\/]/).pop()!, size: 1000, image: false })), refused: [] }),
    attach_read: () => { throw new Error('no preview in the mock'); },
    agents_list: ({ chat }: { chat: string }) => ((params.has('agents') || params.has('threads')) && chat === 'c1' ? agents : []),
    // As the core does: a queued one ends at once, a running one a moment later.
    agents_cancel: ({ chat, handle }: { chat: string; handle: string | null }) => {
      const tell = (a: typeof agents[number], status: string) => emit('agent', { parent: chat, agent: { ...a, chat: undefined, status } });
      for (const a of agents.filter(a => ['queued', 'running'].includes(a.status) && (!handle || a.handle === handle))) {
        tell(a, a.status === 'queued' ? 'cancelled' : 'stopping');
        setTimeout(() => tell(a, 'cancelled'), 600);
      }
    },
    // A running one finishes its step first.
    agents_pause: ({ chat, paused }: { chat: string; paused: boolean }) => {
      for (const a of agents.filter(a => ['queued', 'running'].includes(a.status) || a.paused)) {
        a.paused = paused;
        if (!paused) { a.status = a.handle === 'agent-4' ? 'queued' : 'running'; a.error = undefined; }
        else if (a.status === 'running') setTimeout(() => { if (a.paused) emit('agent', { parent: chat, agent: Object.assign(a, { status: 'interrupted', chat: a.chat }) }); }, 600);
        emit('agent', { parent: chat, agent: { ...a } });
      }
    },
    // As the core does with the sample above: its changes clash, so it goes on.
    agents_bring_back: ({ chat, handle }: { chat: string; handle: string }) => {
      const a = agents.find(a => a.handle === handle)!, clash = !!(a.copy as { why?: string | null }).why;
      Object.assign(a, clash ? { status: 'queued', copy: copies.clash } : { copy: copies.back });
      emit('agent', { parent: chat, agent: { ...a } });
      return clash;
    },
    agents_drop_copy: ({ chat, handle }: { chat: string; handle: string }) => {
      const a = agents.find(a => a.handle === handle)!;
      a.copy = undefined;
      emit('agent', { parent: chat, agent: { ...a } });
    },
    agents_looked: ({ chat, handle }: { chat: string; handle: string }) => {
      const a = agents.find(a => a.handle === handle);
      if (a) emit('agent', { parent: chat, agent: { ...Object.assign(a, { looked: true }) } });
    },
    // A running one reads it with its next step, any other goes on with it.
    agents_write: ({ chat, handle, text }: { chat: string; handle: string; text: string }) => {
      const a = agents.find(a => a.handle === handle);
      if (!a) throw 'No such subagent in this chat.';
      a.said = [...(a.said ?? []), { id: `w${Date.now()}`, text }];
      if (['done', 'failed', 'interrupted', 'cancelled'].includes(a.status) && !a.paused) Object.assign(a, { status: 'queued', waiting: 'Waiting for a free subagent page (3 at once).', error: undefined });
      emit('agent', { parent: chat, agent: { ...a } });
    },
    agents_unwrite: ({ chat, handle, id }: { chat: string; handle: string; id: string }) => {
      const a = agents.find(a => a.handle === handle)!;
      a.said = a.said?.filter(s => s.id !== id);
      emit('agent', { parent: chat, agent: { ...a } });
    },
    project_open: () => undefined,
    // Git for the panel (?git): a feature branch with uncommitted work and a comparison with main.
    git_status: () => (params.has('git') ? {
      repo: true, branch: pick('feat/json-export', 'aleksandra/NOTIF-1284-benachrichtigungseinstellungen-migration-backfill'), upstream: 'origin/feat/json-export', ahead: pick(1, 1284), behind: 0, base: 'main',
      uncommitted: [
        { path: pick('src/commands/export.ts', longFile), status: 'M', added: 9, removed: 2, binary: false },
        { path: 'test/export-json.test.ts', status: '?', added: 24, removed: 0, binary: false },
        { path: 'docs/old-export.md', status: 'D', added: 0, removed: 31, binary: false },
        ...bigFolder,
      ],
      staged: params.has('big') ? [] : [
        { path: 'src/commands/export.ts', status: 'M', added: 9, removed: 2, binary: false },
      ],
      unstaged: [
        { path: 'test/export-json.test.ts', status: '?', added: 24, removed: 0, binary: false },
        { path: 'docs/old-export.md', status: 'D', added: 0, removed: 31, binary: false },
        ...bigFolder,
      ],
      ...(params.has('big') ? { filters_off: ['nbstripout'] } : {}),
      vs_base: { added: 41, removed: 35, files: [
        { path: 'src/commands/export.ts', status: 'M', added: 17, removed: 4, binary: false },
        { path: 'src/writers/csv.ts -> src/writers/table.ts', status: 'R', added: 0, removed: 0, binary: false },
      ] },
    } : { repo: false }),
    // The pull request of the branch (?git&pr=off|offer|main|draft|open|passed|merged|notool|signedout|noaccess); ?pr alone: open.
    pr_status: ({ look }: { look: boolean }) => mockPulls(look),
    pr_states: ({ links }: { links: PullLink[] }) => links.map(l => ({ ...l, title: l.number === 18 ? 'Ask for every price once' : 'Cover checkout with a test', state: l.number === 18 ? 'merged' : 'open', checks: l.number === 18 ? null : 'failed', conflicts: false } as PullStanding)),
    pr_open: async () => { await wait(400); prNow = 'draft'; return { number: 18, url: 'https://github.com/acme/invoice-cli/pull/18' }; },
    pr_comment: async ({ text, answers }: { text: string; answers?: number }) => {
      await wait(300);
      const to = PR_COMMENTS.find(c => c.id === answers);
      PR_COMMENTS.push({ ...PR_COMMENTS[0], id: 100 + PR_COMMENTS.length, kind: to ? 'line' : 'talk', author: 'you', mine: true, member: true, text, path: to?.path ?? null, line: to?.line ?? null, answers: answers ?? null, resolved: null, at: new Date().toISOString() });
    },
    pr_collect: ({ seenIn, number, comments }: { seenIn?: string; number: number; comments: number[] }) => ({
      chat: seenIn ?? chats[0].id,
      entry: { id: 'pr1', command: comments.length ? `Comment from pull request #${number}` : `Failed checks of pull request #${number}`, exit_code: null, output: 'Failed on commit 4ee4aed: windows', truncated: false, duration_ms: 900, time: Date.now(), included: true, page: `https://github.com/acme/invoice-cli/pull/${number}` },
    }),
    pr_watch: ({ chat, on }: { chat: string; on: boolean }) => { prWatch = on ? { chat, on: true, phase: 'told', trouble: null } : null; },
    git_branch_create: () => { prNow = 'offer'; },
    git_stage_file: () => null,
    git_unstage_file: () => null,
    git_stage_hunk: () => null,
    git_unstage_hunk: () => null,
    git_worktree_create: ({ project, branch, title }: { project: string; branch?: string; title?: string }) => {
      const id = `wt${Date.now().toString(36)}`;
      const name = branch || `progravity/${id}`;
      const created = {
        id, project, title: title || `Worktree: ${name}`, updated: Date.now(),
        worktree: { root: `C:\\Users\\dev\\.progravity\\worktrees\\${project}\\${id}`, path: `C:\\Users\\dev\\.progravity\\worktrees\\${project}\\${id}`, branch: name, base: '4ee4aed9c1b07f5f3d5e2d1a0b9c8d7e6f5a4b3c' },
      };
      chats.unshift(created);
      emit('chat-organized', created);
      return created;
    },
    git_worktree_handoff: ({ chat, mode, remove }: { chat: string; mode: 'apply' | 'merge'; remove?: boolean }) => {
      const found = chats.find(c => c.id === chat);
      const branch = found?.worktree?.branch ?? 'progravity/wt';
      if (remove && found) { found.worktree = null; emit('chat-organized', found); }
      return { mode, branch, removed: !!remove, summary: mode === 'merge' ? 'Merged the worktree commits into the original checkout.' : 'Applied the worktree patch to the original checkout.' };
    },
    git_worktree_remove: ({ chat }: { chat: string }) => {
      const found = chats.find(c => c.id === chat);
      if (found) { found.worktree = null; emit('chat-organized', found); }
    },
    git_suggest_message: () => 'Update export.ts and 2 more files',
    git_commit: () => (params.has('slowcommit') ? new Promise((_, reject) => { endCommit = reject; }) : { sha: '4ee4aed', summary: 'Update export.ts' }),
    git_commit_stop: () => endCommit?.('The commit was stopped, with the hooks it ran.'),
    // Agent files, commands and project files for Settings → Instructions, the @ and / pickers and the file tree.
    instructions_get_global: () => ({ text: '# How I work\n\n- Prefer small, reviewable diffs.\n- Run the tests before saying something works.\n- Write plain English in docs.\n', path: 'C:\\Users\\dev\\.progravity\\AGENTS.md', version: 'v1' }),
    instructions_get_local: () => ({ text: '', path: 'C:\\Users\\dev\\code\\invoice-cli\\AGENTS.local.md', version: 'v1' }),
    instructions_set_global: () => 'v2', instructions_set_local: () => 'v2', memory_set: () => 'v2', prompts_save: () => null, prompts_delete: () => null,
    memory_get: ({ scope }: { scope: string }) => ({ text: scope === 'global' ? '- 2026-12-02: The user prefers pnpm over npm.\n' : '', path: '', version: 'v1' }),
    agent_files_status: () => ({ project_enabled: true, counts: { skills: 2, commands: 1, agents: 1, rules: 3 }, errors: [{ scope: 'project', name: 'skills/broken', reason: 'SKILL.md has no description.' }], files: [
      { scope: 'global', path: 'AGENTS.md', bytes: 182, included: true },
      { scope: 'project', path: 'AGENTS.md', bytes: 2_410, included: true },
      { scope: 'project', path: 'CLAUDE.md', bytes: 900, included: false },
    ] }),
    styles_list: () => ownStyles,
    aside_list: () => asides,
    aside_ask: ({ chat, question }: { chat: string; question: string }) => {
      const aside: Aside = { id: asides.length + 1, question, state: 'asking', blocks: [], model: null, error: null };
      const say = (change: Partial<Aside>) => { const now = { ...asides.find(a => a.id === aside.id)!, ...change }; asides = asides.map(a => (a.id === now.id ? now : a)); emit('aside', { chat, aside: now }); };
      asides = [...asides, aside];
      if (question.includes('…')) return aside;
      setTimeout(() => say(question.includes('fail') ? { state: 'failed', error: 'Gemini did not answer. Try again.' } : { state: 'answered', model: '3 Neon', blocks: [
        { t: 'p', c: [{ s: 'In ' }, { s: 'src/commands/export.ts', code: true }, { s: '. Gemini added the flag there, beside the CSV writer.' }] },
        { t: 'p', c: [{ s: 'The chat does not say why it is not in a file of its own.' }] },
      ] }), 60);
      return aside;
    },
    aside_stop: ({ chat, id }: { chat: string; id: number }) => { asides = asides.map(a => (a.id === id ? { ...a, state: 'stopped' } : a)); emit('aside', { chat, aside: asides.find(a => a.id === id)! }); },
    styles_save: ({ scope, name, text, description }: { scope: 'global' | 'project'; name: string; text: string; description?: string }) => { ownStyles = [...ownStyles.filter(s => s.name !== name), { name, text, description, scope }].sort((a, b) => a.name.localeCompare(b.name)); },
    styles_delete: ({ name }: { name: string }) => { ownStyles = ownStyles.filter(s => s.name !== name); },
    chat_style: ({ chat, style }: { chat: string | null; style: string | null }) => { const c = chats.find(c => c.id === chat); if (c) { c.style = style ?? undefined; emit('chat-organized', { ...c }); } },
    prompts_list: () => [
      { name: 'explain', description: 'Explain the selected code', scope: 'builtin' },
      { name: 'release', description: 'Bump the version and write the changelog', 'argument-hint': '<version>', scope: 'project', path: 'x' },
      { name: 'review', description: 'Review the current changes', scope: 'builtin' },
      { name: 'security-review', description: 'Look for security problems in the current changes', scope: 'builtin' },
      { name: 'simplify', description: 'Make the current changes simpler, same behaviour', scope: 'builtin' },
      { name: 'test', description: 'Test the current change', scope: 'builtin' },
      { name: 'verify', description: 'Run the program and see that the change works', scope: 'builtin' },
    ],
    files_find: ({ query }: { query: string }) => ({ truncated: false, paths: ['src/commands/export.ts', 'src/commands/import.ts', 'test/export.test.ts', 'src/writers/csv.ts'].filter(p => [...query].every(c => p.includes(c))) }),
    files_list: ({ dir }: { dir?: string }) => ({ truncated: false, entries: dir ? [{ name: 'export.ts', dir: false, size: 5_400, dimmed: false }, { name: 'import.ts', dir: false, size: 2_100, dimmed: false }]
      : [{ name: 'node_modules', dir: true, size: 0, dimmed: true }, { name: 'src', dir: true, size: 0, dimmed: false }, { name: 'test', dir: true, size: 0, dimmed: false }, { name: 'package.json', dir: false, size: 812, dimmed: false }, { name: 'README.md', dir: false, size: 3_900, dimmed: false }] }),
    files_read: ({ path }: { path: string }) => shownFile(path),
    files_image: () => new TextEncoder().encode(board.chart).buffer,
    files_page: ({ page }: { page: number }) => pdfPage(page),
    files_open: () => undefined,
    git_diff: () => ({ text: tools[4].detail ?? '', truncated: false }),
  };
  const store = await import('./store');
  store.useApp.setState({ project: 'p1', chat: scene === 'new' || scene === 'welcome' ? null : params.get('chat') ?? 'c1' });
  const theme = params.get('theme');
  if (theme === 'light' || theme === 'dark') store.setTheme(theme);
  if (params.has('data') && !params.has('bare')) {
    // Dev-only Demo / Worst case switch, at the top centre over the empty middle of the title bar.
    const bar = document.createElement('div');
    bar.style.cssText = 'position:fixed;top:5px;left:50%;transform:translateX(-50%);z-index:99999;display:flex;gap:2px;padding:2px;border-radius:7px;background:#d4d4d8;font:12px system-ui;-webkit-app-region:no-drag';
    for (const [value, label] of [['demo', 'Demo data'], ['worst', 'Worst case']]) {
      const b = document.createElement('button');
      b.textContent = label;
      b.style.cssText = `padding:2px 10px;border:0;border-radius:5px;color:#18181b;background:${params.get('data') === value ? '#fff' : 'transparent'}`;
      b.onclick = () => { params.set('data', value); location.search = params.toString(); };
      bar.append(b);
    }
    document.body.append(bar);
  }
  if (params.get('files')) {
    // Design review of the attachment chips: a screenshot (drawn here), a document and a long name.
    const c = Object.assign(document.createElement('canvas'), { width: 160, height: 100 });
    const g = c.getContext('2d')!;
    g.fillStyle = '#e8eefc'; g.fillRect(0, 0, 160, 100); g.fillStyle = '#4285f4'; g.fillRect(14, 16, 90, 10); g.fillStyle = '#9aa6bd'; g.fillRect(14, 36, 130, 6); g.fillRect(14, 48, 110, 6);
    const preview = c.toDataURL();
    store.useApp.setState({ draft: 'Why does the total on this invoice differ from the CSV export?', attachments: [
      { id: 'a1', name: 'Screenshot 2026-12-02 101422.png', size: 182_000, image: true, preview },
      { id: 'a2', name: 'invoice-2026-11.pdf', size: 248_000, image: false },
      { id: 'a3', name: 'export-with-a-rather-long-file-name.csv', size: 3_400_000, image: false },
    ] });
    messages.c2 = [{ role: 'user', text: 'What is wrong with this export?', files: [{ name: 'export.csv', size: 3_400_000 }, { name: 'Screenshot 2026-12-02 101422.png', size: 182_000, image: true }] }, ...messages.c2.slice(1)];
  }
  // ?interrupted: c2's last reply was cut off by the app closing (its steps saved, no answer). ?partial: with its text so far.
  if (params.has('partial')) messages.c2 = [...messages.c2.slice(0, -1), { ...messages.c2.at(-1)!, done: undefined, partial: true, error: 'The app closed before Gemini finished this reply.',
    segments: { work: messages.c2.at(-1)!.segments!.work, answer: [{ t: 'p', c: [{ s: 'Fixed. ' }, { s: 'parseDate', code: true }, { s: ' now uses the invoice’s own' }] }] } }];
  if (params.has('interrupted')) messages.c2 = [...messages.c2.slice(0, -1), { id: 'r9', role: 'gemini', mode: 'Neon High · Full access', tools: [{ name: 'list_files', ok: true, summary: '3 entries' }, { name: 'exec_command', ok: true, args: { cmd: 'Start-Sleep 20' } }] }];
  if (params.get('agent')) setTimeout(() => void store.openAgent(params.get('agent')), 600);
  if (params.get('diff')) setTimeout(() => void store.openDiff(params.get('diff')), 600);
  // &comment: a comment on a diff line, shown in the diff and above the composer.
  if (params.has('comment')) setTimeout(() => store.addComment({ path: params.get('diff') ?? 'src/commands/export.ts', line: 46, removed: false, code: '+    process.stdout.write(JSON.stringify(rows, null, 2));', text: 'Pretty-print this with two spaces so it is readable in a terminal.' }), 700);
  if (params.get('file')) setTimeout(() => void store.openFile(params.get('file')), 600);
  // ?browse=folder|files: the app's own picker (Add project, or + in the composer).
  if (params.get('browse')) setTimeout(() => void (params.get('browse') === 'files' ? store.pickFiles() : store.addProject()), 500);
  // ?fold: open every reply's work; ?accountmenu: the account switcher at the foot of the sidebar.
  if (params.has('fold')) setTimeout(() => document.querySelectorAll<HTMLElement>('[data-fold]').forEach(b => b.click()), 900);
  if (params.has('chatmenu')) setTimeout(() => document.querySelector<HTMLElement>('[aria-label^="More for Add a --json"]')?.click(), 900);
  if (params.has('modelmenu')) setTimeout(() => document.querySelector<HTMLElement>('[data-model-menu]')?.click(), 900);
  if (params.has('modemenu')) setTimeout(() => document.querySelector<HTMLElement>('[data-mode-menu]')?.click(), 900);
  // &picked: three chats selected in the sidebar, with the bar for Move to project and Archive.
  // &palette=words: what Search (Ctrl+K) finds, also in messages; &openfound opens the first one.
  const type = (field: HTMLInputElement | null, text: string) => {
    if (!field) return;
    field.focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(field, text);
    field.dispatchEvent(new Event('input', { bubbles: true }));
  };
  if (params.has('palette')) setTimeout(() => { store.setPalette(true); setTimeout(() => type(document.querySelector('[role="dialog"] input'), params.get('palette')!), 100); }, 500);
  if (params.has('openfound')) setTimeout(() => document.querySelector<HTMLElement>('[data-palette-id^="found-"]')?.click(), 1200);
  // ?quit[=chat|command]: Quit was chosen while 2 chats and a command (or one of them) still run.
  if (params.has('quit')) setTimeout(() => emit('quit-asked', { chats: params.get('quit') === 'command' ? 0 : params.get('quit') === 'chat' ? 1 : 2, commands: params.get('quit') !== 'chat',
    // ?quit=runner: commands that can go on, one in the terminal, and a chat that waits for the reset
    ...(params.get('quit') === 'runner' ? { chats: 0, commands: false, terminal: true, waiting: ['c2'], until: Date.now() + 70 * 60_000, runners: ['python train.py --epochs 40 --data ./data/images'] } : {}) }), 900);
  // ?look: Gemini set itself a next look, and the long command could be cut short.
  if (params.has('look')) setTimeout(() => {
    emit('chat-wake', { chat: 'c1', pending: true, held: null, row: 3, look: { at: Date.now() + 25 * 60_000, reason: 'The training writes its first result after about 20 minutes.' } });
    emit('long-run-check', { chat: 'c1', text: 'A long run starts. What could cut it short: the usage limit is near, it runs on battery.' });
  }, 900);
  if (params.has('rewind')) setTimeout(() => store.openRewindDialog('c1'), 900);
  // ?handoff=compact|fork: Compact this chat, or Continue in a new chat.
  if (params.has('handoff')) setTimeout(() => store.openHandoffDialog('c1', params.get('handoff') === 'fork' ? 'fork' : 'compact'), 900);
  // ?worktree=new|back: a new chat in a worktree, or bringing c1's work back.
  if (params.get('worktree') === 'new') setTimeout(() => store.openWorktreeCreate('p1'), 900);
  if (params.get('worktree') === 'back') setTimeout(() => {
    store.useApp.setState(s => ({ chats: s.chats.map(c => (c.id === 'c1' ? { ...c, worktree: { root: 'C:\\Users\\dev\\.progravity\\worktrees\\w1', path: 'C:\\Users\\dev\\.progravity\\worktrees\\w1', branch: 'progravity/json-flag', base: '4ee4aed9c1b0' } } : c)) }));
    store.openWorktreeHandoff('c1');
  }, 900);
  if (params.has('picked')) setTimeout(() => store.useApp.setState({ picked: [...document.querySelectorAll<HTMLElement>('[data-chat-row]')].slice(0, 3).map(el => el.dataset.chatRow!) }), 900);
  if (params.has('term')) setTimeout(() => store.useApp.setState({ terminalOpen: true }), 600);
  if (params.has('planmenu')) setTimeout(() => document.querySelector<HTMLElement>('[aria-label="Other ways to approve"]')?.click(), 900);
  const press = (label: string) => [...document.querySelectorAll<HTMLElement>('button')].find(b => b.textContent?.trim() === label)?.click();
  if (params.has('undo')) setTimeout(() => press('Undo'), 900);
  // ?deleted: a chat was just deleted, with its Undo.
  if (params.has('deleted')) setTimeout(() => void store.deleteChat('c2'), 900);
  if (params.get('undo') === 'done') setTimeout(() => press('Undo edits'), 1300);
  if (params.get('undo') === 'force') { setTimeout(() => press('Undo edits'), 1300); setTimeout(() => press('Replace anyway'), 1700); }
  if (params.has('resend')) setTimeout(() => press('Send again…'), 900);
  if (params.get('cmd')) setTimeout(() => void store.openCommand(Number(params.get('cmd'))), 900);
  if (params.get('check')) setTimeout(() => void store.openCheck(params.get('check')), 900);
  if (harnessScene === 'result') setTimeout(() => void store.openHarnessResult('run1'), 900);
  if (harnessScene === 'start') setTimeout(() => void store.openHarnessStart('c1'), 900);
  if (params.get('fileline')) setTimeout(() => void store.openFile('src/commands/export.ts', Number(params.get('fileline'))), 900);
  if (params.has('accountmenu')) setTimeout(() => document.querySelector<HTMLElement>('[aria-label^="Google account:"]')?.click(), 900);
  if (params.get('pending')) setTimeout(() => store.useApp.setState({ held: [{ chat: null, project: 'p1', text: 'Add a test', draft: true, perm: 'ask', files: [], mentions: [], command: null }] }), 400);
  if (params.has('nav')) setTimeout(() => store.useApp.setState({ navOpen: true }), 600);
if (params.get('draft')) setTimeout(() => { store.setDraft(params.get('draft')!); document.getElementById('prompt')?.focus(); }, 700);
  if (scene === 'settings') setTimeout(() => store.openSettings((params.get('section') as never) ?? 'general'), 300);
  // The core says the queue changed when a chat's input does; Up next and the move buttons read it then.
  if (inputs[scene]) setTimeout(() => { store.useApp.setState({ input: inputs[scene] }); emit('queue-changed', null); }, 300);
  if (params.has('upnext')) setTimeout(() => store.useApp.setState({ running: 'c2', turn: 3, live: { blocks: [], status: 'Reading the parser', tools: [], segments: null, started: Date.now() - 40_000, heard: Date.now() - 40_000 } }), 300);
  if (scene === 'live' || scene === 'ask' || scene === 'shot' || scene === 'queue' || scene === 'limit') {
    setTimeout(() => {
      const last = messages.c1[1];
      messages.c1 = [messages.c1[0], { ...last, blocks: [], tools: [] }];
      store.useApp.setState({ messages: messages.c1, running: 'c1', turn: 1, ...(scene === 'queue' ? { draft: 'Also print a summary line' } : {}) });
      store.useApp.setState({
        live: {
          // &between: the text Gemini wrote between its steps, placed live.
          ...(params.has('between') ? (() => {
            const p = (s: string) => ({ t: 'p' as const, c: [{ s }] });
            const a = p('I will read the export command and its tests first.'), b = p('The flag fits next to --csv. Now the JSON writer and a test.'), c = p('Running the export tests to check the new flag.');
            return { blocks: [a, b, c], segments: { work: [{ blocks: [a] }, { tool: 0 }, { tool: 1 }, { blocks: [b] }, { tool: 2 }, { tool: 3 }, { tool: 4 }], answer: [c] } };
          })() : { blocks: [], segments: null }),
          // &thought[=text]: what Gemini thinks now, one line (also with &between).
          ...(params.has('thought') ? { thought: params.get('thought') || 'Checking how the export command writes its rows' } : {}),
          // &quiet: nothing new from Gemini for 2 minutes and 10 seconds.
          status: params.has('thought') ? 'Thinking' : 'Reading the test suite', started: Date.now() - (params.has('quiet') ? 300_000 : 74_000), heard: Date.now() - (params.has('quiet') ? 130_000 : 2_000),
          tools: tools.slice(0, scene === 'ask' ? 6 : 5),
          offer: scene === 'limit' ? { chat: 'c1', turn: 1, fromId: 'default', fromLabel: 'Account 1', toId: 'a2', toLabel: 'Account 2', reset: 'Limit resets at 18:40', automatic: params.has('auto'), due: Date.now() + 96_000 } : null,
          ask: scene === 'shot' ? { id: 8, kind: 'call', tool: 'screenshot', args: { window: 'invoice-cli preview', question: 'Does the preview show the JSON option?' }, due: Date.now() + 42_000 }
            : scene === 'limit' ? null
            : scene === 'ask' && params.has('action') ? { id: 9, kind: 'call', tool: 'run_action', args: { action: { definition: { name: 'build', program: 'npm', args: ['run', 'build'], folder: 'packages/cli', timeout_ms: 300_000 }, program_path: 'C:\\Program Files\\nodejs\\node.exe', launch_args: ['C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js', 'run', 'build'] }, changes: params.get('action') === 'changed' ? ['Project input changed: packages/cli/package.json'] : [] }, due: Date.now() + 42_000 }
            : scene === 'ask' && params.has('rule') ? { id: 10, kind: 'call', tool: 'exec_command', args: { cmd: 'cargo test --workspace', yield_ms: 10000, purpose: 'Runs all tests, to see that the change breaks nothing.' }, due: Date.now() + 42_000,
                suggest_rule: { kind: 'command', pattern: 'cargo test' } }
            // &new: Auto asks once about programs new to the project (&new=one: a single one).
            : scene === 'ask' && params.has('new') ? { id: 12, kind: 'call', tool: 'exec_command', args: { cmd: 'ffmpeg -i docs/demo.mov -vf scale=960:-1 docs/demo.gif; gifsicle -O3 docs/demo.gif -o docs/demo.min.gif', yield_ms: 10000 }, due: Date.now() + 42_000, new_programs: params.get('new') === 'one' ? ['ffmpeg'] : ['ffmpeg', 'gifsicle'] }
            // ?s=ask&note: a memory note that every project would read.
            : scene === 'ask' && params.has('note') ? { id: 12, kind: 'call', tool: 'remember', args: { scope: 'global', text: 'Use British spelling in every document and commit message.\nAsk before adding a dependency, also a small one, and name what it would replace.' }, due: Date.now() + 42_000 }
            : scene === 'ask' && params.has('long') ? { id: 11, kind: 'call', tool: 'exec_command', args: { cmd: 'npm ci --no-audit --no-fund --prefer-offline --loglevel=error && npm run build -- --mode production --sourcemap && npm test -- --runInBand --reporters=default --coverage && Remove-Item -Recurse -Force dist-old', workdir: 'packages/cli', yield_ms: 10000, purpose: 'Installs the packages this project lists, builds and tests it, and removes the old build folder.' }, due: Date.now() + 42_000 }
            : scene === 'ask' ? { id: 7, kind: 'call', tool: 'exec_command', stays: true, args: { cmd: 'npm run build && npm test', workdir: 'packages/cli', yield_ms: 10000, purpose: 'Builds the command line tool and runs its tests.' }, due: Date.now() + 42_000 } : null,
        },
      });
    }, 300);
  }
  const listeners = new Map<string, ((p: unknown) => void)[]>();
  const emit = (event: string, payload: unknown) => listeners.get(event)?.forEach(h => h(asSent(payload)));
  // ?two: Gemini works in c4, a chat of another project, at the same time (&two=asks: it waits for an approval there).
  const startSecond = () => {
    messages.c4 = [{ role: 'user', text: 'Load the pictures when they come into view' }, { id: 'r40', role: 'gemini', blocks: [], time: Date.now() }];
    emit('chat-started', { chat: 'c4', turn: 40, reply: 'r40', id: 'q40', text: 'Load the pictures when they come into view', permission: 'ask' });
    emit('chat-tool', { chat: 'c4', turn: 40, tool: { name: 'read_file', args: { path: 'src/gallery.ts' }, ok: true, preview: '140 lines' } });
    emit('chat', { chat: 'c4', turn: 40, done: false, blocks: [{ t: 'p', c: [{ s: 'The gallery loads every picture at once.' }] }], status: 'Working' });
    if (params.get('two') === 'asks') emit('chat-approval', { chat: 'c4', turn: 40, ask: { id: 40, kind: 'call', tool: 'exec_command', args: { cmd: 'npm run build' }, left_ms: 95_000 } });
  };
  // ?snapshot: Gemini writes its handoff notes in c1's old conversation.
  if (params.has('snapshot')) setTimeout(() => emit('compact-snapshot', { chat: 'c1', turn: 9, status: 'running' }), 300);
  // ?menu=edit|link: our right-click menu as WebView2 would ask for it over the message box or a link.
  if (params.get('menu')) setTimeout(() => emit('context-menu', {
    id: 1, x: 420, y: 300, editable: params.get('menu') === 'edit', link: params.get('menu') === 'link' ? 'https://example.com/docs' : null, selection: params.get('menu') === 'edit' ? 'recieve' : null, kind: 'page',
    items: params.get('menu') === 'edit' ? [
      { id: 50, name: 'spellCheckSuggestion', label: 'receive', enabled: true, separator: false },
      { id: 51, name: 'spellCheckAddToDictionary', label: 'Add to dictionary', enabled: true, separator: false },
      { id: 0, name: 'separator', label: '', enabled: true, separator: true },
      { id: 1, name: 'undo', label: 'Undo', enabled: true, separator: false }, { id: 2, name: 'redo', label: 'Redo', enabled: false, separator: false },
      { id: 0, name: 'separator', label: '', enabled: true, separator: true },
      { id: 3, name: 'cut', label: 'Cut', enabled: true, separator: false }, { id: 4, name: 'copy', label: 'Copy', enabled: true, separator: false },
      { id: 5, name: 'paste', label: 'Paste', enabled: true, separator: false }, { id: 6, name: 'pasteAndMatchStyle', label: 'Paste as plain text', enabled: true, separator: false },
      { id: 0, name: 'separator', label: '', enabled: true, separator: true },
      { id: 7, name: 'selectAll', label: 'Select all', enabled: true, separator: false },
      { id: 0, name: 'separator', label: '', enabled: true, separator: true },
      { id: 8, name: 'inspectElement', label: 'Inspect', enabled: true, separator: false },
    ] : [{ id: 9, name: 'back', label: 'Back', enabled: false, separator: false }, { id: 10, name: 'copyLinkLocation', label: 'Copy link', enabled: true, separator: false }],
  }), 900);
  return {
    invoke: (async (cmd: string, args?: object) => {
      if (!handlers[cmd]) throw `The mock has no ${cmd}.`;
      return asSent(await handlers[cmd](args as never));
    }) as Bridge['invoke'],
    listen: (event: string, handle: (p: never) => void) => {
      if (event === 'chat-started' && params.has('two') && !listeners.has(event)) setTimeout(startSecond, 500);
      listeners.set(event, [...(listeners.get(event) ?? []), handle as (p: unknown) => void]);
    },
    win: { minimize() {}, toggleMaximize() {}, close() {}, startDragging() {}, isMaximized: async () => params.has('max'), onResized() {} },
    // The browser has no page zoom to set from script; CSS zoom stands in for the design mock.
    setZoom: scale => { document.documentElement.style.zoom = String(scale); },
    setTheme: () => {},
    version: async () => '1.0.7',
    paste: async (name: string, bytes: ArrayBuffer) => ({ id: `p${Date.now()}`, name, size: bytes.byteLength, image: /\.(png|jpe?g|gif|webp)$/i.test(name) }),
    onDragDrop: () => {},
  };
}
