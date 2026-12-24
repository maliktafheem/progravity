// The open branch's pull request on GitHub, in the activity panel: opened from here, its checks and its comments,
// and what Gemini can fix of both. Every push and every post is a button that says what goes where.
// There is no merge: that stays on GitHub.
import { useEffect, useId, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, ExternalLink, GitBranch, GitPullRequest, MessageSquareText, RefreshCw, Reply, Wrench } from 'lucide-react';
import type { GitStatus, PrCheck, PrComment, Pulls, PullRequest } from './tauri';
import { ago, fileCount } from './logic';
import { createBranch, fixPull, loadPulls, openLink, openPull, postComment, selectChat, showPulls, useApp, watchPull } from './store';
import { Button, cx, IconButton, keepFocus, StatusMark, Tip, Toggle, useKept, type Status } from './ui';

type Repo = Extract<GitStatus, { repo: true }>;
type Workspace = { project: string; chat?: string };
type Ready = Extract<Pulls, { state: 'ready' }>;

const Line = ({ children }: { children: React.ReactNode }) => <p className="min-w-0 text-sm text-text-2">{children}</p>;
const Mono = ({ children }: { children: React.ReactNode }) => <span className="font-mono text-[12.5px] text-text [overflow-wrap:anywhere]">{children}</span>;
const FIELD = 'w-full rounded-lg border border-line-2 bg-surface px-3 py-1.5 text-sm outline-none placeholder:text-muted focus:border-control';
const count = (n: number, one: string) => `${n} ${n === 1 ? one : `${one}s`}`;

/** Call before a form closes or a button is used up: focus goes to the button `which` names, or to the first one
 *  of the section, or, for what goes to the chat, to the message box. */
function leave(which?: string) {
  const box = document.querySelector('[data-pr-section]');
  if (which) keepFocus(box, () => document.querySelector<HTMLElement>(`[data-pr="${which}"]`) ?? box?.querySelector<HTMLElement>('button'));
  else keepFocus(box);
}

/** Checks move while nobody touches the app, so an open panel looks again by itself. */
const LOOK_AGAIN = 60_000;

export function PullRequestSection({ git, workspace }: { git: Repo; workspace: Workspace }) {
  const { pulls, error, on } = useApp(useShallow(s => ({ pulls: s.pulls, error: s.pullsError, on: s.github })));
  // Git is read when something may have changed here; then GitHub is worth a look, too.
  useEffect(() => { void loadPulls(); }, [git]);
  const moving = pulls?.state === 'ready' && !!pulls.pr && (pulls.pr.checks.some(c => c.state === 'running') || pulls.pr.watch?.on);
  useEffect(() => {
    if (!moving) return;
    const id = setInterval(() => { if (document.visibilityState === 'visible') void loadPulls(true); }, LOOK_AGAIN);
    return () => clearInterval(id);
  }, [moving]);
  if (!pulls || pulls.state === 'none') {
    return pulls || !error ? null : <Shell on={on}><Line>{error}</Line></Shell>;
  }
  return (
    <Shell on={on} count={pulls.state === 'ready' && pulls.pr ? `#${pulls.pr.number}` : undefined}>
      {error && <p role="status" className="text-xs text-muted">Not up to date. {error}</p>}
      {pulls.state === 'off' ? (
        <div className="flex items-start gap-2">
          <Line>See and open pull requests of <Mono>{pulls.repo}</Mono> here, through GitHub’s own tool <Mono>gh</Mono>.</Line>
          <Button className="btn-sm shrink-0" onClick={() => void showPulls(true)}>Show</Button>
        </div>
      ) : pulls.state === 'no_tool' ? (
        <Missing action={<Button className="btn-sm" onClick={() => openLink('https://cli.github.com')}><ExternalLink size={12} aria-hidden="true" />Get gh</Button>}>
          GitHub’s own tool <Mono>gh</Mono> is not on this computer. Install it, then sign in with <Mono>gh auth login</Mono>.
        </Missing>
      ) : pulls.state === 'signed_out' ? (
        <Missing><Mono>gh</Mono> is not signed in to GitHub. Run <Mono>gh auth login</Mono> in a terminal.</Missing>
      ) : pulls.state === 'no_access' ? (
        <Missing>GitHub does not show <Mono>{pulls.repo}</Mono> to the account that <Mono>gh</Mono> uses. If it is another one, change it with <Mono>gh auth switch</Mono>.</Missing>
      ) : <Here pulls={pulls} git={git} workspace={workspace} />}
    </Shell>
  );
}

