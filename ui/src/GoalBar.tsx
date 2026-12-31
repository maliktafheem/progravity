// Goal mode: the card that starts a goal, and the bar above the message box that shows how it stands.
import { useEffect, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, Pause, Play, Plus, Target, X } from 'lucide-react';
import { PLAIN } from './logic';
import { bridge, type CheckSummary, type Goal, type ProjectAction } from './tauri';
import { cancelGoalSetup, changeGoal, editGoalSetup, goalCard, startGoal, useApp, worksIn } from './store';
import { BarRow, Button, IconButton, StatusMark, cx, type Status } from './ui';

const EMPTY_CHECKS: CheckSummary[] = [];
const REPLIES = [3, 5, 8, 12];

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
  const { objective, most = 5, check = '' } = setup;

  const checkNames = Array.from(new Set([...actions.map(a => a.definition.name), ...checks.map(c => c.name)]));
  const picked = actions.find(a => a.definition.name === check);
  const reviewed = picked?.fingerprint;
  const canStart = objective.trim().length > 0 && conn === 'connected';

  const submit = () => {
    if (!canStart) return;
    void startGoal({
      objective: objective.trim(),
      most,
      check: check || null,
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
            {REPLIES.map(n => (
              <button
                key={n}
                type="button"
                aria-pressed={most === n}
                onClick={() => editGoalSetup({ most: n })}
                className={cx(
                  'h-[26px] rounded-md px-2.5 text-xs font-medium tabular-nums transition-colors',
                  most === n ? 'bg-select text-text' : 'text-text-2 hover:text-text',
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
                aria-pressed={check === ''}
                onClick={() => editGoalSetup({ check: '' })}
                className={cx(
                  'h-7 rounded-md border px-2.5 text-xs transition-colors',
                  check === '' ? 'border-accent font-medium text-text' : 'border-line-2 text-text-2 hover:text-text',
                )}
              >
                No check
              </button>
              {checkNames.map(name => (
                <button
                  key={name}
                  type="button"
                  aria-pressed={check === name}
                  onClick={() => editGoalSetup({ check: name })}
                  className={cx(
                    'h-7 rounded-md border px-2.5 font-mono text-xs transition-colors',
                    check === name ? 'border-accent font-medium text-text' : 'border-line-2 text-text-2 hover:text-text',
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
        <p className="text-xs text-text-2">The app runs <span className="font-mono">{check}</span> itself once Gemini says it is done, so no reply is spent on it. Start allows this action as it is now.{picked?.grant_state === 'changed' && ` Changed since you last allowed it: ${picked.changes.join(' ')}`}</p>
      )}
      <p className="text-xs text-muted">Gemini goes on by itself until the goal is met or its replies are used up, also after Progravity was closed. {!check && 'When it says it is done, a second look at the recorded steps has to agree, which uses a little of your usage. '}Stop pauses it, and a question waits for you.</p>
      <div className="flex items-center gap-1.5">
        <Button variant="primary" className="btn-sm" disabled={!canStart} onClick={submit}>Start</Button>
        <Button variant="ghost" className="btn-sm" onClick={cancelGoalSetup}>Cancel</Button>
      </div>
    </section>
  );
}

const GOAL_MARK: Record<Goal['state'], { mark: Status; label: string }> = {
  active: { mark: 'work', label: 'Goal' }, met: { mark: 'ok', label: 'Goal met' }, paused: { mark: 'hold', label: 'Goal paused' }, spent: { mark: 'you', label: 'Goal not met yet' },
};

/** How the open chat's goal stands: its replies, what each one said, and Pause or Continue. */
export function GoalProgressBar() {
  const { chat, goal, works, conn, stands } = useApp(useShallow(s => ({
    chat: s.chat,
    goal: s.chat ? s.goals[s.chat] ?? null : null,
    works: worksIn(s, s.chat),
    conn: s.conn,
    stands: s.chat ? s.stands[s.chat] : undefined,
  })));
  const [expanded, setExpanded] = useState(false);

  if (!chat || !goal) return null;
  const { mark, label } = GOAL_MARK[goal.state], active = goal.state === 'active';
  const offline = conn !== 'connected';
  // While a reply runs, that says it all.
  const says = active ? !works && stands && `${stands.why}.` : goal.why;

  return (
    <BarRow aria-label="Goal status" mark={<StatusMark status={active && stands && stands.is !== 'works' && !works ? 'hold' : mark} />}
      actions={<>
        <span className="shrink-0 px-1.5 text-xs text-muted tabular-nums">Reply {Math.min(goal.used + (active ? 1 : 0), goal.most)} of {goal.most}</span>
        {goal.steps.length > 0 && (
          <Button variant="ghost" className="btn-sm" aria-expanded={expanded} onClick={() => setExpanded(v => !v)}>Details<ChevronRight size={12} className={cx('transition-transform', expanded && 'rotate-90')} /></Button>
        )}
        {active && <Button className="btn-sm" onClick={() => void changeGoal(chat, 'pause')}><Pause size={12} />Pause</Button>}
        {goal.state === 'paused' && <Button className="btn-sm" disabled={offline} onClick={() => void changeGoal(chat, 'go')}><Play size={12} />Continue</Button>}
        {goal.state === 'spent' && goal.most < 20 && <Button className="btn-sm" disabled={offline} onClick={() => void changeGoal(chat, 'more')}><Plus size={12} />3 more replies</Button>}
        <IconButton label="Dismiss goal" onClick={() => void changeGoal(chat, 'drop')}><X size={14} /></IconButton>
      </>}
      more={expanded && goal.steps.length > 0 && (
        <ul className="flex max-h-40 flex-col gap-1.5 overflow-y-auto pr-3.5 pb-2.5 pl-10">
          {goal.steps.map((step, i) => (
            <li key={step.reply} className="flex items-start gap-2.5">
              <span className="shrink-0 text-muted tabular-nums">Reply {i + 1}</span>
              <span className="min-w-0 flex-1 break-words">{step.said || 'Went on without a note.'}</span>
            </li>
          ))}
        </ul>
      )}>
      <span className="line-clamp-2"><span className="font-medium text-text">{label}</span> {goal.objective}</span>
      {(says || goal.check) && <span className="block text-xs text-muted">{goal.check && active && <>Must pass <span className="font-mono">{goal.check}</span>. </>}{says}</span>}
    </BarRow>
  );
}
