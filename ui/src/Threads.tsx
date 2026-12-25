// Subagents as the user knows them: a name and what it is doing now. One row each, as a card under the reply
// that started them and as the list in the panel.
import { useEffect, useMemo, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, ExternalLink, FolderGit2, GitPullRequest, Play } from 'lucide-react';
import type { AgentInfo, Message, PullLink } from './tauri';
import { forYou, lowerFirst, pullKey, standingWord, startedThreads, threadState, type ThreadTone } from './logic';
import { bringCopyBack, dropCopy, goOnAgent, loadStandings, openAgent, openLink, openProjectFolder, showPulls, useApp } from './store';
import { Button, cx, StatusMark, Tip, type Status } from './ui';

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

const NONE: PullLink[] = [];
const TONE = { bad: 'text-bad', ok: 'text-ok', calm: 'text-text-2' };
/** Checks move while nobody touches the app. */
const LOOK_AGAIN = 60_000;

/** How they stand, read again for as long as they show. */
function useStandings(links: PullLink[]) {
  const key = links.map(pullKey).join(' '), on = useApp(s => s.github);
  const standings = useApp(useShallow(s => links.map(l => s.standings[pullKey(l)])));
  useEffect(() => {
    if (!on || !links.length) return;
    loadStandings(links);
    const id = setInterval(() => { if (document.visibilityState === 'visible') loadStandings(links); }, LOOK_AGAIN);
    return () => clearInterval(id);
  }, [on, key]); // eslint-disable-line react-hooks/exhaustive-deps -- `key` says when the links change
  return standings;
}
const address = (l: PullLink) => `https://github.com/${l.repo}/pull/${l.number}`;

/** The pull requests of a subagent, on its row. One opens on GitHub, several in the subagent's view. */
function PullBadge({ a, className }: { a: AgentInfo; className?: string }) {
  const links = a.pulls ?? NONE, standings = useStandings(links);
  if (!links.length) return null;
  const words = standings.flatMap(s => (s ? [standingWord(s)] : []));
  const shown = words.find(w => w.tone === 'bad') ?? words[0], one = links.length === 1;
  const name = one ? `Pull request #${links[0].number}` : `${links.length} pull requests`;
  return (
    <Tip label={one ? `${standings[0]?.title ?? name}. Opens on GitHub` : 'See them in the subagent'}>
      <button type="button" data-pulls onClick={() => (one ? openLink(address(links[0])) : void openAgent(a.handle))} aria-label={`${name}${shown ? `, ${shown.word}` : ''}`}
        className={cx('flex min-h-7 shrink-0 items-center gap-1.5 rounded-lg px-2 text-xs text-text-2 hover:bg-nav', className)}>
        <GitPullRequest size={13} className={cx('shrink-0', shown ? TONE[shown.tone] : 'text-muted')} aria-hidden="true" />
        <span className="tabular-nums">{one ? `#${links[0].number}` : `${links.length} PRs`}</span>
        {shown && <span className={cx('@max-sm:sr-only', TONE[shown.tone])}>{shown.word}</span>}
      </button>
    </Tip>
  );
}

/** All of them, in the subagent's view. */
export function PullRows({ a }: { a: AgentInfo }) {
  const links = a.pulls ?? NONE, standings = useStandings(links), on = useApp(s => s.github);
  if (!links.length) return null;
  return (
    <ul aria-label="Pull requests" className="shrink-0 border-b border-line px-3 py-1.5">
      {links.map((l, i) => {
        const s = standings[i], w = s && standingWord(s);
        return (
          <li key={pullKey(l)}>
            <button type="button" onClick={() => openLink(address(l))} className="flex min-h-8 w-full items-center gap-2.5 rounded-lg px-1.5 text-left text-sm hover:bg-fill">
              <GitPullRequest size={14} className={cx('shrink-0', w ? TONE[w.tone] : 'text-muted')} aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate"><span className="text-muted tabular-nums">#{l.number} </span>{s?.title ?? l.repo}</span>
              {w && <span className={cx('shrink-0 text-xs', TONE[w.tone])}>{w.word}</span>}
              <ExternalLink size={12} className="shrink-0 text-muted" aria-hidden="true" /><span className="sr-only">, opens on GitHub</span>
            </button>
          </li>
        );
      })}
      {!on && <li className="flex items-center gap-2 px-1.5 text-sm text-text-2"><span className="min-w-0 flex-1">See how they stand on GitHub, through its own tool gh.</span><Button className="btn-sm" onClick={() => void showPulls(true)}>Show</Button></li>}
    </ul>
  );
}

