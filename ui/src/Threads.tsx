// Subagents as the user knows them: a name and what it is doing now. One row each, as a card under the reply
// that started them and as the list in the panel.
import { useMemo } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, Play } from 'lucide-react';
import type { AgentInfo, Message } from './tauri';
import { startedThreads, threadState, type ThreadTone } from './logic';
import { goOnAgent, openAgent, useApp } from './store';
import { Button, cx, StatusMark, type Status } from './ui';

const MARK: Record<ThreadTone, Status> = { work: 'work', you: 'you', ok: 'ok', line: 'todo', hold: 'hold', off: 'hold', bad: 'bad' };
export const ThreadIcon = ({ tone }: { tone: ThreadTone }) => <StatusMark status={MARK[tone]} />;

/** The subagents of the open chat that ask the user something, by handle. */
export function useAsking(): string[] {
  const live = useApp(s => (s.running === s.chat ? s.live?.ask?.worker : undefined));
  const alone = useApp(s => (s.chat ? s.asks[s.chat] : undefined));
  return useMemo(() => [live, ...(alone ?? []).map(a => a.worker)].filter(w => w != null), [live, alone]);
}

/** Whether it stands still until the user presses Continue. A paused one goes on with the others. */
export const goesOn = (a: AgentInfo) => !a.paused && (a.status === 'interrupted' || a.status === 'failed');

/** One subagent: a click opens its chat in the panel. */
export function ThreadRow({ a, asks, className }: { a: AgentInfo; asks: boolean; className?: string }) {
  const st = threadState(a, asks);
  const again = goesOn(a);
  return (
    <div data-thread={a.handle} className={cx('flex items-center transition-colors hover:bg-fill', className)}>
      <button type="button" onClick={() => void openAgent(a.handle)} className="flex min-w-0 flex-1 items-center gap-2.5 px-4 py-2 text-left">
        <span className="flex w-4 shrink-0 justify-center"><ThreadIcon tone={st.tone} /></span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-sm font-medium text-text">{a.name || a.task}</span>
          <span className="block truncate text-xs text-muted">
            <span className={cx(st.tone === 'you' && 'font-medium text-accent', st.tone === 'bad' && 'text-bad')}>{st.word}</span>{st.line && `${a.status === 'done' ? ' ' : ', '}${st.line}`}
          </span>
        </span>
        {!again && <ChevronRight size={13} className="shrink-0 text-muted" aria-hidden="true" />}
      </button>
      {again && <Button className="btn-sm mr-4 shrink-0" aria-label={`Continue ${a.name || a.task}`} onClick={() => void goOnAgent(a.handle)}><Play size={12} aria-hidden="true" />Continue</Button>}
    </div>
  );
}

/** The subagents that this reply started, under it, whatever the fold. */
export function ReplyThreads({ m, className }: { m: Message; className?: string }) {
  const handles = useMemo(() => startedThreads(m.tools ?? []), [m.tools]);
  const agents = useApp(useShallow(s => handles.map(h => s.agents.find(a => a.handle === h)).filter(a => !!a)));
  const asking = useAsking();
  if (!agents.length) return null;
  return (
    <div role="group" aria-label="Subagents this reply started" className={cx('card-surface mt-4 divide-y divide-line overflow-hidden rounded-xl', className)}>
      {agents.map(a => <ThreadRow key={a.handle} a={a} asks={asking.includes(a.handle)} />)}
    </div>
  );
}
