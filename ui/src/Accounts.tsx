// Google accounts: the switcher at the foot of the sidebar, Settings → Accounts, and the
// card that offers another account when Gemini's usage limit is reached during a reply.
// Names and emails come from Gemini's own page and are shown only here, on this computer.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Check, Settings2, UserPlus } from 'lucide-react';
import type { Account, LimitOffer } from './tauri';
import { addAccount, answerLimit, openSettings, removeAccount, setAutoSwitchAccount, switchAccount, useApp } from './store';
import { Group, Row } from './settingsUi';
import { hasUsage, resetText } from './logic';
import { Button, cx, StatusMark, Tip, Toggle, Trouble } from './ui';

export const accountName = (a: Pick<Account, 'googleName' | 'label'>) => a.googleName || a.label;
const used = (a: Account) => (typeof a.usage?.current?.used === 'number' ? a.usage.current.used : null);

function Avatar({ a, active }: { a: Account; active?: boolean }) {
  return (
    <span aria-hidden="true" className={cx('flex size-7 shrink-0 items-center justify-center rounded-full text-xs font-semibold',
      active ? 'bg-nav text-text' : 'text-text-2 ring-1 ring-line-2')}>
      {accountName(a).match(/[\p{L}\p{N}]/u)?.[0].toUpperCase() ?? '?'}
    </span>
  );
}

/** What a row says under the name: the email, or why the account cannot take work yet. */
function accountLine(a: Account) {
  if (!a.googleEmail) return 'Not signed in yet';
  return a.linked ? a.googleEmail : `${a.googleEmail}, tools link on first use`;
}

/** Gemini's usage limits as its own usage page shows them, in words. */
function useUsage() {
  const usage = useApp(s => s.usage);
  if (!hasUsage(usage)) return usage?.stale ? { pct: null, line: 'Its usage limits could not be read', short: '' } : null;
  const week = usage.weekly && usage.weekly.used >= 0 ? usage.weekly.used : null;
  const line = [`${usage.current.used}% of the current limit used`, resetText(usage.current.resets), week != null && `This week ${week}%`].filter(Boolean).join('. ');
  return { pct: Math.min(100, usage.current.used), line: usage.stale ? `${line}. Not updated after the last reply` : line, short: `${usage.current.used}% used` };
}

/** The account in use and how much of its limit is used, at the foot of the sidebar; its menu switches, adds
 *  and manages accounts. `connected`: the connection's words while it is fine (a problem gets its own line above). */
