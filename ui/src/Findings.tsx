// Actionable finding cards rendered under a "Review my changes" reply.
import { AlertTriangle, CheckCircle2, FileCode2, Info, ShieldAlert, Wrench } from 'lucide-react';
import type { FindingSeverity, ReviewFinding } from './review';
import { fixFinding, openFile } from './store';
import { Button, cx } from './ui';

const SEV_STYLE: Record<FindingSeverity, { label: string; pill: string; icon: typeof Info }> = {
  high: { label: 'High', pill: 'border-bad/35 bg-bad/10 text-bad', icon: ShieldAlert },
  medium: { label: 'Medium', pill: 'border-auto/35 bg-auto/12 text-auto', icon: AlertTriangle },
  low: { label: 'Low', pill: 'border-line-2 bg-fill text-text-2', icon: Info },
};

export function FindingCards({ findings, cleanReview }: { findings: ReviewFinding[]; cleanReview: boolean }) {
  if (!cleanReview && findings.length === 0) return null;
  if (cleanReview) {
    return (
      <section aria-label="Review findings" className="mt-3 flex items-center gap-2 rounded-xl border border-ok/35 bg-ok/[0.06] px-3.5 py-2.5 text-sm text-text">
        <CheckCircle2 size={15} className="shrink-0 text-ok" aria-hidden="true" />
        <span>No substantive issues found in this review.</span>
      </section>
    );
  }

  const high = findings.filter(f => f.severity === 'high').length;
  const medium = findings.filter(f => f.severity === 'medium').length;
  const low = findings.filter(f => f.severity === 'low').length;
  const summary = [high && `${high} high`, medium && `${medium} medium`, low && `${low} low`].filter(Boolean).join(', ');

  return (
    <section aria-label="Review findings" className="mt-3 flex flex-col gap-2">
      <div className="flex items-baseline justify-between gap-2 text-xs">
        <h3 className="font-semibold text-text">Review findings ({findings.length})</h3>
        <span className="text-muted tabular-nums">{summary}</span>
      </div>
      <ul className="flex flex-col gap-2">
        {findings.map((f, idx) => {
          const sev = SEV_STYLE[f.severity];
          const Icon = sev.icon;
          const loc = f.line ? `${f.file}:${f.line}` : f.file;
          return (
            <li key={`${f.file}-${f.line ?? 0}-${idx}`} className="rounded-xl border border-line bg-surface p-3.5 shadow-[var(--shadow)]">
              <div className="flex flex-wrap items-center gap-2">
                <span className={cx('inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium', sev.pill)}>
                  <Icon size={11} aria-hidden="true" />{sev.label}
                </span>
                <span className="min-w-0 flex-1 text-sm font-medium text-text">{f.title}</span>
                <button
                  type="button"
                  onClick={() => void openFile(f.file, f.line)}
                  className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-mono text-xs text-accent hover:bg-fill hover:underline"
                >
                  <FileCode2 size={12} aria-hidden="true" />{loc}
                </button>
              </div>
              <p className="mt-2 text-xs leading-relaxed text-text-2">{f.detail}</p>
              {f.fix && (
                <p className="mt-1.5 rounded-lg bg-fill px-2.5 py-1.5 text-xs leading-relaxed text-text-2">
                  <span className="font-medium text-text">Suggested fix: </span>{f.fix}
                </p>
              )}
              <div className="mt-2.5 flex justify-end">
                <Button className="h-7 px-2.5 text-xs" onClick={() => void fixFinding(f)}>
                  <Wrench size={12} aria-hidden="true" />Fix this one
                </Button>
              </div>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
