// Settings: its own page with a section list on the left, so the sidebar keeps only projects and chats.
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Dialog } from '@base-ui/react/dialog';
import { ArrowLeft, BookOpen, Search, Clock, Play, ChevronRight, Eye, EyeOff, Gauge, Globe, Info, Monitor, Moon, HardDrive, Shield, ShieldCheck, SlidersHorizontal, Sun, Users, X } from 'lucide-react';
import { AccountsSettings } from './Accounts';
import { Instructions } from './AgentFiles';
import { HarnessLimits, IfDeveloper } from './HarnessViews';
import { ProjectActions } from './Actions';
import { Notice } from './Composer';
import { PermissionRulesSettings } from './PermissionRules';
import { PrivacySettings } from './Privacy';
import { SchedulesSettings } from './Schedules';
import { StorageSettings } from './Storage';
import type { Theme } from './tauri';
import { connView, hasUsage, keyRowsFor, NEW_CHAT_PERMS, PERM_ICON, PERM_TONE, PERMS, resetText, tokenCount } from './logic';
import { bridge } from './tauri';
import { closeSettings, loadLocalBridge, openSettings, restartApp, setEnterSends, setHardwareAcceleration, setCompactAt, setCompactSnapshot, setNotebooks, setWakeChats, setLocalBridge, forgetRelayToken, setNewChatMode, setKeepAwake, setNotifications, setSubagents, NOTIFY_DEFAULT, type NotificationChoices, setTheme, setupRelay, showGemini, useApp, setZoom, ZOOMS, checkUpdate, installUpdate, setUpdateCheck, setCloseToTray, updateFailure, type NewChatMode, type SettingsSection } from './store';
import { Button, cx, IconButton, Link, Mark, Safe, Segmented, Toggle, type Segment } from './ui';
import { REPORT_NOTE, ReportProblem } from './Launch';

const SECTIONS: { id: SettingsSection; label: string; subtitle: string; icon: typeof Info }[] = [
  { id: 'general', label: 'General', subtitle: 'Appearance, the window, the message box, notifications and performance.', icon: SlidersHorizontal },
  { id: 'accounts', label: 'Accounts', subtitle: 'The Google accounts Gemini runs on, and what happens at a usage limit.', icon: Users },
  { id: 'permissions', label: 'Permissions', subtitle: 'Rules that let Gemini do some things without asking, or never.', icon: ShieldCheck },
  { id: 'instructions', label: 'Instructions', subtitle: 'What Gemini reads in every chat, saved commands, hooks and local MCP servers.', icon: BookOpen },
  { id: 'actions', label: 'Actions', subtitle: 'Named build, test and lint commands Gemini can run once you approve them.', icon: Play },
  { id: 'schedules', label: 'Schedules', subtitle: 'Tasks that run again and again in a project, while Progravity is open.', icon: Clock },
  { id: 'connection', label: 'Connection', subtitle: 'How Gemini reaches this app, and how other programs on this computer can use it.', icon: Globe },
  { id: 'usage', label: 'Usage', subtitle: "Your Gemini plan's usage limits and when they reset.", icon: Gauge },
  { id: 'storage', label: 'Storage', subtitle: 'Chats you deleted, how much room the app takes on this computer, and what can be removed.', icon: HardDrive },
  { id: 'privacy', label: 'Privacy', subtitle: 'How Progravity handles local files, Google data, and network traffic.', icon: Shield },
  { id: 'about', label: 'About', subtitle: 'Version, updates, diagnostics and keyboard shortcuts.', icon: Info },
];

export function SettingsNav() {
  const section = useApp(s => s.section);
  return (
    // Below 560 px (a small window, or 400 % zoom) the names give way to an icon rail; they stay as the
    // buttons' names for Narrator, and the page's own heading says where you are.
    <aside data-region="settings-nav" className="flex w-[264px] shrink-0 flex-col overflow-y-auto px-2.5 pt-1.5 pb-2.5 max-[719px]:w-[184px] max-[559px]:w-auto max-[559px]:px-1.5" aria-label="Settings sections">
      <button type="button" onClick={closeSettings}
        className="flex h-8 shrink-0 items-center gap-2.5 rounded-lg px-2 text-sm text-text-2 hover:bg-fill hover:text-text max-[559px]:justify-center">
        <ArrowLeft size={15} aria-hidden="true" /><span className="max-[559px]:sr-only">Back to chats</span><span className="ml-auto max-[559px]:hidden"><kbd>Esc</kbd></span>
      </button>
      <h1 className="px-2 pt-5 pb-2 font-display text-lg font-semibold tracking-tight max-[559px]:sr-only">Settings</h1>
      <nav className="flex flex-col gap-px max-[559px]:mt-3" aria-label="Settings">
        {SECTIONS.map(({ id, label, icon: Icon }) => (
          <button key={id} type="button" onClick={() => openSettings(id)} aria-current={section === id ? 'page' : undefined}
            className={cx('flex h-8 shrink-0 items-center gap-2.5 rounded-lg px-2.5 text-sm transition-[background-color,color,box-shadow] duration-100 max-[559px]:justify-center',
              section === id ? 'bg-nav font-medium text-text' : 'text-text-2 hover:bg-fill hover:text-text')}>
            <Icon size={15} aria-hidden="true" /><span className="max-[559px]:sr-only">{label}</span>
          </button>
        ))}
      </nav>
    </aside>
  );
}

