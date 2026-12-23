// Goal mode: the card that starts a goal, and the bar above the message box that shows how it stands.
import { useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { CheckCircle2, ChevronDown, ChevronRight, Pause, Play, Plus, ShieldCheck, Target, X } from 'lucide-react';
import { DEFAULT_GOAL_TURNS, type GoalRun } from './goal';
import { DELIVERY } from './logic';
import type { CheckSummary, Delivery } from './tauri';
import {
  cancelGoalSetup,
  dismissGoal,
  editGoalSetup,
  extendAndResumeGoal,
  goalCard,
  pauseGoal,
  resumeGoal,
  startGoal,
  useApp,
} from './store';
import { Button, IconButton, cx } from './ui';

const EMPTY_CHECKS: CheckSummary[] = [];
const BUDGET_PRESETS = [3, 5, 8, 12];

/** Inline setup card opened by `/goal`, the composer target button, or the Command Palette. */
export function GoalSetupCard() {
  const { setup, checks, conn } = useApp(useShallow(s => ({
    setup: goalCard(s),
    checks: s.checks ?? EMPTY_CHECKS,
    conn: s.conn,
  })));
  if (!setup) return null;
  const { objective, maxTurns = DEFAULT_GOAL_TURNS, requiredCheck = '' } = setup;

  const checkNames = Array.from(new Set(checks.map(c => c.name)));
  const canStart = objective.trim().length > 0 && conn === 'connected';

  const submit = () => {
    if (!canStart) return;
    void startGoal({
      objective: objective.trim(),
      maxTurns,
      requiredCheck: requiredCheck || null,
    });
  };

  return (
    <section
      aria-label="Start a goal"
      onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancelGoalSetup(); } }}
      className="pointer-events-auto flex flex-col gap-2.5 rounded-xl border border-accent/35 bg-surface p-3.5 text-sm shadow-[var(--pop-shadow)]"
    >
      <div className="flex items-center gap-2">
        <Target size={15} className="shrink-0 text-accent" aria-hidden="true" />
        <h3 className="font-medium text-text">Goal mode</h3>
        <span className="text-xs text-muted">Gemini keeps working on this until it is done or has used its turns.</span>
        <IconButton label="Cancel goal setup" className="ml-auto size-6" onClick={cancelGoalSetup}>
          <X size={13} />
        </IconButton>
      </div>

      <label htmlFor="goal-objective" className="sr-only">Goal objective</label>
      <textarea
        id="goal-objective"
        autoFocus
        rows={2}
        value={objective}
        onChange={e => editGoalSetup({ objective: e.target.value })}
        onKeyDown={e => {
          if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); submit(); }
        }}
        placeholder="Describe the end state Gemini should work toward and verify…"
        maxLength={4000}
        className="resize-none rounded-lg border border-line-2 bg-panel px-2.5 py-2 text-[13px] leading-snug text-text outline-none placeholder:text-muted focus:border-accent"
      />

      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-xs">
        <div className="flex items-center gap-1.5">
          <span className="text-muted">Turns at most</span>
          <div className="flex rounded-lg border border-line bg-panel p-0.5" role="group" aria-label="Turns at most">
            {BUDGET_PRESETS.map(n => (
              <button
                key={n}
                type="button"
                aria-pressed={maxTurns === n}
                onClick={() => editGoalSetup({ maxTurns: n })}
                className={cx(
                  'rounded-md px-2 py-0.5 font-medium tabular-nums transition-colors',
                  maxTurns === n ? 'bg-select text-text shadow-xs' : 'text-muted hover:text-text',
                )}
              >
                {n}
              </button>
            ))}
          </div>
        </div>

        {checkNames.length > 0 && (
          <div className="flex items-center gap-1.5">
            <span className="text-muted">Must pass</span>
            <div className="flex flex-wrap gap-1" role="group" aria-label="A check that must pass">
              <button
                type="button"
                aria-pressed={requiredCheck === ''}
                onClick={() => editGoalSetup({ requiredCheck: '' })}
                className={cx(
                  'rounded-md border px-2 py-0.5 transition-colors',
                  requiredCheck === '' ? 'border-accent bg-accent/10 font-medium text-text' : 'border-line text-muted hover:text-text',
                )}
              >
                No check
              </button>
              {checkNames.map(name => (
                <button
                  key={name}
                  type="button"
                  aria-pressed={requiredCheck === name}
                  onClick={() => editGoalSetup({ requiredCheck: name })}
                  className={cx(
                    'rounded-md border px-2 py-0.5 font-mono transition-colors',
                    requiredCheck === name ? 'border-accent bg-accent/10 font-medium text-text' : 'border-line text-muted hover:text-text',
                  )}
                >
                  {name}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      <div className="flex items-center gap-2 pt-0.5">
        <span className="min-w-0 flex-1 text-[11.5px] text-muted">
          It pauses when you stop a reply, when one fails or asks you something, or when it is unclear whether Gemini got the message.
        </span>
        <Button variant="ghost" className="h-7 px-2.5 text-xs" onClick={cancelGoalSetup}>Cancel</Button>
        <Button variant="primary" className="h-7 px-3 text-xs" disabled={!canStart} onClick={submit}>
          Start goal
        </Button>
      </div>
    </section>
  );
}

function goalTone(status: GoalRun['status']): { border: string; badge: string; label: string } {
  if (status === 'completed') return { border: 'border-ok/40', badge: 'bg-ok/12 text-ok', label: 'Completed' };
  if (status === 'active') return { border: 'border-accent/40', badge: 'bg-accent/12 text-accent', label: 'Running' };
  if (status === 'budget_reached') return { border: 'border-auto/40', badge: 'bg-auto/12 text-auto', label: 'Turns used up' };
  return { border: 'border-line-2', badge: 'bg-fill text-text-2', label: 'Paused' };
}

/** How the open chat's goal stands: its turns, what each one said, and Pause or Resume. */
export function GoalProgressBar() {
  const { chat, goal, running, conn, resultWaits } = useApp(useShallow(s => ({
    chat: s.chat,
    goal: s.chat ? s.goals[s.chat] ?? null : null,
    running: s.running,
    conn: s.conn,
    resultWaits: !!s.chat && !!s.wakes[s.chat]?.held,
  })));
  const [expanded, setExpanded] = useState(false);

  if (!chat || !goal) return null;
  const tone = goalTone(goal.status);
  const pct = Math.min(100, Math.round((goal.turnsUsed / Math.max(1, goal.maxTurns)) * 100));
  const isThisChatRunning = running === chat;

  return (
    <section
      aria-label="Goal status"
      className={cx('pointer-events-auto flex flex-col gap-1.5 rounded-xl border bg-surface px-3 py-2 text-xs shadow-[var(--pop-shadow)]', tone.border)}
    >
      <div className="flex items-center gap-2">
        {goal.status === 'completed'
          ? <CheckCircle2 size={14} className="shrink-0 text-ok" aria-hidden="true" />
          : <Target size={14} className={cx('shrink-0', goal.status === 'active' ? 'text-accent' : 'text-muted')} aria-hidden="true" />}
        <span className={cx('shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium', tone.badge)}>{tone.label}</span>
        <span className="min-w-0 flex-1 truncate font-medium text-text">{goal.objective}</span>
        {goal.requiredCheck && (
          <span className="inline-flex shrink-0 items-center gap-1 rounded bg-fill px-1.5 py-0.5 font-mono text-[11px] text-text-2">
            <ShieldCheck size={11} aria-hidden="true" />{goal.requiredCheck}
          </span>
        )}
        <span className="shrink-0 text-muted tabular-nums">Turn {goal.turnsUsed} of {goal.maxTurns}</span>

        {goal.history.length > 0 && (
          <button
            type="button"
            aria-expanded={expanded}
            onClick={() => setExpanded(v => !v)}
            className="inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 text-muted hover:bg-raised hover:text-text"
          >
            {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
            What each turn did ({goal.history.length})
          </button>
        )}

        {goal.status === 'active' && (
          <Button className="h-6 px-2 text-[11.5px]" onClick={() => pauseGoal(chat, 'Paused by you.')}>
            <Pause size={11} />Pause
          </Button>
        )}
        {goal.status === 'paused' && (
          <Button variant="primary" className="h-6 px-2 text-[11.5px]" disabled={isThisChatRunning || conn !== 'connected'} onClick={() => void resumeGoal(chat)}>
            <Play size={11} />Resume
          </Button>
        )}
        {goal.status === 'budget_reached' && (
          <Button variant="primary" className="h-6 px-2 text-[11.5px]" disabled={isThisChatRunning || conn !== 'connected'} onClick={() => void extendAndResumeGoal(chat, 3)}>
            <Plus size={11} />+3 turns
          </Button>
        )}
        <IconButton label="Dismiss goal" className="size-6" onClick={() => dismissGoal(chat)}>
          <X size={12} />
        </IconButton>
      </div>

      <div className="h-1 w-full overflow-hidden rounded-full bg-fill" role="progressbar" aria-label="Goal turns used" aria-valuenow={goal.turnsUsed} aria-valuemin={0} aria-valuemax={goal.maxTurns}>
        <div
          className={cx('h-full rounded-full', goal.status === 'completed' ? 'bg-ok' : goal.status === 'budget_reached' ? 'bg-auto' : 'bg-accent')}
          style={{ width: `${pct}%` }}
        />
      </div>

      {goal.completionSummary && (
        <p className="text-[12px] leading-snug text-ok">{goal.completionSummary}</p>
      )}
      {goal.status === 'active' && goal.waitingPrompt && !isThisChatRunning && (
        <p className="text-[12px] leading-snug text-text-2">{resultWaits ? 'Goes on after the background result, which waits for you.' : 'Goes on when the background work ends.'}</p>
      )}
      {goal.pauseReason && goal.status !== 'completed' && (
        <p className="text-[12px] leading-snug text-text-2">{goal.pauseReason}</p>
      )}

      {expanded && goal.history.length > 0 && (
        <ul className="mt-0.5 flex max-h-36 flex-col gap-1 overflow-y-auto border-t border-line pt-1.5">
          {goal.history.map((h, idx) => (
            <li key={`${h.turnIndex}-${idx}`} className="flex items-start gap-2 text-[11.5px] leading-snug text-text-2">
              <span className="shrink-0 font-mono text-muted tabular-nums">#{h.turnIndex}</span>
              <span className="shrink-0 rounded bg-fill px-1.5 text-[10.5px] text-muted">{DELIVERY[h.delivery as Delivery] ?? 'Not recorded'}</span>
              {h.checkState && (
                <span className={cx('shrink-0 rounded px-1.5 text-[10.5px]', h.checkState === 'passed' ? 'bg-ok/12 text-ok' : 'bg-bad/12 text-bad')}>
                  check: {h.checkState}
                </span>
              )}
              <span className="min-w-0 flex-1 break-words">{h.evidence}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