function Shell({ on, count, children }: { on: boolean; count?: string; children: React.ReactNode }) {
  return (
    <section data-pr-section aria-label="Pull request" className="border-t border-line px-4 pt-3.5 pb-4 first:border-t-0">
      <h2 className="mb-1.5 flex min-h-6 items-center gap-2 text-sm font-semibold">
        <span className="min-w-0 flex-1">Pull request{count && <span className="font-normal text-muted tabular-nums"> {count}</span>}</span>
        {on && <IconButton label="Read the pull request again" tipSide="left" className="-mr-1.5 size-7" onClick={() => void loadPulls(true)}><RefreshCw size={13} /></IconButton>}
      </h2>
      <div className="flex flex-col gap-2.5">{children}</div>
    </section>
  );
}

function Missing({ children, action }: { children: React.ReactNode; action?: React.ReactNode }) {
  return (
    <>
      <Line>{children}</Line>
      <div className="flex flex-wrap gap-1.5">
        {action}
        <Button className="btn-sm" onClick={() => void loadPulls(true)}>Look again</Button>
        <Button variant="ghost" className="btn-sm" onClick={() => void showPulls(false)}>Not now</Button>
      </div>
    </>
  );
}

function Here({ pulls, git, workspace }: { pulls: Ready; git: Repo; workspace: Workspace }) {
  const { pr, offer } = pulls;
  const onBase = pulls.branch === pulls.base && pulls.into === pulls.repo;
  return (
    <>
      {pr && <Pull key={`${pulls.into}#${pr.number}`} pr={pr} repo={pulls.into} workspace={workspace} />}
      {offer ? <Offer key={pulls.branch} pulls={pulls} offer={offer} git={git} workspace={workspace} again={!!pr} />
        : pr ? null
        : !pulls.branch ? <Line>Git is on a single commit here. A pull request needs a branch.</Line>
        : onBase ? <NewBranch base={pulls.base} work={git.uncommitted.length > 0 || git.ahead > 0} workspace={workspace} />
        : <Line>None yet. <Mono>{pulls.branch}</Mono> has no commit that <Mono>{pulls.base}</Mono> lacks.</Line>}
    </>
  );
}

/** On the main branch, a pull request starts with a branch of its own. */
function NewBranch({ base, work, workspace }: { base: string; work: boolean; workspace: Workspace }) {
  const [name, setName] = useState<string | null>(null);
  const busy = useApp(s => s.prBusy);
  const id = useId();
  const close = () => { leave('branch'); setName(null); };
  const create = async () => { if (name?.trim() && await createBranch(name.trim(), workspace)) close(); };
  return (
    <>
      <Line>None yet. You are on <Mono>{base}</Mono>, and a pull request needs a branch of its own.{work && name === null && ' Your changes come along.'}</Line>
      {name === null ? <Button data-pr="branch" className="btn-sm self-start" onClick={() => setName('')}><GitBranch size={12} aria-hidden="true" />New branch</Button> : (
        <form className="flex flex-col gap-2" onSubmit={e => { e.preventDefault(); void create(); }}>
          <label htmlFor={id} className="sr-only">Name of the new branch</label>
          <input id={id} autoFocus value={name} onChange={e => setName(e.target.value)} maxLength={200} spellCheck={false} placeholder="fix/login-error" className={cx(FIELD, 'font-mono')}
            onKeyDown={e => { if (e.key === 'Escape') { e.stopPropagation(); close(); } }} />
          <div className="flex gap-1.5">
            <Button type="submit" variant="primary" className="btn-sm" disabled={!!busy || !name.trim()}>{busy === 'branch' ? 'Making it…' : 'Make the branch'}</Button>
            <Button variant="ghost" className="btn-sm" disabled={!!busy} onClick={close}>Cancel</Button>
          </div>
        </form>
      )}
    </>
  );
}

