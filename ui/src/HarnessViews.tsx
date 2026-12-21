// Harness² in the app (H4): the start confirmation, the run's section in the right panel, the finished
// run's result in the widened panel, and the project's experience library in Settings → Instructions.
// Nothing here changes the project by itself: the owner applies the attempt and adopts each harness file.
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Dialog } from '@base-ui/react/dialog';
import { ArrowLeft, Check, ChevronRight, CircleAlert, CircleSlash, FlaskConical, Lightbulb, Minus, Pause, Play, Square, X } from 'lucide-react';
import { bridge, type HarnessFileView, type HarnessLibrary, type HarnessRun } from './tauri';
import { diffLines, PLAIN } from './logic';
import { harnessEnded, harnessEstimate, harnessPanelRuns, harnessFileDiff, libraryRuns, harnessStatus, harnessSteps, harnessChats, harnessUsage, LABEL_NAME, PROMPT_FILE, type HarnessStep } from './harness';
import {
  adoptHarnessFile, closeHarnessStart, controlHarnessRun, decideHarnessAttempt, loadHarnessRuns, openHarnessResult, setHarnessLimits, setHarnessModel,
  showNotice, startHarnessRun, useApp,
} from './store';
import { Group, Row } from './Settings';
import { Button, cx, IconButton, Segmented, Tip } from './ui';

const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const day = (ms: number) => new Date(ms).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });

function StepIcon({ s }: { s: HarnessStep['state'] }) {
  if (s === 'current') return <span className="size-3 rounded-full border-2 border-run/25 border-t-run spin" aria-hidden="true" />;
  if (s === 'done') return <Check size={13} className="text-ok" aria-hidden="true" />;
  if (s === 'failed') return <CircleAlert size={13} className="text-bad" aria-hidden="true" />;
  if (s === 'skipped') return <Minus size={13} className="text-muted" aria-hidden="true" />;
  return <span className="size-2 rounded-full border border-line-2" aria-hidden="true" />;
}

const STEP_WORD: Record<HarnessStep['state'], string> = { done: 'done', current: 'in progress', todo: 'not started', skipped: 'skipped', failed: 'failed' };

/** The run's stages as a list: what each did, or that it has not started. */
function Steps({ run, details }: { run: HarnessRun; details: boolean }) {
  const steps = harnessSteps(run);
  return (
    <ol className="flex flex-col gap-1">
      {steps.map(s => (
        <li key={s.key} className="flex items-start gap-2.5 text-[13px]">
          <span className="flex h-[18px] w-4 shrink-0 items-center justify-center"><StepIcon s={s.state} /></span>
          <span className="min-w-0 flex-1">
            <span className={cx(s.state === 'todo' ? 'text-muted' : 'text-text')}>{s.title}</span>
            <span className="sr-only">, {STEP_WORD[s.state]}</span>
            {s.detail && (details || s.state === 'current' || s.state === 'failed') && (
              <span className={cx('block text-xs', s.state === 'failed' ? 'text-bad' : 'text-muted', details ? '[overflow-wrap:anywhere]' : 'truncate')}>{s.detail}</span>
            )}
          </span>
        </li>
      ))}
    </ol>
  );
}

/** Pause, resume and stop, for a run that has not ended. */
function Controls({ run }: { run: HarnessRun }) {
  if (harnessEnded(run)) return null;
  const paused = run.stage.kind === 'paused';
  return (
    <span className="flex items-center gap-0.5">
      {paused ? (
        <IconButton label="Resume the run" tipSide="left" className="size-7" disabled={run.in_flight} onClick={() => void controlHarnessRun(run.id, 'resume')}><Play size={13} /></IconButton>
      ) : (
        <IconButton label="Pause the run" tipSide="left" className="size-7" onClick={() => void controlHarnessRun(run.id, 'pause')}><Pause size={13} /></IconButton>
      )}
      <IconButton label="Stop the run" tipSide="left" className="size-7" onClick={() => void controlHarnessRun(run.id, 'stop')}><Square size={12} /></IconButton>
    </span>
  );
}

/** Harness² is the Progravity team's own tool: it shows only in developer mode (PROGRAVITY_DEVELOPER=1). */
export function IfDeveloper({ children }: { children: ReactNode }) {
  return useApp(s => s.developer) ? children : null;
}

