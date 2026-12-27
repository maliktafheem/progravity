// Live smoke tests of the real app (release or debug) through its UI window, over a WebView2
// DevTools port on 127.0.0.1. Test runs only: start the app with
//   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333
// (and PROGRAVITY_PROJECT=<scratch folder> on debug builds), then restart it without those settings.
// It drives only the app's own window (tauri.localhost), never Gemini's page.
//
//   node scripts/smoke.mjs eval '<js>'                         run JS in the app window, print the result
//   node scripts/smoke.mjs send '<prompt>' <answer> <mode>     new chat, send, answer approvals, print the turn
//   node scripts/smoke.mjs follow '<prompt>' <answer> <mode>   the same in the chat that is open (a follow-up)
//        answer: allow | deny | plan (switch to Plan when the first approval shows)
//        mode:   plan | ask | accept_edits | auto | full_access (picked before sending)
//   node scripts/smoke.mjs shot <out.png> [width height]       screenshot the app window
//   node scripts/smoke.mjs second '<prompt>' <mode> [project]  while a `send` runs: a second new chat, in the open project or the named one
//        through the hollow host (debug builds with PROGRAVITY_EXPERIMENT and a spare relay entry).
//        Waits for its end (PROGRAVITY_CUTOFF, default 300 s) and prints its saved reply and steps.
// Options for send/follow, as environment variables:
//   PROGRAVITY_MODEL=<label> PROGRAVITY_LEVEL=<label>  pick the model and thinking level from the app's menu first
//                                        After testing, restore the model in the menu or remove
//                                        localStorage['progravity.mode'] and reload the app window.
//                                        Gemini also keeps the last model used on its page.
//   PROGRAVITY_CUTOFF=<seconds>                 stop the turn (real Stop button) when nothing happened that
//                                        long after Send: no approval, step or answer (default 300)
//                                        Total cap is 300 seconds or PROGRAVITY_CUTOFF, whichever is longer.
//   PROGRAVITY_EXPECT=<text>                    the answer must contain this text (use it in every loop: an
//                                        answer can look fine and still be wrong). Gemini's own
//                                        error answers ("Something went wrong") always fail a run.
//   PROGRAVITY_STEPS=<n>                        at least this many steps must have run
//   PROGRAVITY_ASK_DELAY=<seconds>              wait this long after an approval appears before answering it
//   PROGRAVITY_FILES=<path>|<path>...           paste these files into the composer first, as Ctrl+V
//                                        would (small test files: their bytes pass through here)
import fs from 'node:fs';
import geminiFailures from '../src-tauri/src/gemini-failures.json' with { type: 'json' };
// The core recovers only from the four exact answers it has seen. A test is stricter: a short plain
// answer in the same words is a failure too, so a new wording of Gemini's error never counts as a pass.
function geminiFailed(answer) {
  const text = answer.trim().toLowerCase().replaceAll('’', "'").replace(/\s+/g, ' ');
  return geminiFailures.includes(text) ||
    (text.length < 200 && /something went wrong|encounter(ed|ing) an error|having a hard time|try (your request )?again/.test(text));
}

// An automatic continuation (an open plan, a reply that broke off) has its own synthetic user row. Count only the
// replies after our submission, and never accept a different user's follow-up.
function savedSequence(messages, previous, prompt) {
  const start = previous == null ? 0 : messages.findIndex(m => m.id === previous) + 1;
  const rows = messages.slice(start);
  if (!rows.length || rows.length % 2 || !rows.at(-1)?.done) return false;
  if ((previous != null && !start) || (rows[0].text ?? '').trim() !== prompt) return null;
  const steps = [];
  for (let i = 0; i < rows.length; i += 2) {
    const user = rows[i], reply = rows[i + 1];
    if (user.role !== 'user' || reply.role !== 'gemini' || !reply.id || !reply.done) return null;
    if (i && (!user.wake?.length || !user.wake.every(w => w.plan || w.cut) || (rows[i - 1].error && !user.wake.some(w => w.cut)))) return null;
    steps.push(...(reply.tools ?? []));
  }
  return steps;
}

