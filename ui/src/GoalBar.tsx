// Goal mode: the card that starts a goal, and the bar above the message box that shows how it stands.
import { useEffect, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, Pause, Play, Plus, Target, X } from 'lucide-react';
import { DEFAULT_GOAL_TURNS, type GoalRun } from './goal';
import { DELIVERY, PLAIN } from './logic';
import { bridge, type CheckSummary, type Delivery, type ProjectAction } from './tauri';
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
import { BarRow, Button, IconButton, StatusMark, cx, type Status } from './ui';

const EMPTY_CHECKS: CheckSummary[] = [];
const BUDGET_PRESETS = [3, 5, 8, 12];

/** Inline setup card opened by `/goal`, the composer target button, or the Command Palette. */
export function GoalSetupCard() {
  const { setup, checks, conn, project } = useApp(useShallow(s => ({
    setup: goalCard(s),
    checks: s.checks ?? EMPTY_CHECKS,
    conn: s.conn,
    project: s.project,
  })));
  // The project's actions, also those that never ran.
  const [actions, setActions] = useState<ProjectAction[]>([]);
  const [read, readAgain] = useState(0);
  const open = !!setup, chat = setup?.chat ?? null;
  useEffect(() => {
    setActions([]);
    if (!open || !project || project === PLAIN) return;
    let stale = false;
    bridge.invoke('actions_list', { project, chat }).then(list => { if (!stale) setActions(list); }, () => {});
    return () => { stale = true; };
  }, [open, project, chat, read]);
  if (!setup) return null;
  const { objective, maxTurns = DEFAULT_GOAL_TURNS, requiredCheck = '' } = setup;

  const checkNames = Array.from(new Set([...actions.map(a => a.definition.name), ...checks.map(c => c.name)]));
  const picked = actions.find(a => a.definition.name === requiredCheck);
  const reviewed = picked?.fingerprint;
  const canStart = objective.trim().length > 0 && conn === 'connected';

  const submit = () => {
    if (!canStart) return;
    void startGoal({
      objective: objective.trim(),
      maxTurns,
      requiredCheck: requiredCheck || null,
      reviewed,
    }).then(() => readAgain(n => n + 1));
  };

  return (
    <section
      aria-label="Start a goal"
      onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancelGoalSetup(); } }}
      className="flex flex-col gap-3 border-t border-line px-3.5 pt-2 pb-3 text-sm first:border-t-0"
    >
      <div className="-mr-2 flex items-center gap-2.5">
        <Target size={14} className="mx-px shrink-0 text-muted" aria-hidden="true" />
        <h3 className="min-w-0 flex-1 font-semibold text-text">Work toward a goal</h3>
        <IconButton label="Cancel goal setup" onClick={cancelGoalSetup}><X size={14} /></IconButton>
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
        placeholder="What must be true at the end? For example: the export works with --json and every test passes"
        maxLength={4000}
        className="resize-none rounded-lg border border-line-2 bg-surface px-3 py-2 text-base text-text outline-none placeholder:text-muted focus:border-accent"
      />

      <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
        <div className="flex min-w-0 items-center gap-2">
          <span className="text-muted">Replies at most</span>
          <div className="flex rounded-lg bg-nav p-0.5" role="group" aria-label="Replies at most">
            {BUDGET_PRESETS.map(n => (
              <button
                key={n}
                type="button"
                aria-pressed={maxTurns === n}
                onClick={() => editGoalSetup({ maxTurns: n })}
                className={cx(
                  'h-[26px] rounded-md px-2.5 text-xs font-medium tabular-nums transition-colors',
                  maxTurns === n ? 'bg-select text-text' : 'text-text-2 hover:text-text',
                )}
              >
                {n}
              </button>
            ))}
          </div>
        </div>

        {checkNames.length > 0 && (
          <div className="flex min-w-0 items-center gap-2">
            <span className="shrink-0 text-muted">Must pass</span>
            <div className="flex flex-wrap gap-1" role="group" aria-label="A check that must pass">
              <button
                type="button"
                aria-pressed={requiredCheck === ''}
                onClick={() => editGoalSetup({ requiredCheck: '' })}
                className={cx(
                  'h-7 rounded-md border px-2.5 text-xs transition-colors',
                  requiredCheck === '' ? 'border-accent font-medium text-text' : 'border-line-2 text-text-2 hover:text-text',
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
                    'h-7 rounded-md border px-2.5 font-mono text-xs transition-colors',
                    requiredCheck === name ? 'border-accent font-medium text-text' : 'border-line-2 text-text-2 hover:text-text',
                  )}
                >
                  {name}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      {reviewed && (
        <p className="text-xs text-text-2">The app runs <span className="font-mono">{requiredCheck}</span> itself once Gemini says it is done, so no reply is spent on it. Start allows this action as it is now.{picked?.grant_state === 'changed' && ` Changed since you last allowed it: ${picked.changes.join(' ')}`}</p>
      )}
      <p className="text-xs text-muted">Gemini goes on by itself until the goal is met or its replies are used up. It pauses when you stop a reply, when one fails or asks you something, or when it is unclear whether Gemini got the message.</p>
      <div className="flex items-center gap-1.5">
        <Button variant="primary" className="btn-sm" disabled={!canStart} onClick={submit}>Start</Button>
        <Button variant="ghost" className="btn-sm" onClick={cancelGoalSetup}>Cancel</Button>
      </div>
    </section>
  );
}

