// Pure logic for the read-only "Review my changes" workflow (Tier 1 #1):
// baseline check diffing, frozen review prompt generation, structured finding parsing, and "Fix this one" prompts.
import type { Block, CheckState, CheckSummary, ReviewBundle } from './tauri';

export type FindingSeverity = 'high' | 'medium' | 'low';

export interface ReviewFinding {
  severity: FindingSeverity;
  file: string;
  line?: number;
  title: string;
  detail: string;
  fix?: string;
}

export interface CheckDelta {
  name: string;
  state: CheckState;
  previous: CheckState | null;
  regressed: boolean;
}

/** Compares current project checks against the saved baseline to flag newly introduced failures. */
export function diffChecks(checks: CheckSummary[], baseline: Record<string, CheckState>): CheckDelta[] {
  return checks.map(c => {
    const previous = Object.hasOwn(baseline, c.name) ? baseline[c.name] : null;
    const regressed = (c.state === 'failed' || c.state === 'stopped') && (previous === 'passed' || previous === null);
    return { name: c.name, state: c.state, previous, regressed };
  });
}

export function snapshotCheckBaseline(checks: CheckSummary[]): Record<string, CheckState> {
  const out: Record<string, CheckState> = {};
  for (const c of checks) out[c.name] = c.state;
  return out;
}

