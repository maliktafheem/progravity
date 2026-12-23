// The launch screen: the five startup steps live, until all are done or 2.5 s have passed (a first
// run waits for all of them; otherwise the rest
// then shows in the composer). A step that needs the user takes the whole window with one action.
import { useShallow } from 'zustand/react/shallow';
import { useState } from 'react';
import { Check, ChevronRight, CircleAlert, Copy, LogIn, ShieldAlert, Wrench } from 'lucide-react';
import { bridge, type StartupState, type StartupStep, type StartupStepId } from './tauri';
import { cancelHeld, openSettings, showGemini, showNotice, useApp } from './store';
import { Button, cx, Mark, SetupSteps } from './ui';

export const STEP_LABEL: Record<StartupStep['id'], { doing: string; done: string }> = {
  connection: { doing: 'Connecting to Cloudflare', done: 'Connected to Cloudflare' },
  engine: { doing: 'Starting the browser engine', done: 'Browser engine started' },
  signin: { doing: 'Checking your Google sign-in', done: 'Signed in to Google' },
  tools: { doing: 'Connecting the project tools', done: 'Project tools connected' },
  models: { doing: "Reading Gemini's models", done: "Gemini's models read" },
};

function StepIcon({ s }: { s: StartupStep['status'] }) {
  if (s === 'done') return <Check size={14} className="text-ok" strokeWidth={2.5} aria-hidden="true" />;
  if (s === 'running') return <span className="size-3 rounded-full border-2 border-run/25 border-t-run spin" aria-hidden="true" />;
  if (s === 'failed' || s === 'needs_user') return <CircleAlert size={14} className={s === 'failed' ? 'text-bad' : 'text-auto'} aria-hidden="true" />;
  return <span className="size-2.5 rounded-full border-[1.5px] border-line-2" aria-hidden="true" />;
}

type FailedAction = 'show_gemini' | 'retry' | 'restart';
const FAILED: Record<FailedAction, { label: string; act: (step: StartupStepId) => Promise<unknown> }> = {
  show_gemini: { label: 'Show Gemini', act: async () => showGemini() },
  // The core's sentences end "so retry now", so the button uses the same word.
  retry: { label: 'Retry', act: step => bridge.invoke('startup_retry', { step }) },
  restart: { label: 'Restart Progravity', act: () => bridge.invoke('startup_restart', {}) },
};

/** The one action a failed step offers. A refusal (the step moved on meanwhile) shows under it,
 *  or as the app's notice in the one-line form. */
function StepAction({ step, action, compact }: { step: StartupStepId; action: FailedAction; compact?: boolean }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const a = FAILED[action];
  const run = () => {
    setBusy(true); setError('');
    a.act(step).catch(e => (compact ? showNotice : setError)(String(e))).finally(() => setBusy(false));
  };
  if (compact) {
    return <button type="button" disabled={busy} onClick={run}
      className="-mr-1.5 shrink-0 rounded-full px-2 py-0.5 font-medium text-text hover:bg-fill disabled:opacity-50">{a.label}</button>;
  }
  return (
    <span className="mt-2 flex flex-col items-start gap-1">
      <Button className="text-xs" disabled={busy} onClick={run}>{a.label}</Button>
      {error && <span role="alert" className="text-xs text-bad">{error}</span>}
    </span>
  );
}

/** Report a problem (R8): the local report in full, to read before copying. Nothing is uploaded. */
export function ReportProblem() {
  const [report, setReport] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [copied, setCopied] = useState(false);
  const show = () => { setError(''); bridge.invoke('diagnostic_report', {}).then(setReport, e => setError(String(e))); };
  const copy = () => { if (report) void navigator.clipboard.writeText(report).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1500); }); };
  if (report == null) {
    return (
      <div className="flex flex-col items-start gap-1">
        <Button onClick={show}>Show the report</Button>
        {error && <span role="alert" className="text-xs text-bad">{error}</span>}
      </div>
    );
  }
  return (
    <div className="overflow-hidden rounded-lg border border-line bg-code">
      <div className="flex h-8 items-center justify-between border-b border-line pr-1 pl-3 text-xs text-muted">
        Report
        {/* "Show the report" is gone once the report loads, so focus moves here instead of to the page. */}
        <button type="button" autoFocus onClick={copy} className="inline-flex h-6 items-center gap-1 rounded-md px-2 hover:bg-raised hover:text-text">
          {copied ? <Check size={13} /> : <Copy size={13} />}{copied ? 'Copied' : 'Copy'}
        </button>
      </div>
      <pre className="max-h-64 overflow-auto px-3 py-2.5 font-mono text-[12.5px] leading-snug break-words whitespace-pre-wrap text-text">{report}</pre>
    </div>
  );
}

