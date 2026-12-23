// The composer: attachments, message box, model and mode menus, context ring and send / stop. Above
// it, the two things that must not be missed: an approval Gemini waits for, and errors.
import { Fragment, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Popover } from '@base-ui/react/popover';
import { ArchiveRestore, ArrowDown, ArrowUp, Check, ChevronDown, CornerDownLeft, Film, GitFork, Hand, Image as ImageIcon, Info, ListPlus, ListTodo, MessageSquareText, Music, Plus, RotateCcw, Shrink, Sparkles, Square, SquareTerminal, Target, X } from 'lucide-react';
import type { Perm } from './tauri';
import { elapsed, enterSends, fileKind, fileSize, hasUsage, latestPlan, levelsOf, menuNumber, ownComment, pasteAttaches, PERM_ICON, PERM_TONE, PERMS, planLine, recallLast, resetText, sendChoice, tokenCount, waitingChats } from './logic';
import { boxPerm, cancelMediaGen, composerActivity, confirmMediaGen, dismissUndoToast, goToRunning, holdsDraft, MAX_FILES, modelMenuOpened, openCommand, openGoalSetup, openHandoffDialog, openSettings, pasteFiles, pick, pickFiles, removeAttachment, removeComment, runUndoToast, send, sendWhileRunning, setDraft, setPanelOpen, setPerm, showNotice, stopCommand, stopSnapshot, toggleBangEntry, useApp } from './store';
import { besideAgents } from './beside';
import { GoalProgressBar, GoalSetupCard } from './GoalBar';
import { QueueList } from './Input';
import { PickerList, usePicker } from './Picker';
import { StartupLine } from './Launch';
import { InterruptedChats } from './Interrupted';
import { InBackground, WakeWaits } from './Wakes';
import { Button, cx, IconButton, Mark, Tip } from './ui';

const trigger = 'inline-flex h-7 items-center gap-1.5 whitespace-nowrap rounded-md px-2 text-sm text-text-2 transition-colors hover:bg-raised hover:text-text data-popup-open:bg-raised disabled:opacity-50';

export function MenuPopup({ children, label, side = 'top', align = 'start' }: { children: ReactNode; label: string; side?: 'top' | 'bottom'; align?: 'start' | 'end' }) {
  return (
    <Menu.Portal>
      <Menu.Positioner side={side} align={align} sideOffset={8} className="z-50 outline-none">
        {/* 1–9 pick a row, counted from the top across every group; a row that can't be picked does nothing. */}
        <Menu.Popup aria-label={label} className="pop max-h-[min(460px,var(--available-height))] w-[300px] overflow-y-auto py-1.5"
          onKeyDown={e => {
            const n = menuNumber(e);
            if (n === null) return;
            const row = e.currentTarget.querySelectorAll<HTMLElement>('[role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"]')[n - 1];
            if (!row) return;
            e.preventDefault();
            if (row.getAttribute('aria-disabled') !== 'true' && !row.hasAttribute('data-disabled')) row.click();
          }}>{children}</Menu.Popup>
      </Menu.Positioner>
    </Menu.Portal>
  );
}

export const groupLabel = 'px-3.5 pt-2 pb-1 text-xs font-medium text-muted';

function ModelMenu() {
  const { modes, failed, choice, conn, sending, running } = useApp(useShallow(s => ({ modes: s.modes, failed: s.modesFailed, choice: s.choice, conn: s.conn, sending: s.sending, running: s.running != null })));
  const { mode, level } = sendChoice(modes, choice);
  const levels = levelsOf(modes, mode);
  const retry = failed && conn === 'connected' && !running;
  return (
    <Menu.Root onOpenChange={open => { if (open) modelMenuOpened(); }}>
      {/* The tooltip names the model where a narrow composer shows only the icon. */}
      <Tip label={`${mode ?? 'Model'}${level ? ` ${level}` : ''}`}>
        <Menu.Trigger data-model-menu aria-keyshortcuts="Control+Shift+I" className={cx(trigger, 'min-w-0')} disabled={sending}>
          <Sparkles size={14} className="shrink-0" />
          <span className="max-w-[200px] min-w-0 truncate @max-md:sr-only">{mode ?? 'Model'}{level && <span className="text-muted"> {level}</span>}</span>
          <ChevronDown size={13} className="text-muted" />
        </Menu.Trigger>
      </Tip>
      <MenuPopup label="Model and thinking level">
        {!modes ? (
          // One item for every state, so the focus stays on it while the list is read again.
          <Menu.Item className="menu-item text-sm" closeOnClick={false} disabled={!retry} onClick={modelMenuOpened}>
            {retry && <RotateCcw size={14} className="mt-0.5" />}
            <span className="col-start-2 min-w-0 whitespace-normal">{conn !== 'connected' ? 'Models appear once Gemini is connected' : running ? 'Models appear once Gemini has finished its reply'
              : failed ? <>Try again<span className="block text-xs text-muted">The list of models could not be read. Your choice is kept.</span></> : 'Loading models'}</span>
          </Menu.Item>
        ) : (
          <>
            <Menu.Group>
              <Menu.GroupLabel className={groupLabel}>Model</Menu.GroupLabel>
              <Menu.RadioGroup value={mode} onValueChange={v => pick('mode', v as string)}>
                {/* A model with thinking levels keeps the menu open so its level can be picked next;
                    the level pick closes it. */}
                {modes.modes.map(m => <Choice key={m.label} value={m.label} label={m.label} hint={m.limited || m.hint} disabled={!!m.limited}
                  closeOnClick={m.levels.length === 0} />)}
              </Menu.RadioGroup>
            </Menu.Group>
            {levels.length > 0 && (
              <Menu.Group className="mt-1 border-t border-line pt-1">
                <Menu.GroupLabel className={groupLabel}>Thinking</Menu.GroupLabel>
                <Menu.RadioGroup value={level} onValueChange={v => pick('level', v as string)}>
                  {levels.map(l => <Choice key={l.label} value={l.label} label={l.label} hint={l.hint} />)}
                </Menu.RadioGroup>
              </Menu.Group>
            )}
            {failed && <p className="mt-1 border-t border-line px-3.5 pt-2 pb-1 text-xs text-muted">The list could not be read again just now, so it may be out of date.</p>}
          </>
        )}
      </MenuPopup>
    </Menu.Root>
  );
}

