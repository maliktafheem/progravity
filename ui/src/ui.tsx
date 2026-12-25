// Small shared pieces: buttons, the brand mark, tooltips, the segmented control and the switch.
import { Component, useEffect, useId, useRef, useState, type ComponentProps, type KeyboardEvent, type ReactElement, type ReactNode } from 'react';
import { Tooltip } from '@base-ui/react/tooltip';
import { RadioGroup } from '@base-ui/react/radio-group';
import { Radio } from '@base-ui/react/radio';
import { Switch } from '@base-ui/react/switch';
import { Dialog } from '@base-ui/react/dialog';
import { ShieldCheck, X } from 'lucide-react';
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

/** What something is doing: Gemini works, it waits for you, done, failed or cut off, paused or at a limit,
 *  not started, finished but not read yet. */
export type Status = 'work' | 'you' | 'ok' | 'bad' | 'hold' | 'todo' | 'new';
const STATUS_TONE: Record<Status, string> = { work: 'text-work', you: 'text-accent', ok: 'text-ok', bad: 'text-bad', hold: 'text-text-2', todo: 'text-muted', new: 'text-text' };
const ring = { cx: 8, cy: 8, r: 6.25, fill: 'none', stroke: 'currentColor', strokeWidth: 1.5 };
const stroke = { fill: 'none', stroke: 'currentColor', strokeWidth: 1.6, strokeLinecap: 'round', strokeLinejoin: 'round' } as const;

/** The one status mark of the app: a planet, its orbit and its moon. Every state has its own shape, so it
 *  reads without colour and in Windows contrast themes. Only the working one moves. The words beside it
 *  say the state; where there are none, pass `label`. */
export function StatusMark({ status, size = 16, className, label }: { status: Status; size?: number; className?: string; label?: string }) {
  return (
    <svg data-status={status} width={size} height={size} viewBox="0 0 16 16" {...(label ? { role: 'img', 'aria-label': label } : { 'aria-hidden': true })}
      className={cx('shrink-0', `mark-${status}`, STATUS_TONE[status], className)}>
      {status === 'work' && <><circle {...ring} opacity={0.4} /><circle cx="8" cy="8" r="2.6" fill="currentColor" /><g className="moon"><circle cx="8" cy="1.75" r="1.75" fill="currentColor" /></g></>}
      {status === 'you' && <><circle cx="8" cy="8" r="8" fill="var(--you)" /><path d="M8 4.2v4.6" stroke="#fff" strokeWidth="1.9" strokeLinecap="round" /><circle cx="8" cy="11.6" r="1.1" fill="#fff" /></>}
      {status === 'ok' && <><circle {...ring} /><path d="m5.3 8.2 1.9 1.9 3.6-4" {...stroke} /></>}
      {status === 'bad' && <><path d="M8 1.75A6.25 6.25 0 1 0 14.25 8" {...stroke} /><path d="m6 6 4 4m0-4-4 4" {...stroke} /></>}
      {status === 'hold' && <><circle {...ring} /><path d="M6.4 5.8v4.4M9.6 5.8v4.4" {...stroke} /></>}
      {status === 'todo' && <circle {...ring} strokeDasharray="1.6 3.3" strokeLinecap="round" />}
      {status === 'new' && <circle cx="8" cy="8" r="3.4" fill="currentColor" />}
    </svg>
  );
}

/** One line of the bar on the message box (Composer.tsx): a mark, what is so, and what can be done about it.
 *  `more` stands under the line. */
export function BarRow({ mark, actions, more, children, className, ...p }: { mark: ReactNode; actions?: ReactNode; more?: ReactNode } & ComponentProps<'section'>) {
  return (
    <section {...p} className={cx('border-t border-line text-sm text-text-2 first:border-t-0', className)}>
      <div className="flex min-h-10 flex-wrap items-center gap-x-2.5 py-[5px] pr-1.5 pl-3.5">
        <span className="flex min-w-0 flex-[1_1_16rem] items-start gap-2.5 py-1">
          <span className="flex h-[18px] w-4 shrink-0 items-center justify-center text-muted">{mark}</span>
          <span className="min-w-0 flex-1">{children}</span>
        </span>
        {actions && <span className="ml-auto flex max-w-full items-center gap-0.5">{actions}</span>}
      </div>
      {more}
    </section>
  );
}

