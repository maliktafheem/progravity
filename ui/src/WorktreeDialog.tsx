// Per-chat Git worktree create, handoff (apply patch or merge commits), and cleanup dialog.
import { useEffect, useRef, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Dialog } from '@base-ui/react/dialog';
import { AlertTriangle, GitBranch, GitMerge, Layers, Trash2, X } from 'lucide-react';
import { closeWorktreeDialog, createWorktreeChat, handoffWorktree, removeWorktree, useApp } from './store';
import { plainPath } from './logic';
import { Button, cx, IconButton, Tip } from './ui';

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
  const branchRef = useRef<HTMLInputElement>(null);

  const project = target?.mode === 'create' ? projects.find(p => p.id === target.project) : null;
  const chat = target?.mode === 'handoff'
    ? (chats.find(c => c.id === target.chat) ?? archived?.find(c => c.id === target.chat) ?? null)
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
      if (!force && /force|uncommitted|unmerged/i.test(res.error)) setForceArmed(true);
    }
  };

  return (
    <Dialog.Root open={!!target} onOpenChange={open => { if (!open) closeWorktreeDialog(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup
          initialFocus={target?.mode === 'create' ? branchRef : undefined}
          aria-label={target?.mode === 'create' ? 'New worktree chat' : 'Worktree handoff'}
          className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[min(640px,85vh)] w-[min(540px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden"
        >
          <div className="flex items-center justify-between border-b border-line py-2.5 pr-2 pl-4">
            <div className="min-w-0">
              <Dialog.Title className="flex items-center gap-2 font-display text-[15px] font-semibold">
                <GitBranch size={15} className="shrink-0 text-accent" aria-hidden="true" />
                {target?.mode === 'create' ? 'New worktree chat' : 'Worktree handoff'}
              </Dialog.Title>
              {target?.mode === 'create' && project && (
                <p className="mt-0.5 truncate text-xs text-muted">
                  Isolated Git checkout for <span className="font-medium text-text-2">{project.name}</span>
                </p>
              )}
              {target?.mode === 'handoff' && wt && (
                <p className="mt-0.5 truncate font-mono text-xs text-muted">
                  {wt.branch}, based on {wt.base.slice(0, 7)}
                </p>
              )}
            </div>
            <Dialog.Close render={<IconButton label="Close (Esc)" disabled={busy} />}><X size={15} aria-hidden="true" /></Dialog.Close>
          </div>

          {target?.mode === 'create' ? (
            <>
              <div className="flex flex-col gap-3 overflow-y-auto p-4">
                <p className="text-xs leading-relaxed text-text-2">
                  Creates a separate Git worktree on a new branch inside Progravity&rsquo;s data folder. Gemini, subagents, Git, and the terminal in this chat will run inside the isolated checkout without touching your main working tree.
                </p>
                <div className="flex flex-col gap-1">
                  <label htmlFor="wt-branch" className="text-xs font-medium text-text-2">Branch name (optional)</label>
                  <input
                    id="wt-branch"
                    ref={branchRef}
                    value={branch}
                    onChange={e => setBranch(e.target.value)}
                    onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); void onCreate(); } }}
                    maxLength={120}
                    placeholder="progravity/<auto>"
                    className="h-8 rounded-lg border border-line-2 bg-panel px-2.5 font-mono text-xs text-text outline-none focus:border-accent"
                  />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="wt-title" className="text-xs font-medium text-text-2">Chat title (optional)</label>
                  <input
                    id="wt-title"
                    value={title}
                    onChange={e => setTitle(e.target.value)}
                    onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); void onCreate(); } }}
                    maxLength={160}
                    placeholder={branch.trim() ? `Worktree: ${branch.trim()}` : 'Worktree: progravity/...'}
                    className="h-8 rounded-lg border border-line-2 bg-panel px-2.5 text-sm text-text outline-none focus:border-accent"
                  />
                </div>
                {error && <p role="alert" className="text-xs text-bad">{error}</p>}
              </div>
              <div className="flex items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
                <Button variant="ghost" disabled={busy} onClick={closeWorktreeDialog}>Cancel</Button>
                <Button variant="primary" disabled={busy} onClick={() => void onCreate()}>
                  <GitBranch size={13} aria-hidden="true" />{busy ? 'Creating...' : 'Create worktree'}
                </Button>
              </div>
            </>
          ) : (
            <>
              <div className="flex flex-col gap-3 overflow-y-auto p-4">
                {!wt ? (
                  <p className="text-xs text-muted">This chat no longer has an attached Git worktree.</p>
                ) : (
                  <>
                    <div className="rounded-lg border border-line bg-panel px-3 py-2 text-xs">
                      <p className="font-medium text-text">{chat?.title || 'Worktree chat'}</p>
                      <Tip label={plainPath(wt.path)}><p className="mt-0.5 truncate font-mono text-[11.5px] text-muted">{plainPath(wt.path)}</p></Tip>
                    </div>
                    <div role="radiogroup" aria-label="Handoff mode" className="flex flex-col gap-2">
                      <button
                        type="button"
                        role="radio"
                        aria-checked={mode === 'apply'}
                        onClick={() => pickMode('apply')}
                        className={cx(
                          'flex items-start gap-2.5 rounded-lg border px-3 py-2.5 text-left transition-colors',
                          mode === 'apply' ? 'border-accent bg-accent/[0.06]' : 'border-line bg-panel hover:bg-raised',
                        )}
                      >
                        <Layers size={15} className={cx('mt-0.5 shrink-0', mode === 'apply' ? 'text-accent' : 'text-muted')} aria-hidden="true" />
                        <span className="min-w-0 flex-1">
                          <span className="block text-sm font-medium text-text">Apply patch to main checkout</span>
                          <span className="mt-0.5 block text-xs leading-snug text-muted">
                            Applies all tracked changes (committed, staged, and unstaged) as working-tree edits in your original checkout. Stage or commit untracked files first.
                          </span>
                        </span>
                      </button>
                      <button
                        type="button"
                        role="radio"
                        aria-checked={mode === 'merge'}
                        onClick={() => pickMode('merge')}
                        className={cx(
                          'flex items-start gap-2.5 rounded-lg border px-3 py-2.5 text-left transition-colors',
                          mode === 'merge' ? 'border-accent bg-accent/[0.06]' : 'border-line bg-panel hover:bg-raised',
                        )}
                      >
                        <GitMerge size={15} className={cx('mt-0.5 shrink-0', mode === 'merge' ? 'text-accent' : 'text-muted')} aria-hidden="true" />
                        <span className="min-w-0 flex-1">
                          <span className="block text-sm font-medium text-text">Merge commits into main checkout</span>
                          <span className="mt-0.5 block text-xs leading-snug text-muted">
                            Merges <span className="font-mono text-text-2">{wt.branch}</span> into your original checkout&rsquo;s current branch. Both checkouts must be clean.
                          </span>
                        </span>
                      </button>
                    </div>
                    <label className="flex cursor-pointer items-center gap-2 text-xs text-text-2 select-none">
                      <input
                        type="checkbox"
                        checked={removeAfter}
                        onChange={e => setRemoveAfter(e.target.checked)}
                        className="size-3.5 accent-[var(--accent)]"
                      />
                      <span>
                        {mode === 'merge'
                          ? 'Remove worktree and delete merged branch after handoff'
                          : 'Remove worktree after handoff (keeps the branch)'}
                      </span>
                    </label>
                    {error && <p role="alert" className="text-xs leading-snug text-bad">{error}</p>}
                    <div className="mt-1 flex flex-col gap-2 border-t border-line pt-3">
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-xs text-muted">Detach without handing off</span>
                        <Button className="h-7 text-xs text-bad" disabled={busy} onClick={() => void onRemove(false)}>
                          <Trash2 size={12} aria-hidden="true" />Remove worktree
                        </Button>
                      </div>
                      {forceArmed && (
                        <div className="flex items-center justify-between gap-2 rounded-lg border border-bad/35 bg-bad/[0.06] px-2.5 py-2 text-xs">
                          <span className="flex items-center gap-1.5 text-bad">
                            <AlertTriangle size={13} className="shrink-0" aria-hidden="true" />
                            Discard uncommitted or unmerged worktree changes?
                          </span>
                          <Button className="h-7 shrink-0 border-bad/40 text-xs text-bad hover:bg-bad/15" disabled={busy} onClick={() => void onRemove(true)}>
                            Force remove
                          </Button>
                        </div>
                      )}
                    </div>
                  </>
                )}
              </div>
              <div className="flex items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
                <Button variant="ghost" disabled={busy} onClick={closeWorktreeDialog}>Cancel</Button>
                {wt && (
                  <Button variant="primary" disabled={busy} onClick={() => void onHandoff()}>
                    {mode === 'merge' ? <GitMerge size={13} aria-hidden="true" /> : <Layers size={13} aria-hidden="true" />}
                    {busy ? 'Handing off...' : mode === 'merge' ? 'Merge into main' : 'Apply to main'}
                  </Button>
                )}
              </div>
            </>
          )}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
