// Data & risk notice (R7): shared between the first-run welcome gate and Settings -> Privacy.
import { useLayoutEffect, useRef, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, FolderOpen, ShieldCheck } from 'lucide-react';
import { PERMS } from './logic';
import { acceptPrivacy, loadCoreSettings, openDataFolder, startPerm, useApp } from './store';
import { Button, Link, Mark, SetupSteps } from './ui';
import { Group, Row } from './Settings';

export const GEMINI_PRIVACY_URL = 'https://support.google.com/gemini/answer/13594961';

export const PRIVACY_ITEMS: { title: string; text: string }[] = [
  {
    title: 'Where your work goes',
    text: 'Progravity works through your own Gemini account. What you ask, and what Gemini reads while it works (files, command output, screenshots, and project images it looks at or edits), goes to Google as part of your Gemini chats.',
  },
  {
    title: 'What Google keeps',
    text: 'Your chats follow your Gemini history setting (deleted after 18 months by default). With history off, Google still keeps chats for about two months.',
  },
  {
    title: 'People may read chats',
    text: "Google's reviewers, including its service providers, read some chats. Chats they reviewed are kept up to three years, even if you delete them. Don't put anything in a project you would not want a reviewer to see.",
  },
  {
    title: 'Account and automation risk',
    text: "Progravity automates Gemini's web session on your signed-in account and links a custom app with local project tools (including shell commands you approve). Google's policies may restrict automated web access or command tools; Progravity is not made by or affiliated with Google.",
  },
  {
    title: 'The connector',
    text: "Gemini reaches Progravity's tools through a custom app you link in Gemini. Google says it does not monitor or secure data from custom connected apps; Progravity accepts only calls signed for your link and confines tools to the project folder you choose.",
  },
  {
    title: 'Cloudflare',
    text: "The link between Gemini and this computer runs through Cloudflare: a temporary quick tunnel, or your own relay on your Cloudflare account. Cloudflare passes the traffic on; Progravity's relay stores nothing.",
  },
  {
    title: 'Web pages',
    text: 'When Gemini asks to read a web page, Progravity fetches it from this computer, so that site sees your IP address.',
  },
  {
    title: 'Updates',
    text: 'Progravity asks GitHub once a day whether a newer version exists; GitHub sees your IP address. You can turn this off in Settings, About.',
  },
  {
    title: 'Deleting and local data',
    text: 'Deleting a chat in Progravity also deletes it in Gemini, and removing a project also deletes its Gemini notebook. Google may still keep a copy for a while, as for any chat you delete in Gemini. Removing the custom app in Gemini is separate from uninstalling Progravity.',
  },
  {
    title: 'Nothing else',
    text: 'Progravity has no accounts of its own and sends no analytics or telemetry. Report a problem shows its report for you to copy; it sends nothing by itself.',
  },
];

// What a first-time user must know before the first chat; the rest folds under details.
const KEY = new Set(['Where your work goes', 'People may read chats', 'Account and automation risk']);
const KEY_ITEMS = PRIVACY_ITEMS.filter(i => KEY.has(i.title));
const MORE_ITEMS = PRIVACY_ITEMS.filter(i => !KEY.has(i.title));

function PrivacyItem({ item }: { item: { title: string; text: string } }) {
  return (
    <div className="px-4 py-3">
      <dt className="text-sm font-medium text-text">{item.title}</dt>
      <dd className="mt-0.5 text-xs leading-relaxed text-text-2">{item.text}</dd>
    </div>
  );
}

