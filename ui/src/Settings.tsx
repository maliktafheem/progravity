// Settings: its own page with a section list and a search on the left, so the sidebar keeps only projects and chats.
import { lazy, Suspense, useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ArrowLeft, ChevronRight, Eye, EyeOff, Minus, Monitor, Moon, Plus, Search, Sun } from 'lucide-react';
import { AccountsSettings } from './Accounts';
import { Instructions } from './AgentFiles';
import { ProjectActions } from './Actions';
import { Notice } from './Composer';
import { PermissionRulesSettings } from './PermissionRules';
import { PrivacyFacts } from './Privacy';
import { SchedulesSettings } from './Schedules';
import { StorageSettings } from './Storage';
import { Blocks } from './Thread';
import type { AskShortcut, Block, Theme } from './tauri';
import { comboOf, connView, hasUsage, keyRowsFor, NEW_CHAT_PERMS, PERM_ICON, permTone, PERMS, resetText, settingsFor, tokenCount } from './logic';
import { bridge } from './tauri';
import { closeSettings, loadLocalBridge, openSettings, restartApp, setEnterSends, setHardwareAcceleration, setCompactAt, setCompactSnapshot, setNotebooks, setWakeChats, setGoOnAfterLimit, setOwnCopies, setLookInChats, setSuggestNotes, setLocalBridge, forgetRelayToken, setNewChatMode, setKeepAwake, setAwakeAfter, setNotifications, setSubagents, NOTIFY_DEFAULT, type NotificationChoices, setTheme, setupRelay, signInCloudflare, cancelCloudflare, showGemini, useApp, setZoom, ZOOMS, checkUpdate, installUpdate, setUpdateCheck, setCloseToTray, updateFailure, type NewChatMode } from './store';
import { Bar } from './Chrome';
import { Button, cx, FIELD, IconButton, IfDeveloper, Link, Mark, Safe, Segmented, Sheet, StatusMark, Toggle, type Segment } from './ui';
import { REPORT_NOTE, ReportProblem } from './Launch';
import { SECTIONS, SETTINGS, sectionName } from './settingsMeta';
import { Group, Line, Row } from './settingsUi';

export { Group, Line, Row, SECTIONS, SETTINGS };

const HarnessLimits = lazy(() => import('./HarnessViews').then(m => ({ default: m.HarnessLimits })));

export function SettingsNav() {
  const section = useApp(s => s.section);
  const [query, setQuery] = useState('');
  const found = settingsFor(SETTINGS, query, sectionName);
  const item = 'flex shrink-0 items-center gap-2.5 rounded-lg px-2.5 text-left text-sm transition-colors max-[559px]:justify-center';
  return (
    // Below 560 px (a small window, or 400 % zoom) the names give way to an icon rail; they stay as the
    // buttons' names for Narrator, and the page's own heading says where you are.
    <aside data-region="settings-nav" className="flex w-[264px] shrink-0 flex-col overflow-y-auto border-r border-line bg-frame px-2 pb-3 max-[719px]:w-[200px] max-[559px]:w-auto max-[559px]:px-1.5" aria-label="Settings sections">
      <Bar><button type="button" onClick={closeSettings}
        className="flex h-8 w-full items-center gap-2.5 rounded-lg px-2 text-sm font-medium text-text hover:bg-fill max-[559px]:justify-center">
        <ArrowLeft size={16} aria-hidden="true" /><span className="max-[559px]:sr-only">Back to chats</span><span className="ml-auto text-xs font-normal text-muted max-[559px]:hidden">Esc</span>
      </button></Bar>
      <h1 className="px-2.5 pt-4 pb-3 font-display text-lg font-semibold tracking-tight max-[559px]:sr-only">Settings</h1>
      <div className="mb-3 flex h-8 shrink-0 items-center gap-2 rounded-lg border border-line-2 bg-surface px-2.5 focus-within:border-control max-[559px]:hidden">
        <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
        <input type="search" value={query} onChange={e => setQuery(e.target.value)} aria-label="Find a setting" placeholder="Find a setting" spellCheck={false}
          onKeyDown={e => {
            if (e.key === 'Escape' && query) { e.preventDefault(); e.stopPropagation(); setQuery(''); }
            else if (e.key === 'Enter' && found?.[0]) { e.preventDefault(); openSettings(found[0][0], found[0][1]); }
          }}
          className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted" />
      </div>
      {/* Narrow, the search box is not there, so its results are not either. */}
      {found && (
        <nav className="flex flex-col gap-px max-[559px]:hidden" aria-label="Settings found">
          {!found.length && <p role="status" className="px-2.5 py-1.5 text-sm text-muted">No setting is called that.</p>}
          {found.map(([id, name]) => (
            <button key={id + name} type="button" onClick={() => openSettings(id, name)} className={cx(item, 'py-1.5 text-text-2 hover:bg-fill hover:text-text')}>
              <span className="min-w-0"><span className="block text-text">{name}</span><span className="block text-xs text-muted">{sectionName(id)}</span></span>
            </button>
          ))}
        </nav>
      )}
      <nav className={cx('flex flex-col gap-px max-[559px]:mt-3', found && 'min-[560px]:hidden')} aria-label="Settings">
        {SECTIONS.map(({ id, label, icon: Icon }) => (
          <button key={id} type="button" onClick={() => openSettings(id)} aria-current={section === id ? 'page' : undefined}
            className={cx(item, 'h-8', section === id ? 'bg-nav font-medium text-text' : 'text-text-2 hover:bg-fill hover:text-text')}>
            <Icon size={16} aria-hidden="true" /><span className="min-w-0 truncate max-[559px]:sr-only">{label}</span>
          </button>
        ))}
      </nav>
    </aside>
  );
}

