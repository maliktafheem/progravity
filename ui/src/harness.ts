// Harness² runs in plain words: the stages a run goes through, how far it got, and what to tell the
// owner before it starts. Pure functions, so the panel, the dialog and the tests share one reading.
import type { HarnessEdit, HarnessLabel, HarnessRun, HarnessStage, Usage } from './tauri';

/** What each output is, in the owner's words. INV and DOM are Harness²'s two editing dimensions. */
export const LABEL_NAME: Record<HarnessLabel, string> = {
  base: 'Your current harness',
  inv: 'How-it-works edit',
  dom: 'Codebase-knowledge edit',
  final: 'Combined edit',
};

type StageKey = 'base' | 'propose' | 'probe' | 'compose' | 'final' | 'select' | 'reflect';
const ORDER: StageKey[] = ['base', 'propose', 'probe', 'compose', 'final', 'select', 'reflect'];
const TITLE: Record<StageKey, string> = {
  base: 'Attempt with your harness',
  propose: 'Propose two edits',
  probe: 'Try the edits',
  compose: 'Combine the edits',
  final: 'Attempt with the combined edit',
  select: 'Pick the best output, blind',
  reflect: 'Write the lesson',
};

export type StepState = 'done' | 'current' | 'todo' | 'skipped' | 'failed';
export interface HarnessStep { key: StageKey; title: string; state: StepState; detail: string }

/** A stage a run is working on, has paused in, or that ended it. */
function position(run: HarnessRun): number | 'done' | null {
  const stage: HarnessStage = run.stage.kind === 'paused' ? run.resume ?? { kind: 'base' } : run.stage;
  if (stage.kind === 'done') return 'done';
  const i = ORDER.indexOf(stage.kind as StageKey);
  return i >= 0 ? i : null;
}

function editLine(e: HarnessEdit | undefined): string {
  if (!e) return '';
  switch (e.outcome.kind) {
    case 'changed': {
      const n = e.outcome.changes.length;
      return `changed ${n} ${n === 1 ? 'file' : 'files'}`;
    }
    case 'keep_base': return 'kept your harness';
    case 'invalid': return 'proposed an edit that failed checks';
    case 'failed': return 'did not finish';
  }
}

const upper = (s: string) => s && s[0].toUpperCase() + s.slice(1);

/** One line per stage: what happened, or that it has not happened yet. */
export function harnessSteps(run: HarnessRun): HarnessStep[] {
  const r = run.record;
  const at = position(run);
  const ended = run.stage.kind === 'failed' || run.stage.kind === 'stopped';
  // A failed or stopped run ended in the first stage it had not finished.
  const reached = at === 'done' ? ORDER.length : at ?? (ended ? firstOpen(run) : 0);
  return ORDER.map((key, i) => {
    let state: StepState = at === 'done' || i < reached ? 'done' : i === reached ? (ended ? (run.stage.kind === 'failed' ? 'failed' : 'todo') : 'current') : 'todo';
    let detail = '';
    if (key === 'base' || key === 'final') {
      const a = r?.attempts[key];
      if (a?.same_as) { detail = `Not needed: same harness as ${LABEL_NAME[a.same_as].toLowerCase()}`; if (state === 'done') state = 'skipped'; }
      else if (a?.error) detail = a.error;
      else if (a && state === 'done') detail = a.delivered ? 'Delivered' : 'Did not deliver';
    } else if (key === 'propose') {
      const parts = (['inv', 'dom'] as const).filter(l => r?.edits[l]).map(l => `${LABEL_NAME[l]} ${editLine(r?.edits[l])}`);
      detail = upper(parts.join('; '));
    } else if (key === 'probe') {
      const runs = (['inv', 'dom'] as const).filter(l => r?.attempts[l]);
      const tried = runs.filter(l => !r?.attempts[l]?.same_as);
      if (state === 'done' && runs.length && !tried.length) { state = 'skipped'; detail = 'Not needed: neither edit changed the harness'; }
      else if (runs.length) detail = tried.map(l => `${LABEL_NAME[l]}: ${r?.attempts[l]?.error ?? (r?.attempts[l]?.delivered ? 'delivered' : 'did not deliver')}`).join('; ');
    } else if (key === 'compose') {
      const e = r?.edits.final;
      if (e && !e.chat && e.outcome.kind === 'keep_base' && state === 'done') { state = 'skipped'; detail = 'Not needed: no edit to combine'; }
      else detail = upper(editLine(e));
    } else if (key === 'select') {
      const s = r?.selection;
      if (s && !s.chat && state === 'done') { state = 'skipped'; detail = 'Not needed: only one distinct output'; }
      else if (s) detail = `Picked: ${LABEL_NAME[s.choice].toLowerCase()}`;
    } else if (key === 'reflect') {
      const x = r?.reflection;
      if (x?.error) detail = x.error;
      else if (x?.experience) detail = x.experience.lesson;
    }
    return { key, title: TITLE[key], state, detail };
  });
}