function Offer({ pulls, offer, git, workspace, again }: { pulls: Ready; offer: NonNullable<Ready['offer']>; git: Repo; workspace: Workspace; again: boolean }) {
  const [open, setOpen] = useState(false);
  const place = `pr:${pulls.repo}:${pulls.branch}`;
  // null: as it was suggested, so new commits still change it.
  const [title, setTitle] = useKept<string | null>(`${place}:title`, null);
  const [body, setBody] = useKept<string | null>(`${place}:body`, null);
  const [base, setBase] = useState(pulls.base);
  const [draft, setDraft] = useState(false);
  const busy = useApp(s => s.prBusy);
  const ids = { title: useId(), body: useId(), base: useId() };
  const left = fileCount(git.uncommitted);
  if (!open) {
    return (
      <>
        <Line>{offer.commits === null ? <>None yet. <Mono>{pulls.branch}</Mono> can go into <Mono>{pulls.base}</Mono>.</>
          : <>{again ? 'New since then: ' : ''}{count(offer.commits, 'commit')} that <Mono>{pulls.base}</Mono> does not have yet.</>}</Line>
        <Button data-pr="offer" className="btn-sm self-start" onClick={() => setOpen(true)}><GitPullRequest size={13} aria-hidden="true" />Open a pull request…</Button>
      </>
    );
  }
  const close = () => { leave('offer'); setOpen(false); };
  const go = async () => {
    const { repo, into, branch, head } = pulls;
    if (!branch || !head) return;
    const ok = await openPull({ approved: { repo, into, branch, head, public: pulls.public }, title: title ?? offer.title, body: body ?? offer.body, base, draft }, workspace);
    if (ok) { setTitle(null); setBody(null); close(); }
  };
  return (
    <form className="flex flex-col gap-2" onSubmit={e => { e.preventDefault(); void go(); }}>
      <label htmlFor={ids.title} className="sr-only">Title</label>
      <input id={ids.title} autoFocus readOnly={!!busy} value={title ?? offer.title} onChange={e => setTitle(e.target.value)} maxLength={256} placeholder="Title" className={cx(FIELD, 'font-medium')} />
      <label htmlFor={ids.body} className="sr-only">Description</label>
      <textarea id={ids.body} rows={6} readOnly={!!busy} value={body ?? offer.body} onChange={e => setBody(e.target.value)} maxLength={60_000} placeholder="What changes, and why" className={cx(FIELD, 'resize-y')} />
      <div className="flex items-center gap-2 text-sm text-text-2">
        <label htmlFor={ids.base} className="shrink-0">Into</label>
        <input id={ids.base} readOnly={!!busy} value={base} onChange={e => setBase(e.target.value)} maxLength={200} spellCheck={false} className={cx(FIELD, 'min-w-0 flex-1 py-1 font-mono')} />
        <span className="flex shrink-0 items-center gap-1.5">Draft<Toggle label="Open it as a draft" checked={draft} onChange={setDraft} /></span>
      </div>
      <div className="ask flex flex-col gap-2.5 rounded-xl border px-3.5 py-3 text-sm">
        <p>
          Pushes <Mono>{pulls.branch}</Mono> to <Mono>{pulls.repo}</Mono> on GitHub and opens the pull request {pulls.into === pulls.repo ? 'there' : <>in <Mono>{pulls.into}</Mono></>}, under your name.{' '}
          {pulls.public ? 'Everyone can see it.' : 'People with access to the repository can see it.'}
          {left > 0 && ` ${left === 1 ? 'The file' : `The ${left.toLocaleString('en-US')} files`} you have not committed ${left === 1 ? 'stays' : 'stay'} here.`}
        </p>
        <div className="flex gap-1.5">
          <Button type="submit" variant="you" className="btn-sm" disabled={!!busy || !(title ?? offer.title).trim() || !base.trim()}>{busy === 'open' ? 'Opening…' : 'Push and open'}</Button>
          <Button variant="ghost" className="btn-sm" disabled={!!busy} onClick={close}>Cancel</Button>
        </div>
      </div>
    </form>
  );
}

const STATE: Record<PullRequest['state'], string> = { open: 'Open', draft: 'Draft', merged: 'Merged', closed: 'Closed' };