export function Group({ title, children, note }: { title: string; children: ReactNode; note?: ReactNode }) {
  return (
    <section className="mb-7">
      <h2 className="mb-2 px-0.5 text-[13px] font-semibold text-text-2">{title}</h2>
      <div className="card-surface divide-y divide-line overflow-hidden rounded-xl">{children}</div>
      {note && <p className="mt-2 px-1 text-xs leading-relaxed text-muted">{note}</p>}
    </section>
  );
}

export function Row({ label, text, children }: { label: string; text?: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-x-6 gap-y-2.5 px-4 py-3.5">
      {/* The label keeps 220 px; a control that does not fit beside it moves below. */}
      <div className="min-w-0 flex-[1_1_220px]">
        <div className="text-sm">{label}</div>
        {text && <div className="mt-0.5 text-xs leading-relaxed text-muted">{text}</div>}
      </div>
      {children}
    </div>
  );
}

function General() {
  const { theme, enterSends, newChatMode, zoom, toTray } = useApp(useShallow(s => ({ theme: s.theme, enterSends: s.enterSends, newChatMode: s.newChatMode, zoom: s.zoom, toTray: s.core?.settings.closeToTray ?? true })));
  const modeItems = [{ value: 'last' as NewChatMode, label: 'Last used' },
    ...NEW_CHAT_PERMS.map(p => { const I = PERM_ICON[p]; return { value: p as NewChatMode, label: PERMS[p].label, icon: <I size={13} className={PERM_TONE[p]} /> }; })];
  return (
    <>
      <Group title="Appearance">
        <Row label="Theme" text="System follows the Windows setting, including when it changes.">
          <Segmented<Theme> label="Theme" value={theme} onChange={setTheme} items={[
            { value: 'system', label: 'System', icon: <Monitor size={13} /> },
            { value: 'light', label: 'Light', icon: <Sun size={13} /> },
            { value: 'dark', label: 'Dark', icon: <Moon size={13} /> },
          ]} />
        </Row>
        <Row label="Text size" text="Ctrl+= makes everything larger, Ctrl+− smaller, and Ctrl+0 sets it back to 100%.">
          <Segmented<string> label="Text size" value={String(zoom)} onChange={v => setZoom(Number(v))}
            items={ZOOMS.map(z => ({ value: String(z), label: `${Math.round(z * 100)}%` }))} />
        </Row>
      </Group>
      <Group title="Window">
        <Row label="Keep running in the tray when closed" text={toTray
          ? 'Close hides the window; replies, commands and the connection to Gemini go on. Quit from the tray icon.'
          : 'Close quits Progravity, like Quit in the tray menu.'}>
          <Toggle label="Keep running in the tray when closed" checked={toTray} onChange={v => void setCloseToTray(v)} />
        </Row>
      </Group>
      <Group title="Message box">
        <Row label="Enter sends the message" text={enterSends ? 'Shift+Enter starts a new line. Ctrl+Enter also sends.' : 'Ctrl+Enter sends; Enter starts a new line.'}>
          <Toggle label="Enter sends the message" checked={enterSends} onChange={setEnterSends} />
        </Row>
        <Row label="Mode for new chats" text={newChatMode === 'last' ? 'The mode you used last. Auto and Full access do not count: you choose those in each chat.'
          : 'Every new chat starts in this mode. Each chat keeps the mode you choose in it.'}>
          <Segmented<NewChatMode> label="Mode for new chats" value={newChatMode} onChange={setNewChatMode} items={modeItems} />
        </Row>
      </Group>
      <Notifications />
      <LongChats />
      <GeminiNotebooks />
      <BackgroundWork />
      <Subagents />
      <Performance />
    </>
  );
}

