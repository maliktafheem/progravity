// Pure UI primitives with no store dependency so lightweight secondary windows (Tray, Ask) never pull store.ts.
import { useId, type ComponentProps, type ReactElement, type ReactNode } from 'react';
import { Tooltip } from '@base-ui/react/tooltip';

export const cx = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(' ');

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

/** `you` answers Gemini, so there is one such button at a time; `primary` is a dialog's or a page's main one. */
type Variant = 'primary' | 'you' | 'secondary' | 'ghost';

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
