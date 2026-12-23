import { type RefObject, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { useShallow } from 'zustand/react/shallow';
import { Tooltip } from '@base-ui/react/tooltip';
import { ArrowDownToLine, Hand, PanelRight, SquareTerminal } from 'lucide-react';
import { announcement, CHAT_MIN, columnMax, COLUMNS, findChat, PLAIN, inputWaits, isTextEntry, nextRegion, shownChat, spokenOf, waitingChats } from './logic';
import { bridge } from './tauri';
import { answerQuit, chatIsEmpty, closeHandoffDialog, closeHarnessStart, closeRewindDialog, closeSettings, closeWorktreeDialog, setWidth, cycleChat, jumpToChatSlot, jumpToNextWaiting, NARROW_QUERY, newChat, openRewindDialog, openSettings, runUndoToast, selectChat, selectProject, setPalette, setNavOpen, setPanelOpen, stepZoom, toggleExpandedWork, toggleSidebar, toggleTerminal, useApp } from './store';
import { Composer } from './Composer';
import { Thread } from './Thread';
import { NewChat } from './NewChat';
import { Panel } from './Panel';
import { Launch } from './Launch';
import { PrivacyGate, SettingsLoadError } from './Privacy';
import { ConnectionStep } from './FirstRun';
import { Sidebar } from './Sidebar';
import { useCompact } from './Chrome';
import { SettingsNav, SettingsPage, ShortcutSheet } from './Settings';
import { CommandPalette } from './Palette';
import { HandoffDialog } from './HandoffDialog';
import { RewindDialog } from './RewindDialog';
import { WorktreeDialog } from './WorktreeDialog';
import { QuitDialog } from './QuitDialog';
import { HarnessStartDialog, IfDeveloper } from './HarnessViews';
import { TerminalPane } from './TerminalPane';
import { ContextMenuHost, TitleBar } from './Chrome';
import { cx, IconButton, Resizer, Safe, Tip } from './ui';
import { BrowseDialog, cancelBrowse } from './Browse';

/** Settings chooses the theme; "system" leaves it to Windows (CSS media query). */
export function applyTheme(theme: string) {
  if (theme === 'light' || theme === 'dark') document.documentElement.dataset.theme = theme;
  else delete document.documentElement.dataset.theme;
}

/** One hidden status line for screen readers: the open chat's turn started, needs a decision, ended
 *  or failed. The thread itself is not a live region, so streamed text is never read out. */
function Announcer() {
  const [say, setSay] = useState('');
  useEffect(() => {
    let prev = spokenOf(useApp.getState());
    let frame = 0;
    const off = useApp.subscribe(s => {
      const now = spokenOf(s);
      const text = announcement(prev, now);
      prev = now;
      // Cleared first, so the same sentence twice in a row is read again.
      if (text) { setSay(''); cancelAnimationFrame(frame); frame = requestAnimationFrame(() => setSay(text)); }
    });
    return () => { off(); cancelAnimationFrame(frame); };
  }, []);
  return <p role="status" className="sr-only">{say}</p>;
}

/** Gemini waits for the user in the open chat (an approval, a question). How long it has worked is said
 *  once, in the reply's own line, not here as well. */
function Waiting() {
  const waits = useApp(s => inputWaits(s.input) || (!!s.chat && waitingChats(s.chats, s.running, s.live, s.asks).includes(s.chat)));
  // Below 800 px the words give way to the hand: they pushed the chat's title away, and at 560 px the
  // panel button over the window buttons. Screen readers still hear them.
  return waits ? <span className="flex shrink-0 items-center gap-1.5 text-xs font-medium whitespace-nowrap text-auto"><Hand size={13} aria-hidden="true" /><span className="max-[799px]:sr-only">Waiting for you</span></span> : null;
}

/** Other chats that wait for the user's decision; a click opens the first of them. */
function WaitingElsewhere() {
  const others = useApp(useShallow(s => waitingChats(s.chats, s.running, s.live, s.asks).filter(id => id !== s.chat)
    .map(id => s.chats.find(c => c.id === id)).filter(c => !!c)));
  if (!others.length) return null;
  const first = others[0];
  const label = others.length === 1 ? `Waiting in ${first.title || 'Untitled chat'}` : `${others.length} chats waiting`;
  return (
    <Tip label={others.length === 1 ? 'Open that chat' : `Opens ${first.title || 'Untitled chat'} first`}>
      <button type="button" onClick={() => { selectProject(first.project); void selectChat(first.id); }}
        className="flex max-w-[260px] min-w-0 items-center gap-1.5 rounded-md border border-auto/35 bg-auto/[0.08] px-2 py-0.5 text-xs font-medium text-auto hover:bg-auto/15">
        {/* In a narrow window the chat's title needs the room: the hand and the count stay. */}
        <Hand size={13} className="shrink-0" /><span className="truncate max-[999px]:sr-only">{label}</span>
        <span className="hidden tabular-nums max-[999px]:inline" aria-hidden="true">{others.length}</span>
      </button>
    </Tip>
  );
}

// Below this width the panel folds away and opens over the chat (R4).
const NARROW = window.matchMedia(NARROW_QUERY);
const subscribeNarrow = (on: () => void) => { NARROW.addEventListener('change', on); return () => NARROW.removeEventListener('change', on); };
function useNarrow() { return useSyncExternalStore(subscribeNarrow, () => NARROW.matches); }

/** An overlay closes when focus moves on to the rest of the window (Tab past its end, F6, a click on
 *  the chat): it must not stay open over the control that now has focus. It watches where focus lands,
 *  not its own blur: the overlays come last in the page, so Tab past their end leaves the page first and
 *  comes back at the title bar, and that blur names no target. Popups (menus, tooltips) live outside
 *  #root, and the title bar's toggle closes it by itself. */
function useCloseWhenFocusLeaves(box: RefObject<HTMLElement | null>, close: () => void) {
  useEffect(() => {
    const landed = (e: FocusEvent) => {
      const to = e.target;
      if (to instanceof Element && box.current && !box.current.contains(to) && to.closest('#root') && !to.closest('[data-sidebar-toggle], [data-panel-toggle]')) close();
    };
    document.addEventListener('focusin', landed);
    return () => document.removeEventListener('focusin', landed);
  }, [box, close]);
}

/** The sidebar's drag edge, on its border with the chat (ui.tsx Resizer). */
function SidebarEdge() {
  const widths = useApp(s => s.widths);
  const wide = useApp(s => !!(s.panelFile || s.panelDiff || s.panelAgent || s.panelCommand || s.panelCheck || s.panelHarness));
  const project = useApp(s => !!s.project);
  // What the panel takes beside the chat: nothing when it opens over the chat or there is none.
  const narrow = useNarrow();
  const panel = narrow || !project ? 0 : wide ? widths.view : widths.panel;
  return <Resizer label="Resize the sidebar" value={widths.sidebar} min={COLUMNS.sidebar.min} reset={COLUMNS.sidebar.reset} grow={1}
    max={() => columnMax('sidebar', window.innerWidth, panel + 24)}
    target={() => document.querySelector<HTMLElement>('[data-region="sidebar"]')} onChange={x => setWidth('sidebar', x)} />;
}

/** The panel's drag edge, in the gap between the chat and the panel. Its lists and its wide views
 *  (a file, a diff, a subagent) keep a width each. */
function PanelEdge() {
  const project = useApp(s => s.project);
  const wide = useApp(s => !!(s.panelFile || s.panelDiff || s.panelAgent || s.panelCommand || s.panelCheck || s.panelHarness));
  const widths = useApp(s => s.widths);
  const sidebar = useApp(s => s.sidebar);
  if (!project) return null;
  const c = wide ? 'view' : 'panel';
  return <Resizer gap label={wide ? 'Resize the panel view' : 'Resize the panel'} value={widths[c]} min={COLUMNS[c].min} reset={COLUMNS[c].reset} grow={-1}
    max={() => columnMax(c, window.innerWidth, (sidebar ? widths.sidebar : 8) + 24)}
    target={() => document.querySelector<HTMLElement>('[data-region="panel"]')} onChange={x => setWidth(c, x)} />;
}

const closePanel = () => setPanelOpen(false);
const closeNav = () => setNavOpen(false);

/** In a narrow window: opens and closes the folded panel. */
function PanelToggle() {
  const open = useApp(s => s.panelOpen);
  const narrow = useNarrow();
  const project = useApp(s => s.project);
  if (!narrow || !project) return null;
  return (
    <IconButton data-panel-toggle label={open ? 'Hide the panel' : 'Show the panel: plan, changes, files and Git'} tipSide="bottom" aria-expanded={open}
      onClick={() => setPanelOpen(!open)} className={cx('size-7 shrink-0', open && 'bg-fill text-text')}><PanelRight size={15} /></IconButton>
  );
}

/** The folded panel, open over the chat. Opening moves focus into it; Esc closes it and gives focus
 *  back to the title bar's toggle. */
function PanelOverlay() {
  const box = useRef<HTMLDivElement>(null);
  useCloseWhenFocusLeaves(box, closePanel);
  useEffect(() => {
    const el = box.current;
    // A wide view opened from the thread lands on its Back button, as in a wide window.
    const frame = requestAnimationFrame(() => (el?.querySelector<HTMLElement>('[aria-label="Back to the panel"]') ?? el?.querySelector<HTMLElement>('aside'))?.focus());
    return () => cancelAnimationFrame(frame);
  }, []);
  return (
    <div ref={box} className="absolute inset-y-0 right-0 z-30 flex max-w-full pl-6"
      onKeyDown={e => {
        if (e.key !== 'Escape' || e.defaultPrevented || document.querySelector('[data-popup-open]')) return;
        setPanelOpen(false);
        document.querySelector<HTMLElement>('[data-panel-toggle]')?.focus();
      }}>
      <Panel />
    </div>
  );
}

/** The folded sidebar, open over the chat in a compact window. Choosing a chat or a new chat closes it;
 *  Esc closes it and gives focus back to the title bar's toggle. */
function NavOverlay() {
  const box = useRef<HTMLDivElement>(null);
  useCloseWhenFocusLeaves(box, closeNav);
  const where = useApp(s => `${s.project}/${s.chat}`);
  const first = useRef(where);
  useEffect(() => { if (where !== first.current) setNavOpen(false); }, [where]);
  useEffect(() => {
    const frame = requestAnimationFrame(() => (box.current?.querySelector<HTMLElement>('[aria-current="page"]') ?? box.current?.querySelector<HTMLElement>('button'))?.focus());
    return () => cancelAnimationFrame(frame);
  }, []);
  return (
    <div ref={box} className="absolute inset-y-0 left-0 z-30 flex rounded-r-[14px] bg-frame shadow-[var(--pop-shadow)]"
      onKeyDown={e => {
        if (e.key !== 'Escape' || e.defaultPrevented || document.querySelector('[data-popup-open]')) return;
        setNavOpen(false);
        document.querySelector<HTMLElement>('[data-sidebar-toggle]')?.focus();
      }}>
      <Sidebar />
    </div>
  );
}

/** A newer version waits; a click opens About, where it installs. */
function UpdatePill() {
  const version = useApp(s => s.update?.state === 'available' ? s.update.version : null);
  if (!version) return null;
  return (
    <Tip label={`Version ${version} is ready to install`}>
      <button type="button" onClick={() => openSettings('about')}
        className="flex shrink-0 items-center gap-1.5 rounded-md border border-accent/35 bg-accent/[0.08] px-2 py-0.5 text-xs font-medium text-accent hover:bg-accent/15">
        <ArrowDownToLine size={13} />Update
      </button>
    </Tip>
  );
}

/** Toggle button for the integrated ConPTY project terminal (Ctrl+`). */
function TerminalToggle() {
  const { open, project } = useApp(useShallow(s => ({ open: s.terminalOpen, project: s.project })));
  if (!project) return null;
  return (
    <IconButton label={open ? 'Hide terminal (Ctrl+`)' : project === PLAIN ? 'Show terminal (Ctrl+`)' : 'Show project terminal (Ctrl+`)'} tipSide="bottom" aria-pressed={open}
      onClick={toggleTerminal} className={cx('size-7 shrink-0', open && 'bg-fill text-text')}>
      <SquareTerminal size={15} aria-hidden="true" />
    </IconButton>
  );
}

/** What the title bar says over the work area: the project and chat, and whether Gemini works. */
function Title() {
  const view = useApp(s => s.view);
  const p = useApp(s => s.projects.find(x => x.id === s.project));
  const chat = useApp(s => s.chat);
  const c = useApp(s => findChat(s, s.chat));
  if (view === 'settings' || !p) return <span className="ml-auto flex items-center gap-3"><WaitingElsewhere /><UpdatePill /></span>;
  return (
    <>
      {/* Below 440 px (the smallest window at 200 % text) the chat's title takes the project's room too. */}
      <span className="max-w-[35%] shrink-0 truncate text-muted max-[439px]:sr-only">{p.name}</span>
      <span className="text-line-2 max-[439px]:hidden" aria-hidden="true">/</span>
      {/* Grows from zero, so a narrow bar shortens the title before the buttons at its right. */}
      <span className="min-w-0 flex-1 truncate font-medium">{chat ? c && (c.title || 'Untitled chat') : 'New chat'}</span>
      <span className="ml-auto flex min-w-0 items-center gap-2 pl-4"><Waiting /><WaitingElsewhere /><UpdatePill /><TerminalToggle /><PanelToggle /></span>
    </>
  );
}

const FOCUSABLE = 'button:not([disabled]), [href], input:not([disabled]), select, textarea, [tabindex]:not([tabindex="-1"])';

/** F6 and Shift+F6: focus moves to the next main region of the window (sidebar, conversation, message
 *  box, panel; in Settings its sections and page), as in Windows apps. A region lands on its marked
 *  start, its current item, itself when it takes focus, or its first control. */
export function cycleRegion(back: boolean) {
  const regions = [...document.querySelectorAll<HTMLElement>('#root [data-region]')];
  const at = regions.findIndex(r => r.contains(document.activeElement));
  const next = regions[nextRegion(regions.length, at, back)];
  if (!next) return;
  const target = next.querySelector<HTMLElement>('[data-region-start]') ?? next.querySelector<HTMLElement>('[aria-current="page"]')
    ?? (next.hasAttribute('tabindex') ? next : next.querySelector<HTMLElement>(FOCUSABLE));
  target?.focus();
}

function useShortcuts() {
  useEffect(() => {
    let lastEsc = 0;
    const onKey = (e: KeyboardEvent) => {
      const k = e.key.toLowerCase();
      // F6 moves between the main regions; not under a dialog, which keeps focus inside it.
      if (e.key === 'F6' && !e.ctrlKey && !e.altKey) {
        e.preventDefault();
        if (!document.querySelector('[role="dialog"], [role="menu"]')) cycleRegion(e.shiftKey);
      }
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && k === 'n') { e.preventDefault(); if (useApp.getState().projects.length) void newChat(); }
      else if (e.ctrlKey && k === ',') { e.preventDefault(); openSettings(); }
      // Text size: Ctrl+= (or Ctrl++), Ctrl+- and Ctrl+0, on the main keys and the number pad.
      else if (e.ctrlKey && !e.altKey && (e.key === '=' || e.key === '+')) { e.preventDefault(); stepZoom(1); }
      else if (e.ctrlKey && !e.altKey && e.key === '-') { e.preventDefault(); stepZoom(-1); }
      else if (e.ctrlKey && !e.altKey && e.key === '0') { e.preventDefault(); stepZoom(0); }
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && k === 'b' && useApp.getState().view === 'chat') {
        e.preventDefault();
        // Hiding the sidebar with focus in it would drop focus to the page: give it to the message box.
        const inside = !!document.activeElement?.closest('[aria-label="Projects and chats"]');
        flushSync(toggleSidebar);
        if (inside) document.getElementById('prompt')?.focus();
      }
      // The shortcut sheet; not over another dialog or an open menu (Ctrl+/ in the sheet closes it).
      else if (e.ctrlKey && !e.altKey && e.key === '/') {
        e.preventDefault();
        if (useApp.getState().keys || !document.querySelector('[role="dialog"], [role="menu"]')) useApp.setState(s => ({ keys: !s.keys }));
      }
      // Find in chat: open the bar (or select its words again) over a chat on screen, not under a dialog.
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && k === 'f') {
        e.preventDefault();
        if (!document.getElementById('thread') || document.querySelector('[role="dialog"]')) return;
        flushSync(() => {
          if (useApp.getState().find === null) useApp.setState({ find: '' });
          // In a narrow window the panel lies over the bar.
          if (NARROW.matches) setPanelOpen(false);
        });
        const box = document.getElementById('find') as HTMLInputElement | null;
        box?.focus(); box?.select();
      }
      // Command palette (Ctrl+K): searches chats and app actions.
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && k === 'k') {
        e.preventDefault();
        if (useApp.getState().palette || !document.querySelector('[role="dialog"], [role="menu"]')) setPalette(!useApp.getState().palette);
      }
      // Cycle active chats (Ctrl+Tab / Ctrl+Shift+Tab).
      else if (e.ctrlKey && !e.altKey && e.key === 'Tab') {
        e.preventDefault();
        if (!document.querySelector('[role="dialog"]')) void cycleChat(e.shiftKey ? -1 : 1);
      }
      // Jump to chat 1-9 (Ctrl+1..9).
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key >= '1' && e.key <= '9') {
        e.preventDefault();
        if (!document.querySelector('[role="dialog"]')) void jumpToChatSlot(Number(e.key));
      }
      // Jump to next chat waiting for your decision (Ctrl+Alt+A).
      else if (e.ctrlKey && e.altKey && !e.shiftKey && k === 'a') {
        e.preventDefault();
        if (!document.querySelector('[role="dialog"]')) void jumpToNextWaiting();
      }
      // Toggle folded/expanded work steps density (Ctrl+O).
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && k === 'o') {
        e.preventDefault();
        if (useApp.getState().view === 'chat' && !document.querySelector('[role="dialog"]')) toggleExpandedWork();
      }
      // Toggle integrated project terminal (Ctrl+`).
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key === '`') {
        e.preventDefault();
        if (useApp.getState().view === 'chat' && useApp.getState().project && !document.querySelector('[role="dialog"]')) toggleTerminal();
      }
      // The composer's mode menu (Ctrl+Shift+M) and model menu (Ctrl+Shift+I), as in Claude; 1–9 then pick a row.
      else if (e.ctrlKey && e.shiftKey && !e.altKey && (k === 'm' || k === 'i')) {
        if (useApp.getState().view !== 'chat' || document.querySelector('[role="dialog"], [role="menu"]')) return;
        const menu = document.querySelector<HTMLButtonElement>(k === 'm' ? '[data-mode-menu]' : '[data-model-menu]');
        if (!menu) return;
        e.preventDefault();
        if (!menu.disabled) menu.click();
      }
      // Ctrl+Z runs the Undo on the toast (archive, queue removal) while it shows; a text field keeps its own undo.
      else if (e.ctrlKey && !e.shiftKey && !e.altKey && k === 'z') {
        if (!useApp.getState().undoToast || isTextEntry(document.activeElement as HTMLElement | null) || document.querySelector('[role="dialog"]')) return;
        e.preventDefault();
        void runUndoToast();
      }
      else if (e.key === 'Escape' && !e.defaultPrevented && !e.isComposing && !document.querySelector('[data-popup-open], [role="dialog"], [role="menu"]')) {
        const st = useApp.getState();
        if (st.view === 'settings') {
          // In a text field Esc only leaves the field (it may have been meant for a spelling popup).
          if (isTextEntry(document.activeElement as HTMLElement | null)) document.querySelector<HTMLElement>('[data-region="settings-page"]')?.focus();
          else closeSettings();
          return;
        }
        if (st.view === 'chat' && st.chat && st.messages.length > 0 && st.find === null && !document.activeElement?.closest('[data-ask]')) {
          const now = Date.now();
          if (now - lastEsc <= 450) { lastEsc = 0; e.preventDefault(); openRewindDialog(st.chat); }
          else lastEsc = now;
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
}

/** The conversation, guarded per chat: an error in one is not on screen in the next. */
function OpenChat() {
  const chat = useApp(s => s.chat);
  return <Safe key={chat} what="chat"><Thread /></Safe>;
}

export function App() {
  const view = useApp(s => s.view);
  const theme = useApp(s => s.theme);
  const zoom = useApp(s => s.zoom);
  useEffect(() => { bridge.setZoom(zoom); }, [zoom]);
  useEffect(() => {
    applyTheme(theme);
    bridge.setTheme(theme === 'system' ? null : theme);
  }, [theme]);
  useShortcuts();
  // The core is told which chat is on screen (none on the Settings page or under the start screen);
  // it marks it read while the window has focus, and when the window gets focus back.
  const shown = useApp(shownChat);
  useEffect(() => { bridge.invoke('chat_seen', { chat: shown }).catch(() => {}); }, [shown]);
  const { launched, firstRun, relinking, needsUser, fatal, coreLoaded, coreError, needsPrivacy, needsConnection } = useApp(useShallow(s => ({
    launched: s.launched,
    firstRun: s.firstRun,
    relinking: s.relinking,
    needsUser: !!s.startup?.steps.some(x => x.status === 'needs_user'),
    fatal: !!s.startup?.fatal,
    coreLoaded: s.core != null,
    coreError: s.coreError,
    needsPrivacy: s.core != null && s.core.settings.privacyAccepted !== true,
    needsConnection: s.core != null && s.core.settings.connectionChosen === false && !s.relay,
  })));
  // A step that needs the user covers the workspace; Settings stays reachable for first-time setup.
  // A failed start covers everything: nothing else of the app is ready to use.
  // Wait for core settings before unlocking the workspace so the R7 privacy gate is never skipped.
  // A first run goes privacy, stable address (or Skip), then Gemini, and opens the workspace only
  // when everything is ready; the core starts nothing before the first two.
  const launching = fatal || !launched || firstRun || relinking || (needsUser && view !== 'settings') || (!coreLoaded && !coreError);
  const gating = launching || !!coreError || needsPrivacy || needsConnection;
  const sidebar = useApp(s => s.sidebar);
  const narrow = useNarrow();
  const panelOpen = useApp(s => s.panelOpen);
  const compact = useCompact();
  const navOpen = useApp(s => s.navOpen);
  // Widening the window puts the sidebar back in its column; the overlay is for compact windows only.
  useEffect(() => { if (!compact) setNavOpen(false); }, [compact]);
  // A chat without messages shows its message box in the middle (NewChat); with its first one, the box moves down.
  const newChat = useApp(s => s.projects.length > 0 && (!s.chat || chatIsEmpty(s)));
  return (
    <Tooltip.Provider delay={450}>
      <div className="flex h-full flex-col">
        <TitleBar>{!gating && <Safe what="title"><Title /></Safe>}</TitleBar>
        {gating ? (
          <div className="min-h-0 flex-1">
            <Safe what="screen">
              {fatal || (!coreLoaded && !coreError) ? <Launch />
                : coreError ? <SettingsLoadError message={coreError} />
                : needsPrivacy ? <PrivacyGate />
                : needsConnection ? <ConnectionStep />
                : <Launch />}
            </Safe>
          </div>
        ) : (
          <div className="relative flex min-h-0 flex-1">
            {view === 'settings' ? <Safe what="list of sections"><SettingsNav /></Safe> : sidebar && !compact ? <><Safe what="sidebar"><Sidebar /></Safe><SidebarEdge /></> : <div className="w-2 shrink-0" />}
            <main style={{ minWidth: compact ? 0 : CHAT_MIN }} className="panel-surface mr-2 mb-2 flex flex-1 flex-col overflow-hidden rounded-[14px]">
              {view === 'settings' ? <SettingsPage /> : <>
                {newChat ? <Safe what="new chat"><NewChat /></Safe> : <><OpenChat /><Safe what="message box"><Composer /></Safe></>}
                <Safe what="terminal"><TerminalPane /></Safe><Announcer />
              </>}
            </main>
            {view === 'chat' && compact && navOpen && <Safe what="sidebar"><NavOverlay /></Safe>}
            {view === 'chat' && <Safe what="activity panel">{!narrow ? <><PanelEdge /><Panel /></> : panelOpen && <PanelOverlay />}</Safe>}
          </div>
        )}
      </div>
      <Safe what="menu" onClose={() => {}}><ContextMenuHost /></Safe>
      <Safe what="folder dialog" onClose={cancelBrowse}><BrowseDialog /></Safe>
      {!gating && <>
        <Safe what="command palette" onClose={() => setPalette(false)}><CommandPalette /></Safe>
        <Safe what="dialog" onClose={closeHandoffDialog}><HandoffDialog /></Safe>
        <Safe what="dialog" onClose={closeRewindDialog}><RewindDialog /></Safe>
        <Safe what="dialog" onClose={closeWorktreeDialog}><WorktreeDialog /></Safe>
        <Safe what="dialog" onClose={closeHarnessStart}><IfDeveloper><HarnessStartDialog /></IfDeveloper></Safe>
      </>}
      <Safe what="question about quitting" onClose={() => void answerQuit(false)}><QuitDialog /></Safe>
      <Safe what="list of shortcuts" onClose={() => useApp.setState({ keys: false })}><ShortcutSheet /></Safe>
    </Tooltip.Provider>
  );
}