function Subagents() {
  const { core, note } = useApp(useShallow(s => ({ core: s.core, note: s.subagentNote })));
  if (!core?.subagentsAvailable) return null;
  const n = String(Math.min(core.settings.subagents ?? 1, 3)) as '1' | '2' | '3';
  const items = (['1', '2', '3'] as const).map(v => ({ value: v, label: v }));
  return (
    <Group title="Subagents">
      <Row label="Subagents at once" text="Progravity connects this many subagents in the background after sign-in. They share one hidden Gemini page. Running more at once uses your Gemini limit faster.">
        <Segmented label="Subagents at once" value={n} onChange={v => void setSubagents(Number(v))} items={items} />
      </Row>
      {note && <p role="status" className="px-4 py-3 text-xs leading-relaxed text-text-2">{note}</p>}
    </Group>
  );
}

/** Cloudflare's token form, pre-filled (developers.cloudflare.com, "account-owned token template", user token format). */
const TOKEN_FORM = 'https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys='
  + encodeURIComponent(JSON.stringify([{ key: 'workers_scripts', type: 'edit' }, { key: 'account_settings', type: 'read' }]))
  + '&accountId=%2A&zoneId=all&name=Progravity';

const COMPACT_AT = [200_000, 400_000, 600_000, 800_000];
/** When a chat's Gemini conversation is handed over to a fresh one (chat/handoff.rs). */
function LongChats() {
  const core = useApp(s => s.core);
  if (!core) return null;
  const at = core.settings.compactAt === undefined ? 400_000 : core.settings.compactAt;
  const values = at == null || COMPACT_AT.includes(at) ? COMPACT_AT : [...COMPACT_AT, at].sort((a, b) => a - b);
  const items = [{ value: 'off', label: 'Off' }, ...values.map(n => ({ value: String(n), label: tokenCount(n) }))];
  return (
    <Group title="Long chats" note="Type /compact in a chat to start a fresh conversation yourself, with optional notes for Gemini.">
      <Row label="Start a fresh Gemini conversation at" text={at == null
        ? 'Off: a chat stays in one Gemini conversation until it is full, and Gemini may then lose its earliest messages.'
        : `When a chat reaches about ${tokenCount(at)} tokens, its next message goes to a fresh Gemini conversation with a summary of the chat. Smaller conversations answer faster.`}>
        <Segmented label="Start a fresh Gemini conversation at" value={at == null ? 'off' : String(at)} items={items}
          onChange={v => void setCompactAt(v === 'off' ? null : Number(v))} />
      </Row>
      <Row label="Gemini's own notes" text="Before the switch, Gemini writes down in the old conversation what it knows: the goal, decisions, files and next steps. It runs while you read, takes a minute or two and counts toward your Gemini usage. A message you send meanwhile waits for it, or press Skip. The summary and Gemini's search of the chat history work without it.">
        <Toggle label="Gemini's own notes" checked={core.settings.compactSnapshot ?? true} onChange={v => void setCompactSnapshot(v)} />
      </Row>
    </Group>
  );
}

/** Where Progravity's chats sit in Gemini's own history (notebooks.rs). */
function GeminiNotebooks() {
  const core = useApp(s => s.core);
  if (!core) return null;
  const on = core.settings.notebooks ?? true;
  return (
    <Group title="Gemini history" note="Notebooks are not offered on work, school or under-18 Google accounts. Their chats stay in the normal history.">
      <Row label="Keep chats in Gemini notebooks" text={on
        ? 'Each project gets its own notebook in Gemini, named “Progravity:” and the project, and chats without a project share “Progravity: Chats”. Your Gemini history stays tidy, and answers are the same. Deleting one of these notebooks in Gemini also deletes its chats there.'
        : 'New chats stay in your normal Gemini history. Chats already in a notebook stay there.'}>
        <Toggle label="Keep chats in Gemini notebooks" checked={on} onChange={v => void setNotebooks(v)} />
      </Row>
    </Group>
  );
}

/** Whether background work that ends may start a reply (chat/wake.rs). */
function BackgroundWork() {
  const core = useApp(s => s.core);
  if (!core) return null;
  const on = core.settings.wakeChats ?? true;
  const label = 'Let Gemini go on by itself when background work ends';
  return (
    <Group title="Background work">
      <Row label={label} text={on
        ? 'When a long build or test that Gemini left running ends, or a log it watches shows a line it looks for, Gemini reads that and goes on, in the mode of the chat. This uses your Gemini limit. After 5 replies in a row it waits for you.'
        : 'The result waits and goes with your next message.'}>
        <Toggle label={label} checked={on} onChange={v => void setWakeChats(v)} />
      </Row>
    </Group>
  );
}