/** The first stage a run has no record of finishing (for a run that ended early). */
function firstOpen(run: HarnessRun): number {
  const r = run.record;
  if (!r?.attempts.base || r.attempts.base.error) return 0;
  if (!r.edits.inv || !r.edits.dom) return 1;
  if (!r.attempts.inv || !r.attempts.dom) return 2;
  if (!r.edits.final) return 3;
  if (!r.attempts.final) return 4;
  if (!r.selection) return 5;
  return 6;
}

const DAY = 24 * 60 * 60 * 1000;

/** The harness files a finished run offers: the changes of the edit whose harness made the chosen output. */
export function harnessOffered(run: HarnessRun): string[] {
  const label = run.record?.selection?.harness;
  const outcome = label && label !== 'base' ? run.record?.edits[label]?.outcome : undefined;
  return outcome?.kind === 'changed' ? outcome.changes.map(c => c.path) : [];
}

/** Whether the panel shows a run: while it works or waits; once done, until the owner decided about the
 *  attempt and, for a week, while offered harness files wait; a day after it failed, so the error can be
 *  read. A stopped run needs nothing more. */
export function harnessShown(run: HarnessRun, now: number): boolean {
  switch (run.stage.kind) {
    case 'stopped': return false;
    case 'done': {
      if (run.record?.attempt == null) return true;
      const adopted = new Set(run.record.adopted);
      return now - run.created_at < 7 * DAY && harnessOffered(run).some(p => !adopted.has(p));
    }
    case 'failed': return now - run.created_at < DAY;
    default: return true;
  }
}

/** What the panel shows from the project's runs (newest first): the newest run still worth showing,
 *  and older finished runs that still wait for a decision, so a newer run never hides them. */
export function harnessPanelRuns(runs: HarnessRun[], now: number): { run: HarnessRun | null; waiting: HarnessRun[] } {
  const shown = runs.filter(r => harnessShown(r, now));
  return { run: shown[0] ?? null, waiting: shown.slice(1).filter(r => r.stage.kind === 'done') };
}

export const harnessEnded = (run: HarnessRun) => ['done', 'failed', 'stopped'].includes(run.stage.kind);

/** How a run stands, in one sentence. `time` formats a moment for display. */
export function harnessStatus(run: HarnessRun, time: (ms: number) => string): string {
  const s = run.stage;
  switch (s.kind) {
    case 'done': return 'Finished. The result is ready for you to review.';
    case 'stopped': return 'Stopped.';
    case 'failed': return `Ended with an error: ${s.error}`;
    case 'paused': return s.resume_at ? `${s.reason.replace(/\.?$/, '.')} Resumes at ${time(s.resume_at)}.` : s.reason;
    default: {
      const step = harnessSteps(run).find(x => x.state === 'current');
      const working = step ? `Working: ${step.title.toLowerCase()}.` : 'Working.';
      // The core says why the step's prompt has not started yet (no free page, a page connecting).
      return run.waiting ? `${working} ${run.waiting.replace(/\.?$/, '.')}` : working;
    }
  }
}

/** Gemini chats the run has opened so far; each is one Neon High turn or a little more. */
/** The run's Gemini chats as the panel names them: every chat the run opened, and how many have
 *  finished their job (a recorded attempt, edit or pick). The core opens a stage's chats before it
 *  sends to them, so a run paused right after counts chats that never got a prompt (PR #11 finding 6). */
export function harnessChats(run: HarnessRun): string {
  const r = run.record;
  const done = new Set<string>();
  for (const a of Object.values(r?.attempts ?? {})) if (a?.chat && (a.delivered || a.error)) done.add(a.chat);
  for (const e of Object.values(r?.edits ?? {})) if (e?.chat) done.add(e.chat);
  if (r?.selection?.chat) done.add(r.selection.chat);
  const opened = Math.max(run.chats.length, done.size);
  if (!opened) return '';
  const chats = (n: number) => `${n} Gemini ${n === 1 ? 'chat' : 'chats'}`;
  // A finished run's lesson chat records no chat id, so a finished run counts every chat it opened.
  return done.size === opened || run.stage.kind === 'done' ? chats(opened) : `${done.size} of ${chats(opened)} finished`;
}

/** The points of the 5-hour window (or the week) a run's usage readings add up to: a reading below
 *  the one before means the window reset, so it counts from zero (the core only records them). Other chats
 *  running at the same time count too, so it is an upper bound for the run alone. */
export function harnessUsed(points: { current: number; weekly: number }[] | undefined, weekly = false): number {
  let sum = 0;
  for (let i = 1; i < (points?.length ?? 0); i++) {
    const a = weekly ? points![i - 1].weekly : points![i - 1].current;
    const b = weekly ? points![i].weekly : points![i].current;
    sum += b >= a ? b - a : b;
  }
  return sum;
}

/** The run's own usage, for the panel: nothing until it has two readings. */
export function harnessUsage(run: HarnessRun): string {
  if ((run.usage?.length ?? 0) < 2) return '';
  const on = run.model ? ` on ${run.model.model} ${run.model.level}` : '';
  return `Gemini usage rose about ${harnessUsed(run.usage)}% of the 5-hour window and ${harnessUsed(run.usage, true)}% of the week during this run${on}. Other chats at the same time count too.`;
}

