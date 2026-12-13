// Google accounts (ADR 0008): the switcher at the foot of the sidebar, Settings → Accounts, and the
// card that offers another account when Gemini's usage limit is reached during a reply.
// Names and emails come from Gemini's own page and are shown only here, on this computer.
import { useEffect, useRef, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Check, ChevronsUpDown, Gauge, LoaderCircle, Settings2, UserPlus } from 'lucide-react';
import type { Account, LimitOffer } from './tauri';
import { addAccount, answerLimit, openSettings, removeAccount, setAutoSwitchAccount, switchAccount, useApp } from './store';
import { Group, Row } from './Settings';
import { Button, cx, Toggle } from './ui';

export const accountName = (a: Pick<Account, 'googleName' | 'label'>) => a.googleName || a.label;
const used = (a: Account) => (typeof a.usage?.current?.used === 'number' ? a.usage.current.used : null);

function Avatar({ a, active }: { a: Account; active?: boolean }) {
  return (
    <span aria-hidden="true" className={cx('flex size-[22px] shrink-0 items-center justify-center rounded-full text-[11px] font-semibold',
      active ? 'bg-primary text-on-primary' : 'bg-raised text-text-2 ring-1 ring-line')}>
      {accountName(a).match(/[\p{L}\p{N}]/u)?.[0].toUpperCase() ?? '?'}
    </span>
  );
}

/** What a row says under the name: the email, or why the account cannot take work yet. */
function accountLine(a: Account) {
  if (!a.googleEmail) return 'Not signed in yet';
  return a.linked ? a.googleEmail : `${a.googleEmail}, tools link on first use`;
}

/** The active account at the foot of the sidebar; its menu switches, adds and manages accounts. */
/** The account in use, at the foot of the sidebar. `connected`: the connection's words while it is fine
 *  (then it is a dot on the avatar; a problem gets its own line above, in the sidebar). */
export function AccountMenu({ connected }: { connected?: string }) {
  const { accounts, busy, running } = useApp(useShallow(s => ({ accounts: s.accounts, busy: s.accountBusy, running: s.running != null })));
  const active = accounts?.accounts.find(a => a.id === accounts.activeId);
  if (!accounts || !active) return null;
  const locked = running || !!busy;
  return (
    <Menu.Root>
      <Menu.Trigger aria-label={`Google account: ${accountName(active)}${connected ? `. ${connected}` : ''}`}
        className="flex h-9 items-center gap-2.5 rounded-lg px-2 text-left text-sm text-text-2 hover:bg-fill hover:text-text data-popup-open:bg-fill">
        <span className="relative flex shrink-0">
          <Avatar a={active} active />
          {connected && <span aria-hidden="true" className="absolute -right-0.5 -bottom-0.5 size-2 rounded-full bg-ok ring-2 ring-frame" />}
        </span>
        <span className="min-w-0 flex-1 truncate">{accountName(active)}</span>
        {busy ? <LoaderCircle size={14} className="spin shrink-0 text-muted" /> : <ChevronsUpDown size={14} className="shrink-0 text-muted" />}
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner side="top" align="start" sideOffset={6} className="z-50 outline-none">
          <Menu.Popup aria-label="Google accounts" className="pop w-[288px] py-1.5">
            <p className="px-3.5 pt-1 pb-1.5 text-xs font-medium text-muted">Gemini runs on</p>
            <Menu.RadioGroup value={accounts.activeId} onValueChange={v => void switchAccount(v as string)}>
              {accounts.accounts.map(a => {
                const pct = used(a);
                return (
                  <Menu.RadioItem key={a.id} value={a.id} disabled={locked} closeOnClick
                    className="menu-item" style={{ gridTemplateColumns: '22px 1fr auto', alignItems: 'center' }}>
                    <Avatar a={a} active={a.id === accounts.activeId} />
                    <span className="min-w-0">
                      <span className="block truncate text-sm">{accountName(a)}</span>
                      <span className="block truncate text-xs text-muted">{accountLine(a)}</span>
                    </span>
                    <span className="flex items-center gap-2 pl-2 text-xs text-muted tabular-nums">
                      {pct != null && <span className={cx(pct >= 80 && 'text-auto')}>{pct}%</span>}
                      <span className="flex w-3.5 justify-center"><Menu.RadioItemIndicator><Check size={14} className="text-text" /></Menu.RadioItemIndicator></span>
                    </span>
                  </Menu.RadioItem>
                );
              })}
            </Menu.RadioGroup>
            {running && <p className="px-3.5 pt-1 pb-0.5 text-xs text-muted">You can switch once Gemini has finished.</p>}
            <Menu.Separator className="mx-1 my-1.5 h-px bg-line" />
            <Menu.Item className="menu-item text-sm" disabled={locked} onClick={() => void addAccount()}>
              <UserPlus size={14} className="mt-0.5" />Add a Google account
            </Menu.Item>
            <Menu.Item className="menu-item text-sm" onClick={() => openSettings('accounts')}>
              <Settings2 size={14} className="mt-0.5" />Manage accounts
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
    <div className="flex items-center gap-3 px-4 py-3">
      <Avatar a={a} active={active} />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 text-sm">
          <span className="truncate">{accountName(a)}</span>
          {active && <span className="shrink-0 rounded-full bg-fill px-1.5 py-px text-[11px] font-medium text-text-2">In use</span>}
        </div>
        <div className="mt-0.5 truncate text-xs text-muted">
          {accountLine(a)}{pct != null && <span className={cx(pct >= 80 && 'text-auto')}>{`, ${pct}% of the current limit used`}</span>}
        </div>
      </div>
      {busy ? <LoaderCircle size={15} className="spin shrink-0 text-muted" /> : confirm ? (
        <span className="flex shrink-0 items-center gap-1" role="group" aria-label={`Remove ${accountName(a)}?`}
          onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancel(); } }}>
          <span className="mr-1 text-xs text-bad">Sign out and remove?</span>
          <Button className="h-7 px-2.5 text-xs text-bad" autoFocus onClick={() => { setConfirm(false); void removeAccount(a.id); }}>Remove</Button>
          <Button className="h-7 px-2.5 text-xs" onClick={cancel}>Cancel</Button>
        </span>
      ) : (
        <span className="flex shrink-0 gap-1.5">
          {!active && <Button className="h-7 px-2.5 text-xs" disabled={locked} onClick={() => void switchAccount(a.id)}>Use this account</Button>}
          {/* The first account is the app's own browser profile; it can be signed out in Gemini, not removed. */}
          {a.id !== 'default' && <Button ref={removeBtn} className="h-7 px-2.5 text-xs" disabled={locked} onClick={() => setConfirm(true)}>Remove</Button>}
        </span>
      )}
    </div>
  );
}