/** A switch with its row. */
function Switch({ label, text, on, set }: { label: string; text?: ReactNode; on: boolean; set: (on: boolean) => void }) {
  return <Row label={label} text={text}><Toggle label={label} checked={on} onChange={set} /></Row>;
}

function General() {
  const { theme, enterSends, newChatMode, zoom, core } = useApp(useShallow(s => ({ theme: s.theme, enterSends: s.enterSends, newChatMode: s.newChatMode, zoom: s.zoom, core: s.core })));
  const modeItems = [{ value: 'last' as NewChatMode, label: 'Last used' },
    ...NEW_CHAT_PERMS.map(p => { const I = PERM_ICON[p]; return { value: p as NewChatMode, label: PERMS[p].label, icon: <I size={14} className={permTone(p)} /> }; })];
  const at = ZOOMS.indexOf(zoom);
  return (
    <>
      <Group title="Appearance">
        <Row label="Theme" text="System follows Windows.">
          <Segmented<Theme> label="Theme" value={theme} onChange={setTheme} items={[
            { value: 'system', label: 'System', icon: <Monitor size={14} /> },
            { value: 'light', label: 'Light', icon: <Sun size={14} /> },
            { value: 'dark', label: 'Dark', icon: <Moon size={14} /> },
          ]} />
        </Row>
        <Row label="Text size" text="Ctrl + and Ctrl − change it anywhere in the app. Ctrl 0 goes back to 100%.">
          <span role="group" aria-label="Text size" className="flex items-center gap-1">
            <IconButton label="Smaller text" disabled={at <= 0} onClick={() => setZoom(ZOOMS[at - 1])}><Minus size={15} aria-hidden="true" /></IconButton>
            <span role="status" className="w-12 text-center text-sm font-medium tabular-nums">{Math.round(zoom * 100)}%</span>
            <IconButton label="Larger text" disabled={at >= ZOOMS.length - 1} onClick={() => setZoom(ZOOMS[at + 1])}><Plus size={15} aria-hidden="true" /></IconButton>
          </span>
        </Row>
      </Group>
      <Group title="Writing to Gemini">
        <Switch label="Enter sends the message" text={enterSends ? 'Shift+Enter starts a new line.' : 'Ctrl+Enter sends. Enter starts a new line.'} on={enterSends} set={setEnterSends} />
        <Row label="Mode for new chats" text={newChatMode === 'last' ? 'The one you used last. Auto and Full access do not count, because you choose those chat by chat.' : 'Every new chat starts in this one. You can change it in each chat.'}>
          <Segmented<NewChatMode> label="Mode for new chats" value={newChatMode} onChange={setNewChatMode} items={modeItems} />
        </Row>
      </Group>
      {core && <>
        <Notifications />
        <OnItsOwn />
        <ChatMemory />
        <Group title="Your Gemini history" note="Every chat here is also a chat in Gemini. Work, school and under-18 accounts have no notebooks, so theirs stay in the normal history.">
          <Switch label="Keep chats in Gemini notebooks" on={core.settings.notebooks ?? true} set={v => void setNotebooks(v)}
            text={core.settings.notebooks ?? true ? 'Each project gets a notebook named “Progravity:” and the project. Deleting that notebook in Gemini also deletes its chats there.' : 'New chats go into the normal history. Chats already in a notebook stay there.'} />
        </Group>
        <ThisComputer />
      </>}
    </>
  );
}

const REPLIES: Segment<NotificationChoices['replies']>[] = [
  { value: 'never', label: 'Never' }, { value: 'background', label: 'In the background' }, { value: 'always', label: 'Always' },
];

function Notifications() {
  const n = useApp(s => s.core!.settings.notifications) ?? NOTIFY_DEFAULT;
  return (
    <Group title="Notifications" note={n.preview ? 'Click a Windows notification to open its chat.' : "A Windows notification shows only the chat's title. Click it to open the chat."}>
      <Row label="When a reply ends" text={n.replies === 'always' ? 'Also while Progravity is open on another chat.' : n.replies === 'background' ? 'Only while Progravity is minimized, hidden or behind other windows.' : 'The sidebar still marks the chat.'}>
        <Segmented label="When a reply ends" value={n.replies} items={REPLIES} onChange={v => void setNotifications({ replies: v })} />
      </Row>
      <Switch label="When Gemini asks for permission" text="While Progravity is in the background." on={n.approvals} set={v => void setNotifications({ approvals: v })} />
      <Switch label="When Gemini has a question" text="Also when a plan or a step waits for you, while Progravity is in the background." on={n.questions} set={v => void setNotifications({ questions: v })} />
      <Switch label="Show how the answer starts" text="In the notification when a reply ends. Windows can show it on the lock screen too." on={!!n.preview} set={v => void setNotifications({ preview: v })} />
    </Group>
  );
}

