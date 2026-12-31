import { lazy, Suspense, type RefObject, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { useShallow } from 'zustand/react/shallow';
import { Tooltip } from '@base-ui/react/tooltip';
import { ArrowDownToLine, PanelRight, SquarePen, SquareTerminal } from 'lucide-react';
import { announcement, CHAT_MIN, columnMax, COLUMNS, findChat, PLAIN, isTextEntry, panelHasWork, nextRegion, shownChat, spokenOf } from './logic';
import { bridge } from './tauri';
import { answerQuit, needsYou, chatPlace, worksIn, chatIsEmpty, deleteChat, closeHandoffDialog, closeHarnessStart, closeRewindDialog, closeSettings, closeWorktreeDialog, setWidth, cycleChat, jumpToChatSlot, jumpToNextWaiting, NARROW_QUERY, newChat, openRewindDialog, openSettings, runUndoToast, selectChat, selectProject, setPalette, setNavOpen, setPanelOpen, stepZoom, toggleExpandedWork, toggleSidebar, toggleTerminal, useApp, wideView } from './store';
import { ProjectGoal } from './MainChat';
import { Composer } from './Composer';
import { Thread } from './Thread';
import { NewChat } from './NewChat';
import { Panel } from './Panel';
import { Launch } from './Launch';
import { PrivacyGate, SettingsLoadError } from './Privacy';
import { ChatMenu, Confirm, RenameRow, Sidebar } from './Sidebar';
import { ShortcutSheet } from './Shortcuts';
import { CommandPalette } from './Palette';
import { HandoffDialog } from './HandoffDialog';
import { RewindDialog } from './RewindDialog';
import { WorktreeDialog } from './WorktreeDialog';
import { QuitDialog } from './QuitDialog';
import { Bar, Captions, ContextMenuHost, SidebarToggle, useCompact } from './Chrome';
import { IconButton, IfDeveloper, Resizer, Safe, StatusMark, Tip } from './ui';
import { BrowseDialog, cancelBrowse } from './Browse';
import { applyTheme } from './theme';

// Lazy-loaded non-initial surfaces so release builds do not parse first-run, developer-only Harness²,
// or the ConPTY terminal until actually opened.
const ConnectionStep = lazy(() => import('./FirstRun').then(m => ({ default: m.ConnectionStep })));
const HarnessStartDialog = lazy(() => import('./HarnessViews').then(m => ({ default: m.HarnessStartDialog })));
const TerminalPane = lazy(() => import('./TerminalPane').then(m => ({ default: m.TerminalPane })));
const SettingsNav = lazy(() => import('./Settings').then(m => ({ default: m.SettingsNav })));
const SettingsPage = lazy(() => import('./Settings').then(m => ({ default: m.SettingsPage })));

/** Mounts TerminalPane lazily on first open and keeps it mounted so the ConPTY session stays warm. */
function LazyTerminal() {
  const open = useApp(s => s.terminalOpen);
  const [everOpened, setEverOpened] = useState(open);
  useEffect(() => { if (open && !everOpened) setEverOpened(true); }, [open, everOpened]);
  if (!everOpened) return null;
  return <Suspense fallback={null}><TerminalPane /></Suspense>;
}

export { applyTheme };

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

/** Other chats that wait for the user's decision, while the sidebar that lists them is not on screen; a click opens the first. */
function WaitingElsewhere() {
  const others = useApp(useShallow(s => needsYou(s).filter(id => id !== s.chat)
    .map(id => s.chats.find(c => c.id === id)).filter(c => !!c)));
  const first = others[0];
  const place = useApp(s => (first ? chatPlace(s, first.id) : ''));
  if (!others.length) return null;
  const label = others.length === 1 ? `Waiting in ${place}` : `${others.length} chats waiting`;
  return (
    <Tip label={others.length === 1 ? 'Open that chat' : `Opens ${place} first`}>
      <button type="button" onClick={() => { selectProject(first.project); void selectChat(first.id); }}
        className="flex h-[30px] max-w-[260px] min-w-0 items-center gap-1.5 rounded-[7px] px-2 text-xs font-semibold text-accent hover:bg-fill">
        {/* In a narrow window the chat's title needs the room: the mark and the count stay. */}
        <StatusMark status="you" /><span className="truncate max-[999px]:sr-only">{label}</span>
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
  const wide = useApp(s => wideView(s));
  // What the panel takes beside the chat: nothing when it opens over the chat or there is none.
  const panel = !usePanelColumn() ? 0 : wide ? widths.view : widths.panel;
  return <Resizer label="Resize the sidebar" value={widths.sidebar} min={COLUMNS.sidebar.min} reset={COLUMNS.sidebar.reset} grow={1}
    max={() => columnMax('sidebar', window.innerWidth, panel)}
    target={() => document.querySelector<HTMLElement>('[data-region="sidebar"]')} onChange={x => setWidth('sidebar', x)} />;
}

/** The panel's drag edge, on its border with the chat. Its lists and its wide views
 *  (a file, a diff, a subagent) keep a width each. */
function PanelEdge() {
  const wide = useApp(wideView);
  const widths = useApp(s => s.widths);
  const sidebar = useApp(s => s.sidebar);
  const c = wide ? 'view' : 'panel';
  return <Resizer label={wide ? 'Resize the panel view' : 'Resize the panel'} value={widths[c]} min={COLUMNS[c].min} reset={COLUMNS[c].reset} grow={-1}
    max={() => columnMax(c, window.innerWidth, sidebar ? widths.sidebar : 0)}
    target={() => document.querySelector<HTMLElement>('[data-region="panel"]')} onChange={x => setWidth(c, x)} />;
}

const closePanel = () => setPanelOpen(false);
const closeNav = () => setNavOpen(false);

const NO_TOOLS: never[] = [];
/** Whether the panel stands beside the chat. The user's word in this chat counts; without one it is there once
 *  the chat has something to show in it. In a narrow window it only ever opens over the chat. */
function usePanelColumn() {
  const narrow = useNarrow();
  const { messages, tools, agents, choice, on } = useApp(useShallow(s => ({
    messages: s.messages, tools: s.live && s.running === s.chat ? s.live.tools : NO_TOOLS, agents: s.agents.length,
    choice: s.panelChoice[s.chat ?? ''] as boolean | undefined, on: s.view === 'chat' && !!s.project,
  })));
  const work = useMemo(() => panelHasWork(messages, tools, agents), [messages, tools, agents]);
  return on && !narrow && (choice ?? work);
}
function PanelColumn() {
  return usePanelColumn() ? <><PanelEdge /><Panel /></> : null;
}

/** Opens and closes the panel: beside the chat, or over it in a narrow window. */
function PanelToggle() {
  const over = useApp(s => s.panelOpen);
  const narrow = useNarrow(), column = usePanelColumn();
  const project = useApp(s => s.project);
  if (!project) return null;
  const open = narrow ? over : column;
  return (
    <IconButton data-panel-toggle label={open ? 'Hide the panel' : 'Show the panel: plan, changes and files'} tipSide="bottom" aria-expanded={open} aria-pressed={open}
      onClick={() => setPanelOpen(!open)}><PanelRight size={16} aria-hidden="true" /></IconButton>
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
    const frame = requestAnimationFrame(() => (el?.querySelector<HTMLElement>('[data-back], [data-diff="open"]') ?? el?.querySelector<HTMLElement>('aside'))?.focus());
    return () => cancelAnimationFrame(frame);
  }, []);
  return (
    <div ref={box} className="absolute inset-y-0 right-0 z-30 flex max-w-full bg-panel shadow-[var(--pop-shadow)]"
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
    <div ref={box} className="absolute inset-y-0 left-0 z-50 flex shadow-[var(--pop-shadow)]"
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
        className="flex h-[30px] shrink-0 items-center gap-1.5 rounded-[7px] px-2 text-xs font-semibold text-accent hover:bg-fill">
        <ArrowDownToLine size={14} />Update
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
      onClick={toggleTerminal}>
      <SquareTerminal size={16} aria-hidden="true" />
    </IconButton>
  );
}

/** The open chat's title, its project and its menu. */
function ChatTitle() {
  const p = useApp(s => s.projects.find(x => x.id === s.project));
  const c = useApp(s => findChat(s, s.chat));
  const { main, running } = useApp(useShallow(s => ({ main: !!c && p?.main_chat === c.id, running: worksIn(s, c?.id) })));
  const empty = useApp(chatIsEmpty);
  const [mode, setMode] = useState<'' | 'confirm' | 'rename'>('');
  const box = useRef<HTMLSpanElement>(null);
  useEffect(() => setMode(''), [c?.id]);
  const back = () => { setMode(''); requestAnimationFrame(() => box.current?.querySelector('button')?.focus()); };
  useEffect(() => {
    if (mode !== 'confirm') return;
    const onDown = (e: PointerEvent) => { if (!box.current?.contains(e.target as Node)) setMode(''); };
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); back(); } };
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey, true);
    return () => { document.removeEventListener('pointerdown', onDown, true); document.removeEventListener('keydown', onKey, true); };
  }, [mode]);
  if (!c) return <span className="min-w-0 flex-1" />;
  // The start page has a heading of its own.
  const Title = empty ? 'span' : 'h1';
  if (mode === 'rename') return <span className="flex min-w-0 flex-1 items-center"><RenameRow c={c} done={back} className="max-w-[420px]" /></span>;
  return (
    // Grows from zero, so a narrow bar shortens the title before the buttons at its right.
    <span ref={box} className="relative flex min-w-0 flex-1 items-center text-sm">
      <Title className="min-w-0 truncate font-semibold">{c.title || 'Untitled chat'}</Title>
      {p && !p.plain && <span className="ml-2.5 max-w-[35%] shrink-0 truncate text-muted max-[559px]:sr-only">{p.name}</span>}
      {c.app && <Tip label={`The last message came from ${c.app}. You can write here too.`}><span tabIndex={0} data-app className="ml-2.5 max-w-[25%] shrink-0 truncate rounded-md bg-fill px-1.5 text-xs text-text-2 max-[559px]:sr-only">{c.app}</span></Tip>}
      <ChatMenu c={c} main={main} running={running} onRename={() => setMode('rename')} onDelete={() => setMode('confirm')} className="ml-1" />
      {mode === 'confirm' && (
        <span className="pop absolute top-9 right-0 z-50 w-[320px] max-w-[calc(100vw-32px)] sm:right-auto sm:left-0">
          <Confirm className="border-0 bg-transparent p-4" text="Delete here and in Gemini?" note={c.worktree ? 'You can bring the chat back here for 30 days, without its worktree.' : 'You can bring it back here for 30 days.'} action="Delete"
            onDo={() => { setMode(''); void deleteChat(c.id); }} onCancel={back} />
        </span>
      )}
    </span>
  );
}