const NEED = {
  sign_in: { icon: LogIn, title: 'Sign in to Google', text: "Gemini's page opens in its own window. Sign in there; this screen moves on by itself.", button: 'Open Gemini', act: showGemini },
  robot_check: { icon: ShieldAlert, title: 'Google wants to check you are not a robot', text: "Gemini's page opens in its own window. Answer the check there; this screen moves on by itself.", button: 'Open Gemini', act: showGemini },
  setup: { icon: Wrench, title: 'Set up the stable address', text: 'Gemini reaches your project tools through an address on the internet. Set it up once in Settings, Connection.', button: 'Open Connection settings', act: () => openSettings('connection') },
} as const;

export const REPORT_NOTE = 'A short report about this app, Windows and the connection, made on this computer. It holds no chats, files, folder names or account details. Read it, then copy it into your message.';

/** What starting without a damaged file means. */
const WITHOUT = {
  'settings.json': 'Your settings and permission rules go back to their defaults. Your chats stay.',
  'connection.json': 'You connect Gemini again as on a first start. Your chats stay.',
  'schedules.json': 'Your schedules are gone from the app until you add them again. Your chats stay.',
} as const;
type FatalStart = NonNullable<StartupState['fatal']>;

function FatalActions({ f }: { f: FatalStart }) {
  const [error, setError] = useState('');
  const run = (cmd: 'startup_restart' | 'startup_without_file' | 'data_folder_open' | 'startup_quit') => () => {
    setError(''); bridge.invoke(cmd, {}).catch(e => setError(String(e)));
  };
  return (
    <>
      {f.file && <p className="mt-4 text-sm leading-relaxed text-text-2">Or start without {f.file}. {WITHOUT[f.file]} The damaged file is kept in the data folder.</p>}
      <div className="mt-6 flex flex-wrap gap-2">
        <Button variant="primary" autoFocus className="h-9 px-4" onClick={run('startup_restart')}>Restart Progravity</Button>
        {f.file && <Button className="h-9 px-4" onClick={run('startup_without_file')}>Start without it</Button>}
        {f.reason.startsWith('saved_state_') && <Button className="h-9 px-4" onClick={run('data_folder_open')}>Open data folder</Button>}
        <Button className="h-9 px-4" onClick={run('startup_quit')}>Quit Progravity</Button>
      </div>
      {error && <p role="alert" className="mt-2 text-xs text-bad">{error}</p>}
    </>
  );
}

/** The app could not start (its data folder, or a restart): what happened, Restart, Quit and the report,
 *  and for a data file its folder and, where nothing of the chats is lost, a start without it.
 *  Nothing else works in this state. */
function Fatal({ f }: { f: FatalStart }) {
  const [copied, setCopied] = useState(false);
  const copy = () => { void navigator.clipboard.writeText(`${f.title}.\n\n${f.detail}`).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1500); }); };
  return (
    <main className="flex h-full items-center justify-center bg-frame px-6">
      <div className="flex w-full max-w-[480px] flex-col">
        <span className="mb-5 flex size-12 items-center justify-center rounded-full bg-bad/12 text-bad" aria-hidden="true"><CircleAlert size={22} /></span>
        {/* Only the title and sentence are the alert: the report loaded below must not be read out. */}
        <div role="alert">
          <h1 className="font-display text-lg font-semibold tracking-tight">{f.title}</h1>
          <p className="mt-2 text-sm leading-relaxed text-text-2">Progravity stopped before it was ready. Fix what the details below name, then restart Progravity.</p>
        </div>
        <div className="mt-4 overflow-hidden rounded-lg border border-line bg-code">
          <div className="flex h-8 items-center justify-between border-b border-line pr-1 pl-3 text-xs text-muted">
            Details
            <button type="button" onClick={copy} className="inline-flex h-6 items-center gap-1 rounded-md px-2 hover:bg-raised hover:text-text">
              {copied ? <Check size={13} /> : <Copy size={13} />}{copied ? 'Copied' : 'Copy'}
            </button>
          </div>
          <pre className="max-h-48 overflow-auto px-3 py-2.5 font-mono text-[12.5px] leading-snug break-words whitespace-pre-wrap text-text">{f.detail}</pre>
        </div>
        <FatalActions f={f} />
        <details className="group mt-6 text-sm">
          <summary className="flex w-fit cursor-default list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
            Report a problem
            <ChevronRight size={14} className="shrink-0 transition-transform group-open:rotate-90" aria-hidden="true" />
          </summary>
          <p className="mt-2 mb-3 text-xs leading-relaxed text-muted">{REPORT_NOTE}</p>
          <ReportProblem />
        </details>
      </div>
    </main>
  );
}