const names = (files: string[]) => (files.length > 3 ? `${files.slice(0, 2).join(', ')} and ${files.length - 2} more` : files.join(', '));

/** Where the subagent on show works, and what became of its changes (agents/copy.rs). */
export function CopyRow({ a }: { a: AgentInfo }) {
  const [asks, setAsks] = useState(false);
  const project = useApp(s => s.project), c = a.copy;
  if (!c) return null;
  const line = (text: string, more?: string) => (
    <p data-copy={c.state} className="flex shrink-0 items-start gap-2.5 border-b border-line px-4 py-2 text-sm text-text-2">
      <FolderGit2 size={14} className="mt-[3px] shrink-0 text-muted" aria-hidden="true" /><span className="min-w-0 [overflow-wrap:anywhere]">{text}{more && <span className="block text-xs text-muted">{more}</span>}</span>
    </p>
  );
  switch (c.state) {
    case 'works': return line(c.settles.length ? `Its changes clash with the project in ${names(c.settles)}. It settles that in its own copy.` : 'It works in its own copy of the project. Its changes come back when it is done.');
    case 'back': return line(c.files.length ? `Its changes are in the project: ${names(c.files)}` : 'It worked in its own copy and changed nothing in the project.', c.left.length ? `Left out, because only you change such files: ${names(c.left)}` : undefined);
    case 'branch': return line(`It worked in its own copy. Its commits are on the branch ${c.branch}, not in the project folder.`);
    case 'shared': return line(`It works in the project folder beside the others, because ${lowerFirst(forYou(c.why)).replace(/\.$/, '')}.`);
    case 'kept': return (
      <div data-copy="kept" className="flex shrink-0 flex-col gap-2 border-b border-line px-4 py-2.5 text-sm">
        <p className="flex items-start gap-2.5"><FolderGit2 size={14} className="mt-[3px] shrink-0 text-accent" aria-hidden="true" />
          <span className="min-w-0 [overflow-wrap:anywhere]">{asks ? 'Delete its copy, with every change in it? This cannot be undone.' : 'Its changes are still in its own copy, not in the project.'}{!asks && c.why && <span className="block text-xs text-text-2">{forYou(c.why)}</span>}</span></p>
        <div className="flex flex-wrap gap-1.5 pl-6">
          {asks ? <><Button className="btn-sm" onClick={() => { setAsks(false); void dropCopy(a.handle); }}>Delete the copy</Button><Button variant="ghost" className="btn-sm" onClick={() => setAsks(false)}>Keep it</Button></>
            : <><Button variant="primary" className="btn-sm" onClick={() => void bringCopyBack(a.handle)}>Bring them back</Button>{project && a.chat && <Button className="btn-sm" onClick={() => void openProjectFolder(project, a.chat!)}>Open its folder</Button>}<Button variant="ghost" className="btn-sm" onClick={() => setAsks(true)}>Delete the copy</Button></>}
        </div>
      </div>
    );
  }
}

/** One subagent: a click opens its chat in the panel. */
export function ThreadRow({ a, asks, className }: { a: AgentInfo; asks: boolean; className?: string }) {
  const st = threadState(a, asks);
  const again = goesOn(a);
  return (
    <div data-thread={a.handle} className={cx('@container flex items-center transition-colors hover:bg-fill', className)}>
      <button type="button" onClick={() => void openAgent(a.handle)} className={cx('flex min-w-0 flex-1 items-center gap-2.5 py-2 pl-4 text-left', !a.pulls?.length && 'pr-4')}>
        <span className="flex w-4 shrink-0 justify-center"><ThreadIcon tone={st.tone} /></span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-sm font-medium text-text">{a.name || a.task}</span>
          <span className="block truncate text-xs text-muted">
            <span className={cx(st.tone === 'you' && 'font-medium text-accent', st.tone === 'bad' && 'text-bad')}>{st.word}</span>{st.line && `${a.status === 'done' && a.copy?.state !== 'kept' ? ' ' : ', '}${st.line}`}
          </span>
        </span>
        {!again && !a.pulls?.length && <ChevronRight size={13} className="shrink-0 text-muted" aria-hidden="true" />}
      </button>
      <PullBadge a={a} className="mr-2.5" />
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