/** The bar over the conversation, or over a Settings page. */
function MainBar() {
  const settings = useApp(s => s.view === 'settings');
  const folded = useApp(s => !s.sidebar);
  const compact = useCompact(), beside = usePanelColumn();
  if (settings) return <Bar as="header" last className="justify-end pl-4"><WaitingElsewhere /><UpdatePill /></Bar>;
  const alone = folded || compact;
  return (
    <Bar as="header" last={!beside} className={alone ? 'pr-2 pl-2.5' : 'pr-2 pl-6 max-[559px]:pl-4'}>
      {alone && <span className="mr-1.5 flex shrink-0"><SidebarToggle /><IconButton label="New chat (Ctrl+N)" tipSide="bottom" onClick={() => void newChat()} className="max-[439px]:hidden"><SquarePen size={16} /></IconButton></span>}
      <ChatTitle />
      {alone && <WaitingElsewhere />}<UpdatePill /><TerminalToggle /><PanelToggle />
    </Bar>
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
  const empty = useApp(s => s.projects.length > 0 && (!s.chat || chatIsEmpty(s)));
  return (
    <Tooltip.Provider delay={450}>
      <div className="relative flex h-full">
        {gating ? (
          <div className="flex min-w-0 flex-1 flex-col">
            <Safe what="screen">
              {fatal || (!coreLoaded && !coreError) ? <Launch />
                : coreError ? <SettingsLoadError message={coreError} />
                : needsPrivacy ? <PrivacyGate />
                : needsConnection ? <Suspense fallback={null}><ConnectionStep /></Suspense>
                : <Launch />}
            </Safe>
          </div>
        ) : (
          <>
            {view === 'settings' ? <Safe what="list of sections"><Suspense fallback={null}><SettingsNav /></Suspense></Safe> : sidebar && !compact && <><Safe what="sidebar"><Sidebar /></Safe><SidebarEdge /></>}
            <main style={{ minWidth: compact ? 0 : CHAT_MIN }} className="relative flex flex-1 flex-col overflow-hidden bg-panel">
              <Safe what="title"><MainBar /></Safe>
              {view === 'settings' ? <Suspense fallback={null}><SettingsPage /></Suspense> : <>
                {empty ? <Safe what="new chat"><NewChat /></Safe> : <><Safe what="project goal"><ProjectGoal /></Safe><OpenChat /><Safe what="message box"><Composer /></Safe></>}
                <Safe what="terminal"><LazyTerminal /></Safe><Announcer />
              </>}
            </main>
            {view === 'chat' && compact && navOpen && <Safe what="sidebar"><NavOverlay /></Safe>}
            {view === 'chat' && <Safe what="panel">{!narrow ? <PanelColumn /> : panelOpen && <PanelOverlay />}</Safe>}
          </>
        )}
        <Captions />
      </div>
      <Safe what="menu" onClose={() => {}}><ContextMenuHost /></Safe>
      <Safe what="folder dialog" onClose={cancelBrowse}><BrowseDialog /></Safe>
      {!gating && <>
        <Safe what="search" onClose={() => setPalette(false)}><CommandPalette /></Safe>
        <Safe what="dialog" onClose={closeHandoffDialog}><HandoffDialog /></Safe>
        <Safe what="dialog" onClose={closeRewindDialog}><RewindDialog /></Safe>
        <Safe what="dialog" onClose={closeWorktreeDialog}><WorktreeDialog /></Safe>
        <Safe what="dialog" onClose={closeHarnessStart}><IfDeveloper><Suspense fallback={null}><HarnessStartDialog /></Suspense></IfDeveloper></Safe>
      </>}
      <Safe what="question about quitting" onClose={() => void answerQuit(false)}><QuitDialog /></Safe>
      <Safe what="list of shortcuts" onClose={() => useApp.setState({ keys: false })}><ShortcutSheet /></Safe>
    </Tooltip.Provider>
  );
}