export function Launch() {
  const startup = useApp(s => s.startup);
  const firstRun = useApp(s => s.firstRun);
  const relinking = useApp(s => s.relinking && !s.firstRun);
  const steps = startup?.steps ?? [];
  if (startup?.fatal) return <Fatal f={startup.fatal} />;
  const need = steps.find(s => s.status === 'needs_user');
  if (need?.action) {
    const n = NEED[need.action];
    return (
      <main className="flex h-full items-center justify-center bg-frame px-6">
        <div className="flex max-w-[420px] flex-col items-center text-center">
          {firstRun && <div className="mb-8"><SetupSteps at={2} /></div>}
          <span className="mb-5 flex size-12 items-center justify-center rounded-full bg-auto/12 text-auto" aria-hidden="true"><n.icon size={22} /></span>
          <h1 className="font-display text-lg font-semibold tracking-tight">{n.title}</h1>
          <p className="mt-2 text-sm leading-relaxed text-text-2">{need.detail && need.detail !== n.title ? `${/[.!?]$/.test(need.detail) ? need.detail : `${need.detail}.`} ` : ''}{n.text}</p>
          <Button variant="primary" autoFocus className="mt-6 h-9 px-4" onClick={n.act}>{n.button}</Button>
        </div>
      </main>
    );
  }
  return (
    <main className="flex h-full items-center justify-center bg-frame px-6" aria-busy={!steps.some(s => s.status === 'failed')}>
      <div className={cx('flex flex-col', firstRun || relinking ? 'w-[340px]' : 'w-[300px]')}>
        {firstRun && <div className="mb-8"><SetupSteps at={2} /></div>}
        <div className="mb-7 flex items-center gap-2.5">
          <Mark size={22} />
          <h1 className="font-display text-md font-semibold tracking-tight">{firstRun ? 'Getting Gemini ready' : relinking ? 'Linking Gemini at the stable address' : 'Progravity'}</h1>
        </div>
        {(firstRun || relinking) && <p className="-mt-4 mb-6 text-sm leading-relaxed text-text-2">{firstRun ? 'The first time takes a minute or two.' : 'This takes about a minute, once.'} Progravity opens by itself once everything works.</p>}
        <ol className="flex flex-col gap-2.5" aria-label="Starting">
          {steps.map(s => (
            <li key={s.id} className="flex items-start gap-3 text-sm">
              <span className="mt-0.5 flex size-4 shrink-0 items-center justify-center"><StepIcon s={s.status} /></span>
              <span className="min-w-0">
                <span className={cx(s.status === 'done' ? 'text-text-2' : s.status === 'waiting' ? 'text-muted' : 'text-text')}>
                  {s.status === 'done' ? STEP_LABEL[s.id].done : STEP_LABEL[s.id].doing}
                </span>
                {s.status === 'failed' && <span role="alert" className="mt-0.5 block text-xs text-bad">{s.detail}</span>}
                {s.status === 'failed' && <StepAction step={s.id} action={s.action} />}
                {/* A running step can say what it waits for ("Waiting for the network"). */}
                {s.detail && s.status === 'running' && <span className="mt-0.5 block text-xs text-auto">{s.detail}</span>}
              </span>
            </li>
          ))}
        </ol>
      </div>
    </main>
  );
}

/** After launch, the step still running and a message waiting to go, in one line above the message box. */
export function StartupLine() {
  const { startup, held } = useApp(useShallow(s => ({ startup: s.startup, held: s.held.length })));
  const now = startup && !startup.ready ? startup.steps.find(s => s.status !== 'done') : undefined;
  if (!now && !held) return null;
  return (
    <div role="status" className="pointer-events-auto mx-auto flex h-8 max-w-full items-center gap-2 rounded-full border border-line bg-surface px-3.5 text-xs text-text-2 shadow-[var(--pop-shadow)]">
      {now && <StepIcon s={now.status} />}
      <span className="truncate">
        {now ? (now.status === 'running' && now.detail ? now.detail : STEP_LABEL[now.id].doing + (now.status === 'failed' && now.detail ? `: ${now.detail}` : '')) : 'Waiting for Gemini to connect'}
        {held > 0 && <span className="text-muted">{now ? `. ${held > 1 ? `Your ${held} messages go` : 'Your message goes'} out once Gemini is ready` : `: ${held > 1 ? `your ${held} messages go` : 'your message goes'} out once it connects`}</span>}
      </span>
      {now?.status === 'failed' && <StepAction step={now.id} action={now.action} compact />}
      {held > 0 && <button type="button" onClick={cancelHeld} className="-mr-1.5 shrink-0 rounded-full px-2 py-0.5 font-medium text-text hover:bg-fill">{held > 1 ? 'Cancel all' : 'Cancel'}</button>}
    </div>
  );
}
