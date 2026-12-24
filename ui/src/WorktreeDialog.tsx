// Per-chat Git worktree create, handoff (apply patch or merge commits), and cleanup dialog.
import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { closeWorktreeDialog, createWorktreeChat, handoffWorktree, removeWorktree, useApp } from './store';
import { findChat, plainPath } from './logic';
import { Button, Choice, cx, FIELD, Sheet } from './ui';

export function WorktreeDialog() {
  const { target, busy, projects, chats, archived } = useApp(useShallow(s => ({
    target: s.worktreeDialog,
    busy: s.worktreeBusy,
    projects: s.projects,
    chats: s.chats,
    archived: s.archived,
  })));
  const [branch, setBranch] = useState('');
  const [title, setTitle] = useState('');
  const [mode, setMode] = useState<'apply' | 'merge'>('apply');
  const [removeAfter, setRemoveAfter] = useState(false);
  const [forceArmed, setForceArmed] = useState(false);
  const [error, setError] = useState('');
  const first = useRef<HTMLInputElement>(null);

  const project = target?.mode === 'create' ? projects.find(p => p.id === target.project) : null;
  const chat = target?.mode === 'handoff'
    ? findChat({ chats, archived }, target.chat) ?? null
    : null;
  const wt = chat?.worktree ?? null;

  useEffect(() => {
    if (!target) return;
    setBranch('');
    setTitle('');
    setMode('apply');
    setRemoveAfter(false);
    setForceArmed(false);
    setError('');
  }, [target]);

  const pickMode = (next: 'apply' | 'merge') => {
    setMode(next);
    // Merge leaves commits cleanly on the main branch, so removing the checkout afterwards is usually wanted;
    // Apply leaves unstaged edits in the main checkout, so keeping the worktree by default lets you inspect first.
    setRemoveAfter(next === 'merge');
    setError('');
  };

  const onCreate = async () => {
    if (!target || target.mode !== 'create' || busy) return;
    setError('');
    const res = await createWorktreeChat(target.project, branch, title);
    if (res.error) setError(res.error);
  };

  const onHandoff = async () => {
    if (!target || target.mode !== 'handoff' || busy) return;
    setError('');
    const res = await handoffWorktree(target.chat, mode, removeAfter);
    if (res.error) setError(res.error);
  };

  const onRemove = async (force: boolean) => {
    if (!target || target.mode !== 'handoff' || busy) return;
    setError('');
    const res = await removeWorktree(target.chat, force);
    if (res.error) {
      setError(res.error);
      if (!force && /choose to lose|uncommitted|unmerged/i.test(res.error)) setForceArmed(true);
    }
  };

  const create = target?.mode === 'create';
  const onEnter = (e: KeyboardEvent) => { if (e.key === 'Enter') { e.preventDefault(); void onCreate(); } };
  return (
    <Sheet open={!!target} onClose={closeWorktreeDialog} busy={!!busy} initialFocus={create ? first : undefined} className="w-[min(540px,calc(100vw-32px))]"
      title={create ? 'New chat in a worktree' : 'Bring the worktree back'}
      sub={create ? project?.name : chat?.title || 'Untitled chat'}
      buttons={<>
        <Button variant="ghost" disabled={busy} onClick={closeWorktreeDialog}>Cancel</Button>
        {create ? <Button variant="primary" disabled={busy} onClick={() => void onCreate()}>{busy ? 'Making the copy…' : 'Start the chat'}</Button>
          : wt && <Button variant="primary" disabled={busy} onClick={() => void onHandoff()}>{busy ? 'Bringing it back…' : mode === 'merge' ? 'Merge the commits' : 'Copy the changes over'}</Button>}
      </>}>
      {create ? (
        <>
          <p>Gemini, its subagents, Git and the terminal of this chat work in a copy of the project, on a branch of its own. The files you work on stay untouched until you bring the work back.</p>
          <div className="flex flex-col gap-1.5">
            <label htmlFor="wt-title" className="text-text">Name of the chat <span className="text-muted">(optional)</span></label>
            <input id="wt-title" ref={first} value={title} onChange={e => setTitle(e.target.value)} onKeyDown={onEnter} maxLength={160}
              placeholder={branch.trim() ? `Worktree: ${branch.trim()}` : 'Worktree: the name of the branch'} className={FIELD} />
          </div>
          <div className="flex flex-col gap-1.5">
            <label htmlFor="wt-branch" className="text-text">Name of the branch <span className="text-muted">(optional)</span></label>
            <input id="wt-branch" value={branch} onChange={e => setBranch(e.target.value)} onKeyDown={onEnter} maxLength={120}
              placeholder="progravity/…" spellCheck={false} className={cx(FIELD, 'font-mono text-[12.5px]')} />
          </div>
          {error && <p role="alert" className="text-bad">{error}</p>}
        </>
      ) : !wt ? <p>This chat no longer has a worktree.</p> : (
        <>
          <p>
            Its work is on the branch <span className="font-mono text-[12.5px] text-text [overflow-wrap:anywhere]">{wt.branch}</span>, started from <span className="font-mono text-[12.5px]">{wt.base.slice(0, 7)}</span>.
            <span className="block truncate font-mono text-[12.5px] text-muted">{plainPath(wt.path)}</span>
          </p>
          <fieldset className="flex flex-col gap-3" disabled={busy}>
            <legend className="sr-only">How the work comes back</legend>
            <Choice type="radio" name="wt-mode" checked={mode === 'apply'} onChange={() => pickMode('apply')} label="Copy the changes into your own files"
              text="Everything Git tracks there, committed or not, arrives as changes that are not committed yet, so you can look first. New files come along once they are ticked for the commit or committed." />
            <Choice type="radio" name="wt-mode" checked={mode === 'merge'} onChange={() => pickMode('merge')} label="Merge its commits into your branch"
              text="Keeps the commits as they are. Nothing uncommitted may be left on either side." />
          </fieldset>
          <Choice checked={removeAfter} disabled={busy} onChange={e => setRemoveAfter(e.target.checked)} className="border-t border-line pt-4"
            label="Remove the worktree afterwards" text={mode === 'merge' ? 'The merged branch goes too.' : 'The branch stays.'} />
          {error && <p role="alert" className="text-bad">{error}</p>}
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-line pt-4">
            <span className="min-w-0 flex-[1_1_14rem]">{forceArmed ? <span className="text-bad">What is not committed or merged in it is lost for good.</span> : 'Not needed any more?'}</span>
            <Button className="btn-sm text-bad" disabled={busy} onClick={() => void onRemove(forceArmed)}>{forceArmed ? 'Remove it and lose them' : 'Remove without bringing it back'}</Button>
          </div>
        </>
      )}
    </Sheet>
  );
}