/** The choices for subagents at once (up to `api::MAX_SUBAGENTS`), with a number the settings file has and no button. */
export function subagentChoices(now: number) {
  const values = [1, 2, 3, 5, 8, 15];
  if (!values.includes(now)) values.push(now);
  return values.sort((a, b) => a - b).map(v => ({ value: String(v), label: String(v) }));
}

/** Whether work that ends may start a reply (chat/wake.rs), and how many subagents work at once. */
function OnItsOwn() {
  const { core, note } = useApp(useShallow(s => ({ core: s.core!, note: s.subagentNote })));
  const wakes = core.settings.wakeChats ?? true, awake = core.settings.keepAwake ?? true, after = core.settings.awakeAfter;
  const items = [{ value: '0', label: 'No' }, { value: '15', label: '15 min' }, { value: '60', label: '1 hour' }, { value: 'end', label: 'Until it ends' }];
  // A time that the settings file has and no button.
  if (after != null && !items.some(i => i.value === String(after))) items.splice(-1, 0, { value: String(after), label: `${after} min` });
  return (
    <Group title="While Gemini works">
      <Switch label="Continue by itself" on={wakes} set={v => void setWakeChats(v)}
        text={wakes ? 'When a build or test it left running ends, or a log shows the line it waits for, Gemini reads the result and goes on. After 5 such replies in a row it waits for you. It also continues an unfinished plan when the last reply made new progress, and a reply that Gemini broke off, up to 3 times in a row.' : 'A result waits and goes with your next message. Unfinished plans and replies that broke off wait for you.'} />
      <Switch label="Keep the computer awake" text="Windows does not go to sleep during a reply. The screen can still turn off, and closing the lid still lets it sleep." on={awake} set={v => void setKeepAwake(v)} />
      <Row label="Also after a reply" text={awake ? 'While a build, a test or the checks of a pull request still run. A server that only stays up does not count.' : 'Works only with “Keep the computer awake” on.'}>
        <Segmented label="Also after a reply" value={after == null ? 'end' : String(after)} items={items} onChange={v => void setAwakeAfter(v === 'end' ? null : Number(v))} />
      </Row>
      {core.subagentsAvailable && (
        <Row label="Subagents at once" text="More at once is faster and uses your Gemini limit faster too. Your own messages always go first.">
          <Segmented label="Subagents at once" value={String(core.settings.subagents ?? 1)} onChange={v => void setSubagents(Number(v))}
            items={subagentChoices(core.settings.subagents ?? 1)} />
        </Row>
      )}
      {core.subagentsAvailable && (
        <Switch label="Own copies for subagents" on={core.settings.ownCopies ?? true} set={v => void setOwnCopies(v)}
          text="When several of them change files at the same time, each works in a copy of the project. Their changes come back when they are done, and Undo works as before. Needs Git in the project." />
      )}
      {note && <p role="status" className="px-4 py-3 text-sm text-text-2">{note}</p>}
    </Group>
  );
}

/** Cloudflare's token form, pre-filled (developers.cloudflare.com, "account-owned token template", user token format). */
const TOKEN_FORM = 'https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys='
  + encodeURIComponent(JSON.stringify([{ key: 'workers_scripts', type: 'edit' }, { key: 'account_settings', type: 'read' }]))
  + '&accountId=%2A&zoneId=all&name=Progravity';

const COMPACT_AT = [200_000, 400_000, 600_000, 900_000];
/** When a chat's Gemini conversation is handed over to a fresh one (chat/handoff.rs). */
function ChatMemory() {
  const { compactAt, compactSnapshot, lookInChats, suggestNotes } = useApp(s => s.core!.settings);
  const at = compactAt === undefined ? 900_000 : compactAt;
  const values = at == null || COMPACT_AT.includes(at) ? COMPACT_AT : [...COMPACT_AT, at].sort((a, b) => a - b);
  const items = [{ value: 'off', label: 'Never' }, ...values.map(n => ({ value: String(n), label: tokenCount(n) }))];
  return (
    <Group title="Chat memory" note="A long chat can go on in a fresh Gemini conversation that starts with a summary of it. Shorter ones answer faster. You can also do it yourself from the ring in the message box.">
      <Row label="Shorten a chat at" text={at == null ? 'A chat stays in one conversation until it is full. Gemini may then lose its earliest messages.' : `The next message after about ${tokenCount(at)} tokens starts the fresh conversation.`}>
        <Segmented label="Shorten a chat at" value={at == null ? 'off' : String(at)} items={items} onChange={v => void setCompactAt(v === 'off' ? null : Number(v))} />
      </Row>
      <Switch label="Let Gemini write notes first" on={compactSnapshot ?? true} set={v => void setCompactSnapshot(v)}
        text="It writes down the goal, decisions, files and next steps for itself. This takes a minute or two and counts toward your usage." />
      <Switch label="Look in other chats" on={lookInChats ?? true} set={v => void setLookInChats(v)}
        text="When you refer to something from another chat of the same project, Gemini can search them and read one. What it reads goes to Google like the rest of the chat." />
      <Switch label="Offer notes to remember" on={suggestNotes ?? true} set={v => void setSuggestNotes(v)}
        text="When you correct Gemini, it can offer a note for later chats under its reply. Nothing is saved until you press Keep." />
    </Group>
  );
}