function Pull({ pr, repo, workspace }: { pr: PullRequest; repo: string; workspace: Workspace }) {
  const live = pr.state === 'open' || pr.state === 'draft';
  return (
    <>
      <div className="flex items-start gap-2">
        <Tip label="Open it on GitHub">
          <button type="button" onClick={() => openLink(pr.url)} className="min-h-6 min-w-0 flex-1 rounded text-left text-sm font-medium [overflow-wrap:anywhere] hover:underline">
            {pr.title}<ExternalLink size={11} className="ml-1 inline align-[-1px] text-muted" aria-hidden="true" /><span className="sr-only">, opens on GitHub</span>
          </button>
        </Tip>
        <span className="mt-0.5 shrink-0 rounded-md border border-line-2 px-1.5 text-xs leading-[18px] text-text-2">{STATE[pr.state]}</span>
      </div>
      {!live ? <Line>{pr.state === 'merged' ? <>Merged into <Mono>{pr.base}</Mono>.</> : 'Closed without a merge.'}</Line> : (
        <>
          {pr.here === 'ahead' && <p className="text-sm text-accent">Your newest commits are not in it yet. Push them in Changes.</p>}
          {pr.here === 'other' && <p className="text-sm text-accent">It has commits that this computer does not have.</p>}
          {pr.conflicts && <p className="text-sm text-bad">It has conflicts with {pr.base}.</p>}
          <Checks pr={pr} repo={repo} workspace={workspace} />
          {(pr.approved.length > 0 || pr.changes_asked.length > 0) && (
            <Line>{[pr.approved.length && `Approved by ${pr.approved.join(', ')}.`, pr.changes_asked.length && `${pr.changes_asked.join(', ')} asked for changes.`].filter(Boolean).join(' ')}</Line>
          )}
          <Comments pr={pr} repo={repo} workspace={workspace} />
        </>
      )}
    </>
  );
}

/** "2 of 7 checks failed", or how far they are. */
export function checksText(checks: PrCheck[]): string {
  const ran = checks.filter(c => c.state !== 'skipped');
  const of = (state: PrCheck['state']) => ran.filter(c => c.state === state).length;
  if (!ran.length) return checks.length ? 'All checks were skipped' : 'No checks yet';
  const running = of('running'), failed = of('failed');
  const rest = running ? `, ${running} running` : '';
  if (failed) return `${failed} of ${count(ran.length, 'check')} failed${rest}`;
  if (running) return `${ran.length - running} of ${count(ran.length, 'check')} done`;
  if (of('cancelled')) return `${of('cancelled')} of ${count(ran.length, 'check')} cancelled`;
  return ran.length === 1 ? 'The check passed' : `All ${ran.length} checks passed`;
}

const WORD: Record<PrCheck['state'], string> = { running: 'running', passed: 'passed', failed: 'failed', cancelled: 'cancelled', skipped: 'skipped' };
const MARK: Record<PrCheck['state'], Status> = { running: 'work', passed: 'ok', failed: 'bad', cancelled: 'hold', skipped: 'todo' };

function Checks({ pr, repo, workspace }: { pr: PullRequest; repo: string; workspace: Workspace }) {
  const busy = useApp(s => s.prBusy);
  const failed = pr.checks.some(c => c.state === 'failed');
  const [all, setAll] = useState(false);
  // What passed needs no line of its own until somebody asks.
  const first = pr.checks.filter(c => c.state === 'failed' || c.state === 'running');
  const shown = all ? pr.checks : first.slice(0, 8);
  return (
    <div className="flex flex-col gap-1.5">
      <button type="button" aria-expanded={all} disabled={pr.checks.length === shown.length && !all} onClick={() => setAll(a => !a)}
        className="btn-text group/checks w-fit text-sm text-text-2 enabled:hover:text-text">
        <span role="status">{checksText(pr.checks)}</span>
        {(all || pr.checks.length > shown.length) && <ChevronRight size={12} aria-hidden="true" className={cx('transition-transform', all && 'rotate-90')} />}
      </button>
      {shown.length > 0 && (
        <ul className="flex flex-col">
          {shown.map((c, i) => (
            <li key={`${c.name}${i}`}>
              <button type="button" disabled={!c.url} onClick={() => c.url && openLink(c.url)} className="-mx-2 flex h-[30px] w-[calc(100%+16px)] items-center gap-2.5 rounded-lg px-2 text-left text-sm enabled:hover:bg-fill">
                <StatusMark status={MARK[c.state]} size={14} />
                <span className="min-w-0 flex-1 truncate">{c.name}<span className="sr-only"> {WORD[c.state]}{c.url && ', opens its page'}</span></span>
                {c.url && <ExternalLink size={11} className="shrink-0 text-muted" aria-hidden="true" />}
              </button>
            </li>
          ))}
        </ul>
      )}
      {failed && !pr.watch?.on && (
        <Button className="btn-sm self-start" disabled={!!busy} onClick={() => { leave(); void fixPull(repo, pr.number, [], workspace); }}><Wrench size={13} aria-hidden="true" />{busy === 'collect' ? 'Reading the logs…' : 'Fix with Gemini'}</Button>
      )}
      {(failed || pr.checks.some(c => c.state === 'running') || pr.watch) && <Watch pr={pr} repo={repo} workspace={workspace} />}
    </div>
  );
}