const REPLIES: Segment<NotificationChoices['replies']>[] = [
  { value: 'never', label: 'Never' }, { value: 'background', label: 'In the background' }, { value: 'always', label: 'Always' },
];

function Notifications() {
  const core = useApp(s => s.core);
  if (!core) return null;
  const n = core.settings.notifications ?? NOTIFY_DEFAULT;
  return (
    <Group title="Notifications" note="A Windows notification shows only the chat's title. Click it to open the chat.">
      <Row label="When a reply ends" text={n.replies === 'always'
        ? 'Also while Progravity is open on another chat. Never for the chat you are looking at.'
        : 'Finished, failed or stopped. In the background: only while Progravity is minimized, hidden or behind other windows.'}>
        <Segmented label="When a reply ends" value={n.replies} items={REPLIES} onChange={v => void setNotifications({ replies: v })} />
      </Row>
      <Row label="When Gemini asks for permission" text="An approval (a command, a file change, a web page or a screenshot) waits for you while Progravity is in the background.">
        <Toggle label="When Gemini asks for permission" checked={n.approvals} onChange={v => void setNotifications({ approvals: v })} />
      </Row>
      <Row label="When Gemini has a question" text="A question, a plan or a step for you waits while Progravity is in the background.">
        <Toggle label="When Gemini has a question" checked={n.questions} onChange={v => void setNotifications({ questions: v })} />
      </Row>
      <Row label="Keep the computer awake while Gemini works" text="Windows does not go to sleep during a reply. The screen can still turn off.">
        <Toggle label="Keep the computer awake while Gemini works" checked={core.settings.keepAwake ?? true} onChange={v => void setKeepAwake(v)} />
      </Row>
    </Group>
  );
}

function Performance() {
  const { core, note } = useApp(useShallow(s => ({ core: s.core, note: s.restartNote })));
  if (!core) return null;
  const on = core.settings.hardwareAcceleration;
  const pending = on !== core.gpuNow;
  return (
    <Group title="Performance">
      <Row label="Hardware acceleration" text="Draws the app with the graphics card. It can feel smoother on slower computers and uses about 190 MB more memory.">
        <Toggle label="Hardware acceleration" checked={on} onChange={v => void setHardwareAcceleration(v)} />
      </Row>
      {(pending || note) && (
        <div className="flex items-center gap-4 px-4 py-3">
          <p role="status" className="min-w-0 flex-1 text-xs leading-relaxed text-text-2">
            {note || `${on ? 'Turns on' : 'Turns off'} when the app restarts.`}
          </p>
          {pending && <Button onClick={() => void restartApp()}>Restart now</Button>}
        </div>
      )}
    </Group>
  );
}

/** How to get a Cloudflare token, and the field to paste it: Settings, Connection and the first run's step 2. */
export function RelaySteps({ again }: { again?: boolean }) {
  const busy = useApp(s => s.relayBusy);
  const [token, setToken] = useState('');
  const [shown, setShown] = useState(false);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const t = token.trim();
    if (!t) { useApp.setState({ relayStatus: 'Paste a Cloudflare API token first.' }); return; }
    setToken(''); // the page forgets it at once; the core keeps it encrypted
    void setupRelay(t);
  };
  return (
    <>
      <ol className="mt-3 flex flex-col gap-2.5">
        {[
          <>No Cloudflare account yet? <Link href="https://dash.cloudflare.com/sign-up" className="text-accent underline underline-offset-2">Make a free one</Link>. Then open <b className="font-medium text-text">Workers &amp; Pages</b> in its dashboard once; any name works if it asks for one.</>,
          <>Open <Link href={TOKEN_FORM} className="text-accent underline underline-offset-2">Cloudflare's token form</Link>. It is filled in with the only two permissions Progravity needs (Workers Scripts, Edit; Account Settings, Read). Leave <b className="font-medium text-text">TTL</b> empty so the token never expires, then choose <b className="font-medium text-text">Continue to summary</b> and <b className="font-medium text-text">Create Token</b>.</>,
          <>Paste the token here and choose <b className="font-medium text-text">{again ? 'Set up again' : 'Set up'}</b>. It stays encrypted on this computer and is used only to update Progravity's own relays.</>,
        ].map((step, i) => (
          <li key={i} className="flex gap-2.5">
            <span aria-hidden="true" className="mt-px flex size-5 shrink-0 items-center justify-center rounded-full bg-fill text-[11px] font-semibold text-text-2 tabular-nums">{i + 1}</span>
            <span className="min-w-0">{step}</span>
          </li>
        ))}
      </ol>
      <form onSubmit={submit} className="mt-3.5 flex gap-2">
        <label htmlFor="relay-token" className="sr-only">Cloudflare API token</label>
        <span className="relative flex min-w-0 flex-1">
          <input id="relay-token" type={shown ? 'text' : 'password'} autoComplete="off" spellCheck={false} value={token} onChange={e => setToken(e.target.value)}
            placeholder="Cloudflare API token"
            className="h-8 min-w-0 flex-1 rounded-lg border border-line-2 bg-panel pr-9 pl-2.5 font-mono text-xs text-text outline-none placeholder:font-sans placeholder:text-muted focus:border-accent" />
          {token && <IconButton label={shown ? 'Hide the token' : 'Show the token'} className="absolute top-0.5 right-0.5" onClick={() => setShown(!shown)}>{shown ? <EyeOff size={14} /> : <Eye size={14} />}</IconButton>}
        </span>
        <Button type="submit" variant="primary" disabled={busy}>{again ? 'Set up again' : 'Set up'}</Button>
      </form>
    </>
  );
}