/** Shown once before the first chat (R7) until acknowledged. */
export function PrivacyGate() {
  const { perm, firstRun } = useApp(useShallow(s => ({ perm: startPerm(s), firstRun: s.firstRun })));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  // Continue has the focus, which scrolls it into view: with large text the notice opened at its end.
  const page = useRef<HTMLElement>(null);
  useLayoutEffect(() => { page.current!.scrollTop = 0; }, []);
  const proceed = async () => {
    setBusy(true);
    setError('');
    const fail = await acceptPrivacy();
    if (fail) setError(fail);
    setBusy(false);
  };
  return (
    <main ref={page} className="flex h-full items-center justify-center overflow-y-auto bg-frame px-6 py-8" aria-labelledby="privacy-gate-title">
      <div className="my-auto flex w-full max-w-[600px] flex-col rounded-2xl border border-line bg-panel p-6 shadow-[var(--shadow)]">
        {firstRun && <div className="mb-5"><SetupSteps at={0} /></div>}
        <div className="flex items-center gap-2.5">
          <Mark size={22} />
          <h1 id="privacy-gate-title" className="font-display text-lg font-semibold tracking-tight">Before you start with Progravity</h1>
        </div>
        <p className="mt-2 text-sm leading-relaxed text-text-2">
          Progravity connects your Google AI Pro Gemini account to the project folders you choose. Review how your data moves and the account risks before continuing.
        </p>
        <dl className="mt-4 divide-y divide-line rounded-xl border border-line bg-surface">
          {KEY_ITEMS.map(item => <PrivacyItem key={item.title} item={item} />)}
        </dl>
        <details className="group mt-2">
          <summary className="flex w-fit cursor-default list-none items-center gap-1 rounded-md py-1 text-sm text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
            {MORE_ITEMS.length} more points: what Google keeps, the connector, Cloudflare and more
            <ChevronRight size={14} className="shrink-0 transition-transform group-open:rotate-90" aria-hidden="true" />
          </summary>
          <dl className="mt-1 max-h-[min(300px,36vh)] divide-y divide-line overflow-y-auto rounded-xl border border-line bg-surface">
            {MORE_ITEMS.map(item => <PrivacyItem key={item.title} item={item} />)}
          </dl>
        </details>
        <p className="mt-3 text-xs leading-relaxed text-muted">
          More on Google&apos;s side: <Link href={GEMINI_PRIVACY_URL} className="text-accent underline underline-offset-2">Gemini Apps Privacy Hub</Link>. You can read this notice any time in Settings, Privacy.
        </p>
        {error && <p role="alert" className="mt-2 text-xs text-bad">{error}</p>}
        <div className="mt-5 flex items-center justify-between gap-4">
          <span className="flex items-center gap-1.5 text-xs text-muted">
            <ShieldCheck size={14} className="shrink-0 text-ok" aria-hidden="true" />
            New chats start in {PERMS[perm].label}
          </span>
          <Button variant="primary" autoFocus disabled={busy} className="h-9 px-5" onClick={() => void proceed()}>
            Continue
          </Button>
        </div>
      </div>
    </main>
  );
}

/** Shown when settings failed to load before the workspace could verify privacy acknowledgement. */
export function SettingsLoadError({ message }: { message: string }) {
  const [busy, setBusy] = useState(false);
  const retry = async () => {
    setBusy(true);
    await loadCoreSettings();
    setBusy(false);
  };
  return (
    <main className="flex h-full items-center justify-center bg-frame px-6">
      <div className="flex max-w-[420px] flex-col items-center text-center">
        <Mark size={28} />
        <h1 className="mt-4 font-display text-lg font-semibold tracking-tight">Could not load settings</h1>
        <p role="alert" className="mt-2 text-sm leading-relaxed text-text-2">{message}</p>
        <Button variant="primary" autoFocus disabled={busy} className="mt-6 h-9 px-4" onClick={() => void retry()}>
          {busy ? 'Retrying' : 'Try again'}
        </Button>
      </div>
    </main>
  );
}

/** Settings -> Privacy (R7). */
export function PrivacySettings() {
  return (
    <>
      <Group
        title="How your data moves"
        note={
          <>
            Facts from Google&apos;s{' '}
            <Link href={GEMINI_PRIVACY_URL} className="text-accent underline underline-offset-2">Gemini Apps Privacy Hub</Link>{' '}
            and Progravity&apos;s own architecture.
          </>
        }
      >
        {PRIVACY_ITEMS.map(item => (
          <div key={item.title} className="px-4 py-3.5">
            <div className="text-sm font-medium text-text">{item.title}</div>
            <p className="mt-0.5 text-xs leading-relaxed text-text-2">{item.text}</p>
          </div>
        ))}
      </Group>
      <Group title="On this computer" note="Uninstall with “Delete the application data” ticked removes this folder, leaving your project folders untouched.">
        <Row
          label="App data folder"
          text={<>Chats, settings, saved connection, agent files and your Gemini sign-in live in <span className="font-mono">%USERPROFILE%\.progravity</span>.</>}
        >
          <Button onClick={() => void openDataFolder()}>
            <FolderOpen size={14} aria-hidden="true" />Open folder
          </Button>
        </Row>
      </Group>
    </>
  );
}
