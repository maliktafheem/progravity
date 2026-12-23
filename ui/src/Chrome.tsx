// The window's own chrome, so it matches the rest of the app: the title bar with our caption
// buttons, and our right-click menu in place of WebView2's. The core keeps Windows' Snap Layouts
// flyout with a native overlay over our maximize button (chrome.rs) and hands us WebView2's menu
// items (the `context-menu` event), so Cut, Paste and spelling suggestions run natively.
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { Menu } from '@base-ui/react/menu';
import { Copy, ExternalLink, PanelLeft } from 'lucide-react';
import { bridge, type ContextMenu as MenuRequest } from './tauri';
import { COMPACT_QUERY, openLink, toggleSidebar, useApp } from './store';
import { cx, IconButton, Mark } from './ui';

const COMPACT = window.matchMedia(COMPACT_QUERY);
const subscribeCompact = (on: () => void) => { COMPACT.addEventListener('change', on); return () => COMPACT.removeEventListener('change', on); };
/** A compact window: the sidebar folds away (COMPACT_QUERY). */
export function useCompact() { return useSyncExternalStore(subscribeCompact, () => COMPACT.matches); }

function useWindowState() {
  const [max, setMax] = useState(false);
  const [active, setActive] = useState(document.hasFocus());
  useEffect(() => {
    const sync = () => { void bridge.win.isMaximized().then(setMax); };
    sync();
    bridge.win.onResized(sync);
    const on = () => setActive(true), off = () => setActive(false);
    window.addEventListener('focus', on);
    window.addEventListener('blur', off);
    return () => { window.removeEventListener('focus', on); window.removeEventListener('blur', off); };
  }, []);
  return { max, active };
}

/** Glyphs drawn on a 10 px grid, in the stroke weight of the app's icons. */
const GLYPH = {
  min: <path d="M0 5.5h10" />,
  max: <rect x="0.5" y="0.5" width="9" height="9" rx="1.5" />,
  restore: <><rect x="0.5" y="2.5" width="7" height="7" rx="1.2" /><path d="M2.5 2.5V1.8A1.3 1.3 0 0 1 3.8.5h4.4A1.3 1.3 0 0 1 9.5 1.8v4.4a1.3 1.3 0 0 1-1.3 1.3h-.7" /></>,
  close: <path d="M.5.5l9 9M9.5.5l-9 9" />,
};

function Caption({ glyph, label, onClick, close, state, btnRef }: {
  glyph: keyof typeof GLYPH; label: string; onClick: () => void; close?: boolean;
  state?: { hover: boolean; pressed: boolean }; btnRef?: React.Ref<HTMLButtonElement>;
}) {
  return (
    <button ref={btnRef} type="button" aria-label={label} onClick={onClick} tabIndex={-1}
      data-hover={state?.hover || undefined} data-pressed={state?.pressed || undefined}
      className={cx('caption flex h-full w-[46px] items-center justify-center text-text-2 transition-colors duration-100',
        close ? 'caption-close' : 'hover:bg-fill hover:text-text data-hover:bg-fill data-hover:text-text active:bg-raised data-pressed:bg-raised')}>
      <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true">{GLYPH[glyph]}</svg>
    </button>
  );
}

/** The window's top bar: brand over the sidebar column, `children` over the work area, our caption
 *  buttons at the right. Pressing anywhere else drags the window; a double press maximizes. */