function RelayForm() {
  const { relay, relayNotice, relayBusy: busy, relayStatus: status, tokenKept } = useApp(useShallow(s => ({
    relay: s.relay, relayNotice: s.relayNotice, relayBusy: s.relayBusy, relayStatus: s.relayStatus, tokenKept: s.tokenKept,
  })));
  const host = relay ? relay.replace(/^https:\/\//, '') : null;
  const steps = <RelaySteps again={!!host} />;
  return (
    <Group title="Stable address" note="A free relay on your own Cloudflare account. Its token stays encrypted on this computer.">
      <div className="px-4 py-3.5 text-sm leading-relaxed text-text-2">
        <p className="flex items-center gap-2 text-text">
          <span className={cx('size-2 rounded-full', host ? 'bg-ok' : 'bg-line-2')} aria-hidden="true" />
          {host ? <>On, at <span className="font-mono text-xs">{host}</span></> : 'Off'}
        </p>
        <p className="mt-1.5">
          {host ? 'Gemini reaches this app at the same address on every start, so it connects at once.'
            : 'Without it, Gemini gets a new address for this app on every start, so connecting takes a minute or two.'}
        </p>
        {host && (tokenKept ? (
          <p className="mt-1.5 flex flex-wrap items-center gap-x-2">
            Relay updates install by themselves with the kept Cloudflare token.
            <button type="button" disabled={busy} onClick={() => void forgetRelayToken()} className="rounded-md text-text underline underline-offset-2 hover:text-accent disabled:opacity-50">Forget the token</button>
          </p>
        ) : <p className="mt-1.5">No Cloudflare token is kept, so a relay update needs Set up again.</p>)}
        {/* Once it is on, the steps are only needed to set it up again (for example on another Cloudflare account). */}
        {host ? (
          <details className="group mt-2">
            <summary className="flex w-fit list-none items-center gap-1 rounded-md text-text hover:text-accent [&::-webkit-details-marker]:hidden">
              <ChevronRight size={14} className="text-muted transition-transform group-open:rotate-90" />
              {relayNotice === 'rename' ? 'Finish the rename: Set up again with a Cloudflare token'
                : relayNotice === 'update' ? 'Relay update available: Set up again' : 'Set it up again with a new token'}
            </summary>
            {steps}
          </details>
        ) : steps}
        {status && <p role="status" className="mt-2 text-xs text-text-2">{status}</p>}
      </div>
    </Group>
  );
}

function LocalBridgeSection() {
  const status = useApp(s => s.bridgeStatus);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    void loadLocalBridge();
  }, []);

  const update = async (enabled: boolean, allowFullAccess?: boolean) => {
    setBusy(true);
    setError('');
    const err = await setLocalBridge(enabled, allowFullAccess);
    setBusy(false);
    if (err) setError(err);
  };

  return (
    <Group
      title="Local agent bridge"
      note="Lets programs on this computer work through Progravity: its command-line tool (progravity-cli) and other coding agents. Only your Windows account can connect, only to projects you added here, and your Google sign-in never leaves the app."
    >
      <Row
        label="Enable local agent bridge"
        text={status?.running
          ? `Listening for your Windows account (${status.connected_clients} connected).`
          : 'Off by default. Turn it on to use progravity-cli, its MCP or ACP adapters, or its terminal view.'}
      >
        <Toggle
          label="Enable local agent bridge"
          checked={status?.enabled ?? false}
          onChange={v => { if (!busy) void update(v); }}
        />
      </Row>
      {status?.enabled && (
        <>
          <Row
            label="Allow Full access mode over the bridge"
            text="Off by default: external clients are capped at Plan, Ask first, Accept edits, and Auto."
          >
            <Toggle
              label="Allow Full access mode over the bridge"
              checked={status.allow_full_access}
              onChange={v => { if (!busy) void update(true, v); }}
            />
          </Row>
          <div className="px-4 py-3 text-xs text-muted">
            <p className="truncate font-mono text-text-2">Pipe: {status.pipe_name}</p>
            <p className="mt-1.5 font-mono">progravity-cli exec --project &lt;id&gt; --json &quot;…&quot;  |  progravity-cli mcp  |  progravity-cli acp  |  progravity-cli tui</p>
          </div>
        </>
      )}
      {error && <p role="alert" className="px-4 py-2 text-xs text-bad">{error}</p>}
    </Group>
  );
}