const PHASE = {
  looking: 'Waits for the checks.', told: 'What failed goes to Gemini. Look at its change, then push it.',
  passed: 'All passed, so this is done.', closed: 'The pull request was closed.', late: 'Nothing happened for 3 hours, so this ended.',
};

function Watch({ pr, repo, workspace }: { pr: PullRequest; repo: string; workspace: Workspace }) {
  const { chat, title, busy, wakes } = useApp(useShallow(s => ({
    chat: s.chat, busy: s.prBusy, wakes: s.core?.settings.wakeChats ?? true,
    title: s.chats.find(c => c.id === pr.watch?.chat)?.title,
  })));
  const w = pr.watch;
  const elsewhere = !!w?.on && w.chat !== chat;
  // A chat that is not there yet has nothing to go on with.
  if (!chat && !w?.on) return null;
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex items-center gap-2 text-sm">
        <span className="min-w-0 flex-1">Keep fixing failing checks</span>
        <Toggle label="Gemini keeps fixing failing checks" checked={!!w?.on} onChange={on => { if (!busy) void watchPull(repo, pr.number, on, workspace); }} />
      </div>
      <p role="status" className="text-xs text-muted">
        {!w?.on && w?.phase !== 'passed' && w?.phase !== 'late'
          ? `When a check fails, Gemini reads its log and fixes it in this chat, never in Full access. You look at the change and push it.${wakes ? '' : ' It hears of it with your next message, because it does not go on by itself (Settings, General).'}`
          : <>{PHASE[w!.phase]}{w!.trouble && ` ${w!.trouble}`}</>}
        {elsewhere && <> In <button type="button" className="font-medium text-text-2 underline underline-offset-2 hover:text-text" onClick={() => void selectChat(w!.chat)}>{title ?? 'another chat'}</button>.</>}
      </p>
    </div>
  );
}

/** Comments with their answers, in the order they began; `settled` ones apart. */
export function conversations(comments: PrComment[]): { open: PrComment[][]; settled: PrComment[][] } {
  const all = new Map<number, PrComment[]>();
  for (const c of comments) { const first = c.answers ?? c.id; all.set(first, [...(all.get(first) ?? []), c]); }
  const lists = [...all.values()];
  return { open: lists.filter(l => !l[0].resolved), settled: lists.filter(l => l[0].resolved) };
}

function Comments({ pr, repo, workspace }: { pr: PullRequest; repo: string; workspace: Workspace }) {
  const { open, settled } = conversations(pr.comments);
  const [all, setAll] = useState(false);
  const [writing, setWriting] = useState(false);
  const newest = all ? [...settled, ...open] : open.slice(-3);
  const more = open.length + settled.length - newest.length;
  return (
    <div className="flex flex-col gap-2">
      {newest.length > 0 && (
        <ul aria-label="Comments" className="flex flex-col gap-2">
          {newest.map(list => <Conversation key={list[0].id} list={list} pr={pr} repo={repo} workspace={workspace} />)}
        </ul>
      )}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
        {(more > 0 || all) && <button type="button" onClick={() => setAll(a => !a)} className="btn-text font-medium text-text-2 hover:text-text">
          {all ? 'Show fewer' : `Show ${count(more, 'more conversation')}${settled.length ? `, ${settled.length} settled` : ''}`}
        </button>}
        {pr.more_comments && all && <span className="text-muted">Older ones are on GitHub.</span>}
        {!writing && <button data-pr="write" type="button" onClick={() => setWriting(true)} className="btn-text font-medium text-text-2 hover:text-text">Write a comment</button>}
      </div>
      {writing && <Write label="Comment on the pull request" pr={pr} repo={repo} workspace={workspace} onClose={() => { leave('write'); setWriting(false); }} />}
    </div>
  );
}