// Stops a press on the info mark from picking the item it sits in.
const keep = (e: { stopPropagation(): void; preventDefault(): void }) => { e.stopPropagation(); e.preventDefault(); };

export function Choice({ value, label, hint, icon, disabled, detail, closeOnClick = true }: {
  value: string; label: string; hint?: string; icon?: ReactNode; disabled?: boolean;
  /** False keeps the menu open, for a pick that leads to a second choice in the same menu. */
  closeOnClick?: boolean;
  /** The full description: an info mark beside the label shows it, and screen readers hear it with the item. */
  detail?: string;
}) {
  return (
    <Menu.RadioItem value={value} className="menu-item" closeOnClick={closeOnClick} disabled={disabled} aria-description={detail}>
      <span className="mt-0.5 flex size-4 items-center justify-center">
        {icon ?? <Menu.RadioItemIndicator><Check size={14} /></Menu.RadioItemIndicator>}
      </span>
      <span className="min-w-0">
        <span className="flex items-center gap-2 text-sm">
          {label}
          {detail && (
            <Tip label={detail} side="right">
              <span aria-hidden="true" className="-m-1 inline-flex p-1 text-muted hover:text-text" onClick={keep} onPointerDown={keep} onPointerUp={keep}>
                <Info size={13} />
              </span>
            </Tip>
          )}
          {icon && <Menu.RadioItemIndicator className="ml-auto text-text-2"><Check size={14} /></Menu.RadioItemIndicator>}
        </span>
        {hint && <span className="mt-0.5 block text-xs leading-snug text-muted">{hint}</span>}
      </span>
    </Menu.RadioItem>
  );
}

function ModeMenu() {
  const { perm, sending } = useApp(useShallow(s => ({ perm: boxPerm(s), sending: s.sending })));
  const Icon = PERM_ICON[perm];
  return (
    <Menu.Root>
      <Tip label={PERMS[perm].text}>
        {/* Not disabled while a switch is in flight: the menu hands focus back to this button when
            it closes, and a disabled one would drop it. setPerm ignores a second switch meanwhile. */}
        <Menu.Trigger data-mode-menu aria-keyshortcuts="Control+Shift+M" className={cx(trigger, PERM_TONE[perm])} disabled={sending}>
          <Icon size={14} />
          <span className="@max-sm:sr-only">{PERMS[perm].label}</span>
          <ChevronDown size={13} className="text-muted" />
        </Menu.Trigger>
      </Tip>
      <MenuPopup label="What Gemini may do">
        <Menu.RadioGroup value={perm} onValueChange={v => void setPerm(v as Perm)}>
          {(Object.keys(PERMS) as Perm[]).map(p => {
            const I = PERM_ICON[p];
            return <Choice key={p} value={p} label={PERMS[p].label} hint={PERMS[p].short} detail={PERMS[p].text}
              icon={<I size={14} className={PERM_TONE[p]} />} />;
          })}
        </Menu.RadioGroup>
      </MenuPopup>
    </Menu.Root>
  );
}

/** What the app says above the message box lies over the end of the thread. The thread leaves that much
 *  room under its last line (`stackRoom`), so a card's buttons or a cut-off reply's Continue are never
 *  covered. The pills marked `data-seek` show only while the user is elsewhere in the thread: they do
 *  not count, or showing one would move the thread. */
function AboveBox({ children }: { children: ReactNode }) {
  const stack = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const measure = () => {
      const room = [...stack.current!.children].reduce((sum, c) => (c.matches('[data-seek]') ? sum : sum + (c as HTMLElement).offsetHeight + 8), 0);
      if (useApp.getState().stackRoom !== room) useApp.setState({ stackRoom: room });
    };
    const o = new ResizeObserver(measure);
    o.observe(stack.current!);
    measure();
    return () => o.disconnect();
  }, []);
  return <div ref={stack} data-above-box className="pointer-events-none absolute right-8 bottom-full left-8 flex flex-col gap-2 pb-3 max-[559px]:right-4 max-[559px]:left-4">{children}</div>;
}

/** Shown when Gemini waits for an answer whose card is out of view: an approval or a usage-limit
 *  offer (scrolled away or in another chat), or the open chat's question, plan or subagent's approval
 *  scrolled away. */