function Connection() {
  const conn = useApp(s => s.conn);
  const cv = connView(conn || '');
  const tone = { ok: 'bg-ok', busy: 'bg-accent animate-pulse', you: 'bg-auto', bad: 'bg-bad' }[cv.state];
  return (
    <>
      <Group title="Gemini" note="Gemini runs in a hidden window of this app, signed in with your Google account. Its sign-in stays in that window.">
        <Row label={cv.text} text={conn === 'connected' ? "Gemini can use this app's tools." : <span className="font-mono">{conn || 'starting'}</span>}>
          <span className={cx('size-2.5 shrink-0 rounded-full', tone)} aria-hidden="true" />
        </Row>
        <Row label="Gemini window" text="Show it to sign in, answer a Google check, or see what Gemini is doing.">
          <Button onClick={showGemini}>{cv.action ?? 'Show Gemini'}</Button>
        </Row>
      </Group>
      <RelayForm />
      <LocalBridgeSection />
    </>
  );
}

function Meter({ label, used, reset }: { label: string; used: number; reset: string | null }) {
  const high = used >= 80;
  return (
    <div className="px-4 py-3.5">
      <div className="flex items-baseline justify-between text-sm">
        <span>{label}</span>
        <span className={cx('tabular-nums', high ? 'text-auto' : 'text-text-2')}>{used}% used</span>
      </div>
      <div role="progressbar" aria-label={label} aria-valuenow={Math.min(100, used)} aria-valuemin={0} aria-valuemax={100} className="mt-2 h-1.5 overflow-hidden rounded-full bg-line">
        <div className={cx('h-full rounded-full', high ? 'bg-auto' : 'bg-text-2')} style={{ width: `${Math.min(100, used)}%` }} />
      </div>
      {reset && <p className="mt-1.5 text-xs text-muted">{reset}</p>}
    </div>
  );
}

function Usage() {
  const usage = useApp(s => s.usage);
  return (
    <>
      <Group title="Gemini limits" note="Read from Gemini after each reply.">
        {hasUsage(usage) ? (
          <>
            <Meter label="Current" used={usage.current.used} reset={resetText(usage.current.resets)} />
            {usage.weekly && usage.weekly.used >= 0 && <Meter label="This week" used={usage.weekly.used} reset={resetText(usage.weekly.resets)} />}
            {usage.stale && <Row label="Not updated" text="Could not refresh Gemini's usage limits after the last reply." />}
          </>
        ) : usage?.stale ? (
          <Row label="Not updated" text="Could not read Gemini's usage limits after the last reply." />
        ) : <Row label="No usage read yet" text="It appears after Gemini's first reply." />}
      </Group>
      <IfDeveloper><HarnessLimits /></IfDeveloper>
    </>
  );
}