const [cmd, a, b, c] = process.argv.slice(2);
const turnCmd = cmd === 'send' || cmd === 'follow';
const cutoff = Number(process.env.PROGRAVITY_CUTOFF ?? 300) * 1000;
const minSteps = Number(process.env.PROGRAVITY_STEPS ?? 0);
const askDelay = Number(process.env.PROGRAVITY_ASK_DELAY ?? 0) * 1000;
let askSeenAt = 0;
const MODE_LABELS = { plan: 'Plan', ask: 'Ask first', accept_edits: 'Accept edits', auto: 'Auto', full_access: 'Full access' };
const MODES = Object.keys(MODE_LABELS);
const files = (process.env.PROGRAVITY_FILES ?? '').split('|').filter(Boolean);
if (turnCmd && ((!a?.trim() && !files.length) || !['allow', 'deny', 'plan'].includes(b) || !MODES.includes(c))) {
  throw new Error('Usage: send|follow <prompt> <allow|deny|plan> <plan|ask|accept_edits|auto|full_access>');
}
if (turnCmd && files.length > 10) throw new Error('PROGRAVITY_FILES takes up to 10 files.');
if (turnCmd && (!Number.isFinite(cutoff) || cutoff <= 0 || !Number.isSafeInteger(minSteps) || minSteps < 0)) {
  throw new Error('PROGRAVITY_CUTOFF must be positive and PROGRAVITY_STEPS must be a non-negative integer');
}
const PORT = +(process.env.PROGRAVITY_DEVTOOLS_PORT || 9333);
const devtoolsHint = 'Start the app with WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333, or set PROGRAVITY_DEVTOOLS_PORT to the port it is listening on.';
let targets;
try {
  const res = await fetch(`http://127.0.0.1:${PORT}/json`);
  if (res.ok === false) throw new Error(`HTTP ${res.status}`);
  targets = await res.json();
  if (!Array.isArray(targets)) throw new Error('unexpected JSON response');
} catch (err) {
  const detail = err?.cause?.code || err?.cause?.errors?.[0]?.code || err?.cause?.message || err?.message;
  throw new Error(
    `Could not reach the WebView2 DevTools port on 127.0.0.1:${PORT}${detail ? ` (${detail})` : ''}. ${devtoolsHint}`,
    { cause: err },
  );
}
const main = targets.find(t => t.type === 'page' && /^(?:https?:\/\/tauri\.localhost|tauri:\/\/localhost)(?:\/|$)/.test(t.url) && !/[?&]view=(?:tray|ask)(?:&|$)/.test(t.url));
if (!main) {
  console.error(`App window not found on DevTools port 127.0.0.1:${PORT} (no tauri.localhost page target). ${devtoolsHint}`);
  process.exit(1);
}
const ws = new WebSocket(main.webSocketDebuggerUrl);
await new Promise((ok, fail) => { ws.onopen = ok; ws.onerror = fail; });
let n = 0;
const wait = new Map();
ws.onmessage = m => { const d = JSON.parse(m.data); wait.get(d.id)?.(d); wait.delete(d.id); };
const cdp = (method, params = {}) => new Promise(r => { const id = ++n; wait.set(id, r); ws.send(JSON.stringify({ id, method, params })); });
const ev = async expression => {
  const d = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (d.error || d.result?.exceptionDetails) throw new Error(d.error?.message || d.result.exceptionDetails.exception?.description || 'Evaluation failed');
  return d.result.result?.value;
};
const sleep = ms => new Promise(r => setTimeout(r, ms));
// The UI exposes `window.progravity` (state and the actions its menus call) for this script.
async function pickMode(mode) {
  await ev(`progravity.setPerm(${JSON.stringify(mode)})`);
  for (let i = 0; i < 100; i++) {
    // `perm` stays null while the chat's own mode is the one asked for, so read what the message box shows.
    if (await ev(`!progravity.state().switching && [...document.querySelectorAll('form button')].some(b => b.textContent.trim() === ${JSON.stringify(MODE_LABELS[mode])})`)) return mode;
    await sleep(100);
  }
  throw new Error(`Mode did not switch to ${mode}`);
}