/** The message box over other programs, and the combination that opens it. The core refuses one that takes a shortcut
 *  from Windows or from most programs, or that another program has (ask.rs). */
function AskAnywhere() {
  const [now, setNow] = useState<AskShortcut | null>(null);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { bridge.invoke('ask_shortcut_get').then(setNow, () => {}); }, []);
  const save = async (on: boolean, shortcut: string) => {
    try { setNow(await bridge.invoke('ask_shortcut_set', { on, shortcut })); setError(''); setAsking(false); }
    catch (e) { setError(String(e)); }
  };
  const problem = error || now?.problem;
  return (
    <>
      <Switch label="Ask from anywhere" on={now?.on ?? true} set={v => void save(v, now?.shortcut ?? 'Alt+Shift+Space')}
        text="A shortcut opens a small message box over any program and starts a new chat from it, while Progravity runs." />
      <Row label="Shortcut for it" text={problem ? <span role="alert" className="text-bad">{problem}</span> : asking ? 'Press the new combination, such as Ctrl+Alt+G. Esc keeps the old one.' : 'While Progravity runs, other programs do not get this combination.'}>
        <Button aria-label={asking ? 'Press the new combination' : `Change the shortcut, now ${now?.shortcut ?? ''}`} disabled={!now?.on} aria-pressed={asking}
          onClick={() => { setAsking(a => !a); setError(''); }} onBlur={() => setAsking(false)}
          onKeyDown={e => {
            if (!asking || e.key === 'Tab') return;
            e.preventDefault(); e.stopPropagation();
            if (e.key === 'Escape') { setAsking(false); setError(''); return; }
            const combo = comboOf(e);
            if (combo) void save(true, combo);
          }}>
          {asking ? 'Press a combination' : now?.shortcut ?? ''}
        </Button>
      </Row>
    </>
  );
}

function ThisComputer() {
  const { core, note } = useApp(useShallow(s => ({ core: s.core!, note: s.restartNote })));
  const gpu = core.settings.hardwareAcceleration, pending = gpu !== core.gpuNow, tray = core.settings.closeToTray ?? true;
  return (
    <Group title="This computer">
      <Switch label="Keep running when the window is closed" on={tray} set={v => void setCloseToTray(v)}
        text={tray ? 'Replies, commands and the connection go on. Quit from the icon in the taskbar corner.' : 'Closing the window quits Progravity.'} />
      <AskAnywhere />
      <Switch label="Hardware acceleration" text="Draws the app with the graphics card. It can feel smoother, and uses about 190 MB more memory." on={gpu} set={v => void setHardwareAcceleration(v)} />
      {(pending || note) && (
        <div className="flex items-center gap-4 px-4 py-3">
          <p role="status" className="min-w-0 flex-1 text-sm text-text-2">{note || `${gpu ? 'Turns on' : 'Turns off'} when the app restarts.`}</p>
          {pending && <Button onClick={() => void restartApp()}>Restart now</Button>}
        </div>
      )}
    </Group>
  );
}

/** Both ways to the user's Cloudflare account: a sign-in in their browser, where this version has it, and a token.
 *  In Settings, Connection and the first run's step 2. */
export function RelaySteps({ again }: { again?: boolean }) {
  const { signIn, busy, signing } = useApp(useShallow(s => ({ signIn: s.signIn, busy: s.relayBusy, signing: s.relaySigning })));
  if (!signIn) return <TokenSteps again={again} />;
  return (
    <div className="mt-3">
      <p>Your browser opens Cloudflare. Sign in there, choose your account and allow Progravity to set up its relays. It does so once and keeps no access.</p>
      <p className="mt-2">No account yet? <Link href="https://dash.cloudflare.com/sign-up" className="text-accent underline underline-offset-2">Make a free one</Link> first, and open <b className="font-medium text-text">Workers &amp; Pages</b> in its dashboard once; any name works if it asks for one.</p>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button variant="primary" disabled={busy} onClick={() => void signInCloudflare()}>Sign in with Cloudflare</Button>
        {signing && <Button variant="ghost" onClick={cancelCloudflare}>Cancel</Button>}
      </div>
      <details className="group mt-3">
        <summary className="flex w-fit list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
          <ChevronRight size={14} className="text-muted transition-transform group-open:rotate-90" />Use a token instead
        </summary>
        <p className="mt-2">With a token kept here, updates of the relay install by themselves.</p>
        <TokenSteps again={again} />
      </details>
    </div>
  );
}