const KEYS: [string, string][] = [
  ['Ctrl N', 'New chat'], ['Ctrl K', 'Command palette (chats and actions)'], ['Ctrl Tab', 'Next chat (Shift for previous)'],
  ['Ctrl 1–9', 'Jump to chat 1 to 9'], ['Ctrl Alt A', 'Jump to next waiting chat'], ['Ctrl O', 'Expand or fold reply work steps'],
  ['Esc Esc', 'Rewind chat and checkpoints (/rewind)'], ['Ctrl Z', 'Undo the last archive or queue removal, outside a text field'], ['↑', 'Recall your last message, in an empty message box'], ['!', 'Run a local shell command in the composer'],
  ['Ctrl Shift M', 'Mode menu (what Gemini may do)'], ['Ctrl Shift I', 'Model and thinking menu'], ['1–9', 'Pick a row, in an open mode or model menu'], ['Ctrl Click', 'Select several chats in the sidebar (Shift Click for a run)'], ['Ctrl F', 'Find in this chat'], ['Ctrl `', 'Show or hide project terminal'], ['Ctrl B', 'Show or hide the sidebar'],
  ['F6', 'Move between sidebar, chat, message box and panel (Shift for back)'],
  ['Ctrl =', 'Larger text'], ['Ctrl −', 'Smaller text'], ['Ctrl 0', 'Text at 100%'], ['Ctrl ,', 'Settings'], ['Esc', 'Close Settings'],
  ['Ctrl Enter', 'Send (Enter too, unless turned off in General)'], ['Shift Enter', 'New line'],
  ['Ctrl Enter', 'Allow what Gemini asks for, with an empty message box'], ['Esc', 'Deny what Gemini asks for, with an empty message box'],
  ['Enter', 'Steer Gemini with a typed message while it works'], ['Tab', 'Queue a typed message while Gemini works'],
  ['Alt ↑', 'Move a waiting message up'], ['Alt ↓', 'Move a waiting message down'],
  ['@', 'Mention a file, in the message box'], ['/', 'Commands, at the start of a message'],
  ['F2', 'Rename a chat, in the sidebar'], ['Ctrl /', 'This list of shortcuts'],
];

function KeyRows({ dense, query = '' }: { dense?: boolean; query?: string }) {
  const rows = keyRowsFor(KEYS, query);
  if (!rows.length) return <p role="status" className="px-4 py-3 text-sm text-muted">No shortcut matches "{query.trim()}".</p>;
  return rows.map(([k, what]) => (
    <div key={k + what} className={cx('flex items-center justify-between gap-6 px-4 text-sm', dense ? 'py-1.5' : 'py-2.5')}>
      <span className="text-text-2">{what}</span>
      <span className="flex shrink-0 gap-1">{k.split(' ').map((p, i) => <kbd key={i} className="rounded-md border border-line-2 bg-panel px-1.5 py-1 text-text-2">{p}</kbd>)}</span>
    </div>
  ));
}