if (cmd === 'eval') console.log(JSON.stringify(await ev(a), null, 1));

if (cmd === 'second') {
  if (!a?.trim() || !MODES.includes(b)) throw new Error('Usage: second <prompt> <plan|ask|accept_edits|auto|full_access> [project name]');
  const t0 = Date.now();
  const r = await ev(`new Promise(async (ok, fail) => {
    const s = progravity.state();
    const name = ${JSON.stringify(c ?? null)};
    const project = s.projects.find(p => (name ? p.name === name : p.id === s.project))?.id;
    if (!project) return fail(new Error(name ? 'No project has that name' : 'No project is open'));
    let turn = null;
    const ended = new Set();
    const timer = setTimeout(() => fail(new Error('No end within ${cutoff / 1000} s')), ${cutoff});
    const done = () => { clearTimeout(timer); unlisten(); ok(turn); };
    const unlisten = await window.__TAURI__.event.listen('chat', e => {
      if (!e.payload.done) return;
      // By its chat: in a folder where another chat works it waits for its copy first, and has no turn yet.
      if (e.payload.chat === turn?.chat) done(); else ended.add(e.payload.chat);
    });
    try {
      turn = await window.__TAURI__.core.invoke('chat_send', { chat: null, project, text: ${JSON.stringify(a)},
        mode: s.choice.mode ?? null, level: s.choice.level ?? null, permission: ${JSON.stringify(b)}, files: null });
    } catch (e) { clearTimeout(timer); unlisten(); return fail(new Error(String(e))); }
    if (ended.has(turn.chat)) done();
  })`);
  const chat = await ev(`window.__TAURI__.core.invoke('chat_get', { id: ${JSON.stringify(r.chat)} })`);
  const reply = chat.messages.at(-1);
  console.log(JSON.stringify({ seconds: Math.round((Date.now() - t0) / 1000), url: chat.url,
    steps: (reply.tools ?? []).map(t => `${t.name} | ${t.ok ? 'ok' : 'failed'} | ${t.summary}`),
    reply: JSON.stringify(reply.blocks ?? reply.text).slice(0, 400), apart: reply.apart ?? null, error: reply.error ?? null }, null, 1));
  const blocks = reply.blocks ?? [];
  const plain = blocks.length <= 2 && blocks.every(b => b.t === 'p' && b.c.every(s => !s.code && !s.href));
  if (reply.error || reply.role !== 'gemini' || !blocks.length ||
      (plain && geminiFailed(blocks.map(b => b.c.map(s => s.s).join('')).join(' ')))) process.exitCode = 1;
}

if (cmd === 'shot') {
  if (b) await cdp('Emulation.setDeviceMetricsOverride', { width: +b, height: +c, deviceScaleFactor: 1, mobile: false });
  await sleep(400);
  const shot = await cdp('Page.captureScreenshot', { format: 'png' });
  if (b) await cdp('Emulation.clearDeviceMetricsOverride');
  fs.writeFileSync(a, Buffer.from(shot.result.data, 'base64'));
  console.log('saved', a);
}