const GOAL_MARK: Record<GoalRun['status'], { mark: Status; label: string }> = {
  active: { mark: 'work', label: 'Goal' }, completed: { mark: 'ok', label: 'Goal met' }, paused: { mark: 'hold', label: 'Goal paused' }, budget_reached: { mark: 'you', label: 'Goal not met yet' },
};

/** How the open chat's goal stands: its turns, what each one said, and Pause or Resume. */
export function GoalProgressBar() {
  const { chat, goal, running, conn, resultWaits, afterLimit } = useApp(useShallow(s => ({
    chat: s.chat,
    goal: s.chat ? s.goals[s.chat] ?? null : null,
    running: s.running,
    conn: s.conn,
    resultWaits: !!s.chat && !!s.wakes[s.chat]?.held, afterLimit: !!s.chat && !!s.wakes[s.chat]?.limit,
  })));
  const [expanded, setExpanded] = useState(false);

  if (!chat || !goal) return null;
  const { mark, label } = GOAL_MARK[goal.status];
  const busy = running === chat || conn !== 'connected';
  const says = goal.completionSummary || (goal.status === 'active' && goal.waitingPrompt && running !== chat
    ? resultWaits ? 'Goes on after the background result, which waits for you.' : afterLimit ? 'Goes on when the usage limit has reset.' : 'Goes on when the background work ends.'
    : goal.status !== 'completed' && goal.pauseReason);

  return (
    <BarRow aria-label="Goal status" mark={<StatusMark status={mark} />}
      actions={<>
        <span className="shrink-0 px-1.5 text-xs text-muted tabular-nums">Reply {goal.turnsUsed} of {goal.maxTurns}</span>
        {goal.history.length > 0 && (
          <Button variant="ghost" className="btn-sm" aria-expanded={expanded} onClick={() => setExpanded(v => !v)}>Details<ChevronRight size={12} className={cx('transition-transform', expanded && 'rotate-90')} /></Button>
        )}
        {goal.status === 'active' && <Button className="btn-sm" onClick={() => pauseGoal(chat, 'Paused by you.')}><Pause size={12} />Pause</Button>}
        {goal.status === 'paused' && <Button className="btn-sm" disabled={busy} onClick={() => void resumeGoal(chat)}><Play size={12} />Continue</Button>}
        {goal.status === 'budget_reached' && <Button className="btn-sm" disabled={busy} onClick={() => void extendAndResumeGoal(chat, 3)}><Plus size={12} />3 more replies</Button>}
        <IconButton label="Dismiss goal" onClick={() => dismissGoal(chat)}><X size={14} /></IconButton>
      </>}
      more={expanded && goal.history.length > 0 && (
        <ul className="flex max-h-40 flex-col gap-1.5 overflow-y-auto pr-3.5 pb-2.5 pl-10">
          {goal.history.map((h, idx) => (
            <li key={`${h.turnIndex}-${idx}`} className="flex items-start gap-2.5">
              <span className="shrink-0 text-muted tabular-nums">Reply {h.turnIndex}</span>
              <span className="min-w-0 flex-1 break-words">{h.evidence}
                <span className="text-xs text-muted"> {DELIVERY[h.delivery as Delivery] ?? 'Not recorded'}{h.checkState && <>, <span className={h.checkState === 'passed' ? 'text-ok' : 'text-bad'}>check {h.checkState}</span></>}</span></span>
            </li>
          ))}
        </ul>
      )}>
      <span className="line-clamp-2"><span className="font-medium text-text">{label}</span> {goal.objective}</span>
      {(says || goal.requiredCheck) && <span className="block text-xs text-muted">{goal.requiredCheck && <>Must pass <span className="font-mono">{goal.requiredCheck}</span>. </>}{says}</span>}
    </BarRow>
  );
}