/** Settings → Accounts. */
export function AccountsSettings() {
  const { accounts, busy, note, running, auto } = useApp(useShallow(s => ({
    accounts: s.accounts, busy: s.accountBusy, note: s.accountNote, running: s.running != null, auto: s.core?.settings.autoSwitchAccount ?? false,
  })));
  const locked = running || !!busy;
  return (
    <>
      <Group title="Google accounts"
        note="Your chats stay in Progravity whichever account is in use. A chat you continue on another account starts a fresh Gemini conversation there, with a summary of the chat so far.">
        {accounts?.accounts.map(a => <AccountRow key={a.id} a={a} active={a.id === accounts.activeId} locked={locked} busy={busy === a.id} />)}
        <div className="flex items-center gap-4 px-4 py-3">
          <p className="min-w-0 flex-1 text-xs leading-relaxed text-muted">
            {busy === 'add' ? 'Sign in to Google in the window that opened. Gemini\'s tools link by themselves after that.'
              : running ? 'Accounts change once Gemini has finished this reply.'
              : 'You sign in once per account. Everything else is set up for you.'}
          </p>
          <Button disabled={locked} onClick={() => void addAccount()}><UserPlus size={14} />Add a Google account</Button>
        </div>
        {note && <p role="alert" className="px-4 py-3 text-xs leading-relaxed text-bad">{note}</p>}
      </Group>
      <Group title="At a usage limit">
        <Row label="Switch accounts by itself"
          text={auto ? 'When Gemini reaches its usage limit, the reply continues on the next account that has room. It switches at most once per message.'
            : 'When Gemini reaches its usage limit, Progravity asks before it continues the reply on another account.'}>
          <Toggle label="Switch accounts by itself" checked={auto} onChange={v => void setAutoSwitchAccount(v)} />
        </Row>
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
  if (offer.answered === 'stop') return <p role="status" className="mt-2 text-[13px] text-muted">Usage limit on {from}. Stopping here</p>;
  if (offer.automatic || offer.answered) {
    return (
      <p role="status" className="gem-text mt-2 text-[13px] font-medium">
        Usage limit on {from}. Continuing on {to}
      </p>
    );
  }
  return (
    <section data-ask className="my-3 overflow-hidden rounded-xl border border-auto/40 bg-surface shadow-[var(--shadow)]" aria-label="Usage limit reached">
      <div className="flex items-center gap-2.5 border-b border-line px-4 py-2.5">
        <span className="flex size-6 items-center justify-center rounded-full bg-auto/15 text-auto"><Gauge size={13} /></span>
        <h3 className="font-display text-md font-semibold">{from} reached Gemini's usage limit</h3>
      </div>
      <div className="flex flex-col gap-2 px-4 py-3 text-sm text-text-2">
        <p>
          {offer.reset ? `${offer.reset.replace(/\.$/, '')}. ` : ''}Continue this reply on {to}? Gemini starts a fresh conversation there with a summary of this chat. The chat stays here as it is.
        </p>
        <p className={cx('text-xs tabular-nums', left <= 20 ? 'text-auto' : 'text-muted')}>{left ? `Answer within ${left} s, or the reply stops here.` : 'This offer has ended.'}</p>
      </div>
      <div className="flex flex-wrap justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
        <Button disabled={!left} onClick={() => answerLimit(false)}>Stop here</Button>
        <Button variant="primary" data-focus disabled={!left} onClick={() => answerLimit(true)}>Continue on {to}</Button>
      </div>
    </section>
  );
}
