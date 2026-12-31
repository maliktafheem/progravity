// The message box: files, text, what Gemini may do, its model, how full its memory is, stop and send. The bar
// on top of it says what the app has to say about this chat, one row for each thing.
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ComponentProps, type KeyboardEvent, type ReactNode, type RefObject } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Popover } from '@base-ui/react/popover';
import { ClipboardList, FolderGit2, ArchiveRestore, ArrowDown, ArrowUp, AtSign, Check, ChevronDown, GitFork, Info, ListPlus, ListTodo, ChevronRight, MessageCircleQuestion, MessageSquareText, MessageSquareQuote, Paperclip, Plus, RotateCcw, Shrink, Square, SquareSlash, SquareTerminal, Target, X } from 'lucide-react';
import type { Perm } from './tauri';
import { AsideCard } from './Aside';
import { agentsLeft, elapsed, forYou, enterSends, fileKind, fileSize, findChat, hasUsage, latestPlan, levelsOf, menuNumber, ownComment, pasteAttaches, PERM_ICON, permTone, PERMS, planLine, recallSent, resetText, resetTime, sendChoice, styleName, tokenCount, waitingChats } from './logic';
import { boxPerm, chatCopyBack, chatPlace, dropChatCopy, openProjectFolder, worksIn, cancelMediaGen, isAsideCommand, openAside, confirmMediaGen, loadStyles, setStyle, styleOf, dismissUndoToast, goToRunning, holdsDraft, MAX_FILES, modelMenuOpened, openCommand, openGoalSetup, openHandoffDialog, openPaste, openSettings, pasteFiles, pick, pickFiles, removeAttachment, removeComment, runUndoToast, send, sendWhileRunning, setDraft, setPanelOpen, setPerm, showNotice, stopCommand, stopSnapshot, takePaste, toggleBangEntry, useApp } from './store';
import { foldsPaste, markAt, marksIn } from './pastes';
import { GoalProgressBar, GoalSetupCard } from './GoalBar';
import { QueueList } from './Input';
import { PickerList, usePicker } from './Picker';
import { StartupLine } from './Launch';
import { InterruptedChats } from './Interrupted';
import { InBackground, LongRunCheck, LooksAgain, WakeWaits } from './Wakes';
import { BarRow, Button, cx, IconButton, StatusMark, Tip } from './ui';

const trigger = 'inline-flex h-[30px] min-w-0 items-center gap-1.5 whitespace-nowrap rounded-[7px] px-2 text-sm text-text-2 transition-colors hover:bg-fill hover:text-text data-popup-open:bg-nav data-popup-open:text-text disabled:opacity-45';