/** How to get a Cloudflare token, and the field to paste it. */
function TokenSteps({ again }: { again?: boolean }) {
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
      <ol className="mt-3 flex flex-col gap-3">
        {[
          <>No Cloudflare account yet? <Link href="https://dash.cloudflare.com/sign-up" className="text-accent underline underline-offset-2">Make a free one</Link>. Then open <b className="font-medium text-text">Workers &amp; Pages</b> in its dashboard once; any name works if it asks for one.</>,
          <>Open <Link href={TOKEN_FORM} className="text-accent underline underline-offset-2">Cloudflare's token form</Link>. It is filled in with the only two permissions Progravity needs (Workers Scripts, Edit; Account Settings, Read). Leave <b className="font-medium text-text">TTL</b> empty so the token never expires, then choose <b className="font-medium text-text">Continue to summary</b> and <b className="font-medium text-text">Create Token</b>.</>,
          <>Paste the token here and choose <b className="font-medium text-text">{again ? 'Set up again' : 'Set up'}</b>. It stays encrypted on this computer and is used only to update Progravity's own relays.</>,
        ].map((step, i) => (
          <li key={i} className="flex gap-2.5">
            <span aria-hidden="true" className="mt-px flex size-5 shrink-0 items-center justify-center rounded-full bg-fill text-xs font-semibold text-text-2 tabular-nums">{i + 1}</span>
            <span className="min-w-0">{step}</span>
          </li>
        ))}
      </ol>
      <form onSubmit={submit} className="mt-3.5 flex gap-2">
        <label htmlFor="relay-token" className="sr-only">Cloudflare API token</label>
        <span className="relative flex min-w-0 flex-1">
          <input id="relay-token" type={shown ? 'text' : 'password'} autoComplete="off" spellCheck={false} value={token} onChange={e => setToken(e.target.value)}
            placeholder="Cloudflare API token"
            className={cx(FIELD, 'min-w-0 flex-1 pr-9 font-mono text-[12.5px] placeholder:font-sans placeholder:text-sm')} />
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
    <Group title="Stable address" note="Your own free Cloudflare relay. With it, Gemini reaches this app at the same address on every start.">
      <div className="px-4 py-3.5 text-sm text-text-2">
        <p className="flex items-start gap-2.5 text-text">
          <StatusMark status={host ? 'ok' : 'hold'} className="mt-px" />
          <span className="min-w-0 [overflow-wrap:anywhere]">{host ? <>On, at <span className="font-mono text-[12.5px]">{host}</span></> : 'Off. Gemini gets a new address on every start, so connecting takes a minute or two.'}</span>
        </p>
        <div className="pl-[26px]">
          {host && (tokenKept ? (
            <p className="mt-1 text-muted">
              Updates of the relay install by themselves with the Cloudflare token kept here.{' '}
              <button type="button" disabled={busy} onClick={() => void forgetRelayToken()} className="rounded-md text-text-2 underline underline-offset-2 hover:text-text disabled:opacity-50">Forget the token</button>
            </p>
          ) : <p className="mt-1 text-muted">No Cloudflare token is kept here, so an update of the relay needs you to set it up again.</p>)}
          {/* Once it is on, the steps are only needed to set it up again (for example on another Cloudflare account). */}
          {host ? (
            <details className="group mt-2">
              <summary className="flex w-fit list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
                <ChevronRight size={14} className="text-muted transition-transform group-open:rotate-90" />
                {relayNotice === 'rename' ? 'Finish the rename: set it up again'
                  : relayNotice === 'update' ? 'The relay has an update: set it up again' : 'Set it up again'}
              </summary>
              {steps}
            </details>
          ) : steps}
          {status && <p role="status" className="mt-2 text-text-2">{status}</p>}
        </div>
      </div>
    </Group>
  );
}

function LocalBridgeSection() {
  const status = useApp(s => s.bridgeStatus);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { void loadLocalBridge(); }, []);
  const update = async (enabled: boolean, allowFullAccess?: boolean) => {
    if (busy) return;
    setBusy(true);
    setError('');
    const err = await setLocalBridge(enabled, allowFullAccess);
    setBusy(false);
    if (err) setError(err);
  };
  return (
    <Group title="Other programs on this computer"
      note="The command-line tool progravity-cli and other coding agents can work through Progravity. Only your Windows account can connect, and only to projects you added here. Your Google sign-in never leaves the app.">
      <Switch label="Let other programs connect" on={status?.enabled ?? false} set={v => void update(v)}
        text={status?.running ? `On for your Windows account. ${status.connected_clients === 1 ? '1 program is' : `${status.connected_clients} programs are`} connected.` : 'Off. The command line, MCP, ACP and the terminal view need it.'} />
      {status?.enabled && <>
        <Switch label="Allow Full access for them" on={status.allow_full_access} set={v => void update(true, v)} text="Off, they can go up to Auto." />
        <div className="px-4 py-3 text-sm text-muted">
          <p>Start it with one of these. The pipe is <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{status.pipe_name}</span>.</p>
          <ul className="mt-1.5 flex flex-col gap-0.5 font-mono text-[12.5px] text-text-2 [overflow-wrap:anywhere]">
            <li>progravity-cli exec --project &lt;id&gt; --json &quot;…&quot;</li><li>progravity-cli mcp</li><li>progravity-cli acp</li><li>progravity-cli tui</li>
          </ul>
        </div>
      </>}
      {error && <Line bad>{error}</Line>}
    </Group>
  );
}

