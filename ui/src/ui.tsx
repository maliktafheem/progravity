// Small shared pieces: buttons, the brand mark, tooltips, the segmented control and the switch.
import { Component, useEffect, useId, useRef, useState, type ComponentProps, type KeyboardEvent, type ReactElement, type ReactNode } from 'react';
import { Tooltip } from '@base-ui/react/tooltip';
import { RadioGroup } from '@base-ui/react/radio-group';
import { Radio } from '@base-ui/react/radio';
import { Switch } from '@base-ui/react/switch';
import { keep, kept, openLink, useApp } from './store';
import { tabKey } from './logic';

export const cx = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(' ');

/** `useState` for text typed into a card or a page: kept under `key` when that goes from the screen, also
 *  across a restart, until `keep(key)` drops it (sent, saved or cancelled). */
export function useKept<T>(key: string, empty: T): [T, (next: T | ((now: T) => T)) => void] {
  const now = useApp(s => s.kept[key]);
  return [now ? now.value as T : empty, next => keep(key, typeof next === 'function' ? (next as (now: T) => T)(kept<T>(key) ?? empty) : next)];
}

/** Focus is nowhere useful: on the page itself, or on a control that has gone or been disabled. */
export const focusLost = (a: Element | null) => !a || a === document.body || !a.isConnected || (a as HTMLButtonElement).disabled;

/** Call just before a change that disables or removes the control with focus (an answered card, a
 *  removed row). When focus was inside `box`, it goes to `to` (the message box unless said otherwise)
 *  once the change is on screen, unless the user has put it somewhere else meanwhile. */
export function keepFocus(box: Element | null | undefined, to: () => HTMLElement | null | undefined = () => document.getElementById('prompt')) {
  if (!box?.contains(document.activeElement)) return;
  requestAnimationFrame(() => { if (focusLost(document.activeElement)) to()?.focus(); });
}

/** The arrow keys, Home and End in a row of tabs (role="tab" inside `onKeyDown`'s element): the
 *  next tab is chosen and takes focus. Pair with `tabIndex={selected ? 0 : -1}` on each tab. */
export function onTabKeys(e: KeyboardEvent<HTMLElement>, at: number, count: number, pick: (i: number) => void) {
  const to = tabKey(e.key, at, count);
  if (to == null) return;
  e.preventDefault();
  pick(to);
  e.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')[to]?.focus();
}