function AskPill() {
  const { approval, chat, running, messages, request, asks } = useApp(useShallow(s => ({
    approval: waitingChats([], s.running, s.live).length > 0, chat: s.chat, running: s.running, messages: s.messages, request: s.input?.request, asks: (s.chat && s.asks[s.chat]?.length) || 0,
  })));
  const [away, setAway] = useState(false);
  const plan = !!request && request.staged == null;
  const open = plan || asks > 0;
  // Checked again whenever the thread changes (a chat's messages arrive after it opens) and on any
  // scroll: the thread element itself is replaced when a chat opens.
  useEffect(() => {
    const check = () => {
      if (!approval && !open) return setAway(false);
      const th = document.getElementById('thread');
      const card = th?.querySelector('[data-ask]');
      if (!th || !card || (approval && !open && chat !== running)) return setAway(true);
      const t = th.getBoundingClientRect(), c = card.getBoundingClientRect();
      setAway(c.bottom < t.top + 40 || c.top > t.bottom - 40);
    };
    check();
    document.addEventListener('scroll', check, { capture: true, passive: true });
    window.addEventListener('resize', check);
    return () => { document.removeEventListener('scroll', check, { capture: true }); window.removeEventListener('resize', check); };
  }, [approval, open, asks, chat, running, messages]);
  if (!away) return null;
  const go = async () => {
    if (approval && !open) await goToRunning();
    requestAnimationFrame(() => {
      const card = document.querySelector<HTMLElement>('[data-ask]');
      card?.scrollIntoView({ block: 'center' });
      card?.querySelector<HTMLElement>('[data-focus], input, button:not([disabled])')?.focus();
    });
  };
  return (
    <button type="button" data-seek onClick={() => void go()}
      className="pointer-events-auto mx-auto flex h-8 items-center gap-2 rounded-full border border-auto/40 bg-surface px-3.5 text-sm font-medium text-auto shadow-[var(--pop-shadow)]">
      <Hand size={14} />{plan && !approval && request?.kind === 'plan' ? 'Gemini is waiting for you to approve its plan' : 'Gemini is waiting for your answer'}
    </button>
  );
}

/** Back to the end of the thread after scrolling up (new output keeps arriving below while Gemini works). */
function JumpPill() {
  const up = useApp(s => s.scrolledUp);
  if (!up) return null;
  return (
    <Tip label="Jump to latest">
      <button type="button" data-seek aria-label="Jump to latest" onClick={() => useApp.setState(s => ({ toBottom: s.toBottom + 1 }))}
        className="pointer-events-auto mx-auto flex size-8 items-center justify-center rounded-full border border-line bg-surface text-text-2 shadow-[var(--pop-shadow)] transition-colors hover:text-text">
        <ArrowDown size={15} />
      </button>
    </Tip>
  );
}

/** Commands in this chat that are still running (a dev server, a long test): how long each has run,
 *  its output and Stop. Shown only while one runs; every command is also a step in the thread. */
function RunningCommands() {
  const running = useApp(useShallow(s => s.commands.filter(c => c.ended_at == null)));
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!running.length) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [running.length]);
  if (!running.length) return null;
  const shown = running.slice(0, 3);
  return (
    <section aria-label={running.length === 1 ? '1 command running' : `${running.length} commands running`}
      className="pointer-events-auto flex flex-col rounded-xl border border-line bg-surface py-1 shadow-[var(--pop-shadow)]">
      {shown.map(c => (
        <Fragment key={c.id}>
        <div className="flex h-8 items-center gap-2.5 pr-1 pl-3 text-[13px]">
          <span className="size-3 shrink-0 rounded-full border-2 border-run/25 border-t-run spin" aria-hidden="true" />
          <span className="min-w-0 flex-1 truncate font-mono text-[12.5px]">{c.command}</span>
          <span className="shrink-0 text-xs text-muted tabular-nums">{c.stopped ? 'Stopping' : `for ${elapsed(now - c.started_at)}`}</span>
          <button type="button" onClick={() => void openCommand(c.id)} className="inline-flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-xs font-medium text-text-2 hover:bg-raised hover:text-text">
            <SquareTerminal size={12} />Output
          </button>
          {!c.stopped && (
            <button type="button" aria-label={`Stop ${c.command}`} onClick={() => void stopCommand(c.id)} className="inline-flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-xs font-medium text-text-2 hover:bg-raised hover:text-bad">
              <Square size={11} />Stop
            </button>
          )}
        </div>
        {(c.background || c.watch) && !c.stopped && <InBackground c={c} />}
        </Fragment>
      ))}
      {running.length > shown.length && <p className="px-3 pb-1 text-xs text-muted">and {running.length - shown.length} more running; see the thread for each</p>}
    </section>
  );
}