const CONN_MARK = { ok: 'ok', busy: 'work', you: 'you', bad: 'bad' } as const;

function Connection() {
  const conn = useApp(s => s.conn);
  const cv = connView(conn || '');
  // The core's own words, when the heading says less than they do.
  const detail = conn && conn !== 'connected' && conn !== cv.text ? conn.charAt(0).toUpperCase() + conn.slice(1) : null;
  return (
    <>
      <Group title="Gemini" note="Gemini runs in a hidden window of this app, signed in with your Google account. The sign-in stays in that window.">
        <div className="flex flex-wrap items-center gap-x-6 gap-y-2.5 px-4 py-3.5 text-sm">
          <span role="status" className="flex min-w-0 flex-[1_1_260px] items-start gap-2.5">
            <StatusMark status={CONN_MARK[cv.state]} className="mt-px" />
            <span className="min-w-0"><span className="block font-medium">{cv.text}</span>
              <span className="block text-muted [overflow-wrap:anywhere]">{conn === 'connected' ? 'Gemini can use the tools of this app.' : detail}</span></span>
          </span>
          <Button onClick={showGemini}>{cv.action === 'Open Settings' ? 'Show the Gemini window' : cv.action ?? 'Show the Gemini window'}</Button>
        </div>
      </Group>
      <RelayForm />
      <LocalBridgeSection />
    </>
  );
}

function Meter({ label, used, reset }: { label: string; used: number; reset: string | null }) {
  const high = used >= 80;
  return (
    <div className="px-4 py-3.5 text-sm">
      <div className="flex items-baseline justify-between gap-4">
        <span className="font-medium">{label}</span>
        <span className={cx('tabular-nums', high ? 'font-medium text-text' : 'text-text-2')}>{used}% used</span>
      </div>
      <div role="progressbar" aria-label={label} aria-valuenow={Math.min(100, used)} aria-valuemin={0} aria-valuemax={100} className="mt-2 h-1.5 overflow-hidden rounded-full bg-nav">
        <div className={cx('h-full rounded-full', used >= 100 ? 'bg-bad' : 'bg-text-2')} style={{ width: `${Math.min(100, used)}%` }} />
      </div>
      {reset && <p className="mt-2 text-muted">{reset}</p>}
    </div>
  );
}

