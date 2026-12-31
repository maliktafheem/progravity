// The launch screen: the five startup steps live, until all are done or 2.5 s have passed (a first
// run waits for all of them; otherwise the rest
// then shows in the composer). A step that needs the user takes the whole window with one action.
import { useShallow } from 'zustand/react/shallow';
import { useEffect, useState } from 'react';
import { Check, ChevronRight, Copy } from 'lucide-react';
import { bridge, type StartupState, type StartupStep, type StartupStepId } from './tauri';
import { cancelHeld, copyText, helpConnection, openSettings, showGemini, showNotice, useApp } from './store';
import { Start, StartTitle } from './Start';
import { useCompact } from './Chrome';
import { CONN_MARK, connView } from './logic';
import { BarRow, Button, cx, StatusMark, type Status } from './ui';

export const STEP_LABEL: Record<StartupStep['id'], { doing: string; done: string }> = {
  connection: { doing: 'Connecting to Cloudflare', done: 'Connected to Cloudflare' },
  engine: { doing: 'Starting the browser engine', done: 'Browser engine started' },
  signin: { doing: 'Checking your Google sign-in', done: 'Signed in to Google' },
  tools: { doing: 'Connecting the project tools', done: 'Project tools connected' },
  models: { doing: "Reading Gemini's models", done: "Gemini's models read" },
};

const STEP_MARK: Record<StartupStep['status'], Status> = { done: 'ok', running: 'work', failed: 'bad', needs_user: 'you', waiting: 'todo' };

type FailedAction = 'show_gemini' | 'retry' | 'restart';
const FAILED: Record<FailedAction, { label: string; act: (step: StartupStepId) => Promise<unknown> }> = {
  show_gemini: { label: 'Show Gemini', act: async () => showGemini() },
  // The core's sentences say "Press Try again", so the button has that name.
  retry: { label: 'Try again', act: step => bridge.invoke('startup_retry', { step }) },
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
    return <Button className="btn-sm" disabled={busy} onClick={run}>{a.label}</Button>;
  }
  return (
    <span className="mt-2.5 flex flex-col items-start gap-1.5">
      <Button disabled={busy} onClick={run}>{a.label}</Button>
      {error && <span role="alert" className="text-sm text-bad">{error}</span>}
    </span>
  );
}

/** The one button beside a connection problem: the failed step's own, or where the user can look. */
export function ConnHelp({ cv }: { cv: ReturnType<typeof connView> }) {
  const failed = useApp(s => s.startup?.steps.find(x => x.status === 'failed'));
  if (failed?.status === 'failed' && cv.state === 'bad') return <StepAction step={failed.id} action={failed.action} compact />;
  return cv.action && <Button className="btn-sm" onClick={() => helpConnection(cv.action!)}>{cv.action}</Button>;
}

/** Report a problem (R8): the local report in full, to read before copying. Nothing is uploaded. */
export function ReportProblem() {
  const [report, setReport] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [copied, setCopied] = useState(false);
  const show = () => { setError(''); bridge.invoke('diagnostic_report', {}).then(setReport, e => setError(String(e))); };
  const copy = () => { if (report) void copyText(report).then(ok => { if (ok) { setCopied(true); setTimeout(() => setCopied(false), 1500); } }); };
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
  sign_in: { title: 'Sign in to Google', text: "Gemini's page opens in its own window. Sign in there; this screen moves on by itself. Your password goes to Google only, and the sign-in stays in the app's own browser on this computer.", button: 'Open Gemini', act: showGemini },
  robot_check: { title: 'Google wants to check you are not a robot', text: "Gemini's page opens in its own window. Answer the check there; this screen moves on by itself.", button: 'Open Gemini', act: showGemini },
  setup: { title: 'Set up the stable address', text: 'Gemini reaches your project tools through an address on the internet. Set it up once in Settings, Connection.', button: 'Open Connection settings', act: () => openSettings('connection') },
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
      {f.file && <p className="mt-5 text-sm leading-relaxed text-text-2">You can also start without {f.file}. {WITHOUT[f.file]} The damaged file is kept in the data folder.</p>}
      <div className="mt-6 flex flex-wrap gap-2">
        <Button variant="primary" autoFocus className="h-9 px-4" onClick={run('startup_restart')}>Restart Progravity</Button>
        {f.file && <Button className="h-9 px-4" onClick={run('startup_without_file')}>Start without it</Button>}
        {f.reason.startsWith('saved_state_') && <Button className="h-9 px-4" onClick={run('data_folder_open')}>Open data folder</Button>}
        <Button className="h-9 px-4" onClick={run('startup_quit')}>Quit Progravity</Button>
      </div>
      {error && <p role="alert" className="mt-3 text-sm text-bad">{error}</p>}
    </>
  );
}

/** The app could not start (its data folder, or a restart): what happened, Restart, Quit and the report,
 *  and for a data file its folder and, where nothing of the chats is lost, a start without it.
 *  Nothing else works in this state. */