/** After Compact, in a chat continued from another, or in one whose conversation is gone: the next message starts a fresh Gemini conversation. */
function CompactLine() {
  const { notes, fork, detached, here, snapshot } = useApp(useShallow(s => ({
    notes: s.compactNotes, fork: s.forkPreamble, detached: s.detached, here: s.running != null && s.running === s.chat,
    snapshot: s.chat == null ? undefined : s.snapshots[s.chat],
  })));
  if (snapshot == null && ((notes == null && fork == null && !detached) || here)) return null;
  return (
    <div role="status" className="pointer-events-auto mx-auto flex h-8 max-w-full items-center gap-2 rounded-full border border-line bg-surface px-3.5 text-xs text-text-2 shadow-[var(--pop-shadow)]">
      {snapshot != null ? <span className="size-3 shrink-0 rounded-full border-2 border-run/25 border-t-run spin" aria-hidden="true" />
        : fork != null ? <GitFork size={13} className="shrink-0 text-muted" aria-hidden="true" />
        : detached ? <ArchiveRestore size={13} className="shrink-0 text-muted" aria-hidden="true" />
        : <Shrink size={13} className="shrink-0 text-muted" aria-hidden="true" />}
      {snapshot != null
        ? <span className="truncate">Gemini is writing notes for its next conversation<span className="text-muted">. A message you send waits for them</span></span>
        : fork != null
        ? <span className="truncate">Your next message starts a fresh Gemini conversation with a summary of the turns kept here</span>
        : detached
        ? <span className="truncate">{detached === 'bin' ? 'Back from the bin.' : 'Imported chat.'} Your next message starts a new Gemini conversation with a summary of this chat</span>
        : <span className="truncate">Your next message starts a fresh Gemini conversation with a summary of this chat{notes && <span className="text-muted">, with your notes</span>}</span>}
      {snapshot != null && <button type="button" onClick={() => stopSnapshot(snapshot)} className="-mr-1.5 shrink-0 rounded-full px-2 py-0.5 font-medium text-text hover:bg-fill">Skip</button>}
    </div>
  );
}

/** The app's last notice, above the message box or at the foot of a Settings page. */
export function Notice() {
  const notice = useApp(s => s.notice);
  const ok = useApp(s => s.noticeOk);
  if (!notice) return null;
  // Good news reads as plain text with a check, not in the error colour, and is not announced as an alert.
  return (
    <div role={ok ? 'status' : 'alert'} className={cx('pointer-events-auto flex items-start gap-2 rounded-xl border bg-surface py-2 pr-1.5 pl-3.5 text-sm shadow-[var(--pop-shadow)]', ok ? 'border-line text-text' : 'border-bad/30 text-bad')}>
      {ok && <Check size={14} aria-hidden="true" className="mt-[3px] shrink-0 text-ok" />}
      <span className="min-w-0 flex-1 py-0.5">{notice}</span>
      <IconButton label="Dismiss" onClick={() => showNotice('')}><X size={14} /></IconButton>
    </div>
  );
}

/** Below 1000 px the panel folds away; its plan then shows here as one line while Gemini works (as Claude
 *  keeps its plan in view), and the line opens the panel. */
const NARROW = window.matchMedia('(max-width: 999px)');
const onNarrow = (on: () => void) => { NARROW.addEventListener('change', on); return () => NARROW.removeEventListener('change', on); };
function PlanLine() {
  const narrow = useSyncExternalStore(onNarrow, () => NARROW.matches);
  const line = useApp(s => (!narrow || s.panelOpen || !s.live || s.running !== s.chat ? null : planLine(latestPlan([], s.live.tools))));
  if (!narrow || !line) return null;
  return (
    <button type="button" data-plan-line onClick={() => setPanelOpen(true)} aria-label={`Plan, ${line}. Open the panel`}
      className="pointer-events-auto mx-auto flex h-8 max-w-full items-center gap-2 rounded-full border border-line bg-surface px-3.5 text-sm text-text-2 shadow-[var(--pop-shadow)] transition-colors hover:text-text">
      <ListTodo size={14} className="shrink-0 text-plan" aria-hidden="true" />
      <span className="min-w-0 truncate">{line}</span>
    </button>
  );
}

function UndoToast() {
  const toast = useApp(s => s.undoToast);
  if (!toast) return null;
  return (
    <div role="status" className="pointer-events-auto mx-auto flex items-center gap-2 rounded-full border border-line bg-surface py-1 pr-1.5 pl-3.5 text-xs text-text shadow-[var(--pop-shadow)]">
      <span className="max-w-[320px] truncate">{toast.text}</span>
      {/* The key shows in our own tooltip, never a native title. */}
      <Tip label={`${toast.actionLabel} (Ctrl+Z)`}>
        <button type="button" onClick={() => void runUndoToast()} aria-keyshortcuts="Control+Z"
          className="inline-flex h-6 items-center gap-1 rounded-full bg-fill px-2.5 font-medium text-accent hover:bg-raised">
          <RotateCcw size={12} aria-hidden="true" />{toast.actionLabel}
        </button>
      </Tip>
      <IconButton label="Dismiss" className="size-6" onClick={dismissUndoToast}><X size={12} /></IconButton>
    </div>
  );
}

/** Explicit confirmation card for /imagine, /video and /music showing current Gemini usage quota first. /deepresearch
 *  confirms on its plan card instead (ResearchCard). */