if (turnCmd) {
  const t0 = Date.now();
  const connected = () => ev(`progravity.state().conn === 'connected' && (document.querySelector('[data-conn]')?.dataset.conn ?? 'ok') === 'ok'`);
  for (let i = 0; i < 120 && !(await connected()); i++) await sleep(500);
  if (!(await connected())) throw new Error('Connection timed out');
  if (await ev(`progravity.state().running != null || progravity.state().sending`)) throw new Error('Another send is active');
  if (await ev(`!!(progravity.state().attachments.length || progravity.state().attaching)`)) throw new Error('The composer already has files. Remove them before running a smoke turn.');
  if (cmd === 'follow' && !(await ev(`progravity.state().chat`))) throw new Error('No chat is open to follow up in');
  console.log('mode:', await pickMode(c));
  const model = process.env.PROGRAVITY_MODEL;
  const level = process.env.PROGRAVITY_LEVEL;
  if (model || level) {
    const available = await ev(`(() => {
      const { modes, choice } = progravity.state();
      const requested = ${JSON.stringify(model || null)} || choice.mode;
      return modes?.modes.find(m => requested ? m.label === requested : m.on);
    })()`);
    if (!available) throw new Error(`Gemini's model menu is still loading or lacks "${model ?? 'the current model'}"`);
    if (level && !available.levels?.some(l => l.label === level)) throw new Error(`"${available.label}" does not offer level "${level}"`);
  }
  for (const [part, label] of [['mode', model], ['level', level]]) {
    if (label) await ev(`progravity.pick(${JSON.stringify(part)}, ${JSON.stringify(label)})`);
  }
  if (cmd === 'send') await ev(`progravity.newChat()`);
  if (files.length) {
    const { basename } = await import('node:path');
    const items = files.map(p => ({ name: basename(p), b64: fs.readFileSync(p).toString('base64') }));
    const names = await ev(`(async () => {
      const dt = new DataTransfer();
      for (const f of ${JSON.stringify(items)}) dt.items.add(new File([Uint8Array.from(atob(f.b64), c => c.charCodeAt(0))], f.name));
      document.getElementById('prompt').dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
      await new Promise(r => setTimeout(r, 100));
      for (let i = 0; i < 100 && progravity.state().attaching; i++) await new Promise(r => setTimeout(r, 100));
      return progravity.state().attachments.map(a => a.name);
    })()`);
    if (JSON.stringify(names) !== JSON.stringify(items.map(f => f.name))) throw new Error(`Not attached: ${await ev('progravity.state().notice') || names.join(', ')}`);
  }
  const previous = await ev(`progravity.state().messages.at(-1)?.id ?? null`);
  const sequence = `(${savedSequence})(progravity.state().messages, ${JSON.stringify(previous)}, ${JSON.stringify(a.trim())})`;
  await ev(`progravity.setDraft(${JSON.stringify(a)})`);
  await sleep(300);
  // Send with the real button, as a user would.
  const started = await ev(`(() => { const b = document.querySelector('button[type=submit][aria-label="Send"]');
    if (!b || b.disabled) return false; b.click(); return progravity.state().sending || progravity.state().running != null; })()`);
  if (!started) throw new Error('The composer did not submit the prompt');
  const sent = Date.now();
  const totalCap = Math.max(cutoff, 300_000);
  const asks = [];
  let switched = false, activity = false;
  const idle = () => ev(`progravity.state().running == null && !progravity.state().sending && !document.querySelector('article[data-live]')`);
  for (;;) {
    await sleep(500);
    if (b === 'plan') {
      const title = !switched && await ev(`document.querySelector('article[data-live] [data-ask] h3')?.textContent`);
      if (title) { asks.push(`${title} -> switched to ${await pickMode('plan')}`); switched = true; }
    } else {
      const label = b === 'deny' ? 'Deny' : 'Allow';
      const pending = await ev(`!!document.querySelector('article[data-live] [data-ask]')`);
      if (!pending) askSeenAt = 0; else if (!askSeenAt) askSeenAt = Date.now();
      const title = pending && Date.now() - askSeenAt >= askDelay && await ev(`(() => { const ask = document.querySelector('article[data-live] [data-ask]');
        // The button also shows its key ("AllowCtrl+Enter"); it reads "Allow once" when the card also offers
        // "Allow and remember". "Deny and tell Gemini why" is another button.
        const btn = ask && [...ask.querySelectorAll('button')].find(x => ['${label}', '${label} once'].includes(x.firstChild?.textContent?.trim()) && !x.disabled);
        if (!btn) return null; btn.click(); return ask.querySelector('h3')?.textContent; })()`);
      if (title) asks.push(`${title} -> ${label}`);
    }
    // Submission and dispatch can be separated by an idle interval during compaction.
    if (await idle()) {
      const saved = await ev(`(() => {
        const state = progravity.state();
        const wake = state.wakes?.[state.chat];
        if (wake?.plan && wake.pending && !wake.held) return false;
        const steps = ${sequence};
        return steps === null ? 'different prompt' : !!steps;
      })()`);
      if (saved === true) break;
      if (saved || await ev(`!!document.querySelector('[role=alert]')`)) throw new Error('No matching saved reply for this prompt');
    }
    activity ||= asks.length > 0 || await ev(`!!document.querySelector('article[data-live] [data-step], article[data-live] [data-ask]')
      || [...document.querySelectorAll('article[data-live] .prose')].some(el => el.innerText.trim())`);
    const elapsed = Date.now() - sent;
    if ((!activity && elapsed >= cutoff) || elapsed >= totalCap) {
      const reason = elapsed >= totalCap ? 'total time limit' : 'no activity';
      let clicked = false;
      for (let j = 0; j < 40 && !(await idle()); j++) {
        clicked ||= await ev(`(() => {
          const stop = document.querySelector('button[aria-label="Stop"]:not([disabled])');
          stop?.click();
          return !!stop;
        })()`);
        await sleep(500);
      }
      const stopped = await idle();
      const result = clicked ? (stopped ? 'Stop took' : 'Stop did not take')
        : stopped ? 'Turn ended before Stop was available' : 'Stop button was unavailable';
      throw new Error(`Cut after ${Math.round(elapsed / 1000)} s (${reason}). ${result}`);
    }
  }
  if (b === 'plan' && !switched) throw new Error('No approval appeared for the switch to Plan');
  await sleep(500); // the saved reply replaces the live one
  const turn = await ev(`(() => { const t = [...document.querySelectorAll('article[data-turn]')].pop();
    const meta = t?.querySelector('[data-meta]');
    return { meta: meta && [...meta.children].map(e => e.textContent).join(' | '),
      // From the saved reply: the turn's work folds away once the answer shows (chat window v3).
      steps: (${sequence})
        .map(x => [x.name, x.ok ? 'ok' : 'failed', x.summary ?? ''].join(' | ')),
      project: progravity.state().projects.find(p => p.id === progravity.state().project)?.path,
      plain: (() => { const p = t?.querySelector('.prose'); return !!p && p.children.length <= 2 &&
        [...p.children].every(b => b.tagName === 'P') && !p.querySelector('code,a'); })(),
      // A reply with headings or code renders as several .prose blocks: read them all.
      answer: t && [...t.querySelectorAll('.prose')].map(p => p.innerText).join('\\n').trim(), error: t?.querySelector('[data-error]')?.textContent,
      notice: document.querySelector('[role=alert]')?.textContent ?? null }; })()`);
  if (!turn.answer || turn.error || turn.notice) throw new Error(JSON.stringify(turn));
  // Gemini's generic failure, shown as its answer, is not an answer (seen after successful tool
  // calls, 2026-12-02); a run must never count it as a pass.
  if (turn.steps.length && /(?:because (?:no|zero|0) tool calls (?:were|are) available|session started with (?:zero|0) remaining tool calls)/i.test(turn.answer)) {
    throw new Error('Gemini denied tool access despite recorded steps');
  }
  if (turn.plain && geminiFailed(turn.answer)) {
    throw new Error(`Gemini answered with an error: ${JSON.stringify(turn)}`);
  }
  if (process.env.PROGRAVITY_EXPECT && !turn.answer.includes(process.env.PROGRAVITY_EXPECT)) throw new Error(`Answer lacks "${process.env.PROGRAVITY_EXPECT}": ${JSON.stringify(turn)}`);
  if (turn.steps.length < minSteps) throw new Error(`Fewer than ${minSteps} steps: ${JSON.stringify(turn)}`);
  console.log(JSON.stringify({ seconds: Math.round((Date.now() - t0) / 1000), afterSend: Math.round((Date.now() - sent) / 1000),
    asks, ...turn, answer: turn.answer.slice(0, 400) }, null, 1));
}
ws.close();