export function TitleBar({ children }: { children?: ReactNode }) {
  const { max, active } = useWindowState();
  const [snap, setSnap] = useState({ hover: false, pressed: false });
  const maxBtn = useRef<HTMLButtonElement>(null);
  const compact = useCompact();
  // The brand sits over the sidebar column when there is one; in a compact window the chat sidebar folds away.
  const sidebar = useApp(s => s.view === 'settings' || (s.sidebar && !compact));
  const shown = useApp(s => (compact ? s.navOpen : s.sidebar));
  // Not over the start or first-run privacy screen, which has no sidebar.
  const toggles = useApp(s => s.view === 'chat' && s.launched && !s.startup?.fatal && !s.startup?.steps.some(x => x.status === 'needs_user') && s.core != null && s.core.settings.privacyAccepted === true);
  const zoom = useApp(s => s.zoom);
  useEffect(() => { bridge.listen('chrome-snap', setSnap); }, []);
  // Tell the core where the maximize button is, so its overlay brings up Windows' Snap Layouts there.
  // The core scales by the display only, so the text size (page zoom) is applied here.
  useEffect(() => {
    const place = () => {
      const r = maxBtn.current?.getBoundingClientRect();
      if (r) bridge.invoke('chrome_snap', { rect: { x: r.x * zoom, y: r.y * zoom, width: r.width * zoom, height: r.height * zoom } }).catch(() => {});
    };
    place();
    window.addEventListener('resize', place);
    return () => { window.removeEventListener('resize', place); bridge.invoke('chrome_snap', { rect: null }).catch(() => {}); };
  }, [max, zoom]);
  return (
    <header data-inactive={!active || undefined}
      className="titlebar flex h-9 shrink-0 items-stretch bg-frame select-none"
      onMouseDown={e => {
        if (e.button !== 0 || (e.target as Element).closest('button, a, input, [data-no-drag]')) return;
        if (e.detail === 2) bridge.win.toggleMaximize(); else bridge.win.startDragging();
      }}>
      {/* Below 560 px (400 % zoom) the name gives way, so the bar still fits in 320 px. */}
      <div className={cx('flex shrink-0 items-center gap-2.5 pl-[18px] max-[559px]:pl-3', sidebar ? 'w-[var(--sidebar-now,264px)] pr-2 max-[719px]:w-[184px] max-[559px]:w-auto' : 'pr-1')}>
        <Mark size={16} />
        <span className="font-display text-[13px] font-semibold tracking-tight max-[559px]:sr-only">Progravity</span>
        {toggles && (
          <IconButton data-sidebar-toggle aria-expanded={compact ? shown : undefined} label={shown ? 'Hide the sidebar (Ctrl+B)' : 'Show the sidebar (Ctrl+B)'} tipSide="bottom" onClick={toggleSidebar}
            className={cx('size-7', sidebar && 'ml-auto')}><PanelLeft size={15} /></IconButton>
        )}
      </div>
      <div className="flex min-w-0 flex-1 items-center gap-2 pr-3 pl-[21px] text-[13px] max-[559px]:pr-1 max-[559px]:pl-2">{children}</div>
      <div className="flex shrink-0" role="group" aria-label="Window">
        <Caption glyph="min" label="Minimize" onClick={bridge.win.minimize} />
        <Caption glyph={max ? 'restore' : 'max'} label={max ? 'Restore' : 'Maximize'} onClick={bridge.win.toggleMaximize} state={snap} btnRef={maxBtn} />
        <Caption glyph="close" label="Close" onClick={bridge.win.close} close />
      </div>
    </header>
  );
}

/** WebView2's items we show, in its own order, with our labels and keys. Everything else (Back,
 *  Reload, Save as, Print, Inspect, …) is a browser's, not this app's. */
const SHOWN: Record<string, [string, string?]> = {
  undo: ['Undo', 'Ctrl Z'], redo: ['Redo', 'Ctrl Y'],
  cut: ['Cut', 'Ctrl X'], copy: ['Copy', 'Ctrl C'], paste: ['Paste', 'Ctrl V'],
  pasteAndMatchStyle: ['Paste as plain text', 'Ctrl Shift V'],
  selectAll: ['Select all', 'Ctrl A'], copyImage: ['Copy image'],
};
/** WebView2's spelling items reach a custom menu without their text, so the core asks Windows'
 *  spell checker instead (spell_suggest) and the fix is typed into the field like the user would. */
export interface Spelling { word: string; words: string[]; fix: (s: string) => void; add: () => void }

type Row = { key: string; label: string; keys?: string; icon?: ReactNode; run: () => void; disabled?: boolean; strong?: boolean } | 'sep';

export function menuRows(req: MenuRequest, pick: (command: number | null) => void, spell?: Spelling): Row[] {
  const rows: Row[] = [];
  const sep = () => { if (rows.length && rows[rows.length - 1] !== 'sep') rows.push('sep'); };
  const link = req.link;
  if (link && /^https?:/i.test(link)) {
    rows.push({ key: 'open-link', label: 'Open link', icon: <ExternalLink size={14} />, run: () => { pick(null); openLink(link); } });
    rows.push({ key: 'copy-link', label: 'Copy link', icon: <Copy size={14} />, run: () => { pick(null); void navigator.clipboard.writeText(link); } });
  }
  if (spell?.words.length) {
    sep();
    for (const w of spell.words) rows.push({ key: `s-${w}`, label: w, run: () => spell.fix(w), strong: true });
    rows.push({ key: 's-add', label: 'Add to dictionary', run: spell.add });
  }
  let group = -1;
  req.items.forEach((e, i) => {
    if (e.separator) { group = i; return; }
    const shown = SHOWN[e.name];
    if (!shown) return;
    if (group >= 0 || !rows.length) sep();
    group = -1;
    rows.push({ key: `c${e.id}`, label: shown[0], keys: shown[1], run: () => pick(e.id), disabled: !e.enabled });
  });
  while (rows[0] === 'sep') rows.shift();
  while (rows[rows.length - 1] === 'sep') rows.pop();
  return rows;
}