/** A text field on a page or in a dialog. */
export const FIELD = 'h-8 rounded-lg border border-line-2 bg-surface px-2.5 text-sm text-text outline-none placeholder:text-muted focus:border-accent';

/** `you` answers Gemini, so there is one such button at a time; `primary` is a dialog's or a page's main one. */
type Variant = 'primary' | 'you' | 'secondary' | 'ghost';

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
    <RadioGroup data-segmented value={value} onValueChange={v => onChange(v as T)} aria-label={label} className="inline-flex max-w-full flex-wrap rounded-[9px] bg-nav p-0.5">
      {items.map(it => (
        <Radio.Root
          key={it.value}
          value={it.value}
          data-segment
          className="inline-flex h-7 items-center gap-1.5 rounded-[7px] px-3 text-sm font-medium text-text-2 transition-colors hover:text-text data-checked:bg-select data-checked:text-text"
        >
          {it.icon}
          {it.label}
        </Radio.Root>
      ))}
    </RadioGroup>
  );
}

export function Toggle({ checked, onChange, label, disabled }: { checked: boolean; onChange: (on: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <Switch.Root
      data-switch
      checked={checked}
      onCheckedChange={on => onChange(on)}
      disabled={disabled}
      aria-label={label}
      // Edge and thumb keep 3:1 against the page in both themes (WCAG 1.4.11); on, the track is filled and the thumb is across.
      className="group relative inline-flex h-5 w-9 shrink-0 before:absolute before:-inset-2 items-center rounded-full border border-control bg-fill px-[3px] transition-colors data-checked:border-you data-checked:bg-you data-disabled:opacity-40"
    >
      <Switch.Thumb data-switch-thumb className="size-3 rounded-full bg-control transition-transform data-checked:translate-x-4 data-checked:bg-white" />
    </Switch.Root>
  );
}

/** Something went wrong or waits: what happened, what is safe, what you can do. `you` is the one that needs an answer. */
export function Trouble({ status, title, children, safe, actions, label, className, ...p }: Omit<ComponentProps<'section'>, 'title'> & {
  status: Status; title: ReactNode; safe?: ReactNode; actions?: ReactNode; label?: string;
}) {
  return (
    <section aria-label={label} {...p} className={cx('mt-4 grid grid-cols-[16px_minmax(0,1fr)] gap-x-3 rounded-xl border px-4 py-3.5 text-sm', status === 'you' ? 'ask' : 'border-line-2', className)}>
      <StatusMark status={status} className="mt-[3px]" />
      <div className="flex min-w-0 flex-col gap-1.5 text-text-2">
        <h3 className="text-base font-semibold break-words text-text">{title}</h3>
        {children}
        {safe && <p className="flex items-start gap-2"><ShieldCheck size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" /><span className="min-w-0">{safe}</span></p>}
        {actions && <div className="mt-1.5 flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
    </section>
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
    const small = 'btn btn-ghost btn-sm';
    return (
      <div role="alert" className={cx('flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg border border-line px-3 py-2 text-sm text-text-2',
        onClose ? 'pop fixed bottom-6 left-1/2 z-50 -translate-x-1/2' : 'my-2')}>
        <span className="mr-auto">Could not show this {this.props.what}.</span>
        <button type="button" className={small} onClick={() => this.setState({ error: null })}>Try again</button>
        <button type="button" className={small} onClick={() => void navigator.clipboard.writeText(error).then(() => this.setState({ copied: true }))}>
          {copied ? 'Copied' : 'Copy details'}
        </button>
        {onClose && <button type="button" className={small} onClick={() => { onClose(); this.setState({ error: null }); }}>Close</button>}
      </div>
    );
  }
}

/** The frame of every dialog: its name, what it is about, the content, and its buttons at the foot. While
 *  `busy` nothing closes it. `className` sets the size; the content scrolls on its own unless `still`. */
export function Sheet({ open, onClose, title, sub, busy, buttons, className, still, initialFocus, finalFocus, children }: {
  open: boolean; onClose: () => void; title: ReactNode; sub?: ReactNode; busy?: boolean; buttons?: ReactNode; className?: string; still?: boolean;
  initialFocus?: ComponentProps<typeof Dialog.Popup>['initialFocus']; finalFocus?: ComponentProps<typeof Dialog.Popup>['finalFocus']; children: ReactNode;
}) {
  const box = useRef<HTMLDivElement>(null);
  return (
    <Dialog.Root open={open} onOpenChange={o => { if (!o && !busy) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="scrim" />
        {/* The keyboard starts on the main button, not on Close, where the dialog names no other place. */}
        <Dialog.Popup ref={box} initialFocus={initialFocus ?? (() => box.current?.querySelector<HTMLElement>('[data-variant="primary"]:not(:disabled)') ?? true)} finalFocus={finalFocus} aria-busy={busy || undefined}
          className={cx('pop sheet fixed top-1/2 left-1/2 z-50 flex max-h-[min(700px,calc(100vh-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden', className ?? 'w-[min(560px,calc(100vw-32px))]')}>
          <div className="flex shrink-0 items-start gap-3 pt-4 pr-3 pb-3 pl-5">
            <div className="min-w-0 flex-1">
              <Dialog.Title className="font-display text-md font-semibold tracking-tight [overflow-wrap:anywhere]">{title}</Dialog.Title>
              {sub && <p className="mt-0.5 truncate text-sm text-muted">{sub}</p>}
            </div>
            <Dialog.Close render={<IconButton label="Close (Esc)" disabled={busy} className="-mt-1" />}><X size={16} aria-hidden="true" /></Dialog.Close>
          </div>
          {still ? children : <div className="quiet-scroll flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-5 pt-1 pb-5 text-sm leading-relaxed text-text-2">{children}</div>}
          {buttons && <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line px-5 py-3.5">{buttons}</div>}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** One way of several, or one thing to take along: the box, its name and what it means. */
export function Choice({ label, text, className, ...input }: { label: ReactNode; text?: ReactNode } & Omit<ComponentProps<'input'>, 'children'>) {
  return (
    <label className={cx('flex items-start gap-2.5 text-sm', input.disabled && 'opacity-50', className)}>
      <input type="checkbox" {...input} className="mt-px" />
      <span className="min-w-0"><span className="text-text">{label}</span>{text && <span className="block text-muted">{text}</span>}</span>
    </label>
  );
}

/** The drag edge between two columns, as VS Code's sash: the left-right resize cursor on an 8 px
 *  strip, a thin accent line on hover (after a moment) and while dragging, double-click for the
 *  default width, and the keyboard of a WAI-ARIA window splitter (arrows, Shift for bigger steps,
 *  Home, End, Enter to reset). While dragging it sets the column's width directly and saves once,
 *  on release, so nothing else renders on each move. `grow` is 1 when dragging right widens the
 *  column (the sidebar) and -1 when dragging left does (the panel). */
export function Resizer({ label, value, min, max, reset, grow, target, onChange }: {
  label: string; value: number; min: number; max: () => number; reset: number; grow: 1 | -1;
  target: () => HTMLElement | null | undefined; onChange: (w: number) => void;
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
      <span aria-hidden="true" className="absolute inset-y-0 -left-1 w-2 cursor-col-resize touch-none">
        <span className="absolute inset-y-3 left-1/2 w-[2px] -translate-x-1/2 rounded-full bg-accent opacity-0 transition-opacity duration-150 group-hover:opacity-70 group-hover:delay-300 group-focus-visible:opacity-100 group-data-[dragging]:opacity-100 group-data-[dragging]:delay-0" />
      </span>
    </div>
  );
}

/** Renders children only in developer mode (`PROGRAVITY_DEVELOPER=1`), without pulling HarnessViews into non-developer bundles. */
export function IfDeveloper({ children }: { children: ReactNode }) {
  return useApp(s => s.developer) ? <>{children}</> : null;
}

/** A line of a diff or of output: a changed one shows its sign in the colour of the change. */
export function DiffText({ l }: { l: { kind?: 'add' | 'del' | 'hunk' | null; text: string } }) {
  return l.kind === 'add' || l.kind === 'del' ? <><span className="sign">{l.text[0]}</span>{l.text.slice(1)}</> : l.text || ' ';
}