function MediaGenConfirm() {
  // Shown only in the chat it was asked in: another chat has its own mode and model.
  const { req, usage } = useApp(useShallow(s => ({ req: s.pendingMediaGen?.chat === s.chat && s.pendingMediaGen?.project === s.project ? s.pendingMediaGen : null, usage: s.usage })));
  if (!req || req.kind === 'research') return null;
  const Icon = req.kind === 'video' ? Film : req.kind === 'music' ? Music : ImageIcon;
  const label = req.kind;
  const what = `${label} generation`;
  const cost = 'Media generation counts toward your Gemini quota.';
  const reset = hasUsage(usage) ? resetText(usage.current.resets) : null;
  const week = hasUsage(usage) && usage.weekly && usage.weekly.used >= 0 ? usage.weekly.used : null;
  return (
    <section
      aria-label={`Confirm ${what}`}
      onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancelMediaGen(); } }}
      className="pointer-events-auto flex flex-col gap-2 rounded-xl border border-auto/40 bg-surface p-3.5 text-sm shadow-[var(--pop-shadow)]"
    >
      <div className="flex items-center gap-2">
        <Icon size={15} className="shrink-0 text-auto" aria-hidden="true" />
        <h3 className="font-medium text-text">Confirm Gemini {what}</h3>
      </div>
      <p className="line-clamp-3 rounded-lg bg-fill px-2.5 py-1.5 text-xs leading-relaxed text-text-2">{req.prompt}</p>
      <p className="text-xs text-muted tabular-nums">
        {hasUsage(usage)
          ? `Current Gemini usage: ${usage.current.used}%${reset ? ` (${reset})` : ''}${week != null ? `, this week ${week}%` : ''}. ${cost}`
          : `Usage not read yet. ${cost}`}
      </p>
      <div className="flex items-center justify-end gap-2">
        <Button variant="ghost" className="h-7 px-2.5 text-xs" onClick={cancelMediaGen}>Cancel</Button>
        <Button variant="primary" autoFocus className="h-7 px-3 text-xs" onClick={() => void confirmMediaGen()}>
          {`Generate ${label}`}
        </Button>
      </div>
    </section>
  );
}

/** How full this chat's Gemini conversation is, counted on the high side (tokens.rs). Click opens a breakdown card. */
function ContextRing() {
  const { context, compactAt, chat, compactNotes } = useApp(useShallow(s => ({
    context: s.context, compactAt: s.core?.settings.compactAt, chat: s.chat, compactNotes: s.compactNotes,
  })));
  const [open, setOpen] = useState(false);
  if (!context || context.tokens <= 0) return null;
  const share = Math.min(1, context.tokens / context.window);
  const full = context.tokens >= context.window;
  const high = share >= 0.8;
  // A chat with anything in it never reads 0%.
  const pct = Math.max(1, Math.round(share * 100));
  const r = 7, around = 2 * Math.PI * r;
  const said = `About ${tokenCount(context.tokens)} of ${tokenCount(context.window)} tokens`;
  const conversation = Math.max(0, context.tokens - context.unseen);
  const handoffAt = compactAt === undefined ? 400_000 : compactAt;
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tip label={`${said} (${pct}%). Click for the breakdown.`}>
        <Popover.Trigger
          aria-label={`Chat context: ${said}, ${full ? 'full' : `${pct}% of what Gemini can hold`}${context.estimated ? ', partly estimated' : ''}. Open breakdown`}
          className={cx('inline-flex h-7 items-center gap-1 rounded-md px-1.5 text-xs tabular-nums transition-colors hover:bg-raised data-popup-open:bg-raised', high ? 'text-auto' : 'text-muted')}
        >
          <svg viewBox="0 0 18 18" className="size-[18px] -rotate-90" aria-hidden="true">
            <circle cx="9" cy="9" r={r} fill="none" strokeWidth="2" className="stroke-line-2" />
            <circle cx="9" cy="9" r={r} fill="none" strokeWidth="2" strokeLinecap="round" className={high ? 'stroke-auto' : 'stroke-text-2'}
              strokeDasharray={`${around * share} ${around}`} />
          </svg>
          {pct}%
        </Popover.Trigger>
      </Tip>
      <Popover.Portal>
        <Popover.Positioner side="top" align="end" sideOffset={8} className="z-50 outline-none">
          <Popover.Popup aria-label="Conversation context breakdown" className="pop w-[300px] p-3.5 text-xs">
            <div className="flex items-baseline justify-between">
              <Popover.Title className="text-sm font-semibold text-text">Conversation context</Popover.Title>
              <span className={cx('font-medium tabular-nums', high ? 'text-auto' : 'text-text-2')}>{full ? 'Full' : `${pct}%`}</span>
            </div>
            <div role="progressbar" aria-label="Context used" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}
              className="mt-2 h-1.5 overflow-hidden rounded-full bg-line">
              <div className={cx('h-full rounded-full', high ? 'bg-auto' : 'bg-text-2')} style={{ width: `${pct}%` }} />
            </div>
            <dl className="mt-3 flex flex-col gap-1.5 text-text-2">
              <div className="flex justify-between gap-3">
                <dt className="text-muted">Messages, files &amp; tools</dt>
                <dd className="font-mono tabular-nums">{tokenCount(conversation)}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted">Gemini instructions reserve</dt>
                <dd className="font-mono tabular-nums">{tokenCount(context.unseen)}</dd>
              </div>
              <div className="flex justify-between gap-3 border-t border-line pt-1.5 font-medium text-text">
                <dt>Estimated total / window</dt>
                <dd className="font-mono tabular-nums">{tokenCount(context.tokens)} / {tokenCount(context.window)}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted">Compacts by itself at</dt>
                <dd className="font-mono tabular-nums">{handoffAt == null ? 'Off' : tokenCount(handoffAt)}</dd>
              </div>
            </dl>
            {(full || context.estimated) && (
              <p className="mt-2.5 leading-relaxed text-muted">
                {full ? 'Full: Gemini may no longer see the earliest messages of this chat. ' : ''}
                {context.estimated ? 'Older turns saved before counting started are estimated.' : ''}
              </p>
            )}
            <div className="mt-3 flex items-center justify-between gap-2 border-t border-line pt-2.5">
              {chat && compactNotes == null ? (
                <button type="button" onClick={() => { setOpen(false); openHandoffDialog(chat, 'compact'); }}
                  className="inline-flex h-7 items-center gap-1.5 rounded-md bg-fill px-2.5 font-medium text-text hover:bg-raised">
                  <Shrink size={12} aria-hidden="true" />Compact…
                </button>
              ) : <span className="text-muted">{compactNotes != null ? 'Compacts with your next message' : ''}</span>}
              <button type="button" onClick={() => { setOpen(false); openSettings('general'); }}
                className="rounded-md px-1.5 py-1 text-muted hover:text-text">
                Change limit
              </button>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** Pending inline `!` shell outputs queued to attach to the next prompt. */
