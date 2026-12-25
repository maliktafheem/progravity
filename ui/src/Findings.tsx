// The findings of a "Review my changes" reply: each one a row with its place and one way to act on it.
import { Wrench } from 'lucide-react';
import type { FindingSeverity, ReviewFinding } from './review';
import { fixFinding, fixFindings, openFile } from './store';
import { Button, cx, StatusMark } from './ui';

const SEVERITY: Record<FindingSeverity, string> = { high: 'High', medium: 'Medium', low: 'Low' };

export function FindingCards({ findings, cleanReview }: { findings: ReviewFinding[]; cleanReview: boolean }) {
  if (!cleanReview && findings.length === 0) return null;
  if (cleanReview) {
    return (
      <section aria-label="Review findings" className="card-surface mt-4 flex items-center gap-2.5 rounded-xl px-4 py-3 text-sm">
        <StatusMark status="ok" /><span>No substantive issues found in this review.</span>
      </section>
    );
  }
  const count = (s: FindingSeverity) => findings.filter(f => f.severity === s).length;
  const summary = (['high', 'medium', 'low'] as const).filter(count).map(s => `${count(s)} ${s}`).join(', ');
  return (
    <section aria-label="Review findings" className="card-surface mt-4 overflow-hidden rounded-xl text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-4 py-2.5">
        <h3 className="font-semibold">{findings.length === 1 ? '1 finding' : `${findings.length} findings`}</h3>
        <span className="flex items-center gap-3">
          <span className="text-muted tabular-nums">{summary}</span>
          {findings.length > 1 && <Button className="btn-sm" onClick={() => void fixFindings(findings)}><Wrench size={12} aria-hidden="true" />Fix all</Button>}
        </span>
      </div>
      <ul className="divide-y divide-line">
        {findings.map((f, idx) => (
          <li key={`${f.file}-${f.line ?? 0}-${idx}`} className="flex flex-col gap-1.5 px-4 py-3">
            <p className="text-base font-medium"><span className={cx('font-semibold', f.severity === 'high' ? 'text-bad' : 'text-text-2')}>{SEVERITY[f.severity]}: </span>{f.title}</p>
            <p className="text-text-2">{f.detail}</p>
            {f.fix && <p className="text-text-2"><span className="font-medium text-text">Suggested fix: </span>{f.fix}</p>}
            <div className="mt-1 flex flex-wrap items-center gap-2">
              <Button className="btn-sm" onClick={() => void fixFinding(f)}><Wrench size={12} aria-hidden="true" />Fix this one</Button>
              <button type="button" onClick={() => void openFile(f.file, f.line)}
                className="min-w-0 rounded-md px-1.5 py-1 text-left font-mono text-[12.5px] break-all text-accent hover:underline">{f.line ? `${f.file}:${f.line}` : f.file}</button>
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}