/** The panel section: the newest run while it works, waits, or has a result to review. */
export function HarnessSection() {
  const { project, runs } = useApp(useShallow(s => ({ project: s.project, runs: s.harnessRuns })));
  useEffect(() => { void loadHarnessRuns(project); }, [project]);
  const { run, waiting } = harnessPanelRuns(runs, Date.now());
  if (!run) return null;
  const chats = harnessChats(run);
  const usage = harnessUsage(run);
  return (
    <section className="border-t border-line px-4 pt-3 pb-3.5 first:border-t-0" aria-label="Harness run">
      <h2 className="mb-1.5 flex items-center gap-2 text-sm font-semibold">
        <FlaskConical size={14} className="text-muted" />Harness run
        {chats && <span className="text-xs font-normal text-muted tabular-nums">{chats}</span>}
        <span className="ml-auto"><Controls run={run} /></span>
      </h2>
      <p className={cx('mb-2 text-[13px] [overflow-wrap:anywhere]', run.stage.kind === 'failed' ? 'text-bad' : run.stage.kind === 'paused' ? 'text-auto' : 'text-text-2')} role="status">
        {harnessStatus(run, clock)}
      </p>
      <Tip label={run.task}><p className="mb-2 truncate text-xs text-muted">Task: {run.task}</p></Tip>
      {usage && <p className="-mt-1 mb-2 text-xs text-muted tabular-nums">{usage}</p>}
      <Steps run={run} details={false} />
      {run.stage.kind === 'done' && (
        <Button variant="primary" className="mt-2.5 h-7 w-full justify-center" onClick={() => void openHarnessResult(run.id)}>
          Review the result<ChevronRight size={13} />
        </Button>
      )}
      {waiting.length > 0 && (
        <div className="mt-3 border-t border-line pt-2.5">
          <p id="harness-waiting" className="mb-1 text-xs text-muted">Earlier results still waiting for you</p>
          <ul aria-labelledby="harness-waiting" className="flex flex-col gap-0.5">
            {waiting.map(w => (
              <li key={w.id}>
                <Tip label={w.task}>
                  <button type="button" onClick={() => void openHarnessResult(w.id)}
                    className="flex w-full min-w-0 items-center gap-2 rounded-md px-1.5 py-1 text-left text-[13px] text-text-2 hover:bg-fill hover:text-text">
                    <span className="min-w-0 flex-1 truncate">{w.task}</span>
                    <span className="shrink-0 text-xs text-muted">{day(w.created_at)}</span>
                    <ChevronRight size={13} className="shrink-0 text-muted" aria-hidden="true" />
                  </button>
                </Tip>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}

/** A unified diff, read-only, drawn like the panel's other diffs. */
function PlainDiff({ text }: { text: string }) {
  const lines = useMemo(() => diffLines(text), [text]);
  const wrap = useApp(s => s.wrap);
  return (
    <div className="mono-block overflow-x-auto rounded-lg border border-line py-1 font-mono text-[12px] leading-[1.55]">
      {lines.map((l, i) => (
        <div key={i} className={cx('flex', wrap ? 'min-w-0' : 'min-w-max', l.kind)}>
          <span className="w-9 shrink-0 pr-1.5 text-right text-muted tabular-nums select-none">{l.next ?? l.prev ?? ''}</span>
          <span className={cx('pr-3 pl-1', wrap ? 'min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]' : 'whitespace-pre')}>{l.text || ' '}</span>
        </div>
      ))}
    </div>
  );
}

const FILE_WORD = { added: 'New file', changed: 'Changed', removed: 'Removed' } as const;

/** One offered harness file: its diff against the project's harness when the run started, and Adopt. */
function HarnessFile({ run, f, prompt = false }: { run: string; f: HarnessFileView; prompt?: boolean }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const diff = useMemo(() => open ? harnessFileDiff(f.path, f.before, f.after) : '', [open, f]);
  const adopt = async () => {
    setBusy(true);
    setError(await adoptHarnessFile(run, f.path) ?? '');
    setBusy(false);
  };
  return (
    <li className="rounded-lg border border-line">
      <div className="flex items-center gap-2 px-2.5 py-1.5">
        <button type="button" aria-expanded={open} onClick={() => setOpen(o => !o)} className="flex min-w-0 flex-1 items-center gap-2 text-left">
          <ChevronRight size={13} className={cx('shrink-0 text-muted transition-transform', open && 'rotate-90')} aria-hidden="true" />
          <span className="min-w-0 truncate font-mono text-[12.5px]">{f.path}</span>
          <span className="shrink-0 text-xs text-muted">{FILE_WORD[f.status]}</span>
        </button>
        {f.adopted ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-xs text-ok"><Check size={12} />{prompt ? 'Proposal written' : 'Adopted'}</span>
        ) : (
          <Button className="h-7 shrink-0" disabled={busy} onClick={() => void adopt()}>{prompt ? 'Write a proposal' : f.status === 'removed' ? 'Remove from project' : 'Adopt'}</Button>
        )}
      </div>
      {error && <p role="alert" className="px-2.5 pb-2 text-xs text-bad">{error}</p>}
      {open && <div className="px-2.5 pb-2.5"><PlainDiff text={diff} /></div>}
    </li>
  );
}

/** A finished run in the widened panel: the chosen attempt, the harness change, and the lesson. */
export function HarnessView() {
  const h = useApp(s => s.panelHarness);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [showReply, setShowReply] = useState(false);
  // A change over 512 KiB comes in parts; Apply waits until the owner has had every part shown.
  const [more, setMore] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const runId = h?.run;
  useEffect(() => { setMore([]); }, [runId]);
  if (!h) return null;
  const r = h.result;
  const run = r?.run;
  const sel = run?.record?.selection;
  const lesson = run?.record?.reflection?.experience;
  const decide = async (apply: boolean) => {
    setBusy(true);
    setError(await decideHarnessAttempt(h.run, apply) ?? '');
    setBusy(false);
  };
  const decided = run?.record?.attempt;
  const projectFiles = r?.files.filter(f => f.path !== PROMPT_FILE) ?? [];
  const promptFiles = r?.files.filter(f => f.path === PROMPT_FILE) ?? [];
  const parts = r?.attempt_parts ?? 0;
  const shown = Math.min(parts, 1 + more.length);
  const allShown = shown >= parts;
  const nextPart = async () => {
    setLoading(true);
    try {
      const text = await bridge.invoke('harness_attempt_part', { run: h.run, part: shown });
      if (useApp.getState().panelHarness?.run === h.run) setMore(m => m.length + 1 === shown ? [...m, text] : m);
    } catch (e) { setError(String(e)); }
    setLoading(false);
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5">
        <IconButton label="Back to the panel" tipSide="bottom" onClick={() => void openHarnessResult(null)}><ArrowLeft size={15} /></IconButton>
        <span className="min-w-0 flex-1 truncate text-sm font-semibold">Harness run result</span>
        {run && <span className="shrink-0 text-xs text-muted">{day(run.created_at)}</span>}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
        {!r ? <p className="text-[13px] text-muted" role={h.error ? 'alert' : 'status'}>{h.error || 'Reading the result'}</p> : (
          <div className="flex flex-col gap-5">
            <section aria-labelledby="hr-task">
              <h3 id="hr-task" className="mb-1 text-[13px] font-semibold text-text-2">Task</h3>
              <p className="text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{r.run.task}</p>
            </section>

            <section aria-labelledby="hr-attempt">
              <h3 id="hr-attempt" className="mb-1 text-[13px] font-semibold text-text-2">The chosen attempt</h3>
              {sel && (
                <p className="mb-2 text-[13px] text-text-2 [overflow-wrap:anywhere]">
                  The pick, made without knowing which harness produced it: <span className="font-medium text-text">{LABEL_NAME[sel.choice].toLowerCase()}</span>.
                  {sel.why && <> {sel.why}</>}
                </p>
              )}
              {r.attempt_diff ? <PlainDiff text={r.attempt_diff + more.join('')} /> : <p className="text-[13px] text-muted">The attempt changed no files.</p>}
              {!allShown && (
                <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1">
                  <p className="text-xs text-muted" role="status">Part {shown} of {parts} of this large change is shown. Apply is offered once you have seen every part.</p>
                  <Button className="h-7" disabled={loading} onClick={() => void nextPart()}>{loading ? 'Reading the next part' : 'Show the next part'}</Button>
                </div>
              )}
              {r.reply && (
                <div className="mt-2">
                  <button type="button" aria-expanded={showReply} onClick={() => setShowReply(v => !v)} className="inline-flex items-center gap-1 text-xs text-text-2 hover:text-text">
                    <ChevronRight size={12} className={cx('transition-transform', showReply && 'rotate-90')} />Gemini's final reply
                  </button>
                  {showReply && <p className="mt-1.5 rounded-lg border border-line bg-fill px-3 py-2 text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{r.reply}</p>}
                </div>
              )}
              <div className="mt-2.5 flex flex-wrap items-center gap-2">
                {decided ? (
                  <span className={cx('inline-flex items-center gap-1 text-[13px]', decided === 'applied' ? 'text-ok' : 'text-muted')}>
                    {decided === 'applied' ? <><Check size={13} />Applied to your project</> : <><CircleSlash size={13} />Discarded</>}
                  </span>
                ) : (
                  <>
                    <Button variant="primary" className="h-7" disabled={busy || !r.attempt_diff || !allShown} onClick={() => void decide(true)}>Apply to my project</Button>
                    <Button className="h-7" disabled={busy} onClick={() => void decide(false)}><X size={12} />Discard</Button>
                    <span className="text-xs text-muted">It applies only if the same files have not changed since the run started.</span>
                  </>
                )}
              </div>
              {error && <p role="alert" className="mt-1.5 text-xs text-bad">{error}</p>}
            </section>

            <section aria-labelledby="hr-harness">
              <h3 id="hr-harness" className="mb-1 text-[13px] font-semibold text-text-2">Harness change</h3>
              {r.files.length ? (
                <>
                  <p className="mb-2 text-[13px] text-text-2">
                    From the {LABEL_NAME[sel?.harness ?? 'base'].toLowerCase()}. Each file reaches your project only when you adopt it, and only if your copy has not changed since the run started.
                  </p>
                  {r.notes && <p className="mb-2 rounded-lg border border-line bg-fill px-3 py-2 text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{r.notes}</p>}
                  {projectFiles.length > 0 && <ul className="flex flex-col gap-1.5">{projectFiles.map(f => <HarnessFile key={f.path} run={h.run} f={f} />)}</ul>}
                  {promptFiles.length > 0 && (
                    <div className="mt-3">
                      <h4 className="mb-1 text-[13px] font-medium">Progravity's own prompt (all projects)</h4>
                      <p className="mb-2 text-xs leading-relaxed text-text-2">
                        This prompt reaches every project and chat, so adopting it never changes this project or the running app: it writes a proposal (the new prompt.rs and its diff) for a Progravity release, which ships only after a second project agrees.
                      </p>
                      <ul className="flex flex-col gap-1.5">{promptFiles.map(f => <HarnessFile key={f.path} run={h.run} f={f} prompt />)}</ul>
                    </div>
                  )}
                </>
              ) : <p className="text-[13px] text-muted">No harness change is offered: your current harness did as well as the edits.</p>}
            </section>

            <section aria-labelledby="hr-lesson">
              <h3 id="hr-lesson" className="mb-1 flex items-center gap-1.5 text-[13px] font-semibold text-text-2"><Lightbulb size={13} />Lesson for the library</h3>
              {lesson ? (
                <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-[13px] [&_dd]:[overflow-wrap:anywhere]">
                  <dt className="text-muted">When</dt><dd>{lesson.cue}</dd>
                  <dt className="text-muted">Lesson</dt><dd>{lesson.lesson}</dd>
                  <dt className="text-muted">Evidence</dt><dd className="whitespace-pre-wrap">{lesson.evidence}</dd>
                  <dt className="text-muted">Confidence</dt><dd>{lesson.confidence}</dd>
                </dl>
              ) : <p className="text-[13px] text-muted">{r.run.record?.reflection?.error ?? 'This run wrote no lesson.'}</p>}
            </section>

            <section aria-labelledby="hr-steps">
              <h3 id="hr-steps" className="mb-1.5 text-[13px] font-semibold text-text-2">What the run did</h3>
              <Steps run={r.run} details />
              {r.run.excluded_paths.length > 0 && (
                <p className="mt-2 text-xs text-muted [overflow-wrap:anywhere]">Kept out of the run: {r.run.excluded_paths.join(', ')}</p>
              )}
            </section>
          </div>
        )}
      </div>
    </div>
  );
}

/** "Tune the harness with this task": what it costs, what it touches, and the task to use. */
export function HarnessStartDialog() {
  const { dialog, usage, settings, project } = useApp(useShallow(s => ({
    dialog: s.harnessDialog, usage: s.usage, settings: s.core?.settings,
    project: s.projects.find(p => p.id === s.harnessDialog?.project)?.name ?? '',
  })));
  const [task, setTask] = useState('');
  const taskBox = useRef<HTMLTextAreaElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { if (dialog) { setTask(dialog.task); setError(''); setBusy(false); } }, [dialog]);
  const estimate = harnessEstimate(usage, settings?.harnessWindow ?? 90, settings?.harnessWeekly ?? 95, `${settings?.harnessModel ?? 'Helium'} ${settings?.harnessLevel ?? 'High'}`);
  const tooLong = new TextEncoder().encode(task).length > 32 * 1024;
  const start = async () => {
    if (busy || !task.trim() || tooLong) return;
    setBusy(true);
    const e = await startHarnessRun(task);
    setBusy(false);
    if (e) setError(e);
  };
  return (
    <Dialog.Root open={!!dialog} onOpenChange={open => { if (!open && !busy) closeHarnessStart(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup initialFocus={taskBox} aria-label="Tune the harness with this task"
          className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[min(640px,85vh)] w-[min(560px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          <div className="flex items-center justify-between border-b border-line py-2.5 pr-2 pl-4">
            <div className="min-w-0">
              <Dialog.Title className="flex items-center gap-2 font-display text-[15px] font-semibold">
                <FlaskConical size={15} className="shrink-0 text-accent" aria-hidden="true" />Tune the harness with this task
              </Dialog.Title>
              {project && <p className="mt-0.5 truncate text-xs text-muted">{project}</p>}
            </div>
            <Dialog.Close render={<IconButton label="Close (Esc)" disabled={busy} />}><X size={15} aria-hidden="true" /></Dialog.Close>
          </div>
          <div className="flex flex-col gap-3 overflow-y-auto p-4">
            <p className="text-xs leading-relaxed text-text-2">
              Gemini does the task with your project's harness (AGENTS.md, the .agents folder and Progravity's own prompt), proposes two edits to it, tries them, and picks the best result without knowing which harness made it. Everything runs in a private copy of the project inside a Windows sandbox. Your project changes only when you apply the attempt or adopt a harness file.
            </p>
            <div className="flex flex-col gap-1">
              <label htmlFor="harness-task" className="text-xs font-medium text-text-2">Task</label>
              <textarea ref={taskBox} id="harness-task" value={task} onChange={e => setTask(e.target.value)} rows={6}
                placeholder="A real task from this project, as you would ask Gemini."
                className="resize-y rounded-lg border border-line-2 bg-panel px-2.5 py-2 text-[13px] text-text outline-none focus:border-accent" />
              {tooLong && <p className="text-xs text-bad">The task can be up to 32 KB.</p>}
            </div>
            <p className={cx('rounded-lg border px-3 py-2 text-xs leading-relaxed', estimate.waits ? 'border-auto/30 bg-auto/[0.06] text-text' : 'border-line bg-fill text-text-2')}>{estimate.text}</p>
            {error && <p role="alert" className="text-xs text-bad">{error}</p>}
          </div>
          <div className="flex items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
            <Button variant="ghost" disabled={busy} onClick={closeHarnessStart}>Cancel</Button>
            <Button variant="primary" disabled={busy || !task.trim() || tooLong} onClick={() => void start()}>
              <FlaskConical size={13} aria-hidden="true" />{busy ? 'Starting…' : 'Start the run'}
            </Button>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** Settings → Instructions: what past runs learned in this project. Read-only; runs append to it. */
export function HarnessLibrarySection({ project }: { project: string | null }) {
  const [lib, setLib] = useState<HarnessLibrary | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    setLib(null);
    if (!project || project === PLAIN) return;
    let stale = false;
    bridge.invoke('harness_library_get', { project }).then(l => { if (!stale) setLib(l); }, e => { if (!stale) showNotice(String(e)); });
    return () => { stale = true; };
  }, [project]);
  if (!project || project === PLAIN) return null;
  const empty = !lib?.experience.trim() && !lib?.index.trim();
  const runs = lib ? libraryRuns(lib.index, day => new Date(`${day}T00:00:00Z`).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' })) : [];
  return (
    <Group title="Harness library" note="Each harness run adds its lesson and the harness it offered. Later runs read these lessons before they propose edits. Nothing here is sent in ordinary chats.">
      {!lib ? <Row label="Reading the library" /> : empty ? (
        <Row label="No runs yet" text="Start one from a chat's menu or the command palette: Tune the harness with this task." />
      ) : (
        <div className="flex flex-col gap-2.5 px-4 py-3.5">
          {runs.length > 0 && (
            <>
              <p id="hl-runs" className="text-sm">{runs.length} {runs.length === 1 ? 'run' : 'runs'} so far</p>
              <ol aria-labelledby="hl-runs" tabIndex={0} className="flex max-h-56 flex-col divide-y divide-line overflow-auto rounded-lg border border-line bg-fill outline-none focus-visible:ring-2 focus-visible:ring-accent">
                {runs.map((r, i) => (
                  <li key={i} className="px-3 py-2">
                    <p className="text-sm [overflow-wrap:anywhere]">{r.lesson}</p>
                    {r.meta && <p className="mt-0.5 text-xs text-muted">{r.meta}</p>}
                  </li>
                ))}
              </ol>
            </>
          )}
          {lib.experience.trim() && (
            <>
              <button type="button" aria-expanded={open} onClick={() => setOpen(o => !o)} className="inline-flex items-center gap-1 self-start text-sm">
                <ChevronRight size={13} className={cx('transition-transform', open && 'rotate-90')} />The lessons in full
              </button>
              {open && <pre className="max-h-96 overflow-auto rounded-lg border border-line bg-fill px-3 py-2 text-xs whitespace-pre-wrap">{lib.experience.trim()}</pre>}
            </>
          )}
        </div>
      )}
    </Group>
  );
}

// Owner, 2026-12-12: 90 % of the window and 95 % of the week by default. The check runs before every
// prompt and one coding turn used a few percent on 4 Neon High, so a step that starts below 90 % ends before Gemini's own limit.
const LIMITS = [50, 70, 80, 90, 95];

/** Settings → Usage: where a harness run pauses for usage, so the owner's own chats keep room. */
export function HarnessLimits() {
  const { settings, modes } = useApp(useShallow(s => ({ settings: s.core?.settings, modes: s.modes })));
  if (!settings) return null;
  const model = settings.harnessModel ?? 'Helium';
  const level = settings.harnessLevel ?? 'High';
  // Gemini's live list (owner, 2026-12-19: no names in code). A saved model Gemini no longer offers
  // stays shown, so the owner sees why a run waits.
  const offered = modes?.modes.filter(m => !m.limited && m.levels.length) ?? [];
  // The core matches names ignoring case, so the rows show Gemini's own spelling of the match.
  const chosen = offered.find(m => m.label.toLowerCase() === model.toLowerCase());
  const chosenLevel = chosen?.levels.find(l => l.label.toLowerCase() === level.toLowerCase());
  const shownModel = chosen?.label ?? model;
  const shownLevel = chosenLevel?.label ?? level;
  const models = [...offered.map(m => m.label), ...(chosen ? [] : [model])];
  const levels = [...(chosen?.levels.map(l => l.label) ?? []), ...(chosenLevel ? [] : [level])];
  const win = settings.harnessWindow ?? 90;
  const weekly = settings.harnessWeekly ?? 95;
  // The app's own choice row, never a native select element (design.md, Rules); a value set outside the list stays shown.
  const choice = (label: string, value: number, change: (n: number) => void) => (
    <Segmented<string> label={label} value={String(value)} onChange={v => change(Number(v))}
      items={[...new Set([...LIMITS, value])].sort((a, b) => a - b).map(n => ({ value: String(n), label: `${n}%` }))} />
  );
  return (
    <Group title="Harness runs" note="Every chat of a run uses this model. A run checks usage before every step and pauses above these limits. It resumes by itself when usage resets.">
      <Row label="Model for runs" text={modes ? (chosen ? undefined : `${model} is not offered by this account now, so a run waits.`) : 'Gemini’s model list loads once it is connected.'}>
        <Segmented<string> label="Model for runs" value={shownModel} items={models.map(m => ({ value: m, label: m }))}
          onChange={m => { const next = offered.find(o => o.label === m); const keep = next?.levels.find(l => l.label.toLowerCase() === level.toLowerCase()); void setHarnessModel(m, keep?.label ?? next?.levels.at(-1)?.label ?? level); }} />
      </Row>
      <Row label="Thinking level for runs" text={chosen && !chosenLevel ? `${level} is not offered for ${shownModel} now, so a run waits.` : undefined}>
        <Segmented<string> label="Thinking level for runs" value={shownLevel} items={levels.map(l => ({ value: l, label: l }))} onChange={l => void setHarnessModel(shownModel, l)} />
      </Row>
      <Row label="Pause at this share of the 5-hour window">{choice('Pause at this share of the 5-hour window', win, n => void setHarnessLimits(n, weekly))}</Row>
      <Row label="Pause at this share of the weekly limit">{choice('Pause at this share of the weekly limit', weekly, n => void setHarnessLimits(win, n))}</Row>
    </Group>
  );
}