function Conversation({ list, pr, repo, workspace }: { list: PrComment[]; pr: PullRequest; repo: string; workspace: Workspace }) {
  const busy = useApp(s => s.prBusy);
  const [answer, setAnswer] = useState(false);
  const first = list[0];
  // Under the pull request itself, an answer is one more comment.
  const root = first.kind === 'line' ? first.answers ?? first.id : undefined;
  const place = first.path && `${first.path.split('/').at(-1)}${first.line ? `:${first.line}` : ''}`;
  return (
    <li className="flex flex-col gap-1.5 rounded-xl border border-line-2 px-3 py-2.5">
      {place && <Tip label={first.path!}><span className="w-fit max-w-full truncate font-mono text-xs text-muted">{place}</span></Tip>}
      {list.map(c => <Said key={c.id} c={c} />)}
      <div className="flex gap-1.5">
        {!list.every(c => c.mine) && <Button variant="ghost" className="btn-sm -ml-2.5" disabled={!!busy} onClick={() => { leave(); void fixPull(repo, pr.number, [first.id], workspace); }}><Wrench size={11} aria-hidden="true" />Fix with Gemini</Button>}
        {root && !answer && <Button data-pr={`answer-${root}`} variant="ghost" className="btn-sm" onClick={() => setAnswer(true)}><Reply size={11} aria-hidden="true" />Answer</Button>}
      </div>
      {answer && <Write label={`Answer ${first.author}`} answers={root} pr={pr} repo={repo} workspace={workspace} onClose={() => { leave(`answer-${root}`); setAnswer(false); }} />}
    </li>
  );
}

function Said({ c }: { c: PrComment }) {
  const [open, setOpen] = useState(false);
  const long = c.text.length > 240 || c.text.split('\n').length > 4;
  return (
    <div className="text-sm">
      <p className="text-xs text-muted">
        <span className="font-medium text-text-2">{c.mine ? 'You' : c.author}</span>{!c.member && !c.mine && <Tip label="This person does not work on the repository. Read what they ask before Gemini does it."><span className="ml-1 font-medium text-text">from outside</span></Tip>}
        {' '}{ago(Date.parse(c.at), Date.now())}
      </p>
      <p className={cx('whitespace-pre-wrap text-text-2 [overflow-wrap:anywhere]', long && !open && 'line-clamp-4')}>{c.text.split(/(`[^`\n]+`)/).map((t, i) => (i % 2 ? <code key={i} className="font-mono text-[12.5px] text-text">{t.slice(1, -1)}</code> : t))}{c.cut && open && ' […]'}</p>
      {long && <button type="button" aria-expanded={open} onClick={() => setOpen(o => !o)} className="rounded text-xs font-medium text-muted hover:text-text">{open ? 'Less' : 'More'}</button>}
    </div>
  );
}

/** Writes on GitHub as the user, who sees where it goes. */
function Write({ label, answers, pr, repo, workspace, onClose }: { label: string; answers?: number; pr: PullRequest; repo: string; workspace: Workspace; onClose: () => void }) {
  const [text, setText] = useKept(`prc:${repo}#${pr.number}:${answers ?? ''}`, '');
  const busy = useApp(s => s.prBusy);
  const id = useId();
  const post = async () => { if (text.trim() && await postComment(repo, pr.number, text.trim(), answers, workspace)) { setText(''); onClose(); } };
  return (
    <form className="flex flex-col gap-1.5" onSubmit={e => { e.preventDefault(); void post(); }}>
      <label htmlFor={id} className="sr-only">{label}</label>
      <textarea id={id} autoFocus rows={3} readOnly={busy === 'post'} value={text} onChange={e => setText(e.target.value)} maxLength={20_000} placeholder={label} className={cx(FIELD, 'resize-y')}
        onKeyDown={e => { if (e.key === 'Escape' && !e.nativeEvent.isComposing) { e.stopPropagation(); onClose(); } }} />
      <p className="text-xs text-muted">Goes to <span className="font-mono">{repo}</span> #{pr.number} under your name.</p>
      <div className="flex gap-1.5">
        <Button type="submit" variant="primary" className="btn-sm" disabled={!!busy || !text.trim()}><MessageSquareText size={12} aria-hidden="true" />{busy === 'post' ? 'Posting…' : 'Post on GitHub'}</Button>
        <Button variant="ghost" className="btn-sm" disabled={!!busy} onClick={onClose}>Cancel</Button>
      </div>
    </form>
  );
}