function AccountsAndUsage() {
  const { usage, afterReset } = useApp(useShallow(s => ({ usage: s.usage, afterReset: s.core?.settings.goOnAfterLimit ?? true })));
  return (
    <AccountsSettings usage={
      <Group title="Usage" note="How much of Gemini's limits the account in use has taken. Read from Gemini after each reply.">
        {hasUsage(usage) ? (
          <>
            <Meter label="Now" used={usage.current.used} reset={resetText(usage.current.resets)} />
            {usage.weekly && usage.weekly.used >= 0 && <Meter label="This week" used={usage.weekly.used} reset={resetText(usage.weekly.resets)} />}
            {usage.stale && <Line>These numbers are older: Gemini's limits could not be read after the last reply.</Line>}
          </>
        ) : <Line>{usage?.stale ? "Gemini's limits could not be read after the last reply." : "This shows after Gemini's first reply."}</Line>}
      </Group>
    } after={
      <Switch label="Continue by itself after the reset" on={afterReset} set={v => void setGoOnAfterLimit(v)}
        text={afterReset ? 'Gemini goes on with a reply the limit cut off once the limit has reset, while Progravity is open. After 3 times in a row it waits for you.' : 'The reply waits until you press Continue. Messages in the queue still go out after the reset.'} />
    } />
  );
}

// What each key does, in groups. Ctrl+/ shows them.
const KEYS: [string, string, string][] = [
  ['Ctrl N', 'New chat', 'Chats'], ['Ctrl K', 'Search chats, files, settings and actions', 'Chats'], ['Ctrl Tab', 'Next chat (Shift for the previous one)', 'Chats'],
  ['Ctrl 1–9', 'Go to chat 1 to 9', 'Chats'], ['Ctrl Alt A', 'Go to the next chat that waits for you', 'Chats'], ['F2', 'Rename a chat, in the sidebar', 'Chats'],
  ['Ctrl Click', 'Select several chats in the sidebar (Shift Click for a run)', 'Chats'], ['Ctrl Z', 'Undo the last archive, or a message taken out of the queue', 'Chats'],
  ['Ctrl Enter', 'Send (Enter too, unless turned off in General)', 'Message box'], ['Shift Enter', 'New line', 'Message box'], ['↑', 'Your last message again, in an empty message box', 'Message box'],
  ['@', 'Mention a file', 'Message box'], ['/', 'Use a command, at the start of a message', 'Message box'], ['!', 'Run a shell command yourself, at the start of a message', 'Message box'],
  ['Ctrl Shift M', 'What Gemini may do (the mode)', 'Message box'], ['Ctrl Shift I', 'Model and thinking', 'Message box'], ['1–9', 'Pick a row in an open mode or model menu', 'Message box'],
  ['Enter', 'Tell Gemini now, in the middle of its reply', 'While Gemini works'], ['Tab', 'Send when this reply ends', 'While Gemini works'],
  ['Alt ↑', 'Move a waiting message up', 'While Gemini works'], ['Alt ↓', 'Move a waiting message down', 'While Gemini works'],
  ['Ctrl Enter', 'Allow what Gemini asks for, with an empty message box', 'While Gemini works'], ['Esc', 'Deny what Gemini asks for, with an empty message box', 'While Gemini works'],
  ['Ctrl F', 'Find in this chat', 'In a chat'], ['Ctrl O', 'Show or hide the steps of all replies', 'In a chat'], ['Esc Esc', 'Go back to an earlier point', 'In a chat'],
  ['Ctrl `', 'Show or hide the terminal', 'Window'], ['Ctrl B', 'Show or hide the sidebar', 'Window'], ['F6', 'Move between sidebar, chat, message box and panel (Shift for back)', 'Window'],
  ['Ctrl =', 'Larger text', 'Window'], ['Ctrl −', 'Smaller text', 'Window'], ['Ctrl 0', 'Text at 100%', 'Window'],
  ['Ctrl ,', 'Settings', 'Window'], ['Esc', 'Close Settings', 'Window'], ['Ctrl /', 'This list of shortcuts', 'Window'],
];

function KeyRows({ query }: { query: string }) {
  const rows = keyRowsFor(KEYS, query);
  if (!rows.length) return <p role="status" className="px-4 py-3 text-sm text-muted">No shortcut matches "{query.trim()}".</p>;
  return rows.map(([k, what, group], i) => (
    <div key={k + what}>
      {group !== rows[i - 1]?.[2] && <h3 className={cx('px-4 pb-1 text-sm font-semibold', i ? 'pt-4' : 'pt-1.5')}>{group}</h3>}
      <div className="flex items-center justify-between gap-6 px-4 py-1.5 text-sm">
        <span className="text-text-2">{what}</span>
        <span className="flex shrink-0 gap-1">{k.split(' ').map((p, j) => <kbd key={j} className="min-w-6 text-center text-text-2">{p}</kbd>)}</span>
      </div>
    </div>
  ));
}

/** The shortcut sheet (Ctrl+/ and Settings, About), with a search by what a key does or by the keys. */
export function ShortcutSheet() {
  const open = useApp(s => s.keys);
  const box = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState('');
  useEffect(() => { if (!open) setQuery(''); }, [open]);
  return (
    // Focus goes to the search, not to Close and its tooltip; Tab moves on to the list, which scrolls with the arrow keys.
    <Sheet open={open} onClose={() => useApp.setState({ keys: false })} initialFocus={box} still title="Keyboard shortcuts" className="h-[min(640px,calc(100vh-48px))] w-[min(520px,calc(100vw-32px))]">
      <div className="mx-5 mb-3 flex h-8 shrink-0 items-center gap-2 rounded-lg border border-line-2 bg-surface px-2.5 focus-within:border-control">
        <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
        <input ref={box} type="search" aria-label="Search shortcuts" placeholder="Search by action or keys" value={query} spellCheck={false}
          onChange={e => setQuery(e.target.value)} className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted" />
      </div>
      <div tabIndex={0} role="region" aria-label="Shortcuts" className="quiet-scroll min-h-0 flex-1 overflow-y-auto border-t border-line px-1 py-2 focus-visible:-outline-offset-2"><KeyRows query={query} /></div>
    </Sheet>
  );
}

function Updates() {
  const { update, note, core, whatsNew } = useApp(useShallow(s => ({ update: s.update, note: s.updateNote, core: s.core, whatsNew: s.whatsNew })));
  const state = update?.state ?? 'idle';
  const auto = core?.settings.updateCheck ?? true;
  let label = 'Not checked yet', text = auto ? 'Progravity checks at start and every 15 minutes while it runs.' : 'Progravity checks only when you choose.';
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
      className="h-1.5 w-28 overflow-hidden rounded-full bg-nav"><div className="h-full rounded-full bg-work" style={{ width: `${percent}%` }} /></div>;
  }
  if (update?.state === 'failed') {
    // Offline and no release fail the check itself; the others fail an update that was found.
    label = ['offline', 'check_timeout', 'not_found'].includes(update.reason) ? 'Could not check for updates' : 'Update failed';
    text = updateFailure(update.reason);
    action = <Button onClick={() => void checkUpdate()}>Try again</Button>;
  }
  const notes = update?.state === 'available' ? update.notes : null;
  return (
    <>
      <Group title="Updates" note={state === 'idle' || state === 'current' ? note || undefined : undefined}>
        <Row label={label} text={text}>{action}</Row>
        {notes && <div className="px-4 py-3.5 text-sm"><p className="font-medium">What's new in {update?.state === 'available' && update.version}</p><ReleaseNotes text={notes} /></div>}
        <Row label="Check for updates automatically" text="Progravity asks GitHub whether a newer version exists. GitHub sees your IP address, as it does for any website.">
          <Toggle label="Check for updates automatically" checked={auto} onChange={v => void setUpdateCheck(v)} />
        </Row>
      </Group>
      {whatsNew?.notes && (
        <Group title={`What's new in ${whatsNew.version}`}>
          <div className="px-4 py-3.5"><ReleaseNotes text={whatsNew.notes} /></div>
        </Group>
      )}
    </>
  );
}

/** Release notes are Markdown, so they are shown as replies are. */
function ReleaseNotes({ text }: { text: string }) {
  const [blocks, setBlocks] = useState<Block[]>([]);
  useEffect(() => {
    let current = true;
    bridge.invoke('update_notes', { text }).then(b => { if (current) setBlocks(b); }, () => {});
    return () => { current = false; };
  }, [text]);
  return <div data-release-notes className="mt-1 max-w-[68ch] text-text-2"><Blocks blocks={blocks} /></div>;
}

function About() {
  const [version, setVersion] = useState('');
  useEffect(() => { bridge.version().then(setVersion).catch(() => {}); }, []);
  return (
    <>
      <div className="mb-9 flex items-center gap-4 px-0.5">
        <Mark size={48} />
        <div>
          <p className="font-display text-md font-semibold">Progravity</p>
          <p className="text-sm text-muted">Version {version || 'unknown'}</p>
        </div>
      </div>
      <Updates />
      <Group title="Help">
        <Row label="Keyboard shortcuts" text="Every key the app knows. Ctrl / shows them anywhere."><Button onClick={() => useApp.setState({ keys: true })}>Show them</Button></Row>
        <div data-setting="Report a problem" className="px-4 py-3.5 text-sm">
          <p className="font-medium">Report a problem</p>
          <p className="mt-0.5 mb-3 text-muted">{REPORT_NOTE}</p>
          <ReportProblem />
        </div>
      </Group>
    </>
  );
}

/** What went wrong or well on this page, kept in view while the page scrolls. */
function PageNotice() {
  const here = useApp(s => s.noticeIn === 'settings' && !!s.notice);
  return here ? <div className="pointer-events-none sticky bottom-0 z-10 mx-auto max-w-[724px] px-8 pb-5 max-[559px]:px-4"><Notice alone /></div> : null;
}

export function SettingsPage() {
  const { section, at } = useApp(useShallow(s => ({ section: s.section, at: s.settingAt })));
  const meta = SECTIONS.find(s => s.id === section)!;
  const page = useRef<HTMLDivElement>(null);
  // A setting chosen by name (the search, the palette, a link): in view, marked for a moment, its control focused.
  useEffect(() => {
    if (!at) return;
    const found = [...page.current!.querySelectorAll<HTMLElement>('[data-setting]')].findLast(e => e.dataset.setting === at.name);
    if (!found) return;
    found.scrollIntoView({ block: 'center' });
    found.querySelector<HTMLElement>('button, input, textarea, [role="switch"], [role="radio"][tabindex="0"]')?.focus({ preventScroll: true });
    found.dataset.found = '';
    const id = setTimeout(() => { delete found.dataset.found; }, 1600);
    return () => { clearTimeout(id); delete found.dataset.found; };
  }, [at]);
  return (
    <div ref={page} data-region="settings-page" tabIndex={-1} aria-label={meta.label} role="region" className="min-h-0 flex-1 overflow-y-auto overscroll-contain outline-none">
      <div className="mx-auto max-w-[724px] px-8 pt-8 pb-14 max-[559px]:px-4 max-[559px]:pt-5">
        <header className="mb-8 px-0.5">
          <h2 className="font-display text-lg font-semibold tracking-[-0.015em]">{meta.label}</h2>
          <p className="mt-0.5 max-w-[80ch] text-base text-muted">{meta.subtitle}</p>
        </header>
        <Safe key={section} what="page">
          {section === 'general' && <General />}
          {section === 'accounts' && <><AccountsAndUsage /><IfDeveloper><Suspense fallback={null}><HarnessLimits /></Suspense></IfDeveloper></>}
          {section === 'permissions' && <PermissionRulesSettings />}
          {section === 'instructions' && <Instructions />}
          {section === 'actions' && <ProjectActions />}
          {section === 'schedules' && <SchedulesSettings />}
          {section === 'connection' && <Connection />}
          {section === 'storage' && <><StorageSettings /><PrivacyFacts /></>}
          {section === 'about' && <About />}
        </Safe>
      </div>
      <PageNotice />
    </div>
  );
}