function PendingBangs() {
  const items = useApp(s => s.pendingBangs);
  if (!items.length) return null;
  const includedCount = items.filter(b => b.included).length;
  return (
    <section aria-label="Local shell outputs" className="px-3 pt-3">
      <p className="mb-1 flex items-center gap-1.5 text-xs text-muted">
        <SquareTerminal size={12} aria-hidden="true" />
        {includedCount === 0
          ? `${items.length} local shell ${items.length === 1 ? 'output' : 'outputs'} excluded from next message`
          : `${includedCount} local shell ${includedCount === 1 ? 'output goes' : 'outputs go'} with your next message`}
      </p>
      <ul className="flex flex-col gap-1">
        {items.map(b => (
          <li key={b.id} className="flex items-center gap-2 rounded-lg bg-raised py-1 pr-1.5 pl-2.5 text-xs ring-1 ring-line">
            <code className={cx('min-w-0 flex-1 truncate font-mono', !b.included && 'text-muted line-through')}>! {b.command}</code>
            <span className={cx('shrink-0 font-mono text-[11px] tabular-nums', b.exit_code === 0 ? 'text-ok' : 'text-bad')}>
              {b.exit_code === 0 ? 'exit 0' : b.exit_code != null ? `exit ${b.exit_code}` : 'timeout'}
            </span>
            <button
              type="button"
              onClick={() => void toggleBangEntry(b.id, !b.included)}
              className="shrink-0 rounded px-1.5 py-0.5 text-[11px] font-medium text-text-2 hover:bg-fill hover:text-text"
            >
              {b.included ? 'Exclude' : 'Include'}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Comments on diff lines that go with this chat's next message (after its text). */
function Comments() {
  const items = useApp(useShallow(s => s.comments.filter(c => ownComment(c, s))));
  if (!items.length) return null;
  // Removing one moves focus to the next comment's Remove (or the previous one), else the message box.
  const remove = (i: number) => {
    const next = items[i + 1] ?? items[i - 1];
    removeComment(items[i].id);
    requestAnimationFrame(() => document.getElementById(next ? `comment-remove-${next.id}` : 'prompt')?.focus());
  };
  return (
    <section aria-label="Comments on the changes" className="px-3 pt-3">
      <p className="mb-1 flex items-center gap-1.5 text-xs text-muted"><MessageSquareText size={12} />{items.length === 1 ? '1 comment goes' : `${items.length} comments go`} with your next message</p>
      <ul className="flex flex-col gap-1">
        {items.map((c, i) => (
          <li key={c.id} className="group flex items-center gap-2 rounded-lg bg-raised py-1 pr-1 pl-2.5 text-[13px] ring-1 ring-line">
            <span className="shrink-0 font-mono text-xs text-text-2">{c.path.split(/[\\/]/).pop()}:{c.line}{c.removed && ' (removed)'}</span>
            <span className="min-w-0 flex-1 truncate">{c.text}</span>
            <IconButton id={`comment-remove-${c.id}`} label="Remove this comment" className="size-6" onClick={() => remove(i)}><X size={12} /></IconButton>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The files going with the next message: a thumbnail for an image, a card for anything else. */
function Attachments() {
  const items = useApp(s => s.attachments);
  if (!items.length) return null;
  return (
    <ul aria-label="Attachments" className="flex flex-wrap gap-2 px-3 pt-3">
      {items.map(a => (
        <li key={a.id} className="group relative">
          <Tip label={<span className="block max-w-[320px] break-all">{a.name}<span className="opacity-70">, {fileSize(a.size)}</span></span>}>
            {a.preview ? (
              <img src={a.preview} alt={a.name} tabIndex={0} className="block size-14 rounded-xl object-cover ring-1 ring-line" />
            ) : (
              <div tabIndex={0} className="flex h-14 w-[196px] items-center gap-2.5 rounded-xl bg-raised py-2 pr-3 pl-2 ring-1 ring-line">
                <span className="flex h-full w-10 shrink-0 items-center justify-center rounded-lg bg-surface text-[10px] font-semibold text-text-2 ring-1 ring-line">
                  {fileKind(a.name)}
                </span>
                <span className="min-w-0 leading-tight">
                  <span className="block truncate text-[13px]">{a.name}</span>
                  <span className="mt-0.5 block text-xs text-muted tabular-nums">{fileSize(a.size)}</span>
                </span>
              </div>
            )}
          </Tip>
          <button type="button" aria-label={`Remove ${a.name}`} onClick={() => removeAttachment(a.id)}
            className="absolute -top-1.5 -right-1.5 flex size-5 items-center justify-center rounded-full bg-primary text-on-primary opacity-0 shadow-[var(--shadow)] transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
            <X size={11} strokeWidth={2.75} />
          </button>
        </li>
      ))}
    </ul>
  );
}

/** How long the button takes no click after it turned from Send into Stop, in ms. */
const STOP_AFTER = 400;

export function Composer() {
  const activity = useApp(composerActivity);
  const { draft, running, sending, switching, conn, project, projects, perm, enterOn, chat, files, comments, dragging, attaching, waits, queued, bangBusy, beside } = useApp(useShallow(s => ({
    queued: s.queue?.items.length ?? 0, beside: s.running ? null : besideAgents(s.queue, s.chat, boxPerm(s)),
    draft: s.draft, running: s.running, sending: s.sending, switching: s.switching, conn: s.conn, project: s.project, waits: holdsDraft(s),
    projects: s.projects, perm: boxPerm(s), enterOn: s.enterSends, chat: s.chat, files: s.attachments.length, comments: s.comments.filter(c => ownComment(c, s)).length, dragging: s.dragging, attaching: s.attaching, bangBusy: s.bangBusy,
  })));
  const box = useRef<HTMLTextAreaElement>(null);
  // Opening a chat (or a new one) puts the cursor in the message box.
  useEffect(() => { box.current?.focus(); }, [chat, project]);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = Math.min(el.scrollHeight, 260) + 'px';
  }, [draft]);
  const picker = usePicker(box, draft, enterOn);
  if (!projects.length) return null;
  const isRunning = running != null;
  // Gemini works in this chat: a typed message steers it or waits in the queue.
  const here = isRunning && running === chat;
  // Send turns into Stop where it stands: a click meant for Send must not stop a reply that began just before it.
  const stopFrom = useRef(0);
  useLayoutEffect(() => { stopFrom.current = here ? performance.now() + STOP_AFTER : 0; }, [here]);
  const typed = !!draft.trim();
  const bangMode = !here && draft.trimStart().startsWith('!');
  // While Gemini works here, comments alone can steer it or wait in the queue too.
  const steerable = typed || comments > 0;
  const ready = conn === 'connected';
  // Gemini works in another chat, messages already wait, or subagents work that this one cannot go beside
  // (another chat's, or in another mode): it joins the queue.
  const queues = !bangMode && ((isRunning && !here) || queued > 0 || beside === 'mode' || beside === 'other');
  const waitsFor = beside === 'mode' ? 'the subagents are done' : beside === 'other' ? 'another chat’s subagents are done' : 'Gemini is free';
  const canSend = !sending && !bangBusy && (here || (!attaching && !switching && !waits && !!project && (bangMode ? !!draft.trim().slice(1).trim() : (!!draft.trim() || files > 0 || comments > 0))));
  const proj = projects.find(p => p.id === project);
  // A chat without a project is not about a project.
  const name = proj?.plain ? null : proj?.name;
  // Ctrl+Enter always sends; Enter too unless turned off in Settings. While Gemini works, the keys
  // never stop it (only the Stop button does): Enter steers it with the typed message, Tab queues it.
  const onKey = (e: KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return;
    if (picker.onKey(e)) { e.preventDefault(); return; }
    // Up in an empty box brings back this chat's last sent message (never over a draft).
    if (e.key === 'ArrowUp' && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
      const last = recallLast(useApp.getState().messages, draft);
      if (last != null) {
        e.preventDefault();
        setDraft(last);
        requestAnimationFrame(() => box.current?.setSelectionRange(last.length, last.length));
        return;
      }
    }
    if (e.key === 'Tab' && here && typed && !e.shiftKey && !e.ctrlKey && !e.altKey) { e.preventDefault(); void sendWhileRunning('queue'); return; }
    if (e.key !== 'Enter') return;
    if (enterSends({ ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey }, enterOn)) {
      e.preventDefault();
      if (!here) void send();
      else if (steerable) void sendWhileRunning('steer');
    }
  };
  const small = 'inline-flex h-7 items-center gap-1 rounded-md px-2 text-xs font-medium text-text-2 hover:bg-raised hover:text-text';
  return (
    <div data-region="composer" className="relative mx-auto w-full max-w-[780px] px-8 pb-5 max-[559px]:px-4 max-[559px]:pb-3">
      <AboveBox>
        <StartupLine />
        <InterruptedChats />
        <CompactLine />
        <AskPill />
        <GoalSetupCard />
        <GoalProgressBar />
        <MediaGenConfirm />
        <UndoToast />
        <Notice />
        <RunningCommands />
        <WakeWaits />
        <PlanLine />
        <JumpPill />
      </AboveBox>
      
      <form
        data-perm={perm}
        onSubmit={e => { e.preventDefault(); if (performance.now() >= stopFrom.current) void send(); }}
        className={cx('composer-dock @container relative rounded-2xl border transition-[border-color,box-shadow] duration-120',
          dragging ? 'border-dashed border-accent ring-2 ring-accent/20' : bangMode ? 'border-accent/65 ring-2 ring-accent/15' : cx(
            perm === 'plan' ? 'border-plan/45 focus-within:border-plan/75 focus-within:ring-2 focus-within:ring-plan/15'
            : perm === 'auto' ? 'border-auto/45 focus-within:border-auto/75 focus-within:ring-2 focus-within:ring-auto/15'
            : perm === 'full_access' ? 'border-bad/45 focus-within:border-bad/75 focus-within:ring-2 focus-within:ring-bad/15'
            : 'border-line-2/85 focus-within:border-accent/45 focus-within:ring-2 focus-within:ring-accent/12'))}
      >
        {dragging && (
          <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-2xl bg-surface/90 text-sm font-medium text-accent">
            Drop files to attach them
          </div>
        )}
        <PickerList p={picker} />
        <QueueList />
        <Attachments />
        <PendingBangs />
        <Comments />
        {bangMode && (
          <div className="flex items-center gap-2 border-b border-line bg-fill/60 px-3.5 py-1.5 text-xs text-text-2">
            <SquareTerminal size={13} className="shrink-0 text-accent" aria-hidden="true" />
            <span className="font-medium text-text">Local shell command</span>
            <span className="truncate text-muted">Runs in this workspace and adds output to your next message.</span>
          </div>
        )}
        <label htmlFor="prompt" className="sr-only">Message</label>
        <textarea
          id="prompt"
          data-region-start
          ref={box}
          rows={1}
          value={draft}
          onChange={e => setDraft(e.target.value)}
          onKeyDown={onKey}
          onSelect={picker.sync}
          {...picker.field}
          onPaste={e => {
            const pasted = [...e.clipboardData.files];
            if (pasteAttaches([...e.clipboardData.types], pasted.length)) { e.preventDefault(); void pasteFiles(pasted); }
          }}
          placeholder={here ? 'Queue a message, or steer Gemini now' : queues ? `Queue a message for when ${waitsFor}` : beside === 'now' ? 'Message Gemini now, the subagents work on' : name ? `Ask Gemini to work on ${name}` : proj?.plain ? 'Ask Gemini anything' : 'Ask Gemini about this project'}
          className={cx('block max-h-[min(260px,30vh)] w-full resize-none bg-transparent px-4 pt-3.5 pb-1 leading-relaxed outline-none placeholder:text-muted',
            bangMode ? 'font-mono text-[13.5px]' : 'text-[14.5px]')}
        />
        {/* Wraps rather than pushing Send out of view in a very narrow window or at large text. */}
        <div className="flex min-w-0 flex-wrap items-center gap-1 gap-y-1 px-2.5 pb-2.5 pt-0.5">
          <IconButton label={files >= MAX_FILES ? `Gemini takes up to ${MAX_FILES} files per message` : 'Attach files (you can also paste or drop them)'}
            disabled={files >= MAX_FILES} onClick={() => void pickFiles()} className="size-8 rounded-lg text-text-2">
            <Plus size={16} />
          </IconButton>
          <ModelMenu />
          <ModeMenu />
          {activity ? (
            <span role="status" data-activity className="inline-flex h-7 shrink-0 items-center gap-1.5 px-2 text-xs font-medium text-text-2">
              <Mark size={16} className="motion-safe:animate-pulse" />
              {/* With Queue and Steer beside it, the word gives way first: the moving mark still says it. "Sending"
                  stays at every width: the thread shows nothing of the message yet. */}
              <span className={running ? (here && steerable ? '@max-2xl:sr-only' : '@max-md:sr-only') : undefined}>{activity}</span>
            </span>
          ) : (
            <Tip label="Gemini keeps working over several replies until a goal is met, within a turn limit you set (also /goal)">
              <button type="button" disabled={here} onClick={() => openGoalSetup(draft.trim())} className={trigger}>
                <Target size={14} /><span className="@max-md:sr-only">Goal</span>
              </button>
            </Tip>
          )}
          {/* One group, so a row that is too short moves it whole and Stop never lands alone at the left. */}
          <span data-send-group className="ml-auto flex items-center gap-1">
          <ContextRing />
          {here && steerable && (
            <>
              <Tip label={typed ? 'Send when Gemini has finished (Tab)' : 'Send when Gemini has finished'}>
                <button type="button" onClick={() => void sendWhileRunning('queue')} className={small}><ListPlus size={13} /><span className="@max-lg:sr-only">Queue</span></button>
              </Tip>
              <Tip label={`Give it to Gemini with its next step (${enterOn ? 'Enter' : 'Ctrl+Enter'})`}>
                <button type="button" onClick={() => void sendWhileRunning('steer')} className={small}><CornerDownLeft size={13} /><span className="@max-lg:sr-only">Steer</span></button>
              </Tip>
            </>
          )}
          <Tip label={here ? 'Stop' : bangMode ? (bangBusy ? 'Running local command…' : `Run local command (${enterOn ? 'Enter' : 'Ctrl+Enter'})`) : waits ? 'Sends once Gemini is ready' : !ready ? 'Send when ready: it goes out once Gemini is connected' : queues ? `Queue: it goes out when ${waitsFor} (${enterOn ? 'Enter' : 'Ctrl+Enter'})` : enterOn ? 'Send (Enter)' : 'Send (Ctrl+Enter)'}>
            <button
              type="submit"
              disabled={!canSend}
              aria-label={here ? 'Stop' : bangMode ? 'Run local command' : queues ? 'Queue' : 'Send'}
              className={cx('ml-1 inline-flex size-8 shrink-0 items-center justify-center rounded-full transition-[opacity,background-color,border-color,color] duration-120',
                here ? 'bg-raised text-text ring-1 ring-line-2 hover:bg-line'
                : canSend ? 'bg-primary text-on-primary shadow-[0_1px_2px_rgb(0_0_0/0.2)] hover:opacity-92'
                : 'border border-line bg-fill text-muted opacity-70')}
            >
              {here ? <Square size={11.5} fill="currentColor" /> : bangMode ? <SquareTerminal size={15} /> : queues ? <ListPlus size={15} /> : <ArrowUp size={15.5} strokeWidth={2.25} />}
            </button>
          </Tip>
          </span>
        </div>
      </form>
    </div>
  );
}