/** The shortcut sheet (Ctrl+/), the same list as Settings, About, with a search by what a key does or by the keys. */
export function ShortcutSheet() {
  const open = useApp(s => s.keys);
  const box = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState('');
  useEffect(() => { if (!open) setQuery(''); }, [open]);
  return (
    <Dialog.Root open={open} onOpenChange={o => useApp.setState({ keys: o })}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        {/* Focus goes to the search, not to Close and its tooltip; Tab moves on to the list, which scrolls with the arrow keys. */}
        <Dialog.Popup initialFocus={box} className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100vh-64px)] w-[min(460px,calc(100vw-48px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          <div className="flex items-center justify-between border-b border-line py-2 pr-2 pl-4">
            <Dialog.Title className="font-display text-[15px] font-semibold">Keyboard shortcuts</Dialog.Title>
            <Dialog.Close render={<IconButton label="Close (Esc)" />}><X size={15} /></Dialog.Close>
          </div>
          <div className="flex items-center gap-2 border-b border-line px-4 py-2">
            <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
            <input ref={box} type="search" aria-label="Search shortcuts" placeholder="Search by action or keys" value={query} spellCheck={false}
              onChange={e => setQuery(e.target.value)} className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted" />
          </div>
          <div tabIndex={0} role="region" aria-label="Shortcuts" className="overflow-y-auto py-1.5 focus-visible:-outline-offset-2"><KeyRows dense query={query} /></div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Updates() {
  const { update, note, core, whatsNew } = useApp(useShallow(s => ({ update: s.update, note: s.updateNote, core: s.core, whatsNew: s.whatsNew })));
  const state = update?.state ?? 'idle';
  const auto = core?.settings.updateCheck ?? true;
  let label = 'Not checked yet', text = auto ? 'Progravity checks at start and once a day.' : 'Progravity checks only when you choose.';
  let action = <Button onClick={() => void checkUpdate()}>Check now</Button>;
  if (state === 'current') label = 'Progravity is up to date';
  // Not disabled while checking: a disabled button would drop keyboard focus. A second check is refused.
  if (state === 'checking') label = 'Checking for updates';
  if (update?.state === 'available') {
    label = `Version ${update.version} is ready to install`;
    // Why Restart was refused (busy, no_update); a failure after the download shows as the failed state.
    text = note || 'Progravity closes, installs it and opens again. Your chats are saved first.';
    action = <Button variant="primary" onClick={() => void installUpdate()}>Restart to update</Button>;
  }
  if (update?.state === 'downloading' || state === 'ready') {
    const percent = update?.state === 'downloading' ? update.percent : 100;
    label = state === 'ready' ? 'Installing the update' : 'Downloading the update';
    text = 'Progravity restarts by itself when the update is installed.';
    action = <div role="progressbar" aria-label={label} aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100}
      className="h-1.5 w-28 overflow-hidden rounded-full bg-fill"><div className="h-full rounded-full bg-accent" style={{ width: `${percent}%` }} /></div>;
  }
  if (update?.state === 'failed') {
    // Offline and no release fail the check itself; the others fail an update that was found.
    label = ['offline', 'not_found'].includes(update.reason) ? 'Could not check for updates' : 'Update failed';
    text = updateFailure(update.reason);
    action = <Button onClick={() => void checkUpdate()}>Try again</Button>;
  }
  const notes = update?.state === 'available' ? update.notes : null;
  return (
    <>
      <Group title="Updates" note={state === 'idle' || state === 'current' ? note || undefined : undefined}>
        <Row label={label} text={text}>{action}</Row>
        {notes && <div className="px-4 py-3"><p className="mb-1 text-xs font-medium text-text-2">What's new in {update?.state === 'available' && update.version}</p><p className="text-xs leading-relaxed whitespace-pre-wrap text-muted">{notes}</p></div>}
        <Row label="Check for updates automatically" text="Progravity asks GitHub whether a newer version exists. GitHub sees your IP address, as it does for any website.">
          <Toggle label="Check for updates automatically" checked={auto} onChange={v => void setUpdateCheck(v)} />
        </Row>
      </Group>
      {whatsNew?.notes && (
        <Group title={`What's new in ${whatsNew.version}`}>
          <p className="px-4 py-3 text-sm leading-relaxed whitespace-pre-wrap text-text-2">{whatsNew.notes}</p>
        </Group>
      )}
    </>
  );
}

function About() {
  const [version, setVersion] = useState('');
  useEffect(() => { bridge.version().then(setVersion).catch(() => {}); }, []);
  return (
    <>
      <div className="mb-8 flex items-center gap-4">
        <Mark size={40} />
        <div>
          <p className="font-display text-md font-semibold">Progravity</p>
          <p className="text-xs text-muted">Version {version || 'unknown'}</p>
        </div>
      </div>
      <Updates />
      <Group title="Report a problem" note={REPORT_NOTE}>
        <div className="px-4 py-3"><ReportProblem /></div>
      </Group>
      <Group title="Keyboard">
        <KeyRows />
      </Group>
    </>
  );
}

/** What went wrong or well on this page, kept in view while the page scrolls. */
function PageNotice() {
  const here = useApp(s => s.noticeIn === 'settings' && !!s.notice);
  return here ? <div className="pointer-events-none sticky bottom-0 z-10 mx-auto max-w-[700px] px-8 pb-5 max-[559px]:px-4"><Notice /></div> : null;
}

export function SettingsPage() {
  const section = useApp(s => s.section);
  const meta = SECTIONS.find(s => s.id === section)!;
  return (
    <div data-region="settings-page" tabIndex={-1} aria-label={meta.label} role="region" className="min-h-0 flex-1 overflow-y-auto overscroll-contain outline-none">
      <div className="mx-auto max-w-[700px] px-8 pt-9 pb-14 max-[559px]:px-4 max-[559px]:pt-5">
        <header className="mb-7 border-b border-line pb-5">
          <h2 className="font-display text-[22px] font-semibold tracking-[-0.02em] text-text">{meta.label}</h2>
          <p className="mt-1 text-sm text-muted">{meta.subtitle}</p>
        </header>
        <Safe key={section} what="page">
{section === 'general' && <General />}
        {section === 'accounts' && <AccountsSettings />}
        {section === 'permissions' && <PermissionRulesSettings />}
        {section === 'instructions' && <Instructions />}
        {section === 'actions' && <ProjectActions />}
        {section === 'schedules' && <SchedulesSettings />}
        {section === 'connection' && <Connection />}
        {section === 'usage' && <Usage />}
        {section === 'storage' && <StorageSettings />}
        {section === 'privacy' && <PrivacySettings />}
        {section === 'about' && <About />}
</Safe>
      </div>
      <PageNotice />
    </div>
  );
}
