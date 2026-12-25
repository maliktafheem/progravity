// Shared layout rows for Settings sections (kept separate from Settings.tsx to break circular imports).
import type { ReactNode } from 'react';
import { cx } from './ui';

/** Settings that belong together: a name, what there is to know about them, and one row each. */
export function Group({ title, name = title, children, note, action }: { title: string; name?: string; children: ReactNode; note?: ReactNode; action?: ReactNode }) {
  return (
    <section data-setting={name} className="mb-9">
      <div className="mb-3 flex flex-wrap items-end gap-x-4 gap-y-2 px-0.5">
        <div className="min-w-0 flex-[1_1_260px]">
          <h2 className="text-base font-semibold">{title}</h2>
          {note && <p className="mt-0.5 max-w-[80ch] text-sm text-muted">{note}</p>}
        </div>
        {action}
      </div>
      <div className="card-surface divide-y divide-line overflow-hidden rounded-xl">{children}</div>
    </section>
  );
}

export function Row({ label, text, children }: { label: string; text?: ReactNode; children?: ReactNode }) {
  return (
    <div data-setting={label} className="flex flex-wrap items-center gap-x-8 gap-y-2.5 px-4 py-3.5">
      {/* The label keeps 220 px; a control that does not fit beside it moves below. */}
      <div className="min-w-0 flex-[1_1_220px]">
        <div className="text-sm font-medium">{label}</div>
        {text && <div className="mt-0.5 text-sm text-muted">{text}</div>}
      </div>
      {children}
    </div>
  );
}

/** A line in a group that says how things are, or that there is nothing yet. */
export const Line = ({ children, bad, ...p }: { children: ReactNode; bad?: boolean; tabIndex?: number; role?: string }) =>
  <p {...p} role={p.role ?? (bad ? 'alert' : undefined)} className={cx('px-4 py-3.5 text-sm outline-none', bad ? 'text-bad' : 'text-muted')}>{children}</p>;