export function AccountMenu({ connected }: { connected?: string }) {
  const { accounts, busy, running } = useApp(useShallow(s => ({ accounts: s.accounts, busy: s.accountBusy, running: s.running != null })));
  const usage = useUsage();
  const active = accounts?.accounts.find(a => a.id === accounts.activeId);
  if (!accounts || !active) return null;
  const locked = running || !!busy;
  const high = (usage?.pct ?? 0) >= 80;
  return (
    <Menu.Root>
      <Tip label={usage ? `Gemini usage: ${usage.line}` : 'Google account'}><Menu.Trigger aria-label={`Google account: ${accountName(active)}${usage ? `, ${usage.line}` : ''}${connected ? `. ${connected}` : ''}`}
        className="flex h-11 items-center gap-2.5 rounded-lg px-2 text-left text-sm text-text transition-colors hover:bg-fill data-popup-open:bg-nav">
        <Avatar a={active} active />
        <span className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="flex items-baseline gap-2">
            <span className="min-w-0 flex-1 truncate">{accountName(active)}</span>
            {busy ? <StatusMark status="work" className="self-center" /> : usage?.short && <span className={cx('shrink-0 text-xs tabular-nums', high ? 'font-semibold text-text' : 'text-muted')}>{usage.short}</span>}
          </span>
          {usage?.pct != null && <span data-meter className="h-[3px] overflow-hidden rounded-full bg-nav" aria-hidden="true"><span data-meter-fill className={cx('block h-full rounded-full', high ? 'bg-text' : 'bg-muted')} style={{ width: `${usage.pct}%` }} /></span>}
        </span>
      </Menu.Trigger></Tip>
      <Menu.Portal>
        <Menu.Positioner side="top" align="start" sideOffset={6} className="z-50 outline-none">
          <Menu.Popup aria-label="Google accounts" className="pop w-[300px] py-1.5">
            {usage && <p className="px-4 pt-1.5 pb-2.5 text-xs text-text-2"><span className="block text-sm font-semibold text-text">Gemini usage</span>{usage.line}</p>}
            <p className="px-4 pt-1 pb-1 text-xs text-muted">Gemini runs on</p>
            <Menu.RadioGroup value={accounts.activeId} onValueChange={v => void switchAccount(v as string)}>
              {accounts.accounts.map(a => {
                const pct = used(a);
                return (
                  <Menu.RadioItem key={a.id} value={a.id} disabled={locked} closeOnClick
                    className="menu-item" style={{ gridTemplateColumns: '28px 1fr auto', alignItems: 'center' }}>
                    <Avatar a={a} active={a.id === accounts.activeId} />
                    <span className="min-w-0">
                      <span className="block truncate text-sm">{accountName(a)}</span>
                      <span className="block truncate text-xs text-muted">{accountLine(a)}</span>
                    </span>
                    <span className="flex items-center gap-2 pl-2 text-xs text-muted tabular-nums">
                      {pct != null && <span className={cx(pct >= 80 && 'font-semibold text-text')}>{pct}%</span>}
                      <span className="flex w-3.5 justify-center"><Menu.RadioItemIndicator><Check size={14} className="text-text" /></Menu.RadioItemIndicator></span>
                    </span>
                  </Menu.RadioItem>
                );
              })}
            </Menu.RadioGroup>
            {running && <p className="px-3.5 pt-1 pb-0.5 text-xs text-muted">You can switch once Gemini has finished.</p>}
            <Menu.Separator className="mx-3 my-1.5 h-px bg-line" />
            <Menu.Item className="menu-item" disabled={locked} onClick={() => void addAccount()}>
              <UserPlus size={14} className="mt-0.5" />Add a Google account
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={() => openSettings('accounts')}>
              <Settings2 size={14} className="mt-0.5" />Accounts and usage
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

function AccountRow({ a, active, locked, busy }: { a: Account; active: boolean; locked: boolean; busy: boolean }) {
  const [confirm, setConfirm] = useState(false);
  const removeBtn = useRef<HTMLButtonElement>(null);
  // Cancel or Escape puts focus back on Remove; Escape must not also leave Settings (App.tsx).
  const cancel = () => { setConfirm(false); requestAnimationFrame(() => removeBtn.current?.focus()); };
  const pct = used(a);
  return (
    <div className="flex items-center gap-x-3 gap-y-2 px-4 py-3 max-[559px]:flex-wrap">
      <Avatar a={a} active={active} />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 text-sm">
          <span className="truncate font-medium">{accountName(a)}</span>
          {active && <span className="shrink-0 rounded-md border border-line-2 px-1.5 text-xs text-text-2">In use</span>}
        </div>
        <div className="truncate text-sm text-muted max-[559px]:whitespace-normal max-[559px]:[overflow-wrap:anywhere]">
          {accountLine(a)}{pct != null && <span className={cx(pct >= 80 && 'font-semibold text-text')}>{`, ${pct}% of the current limit used`}</span>}
        </div>
      </div>
      {busy ? <StatusMark status="work" /> : confirm ? (
        <span className="flex shrink-0 items-center gap-1 max-[559px]:w-full max-[559px]:pl-10" role="group" aria-label={`Remove ${accountName(a)}?`}
          onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancel(); } }}>
          <span className="mr-1 text-sm">Sign out and remove?</span>
          <Button className="btn-sm text-bad" autoFocus onClick={() => { setConfirm(false); void removeAccount(a.id); }}>Remove</Button>
          <Button className="btn-sm" onClick={cancel}>Cancel</Button>
        </span>
      ) : (!active || a.id !== 'default') && (
        <span className="flex shrink-0 gap-1.5 max-[559px]:w-full max-[559px]:pl-10">
          {!active && <Button className="btn-sm" disabled={locked} onClick={() => void switchAccount(a.id)}>Use this account</Button>}
          {/* The first account is the app's own browser profile; it can be signed out in Gemini, not removed. */}
          {a.id !== 'default' && <Button ref={removeBtn} className="btn-sm" disabled={locked} onClick={() => setConfirm(true)}>Remove</Button>}
        </span>
      )}
    </div>
  );
}