/** Progravity's own prompt in a run's harness (harness/validate.rs `PROMPT_FILE`). */
export const PROMPT_FILE = 'progravity/system-prompt.md';

/** The cost note on the start dialog, from Gemini's last usage reading and the run's pause limits. */
export function harnessEstimate(usage: Usage | null, window = 90, weekly = 95, model = 'Helium High'): { text: string; waits: boolean } {
  // Measured 2026-12-12 on 4 Neon High, both accounts: about 0.9 point per small prompt,
  // about 4 per coding task. Each run now records what it really used (harnessUsage).
  const cost = `A full run usually sends 4 to 9 ${model} prompts, and one more each time an answer is sent back to be fixed or an unfinished turn is continued. The runs measured so far each used about a quarter to a half of the 5-hour window; the run shows the usage it saw.`;
  const now = usage?.current?.used;
  const week = usage?.weekly?.used;
  if (now == null || now < 0) return { text: `${cost} Usage has not been read yet, so the run checks it before its first step.`, waits: false };
  const waits = now >= window || (week != null && week >= weekly);
  const weekText = week != null && week >= 0 ? ` and this week at ${week}%` : '';
  const limit = `Runs pause at ${window}% of the window or ${weekly}% of the week.`;
  return {
    text: `${cost} Your 5-hour window is at ${now}%${weekText}. ${limit}${waits ? ' The run will wait until usage resets before it starts.' : ''}`,
    waits,
  };
}

/** The task a run would tune with: the chat's last message of the owner's own. */
export function harnessTask(messages: { role: string; text?: string; wake?: unknown }[]): string {
  return [...messages].reverse().find(m => m.role === 'user' && !m.wake && m.text?.trim())?.text?.trim() ?? '';
}

/** A unified diff of one harness file, for the review: every line, marked kept, removed or added.
 *  Harness files are small; past about two million line pairs it shows the old text removed and the new added. */
export function harnessFileDiff(path: string, before: string | null, after: string | null): string {
  const a = before == null || before === '' ? [] : before.replace(/\n$/, '').split('\n');
  const b = after == null || after === '' ? [] : after.replace(/\n$/, '').split('\n');
  const head = `--- ${before == null ? '/dev/null' : `a/${path}`}\n+++ ${after == null ? '/dev/null' : `b/${path}`}\n@@ -${a.length ? 1 : 0},${a.length} +${b.length ? 1 : 0},${b.length} @@`;
  const out: string[] = [];
  if (a.length * b.length > 2_000_000) {
    out.push(...a.map(l => `-${l}`), ...b.map(l => `+${l}`));
  } else {
    // Longest common subsequence, filled from the end so the walk below goes forward.
    const w = b.length + 1;
    const lcs = new Uint32Array((a.length + 1) * w);
    for (let i = a.length - 1; i >= 0; i--)
      for (let j = b.length - 1; j >= 0; j--)
        lcs[i * w + j] = a[i] === b[j] ? lcs[(i + 1) * w + j + 1] + 1 : Math.max(lcs[(i + 1) * w + j], lcs[i * w + j + 1]);
    let i = 0, j = 0;
    while (i < a.length || j < b.length) {
      if (i < a.length && j < b.length && a[i] === b[j]) { out.push(` ${a[i]}`); i++; j++; }
      else if (i < a.length && (j >= b.length || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1])) out.push(`-${a[i++]}`);
      else out.push(`+${b[j++]}`);
    }
  }
  return [head, ...out].join('\n');
}

export interface LibraryRun { day: string; lesson: string; meta: string }
const PICKED: Record<HarnessLabel, string> = { base: 'your current harness', inv: 'the how-it-works edit', dom: 'the codebase-knowledge edit', final: 'the combined edit' };

/** The library's INDEX.md in plain words, newest first. jobs.rs writes one line per run:
 * "- 2026-12-11 run <id>: chose `final`; 2 harness file(s) offered; lesson: <cue>". A line in
 * another shape is shown as it is. */
export function libraryRuns(index: string, date: (day: string) => string): LibraryRun[] {
  return index.split('\n').filter(l => l.startsWith('- ')).map(line => {
    const m = /^- (\d{4}-\d{2}-\d{2}) run \S+: chose `(\w+)`; (\d+) harness file\(s\) offered; lesson: (.*)$/.exec(line.trim());
    if (!m) return { day: '', lesson: line.slice(2).trim(), meta: '' };
    const n = Number(m[3]);
    const picked = PICKED[m[2] as HarnessLabel] ?? m[2];
    const lesson = m[4] === 'none' ? 'This run wrote no lesson.' : m[4] === 'reflection failed' ? 'The lesson could not be written.' : m[4];
    return { day: m[1], lesson, meta: `${date(m[1])}: picked ${picked}, ${n === 0 ? 'no' : n} harness ${n === 1 ? 'file' : 'files'} offered.` };
  }).reverse();
}