function Fatal({ f }: { f: FatalStart }) {
  return (
    <Start>
      <StatusMark status="bad" size={28} className="mb-4" />
      {/* Only the title and sentence are the alert: the report loaded below must not be read out. */}
      <div role="alert">
        <StartTitle text={f.detail}>{f.title}</StartTitle>
      </div>
      <FatalActions f={f} />
      <details className="group mt-6 text-sm">
        <summary className="flex w-fit cursor-default list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
          <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open:rotate-90" aria-hidden="true" />
          Report a problem
        </summary>
        <p className="mt-2 mb-3 max-w-[80ch] text-sm leading-relaxed text-muted">{REPORT_NOTE}</p>
        <ReportProblem />
      </details>
    </Start>
  );
}

export function Launch() {
  const startup = useApp(s => s.startup);
  const firstRun = useApp(s => s.firstRun);
  const relinking = useApp(s => s.relinking && !s.firstRun);
  const [stalled, setStalled] = useState(false);
  const steps = startup?.steps ?? [];
  const need = steps.find(s => s.status === 'needs_user');
  const waitingSteps = !startup?.fatal && !need?.action;
  useEffect(() => {
    if (!waitingSteps) { setStalled(false); return; }
    const id = setTimeout(() => setStalled(true), 15_000);
    return () => clearTimeout(id);
  }, [waitingSteps]);
  if (startup?.fatal) return <Fatal f={startup.fatal} />;
  if (need?.action) {
    const n = NEED[need.action];
    return (
      <Start step={firstRun && 2}>
        {!firstRun && <StatusMark status="you" size={28} className="mb-4" />}
        <StartTitle text={need.action === 'setup' && need.detail ? need.detail : n.text}>{n.title}</StartTitle>
        <Button variant="primary" autoFocus className="mt-7 h-9 px-5" onClick={n.act}>{n.button}</Button>
      </Start>
    );
  }
  const hasFailed = steps.some(s => s.status === 'failed');
  return (
    <Start step={firstRun && 2} waits={false} aria-busy={!hasFailed}>
      <StartTitle text={(firstRun || relinking) && `${firstRun ? 'The first time takes a minute or two.' : 'This takes about a minute, once.'} Progravity opens by itself once everything works.`}>
        {firstRun ? 'Getting Gemini ready' : relinking ? 'Linking Gemini at the stable address' : 'Starting Progravity'}
      </StartTitle>
      <ol className="mt-6 flex flex-col gap-3.5" aria-label="Starting">
        {steps.map(s => (
          <li key={s.id} className="flex items-start gap-3 text-base">
            <StatusMark status={STEP_MARK[s.status]} className="mt-[3px]" />
            <span className="min-w-0">
              <span className={cx(s.status === 'done' ? 'text-text-2' : s.status === 'waiting' ? 'text-muted' : 'text-text')}>
                {s.status === 'done' ? STEP_LABEL[s.id].done : STEP_LABEL[s.id].doing}
              </span>
              {s.status === 'failed' && <span role="alert" className="mt-1 block text-sm text-bad">{s.detail}</span>}
              {s.status === 'failed' && <StepAction step={s.id} action={s.action} />}
              {/* A running step can say what it waits for ("Waiting for the network"). */}
              {s.detail && s.status === 'running' && <span className="mt-0.5 block text-sm text-text-2">{s.detail}</span>}
            </span>
          </li>
        ))}
      </ol>
      {(hasFailed || stalled) && (
        <details className="group mt-6 text-sm">
          <summary className="flex w-fit cursor-default list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
            <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open:rotate-90" aria-hidden="true" />
            Taking too long? Report a problem
          </summary>
          <p className="mt-2 mb-3 max-w-[80ch] text-sm leading-relaxed text-muted">{REPORT_NOTE}</p>
          <ReportProblem />
        </details>
      )}
    </Start>
  );
}

/** Above the message box: the start step still running, a message waiting to go, and Gemini's connection while the
 *  sidebar, which shows it otherwise, is folded away. */
export function StartupLine() {
  const compact = useCompact();
  const { startup, held, conn } = useApp(useShallow(s => ({ startup: s.startup, held: s.held.length, conn: !(compact ? s.navOpen : s.sidebar) && s.startup?.ready !== false && s.conn ? s.conn : 'connected' })));
  const now = startup && !startup.ready ? startup.steps.find(s => s.status !== 'done') : undefined;
  const cv = connView(conn);
  if (!now && !held && cv.state === 'ok') return null;
  const help = !now && !!cv.action;
  return (
    <BarRow role="status" mark={<StatusMark status={now ? STEP_MARK[now.status] : cv.state === 'ok' ? 'hold' : CONN_MARK[cv.state]} />}
      actions={(now?.status === 'failed' || help || held > 0) && <>
        {now?.status === 'failed' && <StepAction step={now.id} action={now.action} compact />}
        {help && <ConnHelp cv={cv} />}
        {held > 0 && <Button variant="ghost" className="btn-sm" onClick={cancelHeld}>{held > 1 ? 'Take them back' : 'Take it back'}</Button>}
      </>}>
      {now ? (now.status === 'running' && now.detail ? now.detail : STEP_LABEL[now.id].doing + (now.status === 'failed' && now.detail ? `: ${now.detail}` : '')) : cv.state === 'ok' ? 'Waiting for Gemini to connect' : cv.text}
      {held > 0 && <span className="text-muted">{now ? `. ${held > 1 ? `Your ${held} messages go` : 'Your message goes'} out once Gemini is ready` : `: ${held > 1 ? `your ${held} messages go` : 'your message goes'} out once it connects`}</span>}
    </BarRow>
  );
}