/** Builds a frozen, read-only review prompt over the captured Git diff and latest check results. */
export function buildReviewPrompt(
  bundle: ReviewBundle,
  checks: CheckSummary[],
  baseline: Record<string, CheckState>,
): string {
  const scopeLabel = bundle.scope === 'base' && bundle.base
    ? `branch ${bundle.branch ?? 'HEAD'} against ${bundle.base}`
    : `uncommitted changes${bundle.branch ? ` on ${bundle.branch}` : ''}`;

  const fileLines = bundle.files.map(f => {
    const stats = f.binary ? 'binary' : `+${f.added} -${f.removed}`;
    return `- [${f.status}] ${f.path} (${stats})`;
  });

  const deltas = diffChecks(checks, baseline);
  const checkLines = deltas.map(d => {
    const note = d.regressed
      ? (d.previous ? ` [NEWLY REGRESSED from ${d.previous}]` : ' [FAILING]')
      : '';
    return `- ${d.name}: ${d.state}${note}`;
  });

  // Longer than any run of backticks in the diff, so nothing in it closes the block.
  const fence = '`'.repeat(Math.max(3, ...[...(bundle.diff ?? '').matchAll(/`+/g)].map(m => m[0].length + 1)));
  const parts: string[] = [
    `Review my ${scopeLabel} in read-only mode. Do not modify any files or run mutating commands.`,
    'Focus on real bugs, security/safety flaws, regressions, missing edge cases, and test gaps. Skip minor style nits.',
    '',
    `Changed files (${bundle.files.length}):`,
    ...fileLines,
  ];

  if (bundle.skipped_hidden > 0) {
    parts.push(`(${bundle.skipped_hidden} hidden or secret ${bundle.skipped_hidden === 1 ? 'file was' : 'files were'} omitted.)`);
  }

  if (checkLines.length > 0) {
    parts.push('', 'Latest project check results:', ...checkLines);
  }

  parts.push(
    '',
    'Frozen diff:',
    `${fence}diff`,
    bundle.diff || '(No text diff available.)',
    fence,
  );
  if (bundle.truncated) {
    parts.push('Note: the diff above was truncated to 24 KiB to fit the message queue budget; use read_file if you need more context on a changed file.');
  }

  parts.push(
    '',
    'Respond with a brief summary first, then end with a JSON array inside a ```progravity-findings code block.',
    'Each entry must use keys: "severity" ("high" | "medium" | "low"), "file" (project-relative path), optional "line" (positive integer), "title" (short summary), "detail" (why it matters), and optional "fix" (concrete fix).',
    'If there are no substantive findings, output `[]` inside ```progravity-findings.',
  );

  return parts.join('\n');
}

const SEVERITIES = new Set<FindingSeverity>(['high', 'medium', 'low']);

/** Validates a project-relative file path for review findings (allows extensionless names like Dockerfile and spaces). */
export function reviewFilePath(raw: string): string | null {
  const normalized = raw.trim().replaceAll('\\', '/').replace(/^\.\//, '');
  if (!normalized || normalized.length > 260) return null;
  if (normalized.startsWith('/') || normalized.endsWith('/') || /^[A-Za-z]:/.test(normalized)) return null;
  if (/[\x00-\x1f<>:"|?*]/.test(normalized)) return null;
  const parts = normalized.split('/');
  if (parts.some(p => !p || p === '.' || p === '..')) return null;
  return normalized;
}

function parseFindingList(raw: string): { findings: ReviewFinding[]; emptyExplicit: boolean } | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw.trim());
  } catch {
    return null;
  }
  if (!Array.isArray(parsed)) return null;
  if (parsed.length === 0) return { findings: [], emptyExplicit: true };
  const out: ReviewFinding[] = [];
  for (const item of parsed) {
    if (!item || typeof item !== 'object') continue;
    const r = item as Record<string, unknown>;
    const sevRaw = typeof r.severity === 'string' ? r.severity.toLowerCase().trim() : 'medium';
    const severity: FindingSeverity = SEVERITIES.has(sevRaw as FindingSeverity) ? (sevRaw as FindingSeverity) : 'medium';
    const rawFile = typeof r.file === 'string' ? r.file : '';
    const safeFile = reviewFilePath(rawFile);
    const title = typeof r.title === 'string' ? r.title.trim() : '';
    const detail = typeof r.detail === 'string' ? r.detail.trim() : '';
    if (!safeFile || !title || !detail) continue;
    const lineNum = typeof r.line === 'number' && Number.isInteger(r.line) && r.line > 0 ? r.line : undefined;
    const fix = typeof r.fix === 'string' && r.fix.trim() ? r.fix.trim() : undefined;
    out.push({ severity, file: safeFile, line: lineNum, title, detail, fix });
  }
  // If Gemini returned non-empty entries but every single one was invalid/rejected, do not falsely
  // report a clean review: leave the raw code block visible instead.
  if (out.length === 0) return null;
  const rank: Record<FindingSeverity, number> = { high: 0, medium: 1, low: 2 };
  out.sort((a, b) => rank[a.severity] - rank[b.severity]);
  return { findings: out, emptyExplicit: false };
}

/** Extracts validated ReviewFinding cards from ```progravity-findings blocks and strips those raw JSON blocks. */
export function extractFindings(blocks: Block[]): { findings: ReviewFinding[]; blocks: Block[]; cleanReview: boolean } {
  const findings: ReviewFinding[] = [];
  const rest: Block[] = [];
  let emptyExplicit = false;
  for (const b of blocks) {
    if (b.t === 'code' && b.lang?.toLowerCase() === 'progravity-findings') {
      const parsed = parseFindingList(b.s);
      if (parsed !== null) {
        if (parsed.emptyExplicit) emptyExplicit = true;
        findings.push(...parsed.findings);
        continue;
      }
    }
    rest.push(b);
  }
  return { findings, blocks: rest, cleanReview: emptyExplicit && findings.length === 0 };
}

/** Builds a focused prompt for the "Fix this one" button on a review finding card. */
/** All findings of a review in one request, the worst first. */
export function buildFixAllPrompt(findings: ReviewFinding[]): string {
  const rank = { high: 0, medium: 1, low: 2 };
  const each = findings.toSorted((a, b) => rank[a.severity] - rank[b.severity]).map((f, i) =>
    `${i + 1}. \`${f.line ? `${f.file}:${f.line}` : f.file}\`: **${f.title}** (${f.severity} severity). ${f.detail}${f.fix ? ` Suggested approach: ${f.fix}` : ''}`);
  return [`Fix these ${findings.length} review findings:`, each.join('\n'),
    'Check each one against the code first, and leave out one that is wrong: say which and why. Keep the changes minimal, add or update tests that cover them, and run the checks at the end.'].join('\n\n');
}

export function buildFixPrompt(f: ReviewFinding): string {
  const where = f.line ? `${f.file}:${f.line}` : f.file;
  const lines = [
    `Fix this review finding in \`${where}\`:`,
    `**${f.title}** (${f.severity} severity)`,
    f.detail,
  ];
  if (f.fix) lines.push(`Suggested approach: ${f.fix}`);
  lines.push('Keep the change minimal and add or update a test covering it.');
  return lines.join('\n\n');
}