export function MenuPopup({ children, label, side = 'top', align = 'start', finalFocus }: { children: ReactNode; label: string; side?: 'top' | 'bottom' | 'right'; align?: 'start' | 'end'; finalFocus?: ComponentProps<typeof Menu.Popup>['finalFocus'] }) {
  return (
    <Menu.Portal>
      <Menu.Positioner side={side} align={align} sideOffset={8} className="z-50 outline-none">
        {/* 1–9 pick a row, counted from the top across every group; a row that can't be picked does nothing. */}
        <Menu.Popup aria-label={label} finalFocus={finalFocus} className="pop max-h-[min(460px,var(--available-height))] w-[300px] overflow-y-auto py-1.5"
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
  const { modes, failed, choice, conn, sending, running } = useApp(useShallow(s => ({ modes: s.modes, failed: s.modesFailed, choice: s.choice, conn: s.conn, sending: s.sending, running: worksIn(s, s.chat) })));
  const { mode, level } = sendChoice(modes, choice);
  const levels = levelsOf(modes, mode);
  const retry = failed && conn === 'connected' && !running;
  return (
    <Menu.Root onOpenChange={open => { if (open) modelMenuOpened(); }}>
      {/* The tooltip names the model where a narrow composer shows only the icon. */}
      <Tip label={`${mode ?? 'Model'}${level ? ` ${level}` : ''}`}>
        <Menu.Trigger data-model-menu aria-keyshortcuts="Control+Shift+I" className={trigger} disabled={sending}>
          <span className="max-w-[200px] min-w-0 truncate @max-md:max-w-[112px]">{mode ?? 'Model'}{level && <span className="text-muted"> {level}</span>}</span>
          <ChevronDown size={13} className="shrink-0 text-muted" />
        </Menu.Trigger>
      </Tip>
      <MenuPopup label="Model and thinking level" align="end">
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

/** How Gemini answers here. The app's three styles and the user's own. */
function StyleChoices() {
  const { style, styles } = useApp(useShallow(s => ({ style: styleOf(s), styles: s.styles })));
  useEffect(() => { void loadStyles(); }, []);
  return (
    <>
      <Menu.RadioGroup value={style ?? ''} onValueChange={v => void setStyle((v as string) || null)}>
        <Choice value="" label="Normal" hint="No style" />
        {styles?.map(s => <Choice key={s.name} value={s.name} label={styleName(s.name)} hint={s.description ?? undefined} />)}
        {style && styles && !styles.some(s => s.name === style) && <Choice value={style} label={style} hint="Its file is gone, so it does nothing" disabled />}
      </Menu.RadioGroup>
      <Menu.Item className="menu-item mt-1 border-t border-line" onClick={() => openSettings('instructions', 'Answer styles')}>
        <span className="col-start-2 min-w-0">Write your own…</span>
      </Menu.Item>
    </>
  );
}

/** Stands beside the mode while the chat has a style, so that it is never a surprise. */
function StyleMenu() {
  const style = useApp(styleOf);
  if (!style) return null;
  return (
    <Menu.Root>
      <Tip label={`Answer style: ${styleName(style)}`}>
        <Menu.Trigger data-style-menu aria-label={`Answer style: ${styleName(style)}`} className={trigger}>
          <MessageSquareQuote size={14} className="shrink-0" />
          <span className="max-w-[120px] truncate @max-md:sr-only">{styleName(style)}</span>
          <ChevronDown size={13} className="text-muted" />
        </Menu.Trigger>
      </Tip>
      <MenuPopup label="How Gemini answers"><StyleChoices /></MenuPopup>
    </Menu.Root>
  );
}

/** What can go into a message, and the ways to write one that are not visible from an empty box. */
function AddMenu({ box, full, here }: { box: RefObject<HTMLTextAreaElement | null>; full: boolean; here: boolean }) {
  const style = useApp(styleOf), chat = useApp(s => !!s.chat);
  // A mark goes into the message with the cursor behind it, as if typed: the picker opens by itself.
  const into = useRef<number | 'goal' | 'aside' | null>(null);
  const type = (mark: '@' | '/' | '!') => {
    const text = useApp.getState().draft;
    const next = mark === '@' ? `${text}${text && !/\s$/.test(text) ? ' ' : ''}@` : mark + text;
    setDraft(next);
    into.current = mark === '@' ? next.length : 1;
  };
  return (
    <Menu.Root onOpenChange={open => { if (open) into.current = null; }}>
      <Tip label="Add files, commands or a goal">
        <Menu.Trigger data-add-menu aria-label="Add to the message" className="icon-btn"><Plus size={17} /></Menu.Trigger>
      </Tip>
      <MenuPopup label="Add to the message" finalFocus={() => {
        const at = into.current, el = box.current;
        if (at === 'goal') return document.getElementById('goal-objective');
        if (at === 'aside') return document.getElementById('aside') ?? false;
        if (at === null || !el) return true;
        requestAnimationFrame(() => el.setSelectionRange(at, at));
        return el;
      }}>
        <Menu.Item className="menu-item" disabled={full} onClick={() => void pickFiles()}>
          <Paperclip size={14} className="mt-0.5 text-muted" />
          <span className="min-w-0">Attach files…<span className="block text-xs text-muted">{full ? `A message takes ${MAX_FILES} files at most` : 'You can also paste or drop them'}</span></span>
        </Menu.Item>
        <Menu.Item className="menu-item" onClick={() => type('@')}>
          <AtSign size={14} className="mt-0.5 text-muted" /><span className="flex items-center justify-between gap-3">Mention a project file<kbd>@</kbd></span>
        </Menu.Item>
        <Menu.Item className="menu-item" onClick={() => type('/')}>
          <SquareSlash size={14} className="mt-0.5 text-muted" />
          <span className="min-w-0"><span className="flex items-center justify-between gap-3">Use a command<kbd>/</kbd></span><span className="block text-xs text-muted">Images, music, research, your prompts</span></span>
        </Menu.Item>
        <Menu.Item className="menu-item" disabled={here} onClick={() => type('!')}>
          <SquareTerminal size={14} className="mt-0.5 text-muted" />
          <span className="min-w-0"><span className="flex items-center justify-between gap-3">Run a shell command yourself<kbd>!</kbd></span><span className="block text-xs text-muted">Gemini sees its output next time</span></span>
        </Menu.Item>
        <Menu.Item className="menu-item" disabled={here} onClick={() => { into.current = 'goal'; openGoalSetup(useApp.getState().draft.trim()); }}>
          <Target size={14} className="mt-0.5 text-muted" />
          <span className="min-w-0">Work toward a goal…<span className="block text-xs text-muted">Gemini goes on by itself until it is met</span></span>
        </Menu.Item>
        <Menu.Item className="menu-item" disabled={!chat} onClick={() => { into.current = 'aside'; void openAside(); }}>
          <MessageCircleQuestion size={14} className="mt-0.5 text-muted" />
          <span className="min-w-0">Ask a side question…<span className="block text-xs text-muted">{chat ? 'Also while Gemini works. Not added to the chat' : 'Once this chat has begun'}</span></span>
        </Menu.Item>
        <Menu.SubmenuRoot>
          <Menu.SubmenuTrigger data-style-choice className="menu-item">
            <MessageSquareQuote size={14} className="mt-0.5 text-muted" />
            <span className="flex min-w-0 items-center justify-between gap-3">Answer style<span className="flex items-center gap-1 text-xs text-muted">{style ? styleName(style) : 'Normal'}<ChevronRight size={13} /></span></span>
          </Menu.SubmenuTrigger>
          <MenuPopup label="How Gemini answers" side="right"><StyleChoices /></MenuPopup>
        </Menu.SubmenuRoot>
      </MenuPopup>
    </Menu.Root>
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
        <Menu.Trigger data-mode-menu aria-keyshortcuts="Control+Shift+M" className={cx(trigger, perm === 'full_access' && 'text-bad hover:text-bad data-popup-open:text-bad')} disabled={sending}>
          <Icon size={14} className="shrink-0" />
          <span className="@max-xs:sr-only">{PERMS[perm].label}</span>
          <ChevronDown size={13} className="text-muted" />
        </Menu.Trigger>
      </Tip>
      <MenuPopup label="What Gemini may do">
        <Menu.RadioGroup value={perm} onValueChange={v => void setPerm(v as Perm)}>
          {(Object.keys(PERMS) as Perm[]).map(p => {
            const I = PERM_ICON[p];
            return <Choice key={p} value={p} label={PERMS[p].label} hint={PERMS[p].short} detail={PERMS[p].text}
              icon={<I size={14} className={permTone(p)} />} />;
          })}
        </Menu.RadioGroup>
      </MenuPopup>
    </Menu.Root>
  );
}

/** Shown when Gemini waits for an answer whose card is out of view: an approval or a usage-limit
 *  offer (scrolled away or in another chat), or the open chat's question, plan or subagent's approval
 *  scrolled away. */
function AskPill() {
  const { approval, chat, running, messages, request, asks } = useApp(useShallow(s => ({
    approval: waitingChats([], s.running, s.live, {}, s.others).length > 0, chat: s.chat, running: s.running, messages: s.messages, request: s.input?.request, asks: (s.chat && s.asks[s.chat]?.length) || 0,
  })));
  // One in another chat is named: pressing goes there.
  const elsewhere = useApp(s => { const id = waitingChats([], s.running, s.live, {}, s.others).find((id, _, all) => id !== s.chat && !all.includes(s.chat!)); return id ? chatPlace(s, id) : null; });
  const [away, setAway] = useState(false);
  const plan = !!request && request.staged == null;
  const open = plan || asks > 0;
  // Watch whether the waiting card stays inside the thread viewport via IntersectionObserver (zero scroll-event reflows).
  useEffect(() => {
    if (!approval && !open) { setAway(false); return; }
    const th = document.getElementById('thread');
    const card = th?.querySelector('[data-ask]');
    if (!th || !card || (approval && !open && chat !== running)) { setAway(true); return; }
    const measure = () => {
      const t = th.getBoundingClientRect(), c = card.getBoundingClientRect();
      setAway(c.bottom < t.top + 40 || c.top > t.bottom - 40);
    };
    measure();
    if (typeof IntersectionObserver === 'function') {
      const io = new IntersectionObserver(
        entries => {
          const e = entries[0];
          if (e) setAway(!e.isIntersecting);
        },
        { root: th, rootMargin: '-40px 0px -40px 0px', threshold: 0 },
      );
      io.observe(card);
      return () => io.disconnect();
    }
    th.addEventListener('scroll', measure, { passive: true });
    window.addEventListener('resize', measure);
    return () => { th.removeEventListener('scroll', measure); window.removeEventListener('resize', measure); };
  }, [approval, open, asks, chat, running, messages]);
  if (!away) return null;
  const go = async () => {
    if (approval && !open) await goToRunning();
    requestAnimationFrame(() => {
      const card = document.querySelector<HTMLElement>('[data-ask]');
      card?.scrollIntoView({ block: 'center' });
      // The card, not its first button: a second Enter must never approve anything.
      if (card) { card.tabIndex = -1; card.focus({ preventScroll: true }); }
    });
  };
  return (
    <Button variant="you" data-seek onClick={() => void go()} className="pointer-events-auto rounded-full px-4 shadow-[var(--pop-shadow)]">
      {elsewhere && !open ? <span className="max-w-[260px] truncate">{`Waiting in ${elsewhere}`}</span> : plan && !approval && request?.kind === 'plan' ? 'Gemini waits for you to approve its plan' : plan && !approval && request?.kind === 'agents' ? 'Subagents wait for you to start them' : 'Gemini waits for your answer'}
    </Button>
  );
}

/** Back to the end of the thread after scrolling up (new output keeps arriving below while Gemini works). */
function JumpPill() {
  const up = useApp(s => s.scrolledUp);
  if (!up) return null;
  return (
    <Tip label="Jump to latest">
      <button type="button" data-seek aria-label="Jump to latest" onClick={() => useApp.setState(s => ({ toBottom: s.toBottom + 1 }))}
        className="pointer-events-auto flex size-8 items-center justify-center rounded-full border border-line-2 bg-surface text-text-2 shadow-[var(--pop-shadow)] transition-colors hover:text-text">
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
    <section aria-label={running.length === 1 ? '1 command running' : `${running.length} commands running`} className="border-t border-line first:border-t-0">
      {shown.map(c => (
        <BarRow key={c.id} mark={<StatusMark status="work" size={14} />}
          actions={<>
            <span className="shrink-0 px-1.5 text-xs text-muted tabular-nums">{c.stopped ? 'Stopping' : elapsed(now - c.started_at)}</span>
            <Button variant="ghost" className="btn-sm" onClick={() => void openCommand(c.id)}>Output</Button>
            {!c.stopped && <Button variant="ghost" className="btn-sm hover:text-bad" aria-label={`Stop ${c.command}`} onClick={() => void stopCommand(c.id)}>Stop</Button>}
          </>}
          more={(c.background || c.watch) && !c.stopped && <InBackground c={c} />}>
          <span className="block truncate font-mono text-[12.5px] text-text">{c.command}</span>
          {c.last_line && <span data-last-line className="block truncate font-mono text-xs text-muted">{c.last_line}</span>}
        </BarRow>
      ))}
      {running.length > shown.length && <p className="pb-2 pl-10 text-xs text-muted">and {running.length - shown.length} more; each has its step in the conversation</p>}
    </section>
  );
}

/** The open chat works in a copy of the project, because another chat works in the folder, or its changes are still
 *  there and wait for the user (chat/apart.rs). */
function CopyLine() {
  const { chat, project, copy, works } = useApp(useShallow(s => ({ chat: s.chat, project: s.project, copy: findChat(s, s.chat)?.copy, works: worksIn(s, s.chat) || !!s.input?.queue.length })));
  const [asks, setAsks] = useState(false);
  useEffect(() => setAsks(false), [chat, works]);
  if (!copy || !chat || !project) return null;
  const files = copy.settles.length > 3 ? `${copy.settles.slice(0, 2).join(', ')} and ${copy.settles.length - 2} more` : copy.settles.join(', ');
  if (works) return (
    <BarRow data-copy="works" mark={<FolderGit2 size={14} />}>
      {files ? `The changes of this chat clash with the project in ${files}. Gemini settles that in its own copy.` : 'This chat works in its own copy of the project, because another one works in the folder. Its changes come back at the end.'}
    </BarRow>
  );
  return (
    <BarRow data-copy="kept" mark={<StatusMark status="you" />} actions={asks
      ? <><Button className="btn-sm" onClick={() => { setAsks(false); void dropChatCopy(chat); }}>Delete the copy</Button><Button variant="ghost" className="btn-sm" onClick={() => setAsks(false)}>Keep it</Button></>
      : <><Button variant="primary" className="btn-sm" onClick={() => void chatCopyBack(chat)}>Bring them back</Button><Button variant="ghost" className="btn-sm" onClick={() => void openProjectFolder(project, chat)}>Open its folder</Button><Button variant="ghost" className="btn-sm" onClick={() => setAsks(true)}>Delete the copy</Button></>}>
      <span className="text-text">{asks ? 'Delete the copy, with every change in it? This cannot be undone.' : 'The changes of this chat are still in its own copy, not in the project.'}</span>
      {!asks && copy.why && <span className="block text-muted">{forYou(copy.why)}</span>}
    </BarRow>
  );
}

/** After Compact, in a chat continued from another, or in one whose conversation is gone: the next message starts a fresh Gemini conversation. */
function CompactLine() {
  const { notes, fork, detached, here, snapshot } = useApp(useShallow(s => ({
    notes: s.compactNotes, fork: s.forkPreamble, detached: s.detached, here: s.running != null && s.running === s.chat,
    snapshot: s.chat == null ? undefined : s.snapshots[s.chat],
  })));
  if (snapshot == null && ((notes == null && fork == null && !detached) || here)) return null;
  const Icon = fork != null ? GitFork : detached ? ArchiveRestore : Shrink;
  return (
    <BarRow role="status" mark={snapshot != null ? <StatusMark status="work" /> : <Icon size={14} />}
      actions={snapshot != null && <Button variant="ghost" className="btn-sm" onClick={() => stopSnapshot(snapshot)}>Skip</Button>}>
      {snapshot != null ? <>Gemini writes notes for its next conversation.<span className="text-muted"> A message you send waits for them.</span></>
        : fork != null ? 'Your next message starts a new Gemini conversation with a summary of what is kept here.'
        : detached ? `${detached === 'bin' ? 'Back from the bin.' : 'Imported chat.'} Your next message starts a new Gemini conversation with a summary of this chat.`
        : `Your next message starts a new Gemini conversation with a summary of this chat${notes ? ' and your notes' : ''}.`}
    </BarRow>
  );
}

/** The app's last notice: a row of the message box's bar, or (`alone`) a card at the foot of a Settings page. */
export function Notice({ alone }: { alone?: boolean }) {
  const notice = useApp(s => s.notice);
  const ok = useApp(s => s.noticeOk);
  if (!notice) return null;
  // Good news has a quiet check, not the error colour, and is not announced as an alert.
  return (
    <BarRow role={ok ? 'status' : 'alert'} mark={<StatusMark status={ok ? 'ok' : 'bad'} />} className={cx(alone && 'pointer-events-auto rounded-xl border border-line-2 bg-pop shadow-[var(--pop-shadow)] first:border-t')}
      actions={<IconButton label="Dismiss" onClick={() => showNotice('')}><X size={14} /></IconButton>}>
      <span className="text-text">{notice}</span>
    </BarRow>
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
    <BarRow mark={<ListTodo size={14} />} actions={<Button variant="ghost" className="btn-sm" data-plan-line onClick={() => setPanelOpen(true)} aria-label={`Plan, ${line}. Open the panel`}>Plan</Button>}>
      <span className="block truncate">{line}</span>
    </BarRow>
  );
}

function UndoToast() {
  const toast = useApp(s => s.undoToast);
  if (!toast) return null;
  return (
    <BarRow role="status" mark={<StatusMark status="ok" className="text-muted!" />}
      actions={<>
        {/* The key shows in our own tooltip, never a native title. */}
        <Tip label={`${toast.actionLabel} (Ctrl+Z)`}>
          <Button className="btn-sm" onClick={() => void runUndoToast()} aria-keyshortcuts="Control+Z"><RotateCcw size={12} aria-hidden="true" />{toast.actionLabel}</Button>
        </Tip>
        <IconButton label="Dismiss" onClick={dismissUndoToast}><X size={14} /></IconButton>
      </>}>
      <span className="block truncate text-text">{toast.text}</span>
    </BarRow>
  );
}

/** Before /imagine, /video and /music: what is made, and how much of Gemini's usage is gone already. /deepresearch
 *  confirms on its plan card instead (ResearchCard). */
function MediaGenConfirm() {
  // Shown only in the chat it was asked in: another chat has its own mode and model.
  const { req, usage } = useApp(useShallow(s => ({ req: s.pendingMediaGen?.chat === s.chat && s.pendingMediaGen?.project === s.project ? s.pendingMediaGen : null, usage: s.usage })));
  if (!req || req.kind === 'research') return null;
  const what = req.kind === 'video' ? 'a video' : req.kind === 'music' ? 'music' : 'an image';
  const reset = hasUsage(usage) ? resetText(usage.current.resets) : null;
  const week = hasUsage(usage) && usage.weekly && usage.weekly.used >= 0 ? usage.weekly.used : null;
  return (
    <section aria-label={`Make ${what}`} onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancelMediaGen(); } }}
      className="ask border-t border-line px-3.5 py-3 text-sm first:border-t-0">
      <h3 className="flex items-center gap-2.5 font-semibold text-text"><StatusMark status="you" />Make {what} with Gemini?</h3>
      <p className="mt-1.5 line-clamp-3 pl-[26px] text-text">{req.prompt}</p>
      <p className="mt-1.5 pl-[26px] text-xs text-muted tabular-nums">
        This counts toward your Gemini usage. {hasUsage(usage)
          ? `Used so far: ${usage.current.used}%${reset ? `, ${reset[0].toLowerCase()}${reset.slice(1)}` : ''}.${week != null ? ` This week ${week}%.` : ''}`
          : 'How much is used is not known yet.'}
      </p>
      <div className="mt-2.5 flex items-center gap-1.5 pl-[26px]">
        <Button variant="you" autoFocus className="btn-sm" onClick={() => void confirmMediaGen()}>{`Make ${what}`}</Button>
        <Button variant="ghost" className="btn-sm" onClick={cancelMediaGen}>Cancel</Button>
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
  const said = `about ${tokenCount(context.tokens)} of ${tokenCount(context.window)} tokens`;
  const conversation = Math.max(0, context.tokens - context.unseen);
  const handoffAt = compactAt === undefined ? 900_000 : compactAt;
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tip label={full ? 'Chat memory is full' : `Chat memory ${pct}% full`}>
        <Popover.Trigger
          aria-label={`Chat memory: ${said}, ${full ? 'full' : `${pct}% of what Gemini can hold`}${context.estimated ? ', partly estimated' : ''}. Show details`}
          className={cx(trigger, 'gap-1.5 px-1.5 text-xs tabular-nums', high ? 'font-medium text-text' : 'text-muted')}
        >
          <svg viewBox="0 0 18 18" className="size-4 -rotate-90" aria-hidden="true">
            <circle cx="9" cy="9" r={r} fill="none" strokeWidth="2" className="stroke-line-2" />
            <circle cx="9" cy="9" r={r} fill="none" strokeWidth="2" strokeLinecap="round" className={high ? 'stroke-accent' : 'stroke-text-2'}
              strokeDasharray={`${around * share} ${around}`} />
          </svg>
          {pct}%
        </Popover.Trigger>
      </Tip>
      <Popover.Portal>
        <Popover.Positioner side="top" align="end" sideOffset={8} className="z-50 outline-none">
          <Popover.Popup aria-label="Chat memory" className="pop w-[320px] p-4 text-sm">
            <div className="flex items-baseline justify-between">
              <Popover.Title className="font-semibold text-text">Chat memory</Popover.Title>
              <span className="tabular-nums">{full ? 'Full' : `${pct}% full`}</span>
            </div>
            <p className="mt-1 text-text-2">What Gemini can keep in mind in this chat. {full ? 'It may no longer see the first messages.' : 'When it is full, it loses sight of the first messages.'}</p>
            <div role="progressbar" aria-label="Chat memory used" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}
              className="mt-3 h-1.5 overflow-hidden rounded-full bg-nav">
              <div className={cx('h-full rounded-full', high ? 'bg-accent' : 'bg-text-2')} style={{ width: `${pct}%` }} />
            </div>
            <dl className="mt-3 flex flex-col gap-1.5">
              {([['Messages, files and steps', tokenCount(conversation)], ["Gemini's own instructions", tokenCount(context.unseen)],
                ['Together', `${tokenCount(context.tokens)} of ${tokenCount(context.window)} tokens`], ['Shortened by itself at', handoffAt == null ? 'Never' : tokenCount(handoffAt)]] as const).map(([k, v]) => (
                <div key={k} className="flex justify-between gap-3"><dt className="text-muted">{k}</dt><dd className="tabular-nums">{v}</dd></div>
              ))}
            </dl>
            {context.estimated && <p className="mt-2 text-xs text-muted">Older replies, from before the counting started, are estimated.</p>}
            <div className="mt-3.5 flex items-center gap-1.5">
              {chat && compactNotes == null
                ? <Button className="btn-sm" onClick={() => { setOpen(false); openHandoffDialog(chat, 'compact'); }}><Shrink size={12} aria-hidden="true" />Shorten it now…</Button>
                : <span className="text-muted">{compactNotes != null ? 'Shortened with your next message' : ''}</span>}
              <Button variant="ghost" className="btn-sm" onClick={() => { setOpen(false); openSettings('general'); }}>Change when</Button>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** Pending inline `!` shell outputs, and text taken over from GitHub, queued to attach to the next prompt. */
function PendingBangs() {
  // What Gemini has read waits for nothing: only its card is still under the reply.
  const items = useApp(useShallow(s => s.pendingBangs.filter(b => !b.told)));
  if (!items.length) return null;
  const includedCount = items.filter(b => b.included).length;
  const pages = items.some(b => b.page);
  const one = pages ? 'attached text' : 'local shell output', several = `${one}s`;
  return (
    <section aria-label={pages ? 'Attached outputs' : 'Local shell outputs'} className="px-3.5 pt-3">
      <p className="mb-1 flex items-center gap-1.5 text-xs text-muted">
        <SquareTerminal size={12} aria-hidden="true" />
        {includedCount === 0
          ? `${items.length} ${items.length === 1 ? one : several} left out of your next message`
          : `${includedCount} ${includedCount === 1 ? `${one} goes` : `${several} go`} with your next message`}
      </p>
      <ul className="flex flex-col gap-1">
        {items.map(b => (
          <li key={b.id} className="flex h-8 items-center gap-2 rounded-lg bg-fill pr-0.5 pl-2.5">
            <code className={cx('min-w-0 flex-1 truncate font-mono text-[12.5px]', !b.included && 'text-muted line-through')}>{b.page ? '' : '! '}{b.command}</code>
            {!b.page && <span className={cx('shrink-0 text-xs tabular-nums', b.exit_code === 0 ? 'text-muted' : 'text-bad')}>
              {b.exit_code === 0 ? 'exit 0' : b.exit_code != null ? `exit ${b.exit_code}` : 'timeout'}
            </span>}
            <Button variant="ghost" className="btn-sm" onClick={() => void toggleBangEntry(b.id, !b.included)}>{b.included ? 'Leave out' : 'Put back'}</Button>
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
    <section aria-label={items.some(c => c.file) ? 'Your comments' : 'Comments on the changes'} className="px-3.5 pt-3">
      <p className="mb-1 flex items-center gap-1.5 text-xs text-muted"><MessageSquareText size={12} />{items.length === 1 ? '1 comment goes' : `${items.length} comments go`} with your next message</p>
      <ul className="flex flex-col gap-1">
        {items.map((c, i) => (
          <li key={c.id} className="group flex h-8 items-center gap-2 rounded-lg bg-fill pr-0.5 pl-2.5 text-sm">
            <span className="shrink-0 font-mono text-[12.5px] text-text-2">{c.path.split(/[\\/]/).pop()}:{c.line}{c.removed && ' (removed)'}</span>
            <span className="min-w-0 flex-1 truncate">{c.text}</span>
            <IconButton id={`comment-remove-${c.id}`} label="Remove this comment" className="size-7" onClick={() => remove(i)}><X size={13} /></IconButton>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Writes over the selection as typing does, so Ctrl+Z takes it back. */
function insertText(el: HTMLTextAreaElement, text: string) {
  el.focus();
  if (document.execCommand?.(text ? 'insertText' : 'delete', false, text)) return;
  const [from, to] = [el.selectionStart, el.selectionEnd];
  setDraft(el.value.slice(0, from) + text + el.value.slice(to));
  requestAnimationFrame(() => el.setSelectionRange(from + text.length, from + text.length));
}

/** The long pastes that stand as marks in the message: each can be read, put into the box in full, or dropped. */
function Pasted() {
  const { draft, pastes } = useApp(useShallow(s => ({ draft: s.draft, pastes: s.pastes })));
  const [open, setOpen] = useState<number | null>(null);
  const marks = marksIn(draft, pastes);
  if (!marks.length) return null;
  return (
    <section aria-label="Pasted text" className="px-3.5 pt-3">
      <ul className="flex flex-col gap-1">
        {marks.map(m => (
          <li key={m.n} className="rounded-lg bg-fill">
            <div className="flex h-8 items-center gap-2 pr-0.5 pl-2.5 text-sm">
              <ClipboardList size={13} className="shrink-0 text-muted" aria-hidden="true" />
              <span className="min-w-0 shrink-0 text-text-2">{m.mark.slice(1, -1)}</span>
              <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-muted">{pastes[m.n].trimStart().split('\n')[0].slice(0, 200)}</span>
              <Button variant="ghost" className="btn-sm" aria-expanded={open === m.n} onClick={() => setOpen(o => (o === m.n ? null : m.n))}>{open === m.n ? 'Hide' : 'Show'}</Button>
              <Tip label="Put the whole text into the message box"><button type="button" className="btn btn-ghost btn-sm" onClick={() => { openPaste(m.n, true); document.getElementById('prompt')?.focus(); }}>Unfold</button></Tip>
              <IconButton label={`Remove pasted text ${m.n}`} className="size-7" onClick={() => { openPaste(m.n, false); document.getElementById('prompt')?.focus(); }}><X size={13} /></IconButton>
            </div>
            {open === m.n && <pre tabIndex={0} className="max-h-52 overflow-auto border-t border-line px-3 py-2 font-mono text-[12.5px] leading-[1.5] whitespace-pre-wrap [overflow-wrap:anywhere]">{pastes[m.n]}</pre>}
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
    <ul aria-label="Attachments" className="flex flex-wrap gap-2 px-3.5 pt-3.5">
      {items.map(a => (
        <li key={a.id} className="group relative">
          <Tip label={<span className="block max-w-[320px] break-all">{a.name}<span className="opacity-70">, {fileSize(a.size)}</span></span>}>
            {a.preview ? (
              <img src={a.preview} alt={a.name} tabIndex={0} className="block size-14 rounded-xl object-cover ring-1 ring-line" />
            ) : (
              <div tabIndex={0} className="flex h-14 w-[196px] items-center gap-2.5 rounded-xl bg-fill py-2 pr-3 pl-2">
                <span className="flex h-full w-10 shrink-0 items-center justify-center rounded-lg bg-nav text-xs font-semibold text-text-2">
                  {fileKind(a.name)}
                </span>
                <span className="min-w-0 leading-tight">
                  <span className="block truncate text-sm">{a.name}</span>
                  <span className="mt-0.5 block text-xs text-muted tabular-nums">{fileSize(a.size)}</span>
                </span>
              </div>
            )}
          </Tip>
          <button type="button" aria-label={`Remove ${a.name}`} onClick={() => removeAttachment(a.id)}
            className="absolute -top-1.5 -right-1.5 flex size-5 items-center justify-center rounded-full bg-primary text-on-primary opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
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
  const { draft, talked, running, sending, switching, conn, project, projects, perm, enterOn, chat, files, comments, dragging, attaching, waits, queued, bangBusy, beside } = useApp(useShallow(s => ({
    queued: s.queue?.items.some(q => q.chat === s.chat) ?? false, beside: !!agentsLeft(s.agents)?.stop,
    draft: s.draft, talked: s.messages.length > 0, running: s.running, sending: s.sending, switching: s.switching, conn: s.conn, project: s.project, waits: holdsDraft(s),
    projects: s.projects, perm: boxPerm(s), enterOn: s.enterSends, chat: s.chat, files: s.attachments.length, comments: s.comments.filter(c => ownComment(c, s)).length, dragging: s.dragging, attaching: s.attaching, bangBusy: s.bangBusy,
  })));
  const box = useRef<HTMLTextAreaElement>(null);
  // Opening a chat (or a new one) puts the cursor in the message box.
  useEffect(() => { box.current?.focus(); }, [chat, project]);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    // Chromium/WebView2 natively sizes the textarea via CSS `field-sizing: content`, avoiding
    // synchronous `scrollHeight` reflow on every keystroke; keep JS fallback for engines without it.
    if (typeof CSS !== 'undefined' && CSS.supports?.('field-sizing', 'content')) return;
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
  const bangMode = draft.trimStart().startsWith('!');
  // While Gemini works here, comments alone can steer it or wait in the queue too.
  const steerable = typed || comments > 0;
  const bangReady = !!draft.trim().slice(1).trim();
  const ready = conn === 'connected';
  // Messages of this chat already wait, or the limit is used up: it joins the queue.
  const hold = useApp(s => (s.queue?.paused && s.queue.items.length ? 'you press Continue' : s.queue?.held ? `the usage limit resets${s.queue.held_until ? `, ${resetTime(s.queue.held_until)}` : ''}` : null));
  const queues = !bangMode && (queued || !!hold);
  const waitsFor = hold ?? 'Gemini is free';
  // A message can go into the reply while an own command runs beside it.
  const canSend = !sending && (here ? !bangMode || (!bangBusy && bangReady)
    : !bangBusy && !attaching && !switching && !waits && !!project && (bangMode ? bangReady : !!draft.trim() || files > 0 || comments > 0));
  const proj = projects.find(p => p.id === project);
  // Ctrl+Enter always sends; Enter too unless turned off in Settings. While Gemini works, the keys
  // never stop it (only the Stop button does): Enter steers it with the typed message, Tab queues it.
  const onKey = (e: KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return;
    if (picker.onKey(e)) { e.preventDefault(); return; }
    const plain = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey, el = box.current;
    // Up in an empty box brings back this chat's last sent message, and Up again an older one (never over a draft).
    // Inside a message of several lines the arrows move the cursor first.
    if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && plain && el && el.selectionStart === el.selectionEnd
      && (el.selectionStart === 0 || el.selectionStart === draft.length)) {
      const sent = recallSent(useApp.getState().messages, draft, e.key === 'ArrowUp' ? 1 : -1);
      if (sent != null) {
        e.preventDefault();
        setDraft(sent);
        requestAnimationFrame(() => box.current?.setSelectionRange(sent.length, sent.length));
        return;
      }
    }
    // A folded paste goes as a whole.
    if ((e.key === 'Backspace' || e.key === 'Delete') && plain && el && el.selectionStart === el.selectionEnd) {
      const m = markAt(draft, useApp.getState().pastes, el.selectionStart, e.key === 'Backspace');
      if (m) { e.preventDefault(); el.setSelectionRange(m.from, m.to); insertText(el, ''); return; }
    }
    if (e.key === 'Tab' && here && typed && !bangMode && !e.shiftKey && !e.ctrlKey && !e.altKey) { e.preventDefault(); void sendWhileRunning('queue'); return; }
    if (e.key !== 'Enter') return;
    if (enterSends({ ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey }, enterOn)) {
      e.preventDefault();
      if (!here) void send();
      else if (steerable) void sendWhileRunning('steer');
    }
  };
  const how = enterOn ? 'Enter' : 'Ctrl+Enter';
  const [label, tip] = isAsideCommand(draft) && chat ? ['Ask at the side', `Ask at the side, not in the chat (${how})`]
    : bangMode ? ['Run local command', bangBusy ? 'The command is running' : `Run it (${how})`]
    : here ? ['Tell Gemini now', `Tell Gemini now, with its next step (${how})`]
    : queues ? ['Queue', `Goes out when ${waitsFor} (${how})`]
    : ['Send', waits ? 'Goes out once Gemini is ready' : !ready ? 'You can send now: it goes out once Gemini is connected' : `Send (${how})`];
  return (
    <div data-region="composer" className="relative mx-auto w-full max-w-[792px] px-6 pb-4 max-[559px]:px-4 max-[559px]:pb-3">
      {/* Over the end of the conversation, only while the reader is somewhere else in it. */}
      <div className="pointer-events-none absolute inset-x-0 bottom-full flex flex-col items-center gap-2 pb-3">
        <AskPill />
        <JumpPill />
      </div>
      {/* What the app has to say about this chat, on the box and in the page's own flow: it never covers a card or
          the end of a reply. */}
      <div data-bar className="mx-3 max-h-[45vh] overflow-y-auto rounded-t-xl border border-b-0 border-line-2 bg-panel empty:hidden max-[559px]:mx-2">
        <Notice />
        <UndoToast />
        <StartupLine />
        {/* The start page lists them itself. */}
        {chat != null && <InterruptedChats />}
        <GoalSetupCard />
        <GoalProgressBar />
        <RunningCommands />
        <LongRunCheck />
        <LooksAgain />
        <WakeWaits />
        <CompactLine />
        <PlanLine />
        <CopyLine />
        <QueueList />
        <MediaGenConfirm />
        <AsideCard />
      </div>
      <form
        data-perm={perm}
        onSubmit={e => { e.preventDefault(); if (here) void sendWhileRunning('steer'); else void send(); }}
        className={cx('composer-dock @container relative rounded-2xl border transition-[border-color,box-shadow] duration-120',
          dragging ? 'border-dashed border-accent' : bangMode ? 'border-accent' : perm === 'full_access' ? 'border-bad/50 focus-within:border-bad/80' : 'border-line-2 focus-within:border-control')}
      >
        {dragging && (
          <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-2xl bg-surface/90 text-sm font-medium text-accent">
            Drop files to attach them
          </div>
        )}
        <PickerList p={picker} />
        <Attachments />
        <PendingBangs />
        <Comments />
        <Pasted />
        {bangMode && (
          <div className="flex items-center gap-2 border-b border-line px-4 py-2 text-xs text-text-2">
            <SquareTerminal size={14} className="shrink-0 text-accent" aria-hidden="true" />
            <span className="shrink-0 font-medium text-text">Your own shell command</span>
            <span className="truncate text-muted">{here ? 'It runs now, beside Gemini. Gemini sees its output with your next message.' : 'It runs in this folder, and Gemini sees its output with your next message.'}</span>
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
            if (pasteAttaches([...e.clipboardData.types], pasted.length)) { e.preventDefault(); void pasteFiles(pasted); return; }
            const text = e.clipboardData.getData('text/plain');
            // Your own command runs as it stands.
            if (!bangMode && foldsPaste(text)) { e.preventDefault(); insertText(e.currentTarget, takePaste(text)); }
          }}
          placeholder={here ? 'Add something while Gemini works' : queues ? `Goes out when ${waitsFor}` : beside ? 'Message Gemini now, the subagents work on'
            : talked ? 'Reply, or give the next task' : proj?.plain ? 'Ask anything. Type / for a command' : 'Describe the task. Type @ for a file, / for a command'}
          className={cx('block max-h-[min(260px,30vh)] w-full resize-none bg-transparent px-4 pt-3.5 pb-1 leading-relaxed outline-none placeholder:text-muted',
            bangMode ? 'font-mono text-sm' : 'text-base')}
        />
        {/* Wraps rather than pushing Send out of view in a very narrow window or at large text. */}
        <div className="flex min-w-0 flex-wrap items-center gap-0.5 px-2 pt-0.5 pb-2">
          <AddMenu box={box} full={files >= MAX_FILES} here={here} />
          <ModeMenu />
          <StyleMenu />
          {/* One group, so a row that is too short moves it whole and Stop never lands alone at the left. */}
          <span data-send-group className="ml-auto flex min-w-0 items-center gap-0.5">
            {/* The conversation shows nothing of the message yet. */}
            {sending && !isRunning && !queued && <span role="status" data-activity className="flex shrink-0 items-center gap-1.5 px-1.5 text-xs text-text-2"><StatusMark status="work" size={14} />Sending</span>}
            <ModelMenu />
            <ContextRing />
            {here && steerable && !bangMode && (
              <Tip label={typed ? 'Send when this reply ends (Tab)' : 'Send when this reply ends'}>
                <button type="button" aria-label="Send when this reply ends" onClick={() => void sendWhileRunning('queue')} className={cx(trigger, 'shrink-0')}><ListPlus size={15} /><span className="@max-lg:sr-only">When it ends</span></button>
              </Tip>
            )}
            {here && (
              <Tip label="Stop Gemini">
                <button type="button" aria-label="Stop" onClick={() => { if (performance.now() >= stopFrom.current) void send(); }}
                  className="ml-1.5 inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-nav text-text transition-colors hover:bg-line-2">
                  <Square size={11} fill="currentColor" />
                </button>
              </Tip>
            )}
            {(!here || steerable) && (
              <Tip label={tip}>
                <button type="submit" disabled={!canSend} aria-label={label}
                  className={cx('ml-1.5 inline-flex size-8 shrink-0 items-center justify-center rounded-full transition-colors', canSend ? 'bg-primary text-on-primary hover:bg-[color-mix(in_srgb,var(--primary)_86%,var(--panel))]' : 'bg-nav text-muted')}>
                  {bangMode ? <SquareTerminal size={15} /> : queues && !here ? <ListPlus size={15} /> : <ArrowUp size={16} strokeWidth={2.25} />}
                </button>
              </Tip>
            )}
          </span>
        </div>
      </form>
    </div>
  );
}
