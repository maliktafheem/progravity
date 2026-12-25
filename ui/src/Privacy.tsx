// Data & risk notice (R7): shared between the first-run welcome gate and Settings, Storage and privacy.
import { useLayoutEffect, useRef, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, ShieldCheck } from 'lucide-react';
import { PERMS } from './logic';
import { acceptPrivacy, loadCoreSettings, startPerm, useApp } from './store';
import { Start, StartTitle } from './Start';
import { Button, Link, StatusMark } from './ui';
import { Group } from './settingsUi';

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
    text: "Gemini reaches Progravity's tools through a custom app you link in Gemini. Google says it does not monitor or secure data from custom connected apps; Progravity accepts only calls that carry the key of your link. Its file tools stay in the project folder and the read-only folders you add; a command runs with your Windows rights and can reach further.",
  },
  {
    title: 'Cloudflare',
    text: "The link between Gemini and this computer runs through Cloudflare: a temporary address, or your own relay on your Cloudflare account. Cloudflare passes the traffic on; Progravity's relay keeps no messages, files or history.",
  },
  {
    title: 'Web pages',
    text: 'When Gemini asks to read a web page, Progravity fetches it from this computer, so that site sees your IP address.',
  },
  {
    title: 'Updates',
    text: 'Progravity asks GitHub when it starts, every 15 minutes while it runs and when you come back to its window whether a newer version exists; GitHub sees your IP address. You can turn this off in Settings, About.',
  },
  {
    title: 'Pull requests',
    text: 'If you press Show under Pull request, Progravity asks GitHub for the pull requests of the open project, through GitHub\'s own tool gh and the account it is signed in with. It never sees that sign-in. The panel pushes or posts there only when you press the button for it; a command you allow can do so too. When you ask for a fix, the logs of the failed checks or the conversation you chose go to Gemini; the logs also go while Keep fixing failing checks is on.',
  },
  {
    title: 'Deleting and local data',
    text: 'Deleting a chat in Progravity also deletes it in Gemini, and removing a project also deletes its Gemini notebook. What belongs to another of your Google accounts is deleted there when you next use that account, and stays in Gemini if you remove the account first. The chat stays on this computer for 30 days, so you can restore it, or until you delete it for good in Settings, Storage and privacy. If you used version 1.0.12 or earlier, the old chats.json in the data folder still holds the chats of that time. Google may still keep a copy for a while, as for any chat you delete in Gemini. Removing the custom app in Gemini is separate from uninstalling Progravity.',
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

const Points = ({ items }: { items: typeof PRIVACY_ITEMS }) => (
  <dl className="flex flex-col gap-4">
    {items.map(i => (
      <div key={i.title}>
        <dt className="text-sm font-semibold">{i.title}</dt>
        <dd className="mt-0.5 max-w-[80ch] text-sm leading-relaxed text-text-2">{i.text}</dd>
      </div>
    ))}
  </dl>
);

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
  const { label, short } = PERMS[perm];
  return (
    <Start step={firstRun && 0} pageRef={page} aria-labelledby="privacy-gate-title">
      <StartTitle id="privacy-gate-title" text="Progravity turns your own Gemini account into a coding agent for the project folders you choose. Three things to know first.">
        Before you start
      </StartTitle>
      <div className="mt-6"><Points items={KEY_ITEMS} /></div>
      <details className="group mt-4">
        <summary className="flex w-fit cursor-default list-none items-start gap-1 rounded-md py-1 text-sm text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
          <ChevronRight size={14} className="mt-[3px] shrink-0 text-muted transition-transform group-open:rotate-90" aria-hidden="true" />
          {MORE_ITEMS.length} more points: what Google keeps, the connector, Cloudflare and more
        </summary>
        <div className="mt-2 pl-[18px]"><Points items={MORE_ITEMS} /></div>
      </details>
      <p className="mt-4 text-sm leading-relaxed text-muted">
        Google&apos;s side in full: <Link href={GEMINI_PRIVACY_URL} className="text-accent underline underline-offset-2">Gemini Apps Privacy Hub</Link>. All of this stays in Settings, Storage and privacy.
      </p>
      {error && <p role="alert" className="mt-3 text-sm text-bad">{error}</p>}
      <div className="mt-7 flex flex-wrap items-center gap-x-4 gap-y-3">
        <Button variant="primary" autoFocus disabled={busy} className="h-9 px-5" onClick={() => void proceed()}>Continue</Button>
        <span className="flex items-center gap-2 text-sm text-text-2">
          <ShieldCheck size={16} className="shrink-0 text-muted" aria-hidden="true" />
          <span>New chats start in {label}<span className="text-muted">: {short[0].toLowerCase()}{short.slice(1)}</span></span>
        </span>
      </div>
    </Start>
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
    <Start>
      <StatusMark status="bad" size={28} className="mb-4" />
      <StartTitle text={<span role="alert">{message}</span>}>Could not load settings</StartTitle>
      <Button variant="primary" autoFocus disabled={busy} className="mt-6 h-9 px-4" onClick={() => void retry()}>
        {busy ? 'Trying again…' : 'Try again'}
      </Button>
    </Start>
  );
}

/** Settings, Storage and privacy (R7): the same facts, one line each until opened. */
export function PrivacyFacts() {
  return (
    <Group title="Where your data goes" note={<>From Google&apos;s <Link href={GEMINI_PRIVACY_URL} className="text-accent underline underline-offset-2">Gemini Apps Privacy Hub</Link> and from how Progravity works.</>}>
      {PRIVACY_ITEMS.map(item => (
        <details key={item.title} className="group">
          <summary className="flex cursor-default list-none items-center gap-3 px-4 py-2.5 text-sm hover:bg-fill focus-visible:-outline-offset-2 [&::-webkit-details-marker]:hidden">
            <span className="min-w-0 flex-1">{item.title}</span>
            <ChevronRight size={14} className="shrink-0 text-muted transition-transform group-open:rotate-90" aria-hidden="true" />
          </summary>
          <p className="max-w-[80ch] px-4 pb-3.5 text-sm text-text-2">{item.text}</p>
        </details>
      ))}
    </Group>
  );
}