/** Progravity's mark: a planet with a moon on a tilted orbit (the app icon without its tile). */
export function Mark({ size = 18, className }: { size?: number; className?: string }) {
  const id = useId();
  const orbit = { cx: 256, cy: 256, rx: 200, ry: 74, transform: 'rotate(-24 256 256)', fill: 'none', stroke: `url(#${id}g)`, strokeWidth: 24 };
  return (
    <svg width={size} height={size} viewBox="48 48 420 420" aria-hidden="true" className={className}>
      <defs>
        <linearGradient id={`${id}g`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#ffb547" />
          <stop offset="1" stopColor="#ff6a3d" />
        </linearGradient>
        <mask id={`${id}m`} maskUnits="userSpaceOnUse" x="0" y="0" width="512" height="512">
          <rect width="512" height="512" fill="#fff" />
          <circle cx="256" cy="256" r="122" fill="#000" />
        </mask>
        <clipPath id={`${id}c`}><rect x="-100" y="256" width="712" height="400" /></clipPath>
      </defs>
      <ellipse {...orbit} mask={`url(#${id}m)`} />
      <circle cx="256" cy="256" r="104" fill={`url(#${id}g)`} />
      <ellipse {...orbit} clipPath={`url(#${id}c)`} />
      <circle cx="436" cy="176" r="30" fill={`url(#${id}g)`} />
    </svg>
  );
}

type Variant = 'primary' | 'secondary' | 'ghost';

/** A web link. It opens only in the system browser (the core accepts http and https); a middle
 *  click or Shift+click must never open it in a new window of this app's browser engine. */
export function Link({ href, ...p }: ComponentProps<'a'> & { href: string }) {
  return <Tip label={href}><a href={href} {...p} onClick={e => { e.preventDefault(); openLink(href); }} onAuxClick={e => e.preventDefault()} /></Tip>;
}

export function Button({ variant = 'secondary', className, ...p }: ComponentProps<'button'> & { variant?: Variant }) {
  return (
    <button
      type="button"
      data-variant={variant}
      {...p}
      className={cx('btn', `btn-${variant}`, className)}
    />
  );
}

export function Tip({ label, children, side = 'top', disabled }: { label: ReactNode; children: ReactElement; side?: 'top' | 'bottom' | 'left' | 'right'; disabled?: boolean }) {
  return (
    <Tooltip.Root disabled={disabled}>
      <Tooltip.Trigger render={children} />
      <Tooltip.Portal>
        {/* Above menus and dialogs (z-50) and the right-click menu (z-[60]): a tip can belong to an item inside them. */}
        <Tooltip.Positioner side={side} sideOffset={6} className="z-[70]">
          <Tooltip.Popup className="tip pop">{label}</Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

/** An icon-only button. The label is its accessible name and its tooltip. */
export function IconButton({ label, children, className, tipSide, ...p }: ComponentProps<'button'> & { label: string; tipSide?: 'top' | 'bottom' | 'left' | 'right' }) {
  return (
    <Tip label={label} side={tipSide}>
      <button
        type="button"
        aria-label={label}
        {...p}
        className={cx('icon-btn', className)}
      >
        {children}
      </button>
    </Tip>
  );
}

export const Kbd = ({ children }: { children: ReactNode }) => <kbd>{children}</kbd>;

export interface Segment<T extends string> { value: T; label: string; icon?: ReactNode }

/** A row of mutually exclusive choices (arrow keys move between them). */
export function Segmented<T extends string>({ value, onChange, items, label }: { value: T; onChange: (v: T) => void; items: Segment<T>[]; label: string }) {
  return (
    <RadioGroup data-segmented value={value} onValueChange={v => onChange(v as T)} aria-label={label} className="inline-flex max-w-full flex-wrap rounded-lg border border-line bg-fill/90 p-0.5">
      {items.map(it => (
        <Radio.Root
          key={it.value}
          value={it.value}
          data-segment
          className="inline-flex h-7 items-center gap-1.5 rounded-[6px] px-2.5 text-[13px] font-medium text-text-2 transition-[background-color,color,box-shadow] duration-120 hover:text-text data-checked:bg-select data-checked:text-text data-checked:shadow-[var(--card-shadow)] data-checked:ring-1 data-checked:ring-line-2/80"
        >
          {it.icon}
          {it.label}
        </Radio.Root>
      ))}
    </RadioGroup>
  );
}

export function Toggle({ checked, onChange, label }: { checked: boolean; onChange: (on: boolean) => void; label: string }) {
  return (
    <Switch.Root
      data-switch
      checked={checked}
      onCheckedChange={on => onChange(on)}
      aria-label={label}
      // Track and thumb keep 3:1 against the page and each other in both themes (WCAG 1.4.11).
      className="relative inline-flex h-5 w-9 shrink-0 items-center rounded-full bg-muted p-0.5 transition-colors data-checked:bg-accent"
    >
      <Switch.Thumb data-switch-thumb className="size-4 rounded-full bg-panel shadow-sm transition-transform data-checked:translate-x-4" />
    </Switch.Root>
  );
}

/** One part of the window that fails to draw shows a short line in its place; the rest keeps working
 *  (a render error would otherwise blank the whole window). `what` names the part: "message", "panel". With
 *  `onClose` it is a dialog: the line floats over the page, and Close shuts the dialog. */
export class Safe extends Component<{ what: string; onClose?: () => void; children: ReactNode }, { error: string | null; copied: boolean }> {
  state = { error: null as string | null, copied: false };
  static getDerivedStateFromError(e: unknown) { return { error: e instanceof Error ? `${e.name}: ${e.message}` : String(e) }; }
  componentDidCatch(e: unknown, info: { componentStack?: string | null }) { console.error(`[Safe ${this.props.what}]`, e, info.componentStack); }
  render() {
    const { error, copied } = this.state, { onClose } = this.props;
    if (error == null) return this.props.children;
    const small = 'rounded-md px-1.5 py-0.5 font-medium text-text-2 hover:bg-fill hover:text-text';
    return (
      <div role="alert" className={cx('flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg border border-line px-3 py-2 text-xs text-muted',
        onClose ? 'fixed bottom-6 left-1/2 z-50 -translate-x-1/2 bg-surface shadow-[var(--pop-shadow)]' : 'my-2 bg-fill/60')}>
        <span>Couldn't show this {this.props.what}.</span>
        <button type="button" className={small} onClick={() => this.setState({ error: null })}>Try again</button>
        <button type="button" className={small} onClick={() => void navigator.clipboard.writeText(error).then(() => this.setState({ copied: true }))}>
          {copied ? 'Copied' : 'Copy details'}
        </button>
        {onClose && <button type="button" className={small} onClick={() => { onClose(); this.setState({ error: null }); }}>Close</button>}
      </div>
    );
  }
}

const SETUP_STEPS = ['Privacy', 'Connection', 'Gemini'] as const;

/** Where the first run is: the privacy notice, the stable address (or Skip), then Gemini's sign-in and
 *  setup. The workspace opens after the last. */
export function SetupSteps({ at }: { at: 0 | 1 | 2 }) {
  return (
    <ol aria-label="First-time setup" className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
      {SETUP_STEPS.map((label, i) => (
        <li key={label} aria-current={i === at ? 'step' : undefined}
          className={cx('flex items-center gap-1.5', i === at ? 'font-medium text-text' : i < at ? 'text-text-2' : 'text-muted')}>
          <span aria-hidden="true" className={cx('flex size-[18px] shrink-0 items-center justify-center rounded-full text-[10.5px] tabular-nums',
            i < at ? 'bg-ok/15 text-ok' : i === at ? 'bg-primary text-on-primary' : 'border border-line-2')}>
            {i < at ? <SetupCheck /> : i + 1}
          </span>
          <span>{label}{i < at && <span className="sr-only"> (done)</span>}</span>
          {i < SETUP_STEPS.length - 1 && <span aria-hidden="true" className="ml-0.5 h-px w-5 bg-line-2 max-sm:hidden" />}
        </li>
      ))}
    </ol>
  );
}

function SetupCheck() {
  return <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round"><path d="M2 5.2 4.1 7.2 8 3" /></svg>;
}

/** The drag edge between two columns, as VS Code's sash: the left-right resize cursor on an 8 px
 *  strip, a thin accent line on hover (after a moment) and while dragging, double-click for the
 *  default width, and the keyboard of a WAI-ARIA window splitter (arrows, Shift for bigger steps,
 *  Home, End, Enter to reset). While dragging it sets the column's width directly and saves once,
 *  on release, so nothing else renders on each move. `grow` is 1 when dragging right widens the
 *  column (the sidebar) and -1 when dragging left does (the panel). `gap`: the edge sits in the
 *  8 px gap before it, not on a column's border. */
export function Resizer({ label, value, min, max, reset, grow, target, onChange, gap }: {
  label: string; value: number; min: number; max: () => number; reset: number; grow: 1 | -1;
  target: () => HTMLElement | null | undefined; onChange: (w: number) => void; gap?: boolean;
}) {
  const [dragging, setDragging] = useState(false);
  const drag = useRef<{ x: number; w: number; last: number } | null>(null);
  const fit = (w: number) => Math.round(Math.min(Math.max(w, min), Math.max(min, max())));
  // Removed mid-drag (the window narrowed, the chat closed): the cursor goes back to normal.
  useEffect(() => () => { if (drag.current) document.documentElement.classList.remove('resizing'); }, []);
  const top = Math.max(min, max());
  const end = () => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    setDragging(false);
    document.documentElement.classList.remove('resizing');
    if (d.last !== value) onChange(d.last);
  };
  return (
    <div role="separator" aria-orientation="vertical" aria-label={label} aria-valuenow={Math.min(value, top)} aria-valuemin={min} aria-valuemax={top}
      tabIndex={0} data-resizer data-dragging={dragging || undefined} className="group relative z-20 w-0 shrink-0 outline-none"
      onPointerDown={e => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, w: value, last: value };
        setDragging(true);
        document.documentElement.classList.add('resizing');
      }}
      onPointerMove={e => {
        const d = drag.current;
        if (!d) return;
        d.last = fit(d.w + grow * (e.clientX - d.x));
        const el = target();
        if (el) el.style.width = `${d.last}px`;
      }}
      onPointerUp={end} onLostPointerCapture={end} onPointerCancel={end}
      onDoubleClick={() => onChange(reset)}
      onKeyDown={e => {
        const step = e.shiftKey ? 64 : 16;
        const to = e.key === 'ArrowRight' ? value + grow * step : e.key === 'ArrowLeft' ? value - grow * step
          : e.key === 'Home' ? min : e.key === 'End' ? max() : e.key === 'Enter' ? reset : null;
        if (to == null) return;
        e.preventDefault();
        onChange(fit(to));
      }}>
      <span aria-hidden="true" className={cx('absolute inset-y-0 w-2 cursor-col-resize touch-none', gap ? '-left-2' : '-left-1')}>
        <span className="absolute inset-y-3 left-1/2 w-[2px] -translate-x-1/2 rounded-full bg-accent opacity-0 transition-opacity duration-150 group-hover:opacity-70 group-hover:delay-300 group-focus-visible:opacity-100 group-data-[dragging]:opacity-100 group-data-[dragging]:delay-0" />
      </span>
    </div>
  );
}