/** Settings → Accounts. */
export function AccountsSettings({ usage, after }: { usage: ReactNode; after: ReactNode }) {
  const { accounts, busy, note, running, auto } = useApp(useShallow(s => ({
    accounts: s.accounts, busy: s.accountBusy, note: s.accountNote, running: s.running != null, auto: s.core?.settings.autoSwitchAccount ?? false,
  })));
  const locked = running || !!busy;
  return (
    <>
      <Group title="Google accounts"
        note="Your chats stay here whichever account is in use. On another account, a chat goes on in a fresh Gemini conversation with a summary of it.">
        {accounts?.accounts.map(a => <AccountRow key={a.id} a={a} active={a.id === accounts.activeId} locked={locked} busy={busy === a.id} />)}
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3">
          <p className="min-w-0 flex-[1_1_220px] text-sm text-muted">
            {busy === 'add' ? 'Sign in to Google in the window that opened. Gemini\'s tools link by themselves after that.'
              : running ? 'Accounts change once Gemini has finished this reply.'
              : 'You sign in once per account. The rest is set up for you.'}
          </p>
          <Button disabled={locked} onClick={() => void addAccount()}><UserPlus size={14} aria-hidden="true" />Add an account</Button>
        </div>
        {note && <p role="alert" className="px-4 py-3 text-sm text-bad">{note}</p>}
      </Group>
      {usage}
      <Group title="When a limit is reached">
        <Row label="Switch accounts by itself"
          text={auto ? 'The reply goes on with the next account that has room, at most one switch per message.' : 'Progravity asks before a reply goes on with another account.'}>
          <Toggle label="Switch accounts by itself" checked={auto} onChange={v => void setAutoSwitchAccount(v)} />
        </Row>
        {after}
      </Group>
    </>
  );
}

/** Seconds left to answer, counted down once a second. */
function useSecondsLeft(due: number) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => { const id = setInterval(() => setNow(Date.now()), 1000); return () => clearInterval(id); }, []);
  return Math.max(0, Math.ceil((due - now) / 1000));
}

/** Gemini's usage limit during a reply: continue on another account (asked, or already switching). */
export function LimitCard({ offer }: { offer: LimitOffer & { due: number; answered?: 'continue' | 'stop' } }) {
  const accounts = useApp(s => s.accounts?.accounts);
  const left = useSecondsLeft(offer.due);
  const name = (id: string, label: string) => accountName({ googleName: accounts?.find(a => a.id === id)?.googleName ?? null, label });
  const from = name(offer.fromId, offer.fromLabel), to = name(offer.toId, offer.toLabel);
  if (offer.answered === 'stop') return <p role="status" className="mt-3 pl-[26px] text-sm text-text-2">{from} reached its usage limit. The reply stops here.</p>;
  if (offer.automatic || offer.answered) {
    return (
      <p role="status" className="mt-3 pl-[26px] text-sm font-medium text-work">
        {from} reached its usage limit. Gemini goes on with {to}.
      </p>
    );
  }
  return (
    <Trouble data-ask status="you" label="Usage limit reached" title={`${from} reached Gemini's usage limit`}
      safe="This chat, your message and the work so far stay here as they are."
      actions={<>
        <Button variant="you" data-focus disabled={!left} onClick={() => answerLimit(true)}>Continue on {to}</Button>
        <Button disabled={!left} onClick={() => answerLimit(false)}>Stop here</Button>
        <span className={cx('ml-auto tabular-nums', left > 0 && left <= 20 ? 'font-medium text-text' : 'text-muted')}>{left ? `Answer within ${left} s, or the reply stops here.` : 'This offer has ended.'}</span>
      </>}>
      <p>{offer.reset ? `${offer.reset.replace(/\.$/, '')}. ` : ''}On {to}, Gemini starts a fresh conversation with a summary of this chat.</p>
    </Trouble>
  );
}