/** Our right-click menu, at the pointer, filled from WebView2's request. Exactly one answer goes
 *  back per request: the chosen command, or none when the menu closes without one. */
export function ContextMenuHost() {
  const [req, setReq] = useState<MenuRequest | null>(null);
  const [words, setWords] = useState<{ id: number; word: string; words: string[] } | null>(null);
  const answered = useRef(new Set<number>());
  const focus = useRef<HTMLElement | null>(null);
  // The newest request, and the one on screen: a request that another replaces still gets its answer.
  const latest = useRef(-1), shown = useRef<MenuRequest | null>(null);
  const answer = (r: MenuRequest, command: number | null) => {
    if (answered.current.has(r.id)) return;
    answered.current.add(r.id);
    setReq(cur => (cur?.id === r.id ? null : cur));
    // The command (Paste, a spelling fix) acts on the focused field, so give it its focus back first.
    focus.current?.focus({ preventScroll: true });
    bridge.invoke('context_menu_pick', { id: r.id, command }).catch(() => {});
  };
  useEffect(() => {
    bridge.listen('context-menu', async r => {
      latest.current = r.id;
      focus.current = document.activeElement as HTMLElement | null;
      // Chromium selects the word under the pointer; ask for suggestions before the menu shows.
      const word = r.editable ? r.selection?.trim() ?? '' : '';
      const found = /^[\p{L}\p{M}'’-]{2,64}$/u.test(word) ? (await bridge.invoke('spell_suggest', { word }).catch(() => null)) ?? [] : [];
      if (latest.current !== r.id) return answer(r, null);
      // (StrictMode registers this listener twice in development: the same request is not a newer one.)
      if (shown.current && shown.current.id !== r.id) answer(shown.current, null);
      shown.current = r;
      setWords(found.length ? { id: r.id, word, words: found } : null);
      setReq(r);
    });
  }, []); // eslint-disable-line react-hooks/exhaustive-deps -- answer uses refs and setState only
  const spell: Spelling | undefined = req && words?.id === req.id ? {
    ...words,
    fix: s => { answer(req, null); document.execCommand('insertText', false, s); },
    add: () => { answer(req, null); bridge.invoke('spell_add', { word: words.word }).catch(() => {}); },
  } : undefined;
  const rows = req ? menuRows(req, c => answer(req, c), spell) : [];
  useEffect(() => { if (req && !rows.length) answer(req, null); });
  if (!req || !rows.length) return null;
  const at = { getBoundingClientRect: () => DOMRect.fromRect({ x: req.x, y: req.y, width: 0, height: 0 }) };
  const icons = rows.some(r => r !== 'sep' && r.icon);
  return (
    <Menu.Root key={req.id} open modal={false} onOpenChange={open => { if (!open) answer(req, null); }}>
      <Menu.Portal>
        <Menu.Positioner anchor={at} side="bottom" align="start" sideOffset={2} collisionPadding={6} className="z-[60] outline-none">
          <Menu.Popup aria-label="Edit" className="pop min-w-[200px] max-w-[300px] py-1">
            {rows.map((r, i) => r === 'sep' ? <Menu.Separator key={`sep${i}`} className="mx-2 my-1 h-px bg-line" />
              : (
                <Menu.Item key={r.key} disabled={r.disabled} closeOnClick={false} onClick={r.run}
                  className="mx-1 flex h-[30px] items-center gap-2.5 rounded-md px-2.5 text-sm outline-none select-none data-disabled:opacity-45 data-highlighted:bg-raised">
                  {icons && <span className="flex size-4 shrink-0 items-center justify-center text-text-2">{r.icon}</span>}
                  <span className={cx('min-w-0 truncate', r.strong && 'font-semibold')}>{r.label}</span>
                  {r.keys && <span className="ml-auto shrink-0 pl-6 text-xs text-muted">{r.keys}</span>}
                </Menu.Item>
              ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
