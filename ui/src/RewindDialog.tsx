// Full checkpoint rewind dialog (Esc+Esc / /rewind / Command Palette) — tools/checkpoints.rs.
import { useEffect, useMemo, useRef, useState } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { AlertTriangle, Check, FileCode2, GitFork, History, RotateCcw, Trash2, X } from 'lucide-react';
import { bridge, type RewindMode, type RewindPreview, type RewindResult } from './tauri';
import { findChat, tabKey } from './logic';
import { closeRewindDialog, runRewind, useApp } from './store';
import { Button, cx, IconButton, Segmented } from './ui';

/** A file's row after a rewind that stopped, in words. The core's preflight also reports `ready`. */
const REWIND_ROW: Record<string, string> = {
  ready: 'not changed yet', restored: 'put back', unchanged: 'already as before', conflict: 'changed since',
  error: 'failed', removed: 'deleted, copy kept 30 days',
};

/** With its day: a chat's turns can be weeks apart. */
const when = (ms: number) => new Date(ms).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });

const MODES: { value: RewindMode; label: string; hint: string }[] = [
  { value: 'both', label: 'Code & chat', hint: 'Roll back file checkpoints and rewind the conversation to this point.' },
  { value: 'code_only', label: 'Code only', hint: 'Roll back file checkpoints without changing conversation history.' },
  { value: 'conversation_only', label: 'Chat only', hint: 'Rewind conversation history without touching files on disk.' },
  { value: 'fork', label: 'New chat from here', hint: 'Continue from this point in a new chat, without changing this chat or files.' },
];

export function RewindDialog() {
  const chatId = useApp(s => s.rewindDialog);
  const chatTitle = useApp(s => findChat(s, chatId)?.title);
  const [preview, setPreview] = useState<RewindPreview | null>(null);
  const [previewFor, setPreviewFor] = useState<string | null>(null);
  const [selectedReply, setSelectedReply] = useState<string | null>(null);
  const [inclusive, setInclusive] = useState(false);
  const [mode, setMode] = useState<RewindMode>('both');
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [result, setResult] = useState<RewindResult | null>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!chatId) {
      setPreview(null);
      setPreviewFor(null);
      setSelectedReply(null);
      setError('');
      setResult(null);
      setLoading(false);
      return;
    }
    let stale = false;
    setPreview(null);
    setPreviewFor(null);
    setSelectedReply(null);
    setInclusive(false);
    setMode('both');
    setError('');
    setResult(null);
    setLoading(true);
    bridge.invoke('chat_rewind_preview', { chat: chatId })
      .then(res => {
        if (stale) return;
        setPreview(res);
        setPreviewFor(chatId);
        const last = res.turns.at(-1);
        setSelectedReply(last?.reply_id ?? null);
        if (res.running) setMode('fork');
      })
      .catch(e => {
        if (!stale) setError(String(e));
      })
      .finally(() => {
        if (!stale) setLoading(false);
      });
    return () => { stale = true; };
  }, [chatId]);

  const ready = !!chatId && previewFor === chatId && !!preview;
  const turns = useMemo(() => preview?.turns ?? [], [preview]);
  const selectedIdx = useMemo(() => turns.findIndex(t => t.reply_id === selectedReply), [turns, selectedReply]);

  const affectedFiles = useMemo(() => {
    if (selectedIdx < 0) return [] as string[];
    const start = inclusive ? selectedIdx + 1 : selectedIdx;
    const set = new Set<string>();
    for (let i = start; i < turns.length; i++) {
      for (const f of turns[i].checkpoint_files) set.add(f);
    }
    return Array.from(set).sort();
  }, [turns, selectedIdx, inclusive]);

  // The chosen turn is in view, also the one chosen when the list opens (the last), and has the focus
  // once the list is there.
  const chosen = () => listRef.current?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]');
  useEffect(() => {
    chosen()?.scrollIntoView({ block: 'nearest' });
    if (document.activeElement === listRef.current) chosen()?.focus({ preventScroll: true });
  }, [selectedReply, ready]);
  const choose = (i: number) => {
    setSelectedReply(turns[i].reply_id); setResult(null); setError('');
    listRef.current?.querySelectorAll<HTMLElement>('[role="radio"]')[i]?.focus({ preventScroll: true });
  };

  const hasConflicts = !!result && !result.ok && result.files.some(f => f.status === 'conflict');
  const runningBlocked = !!preview?.running && mode !== 'fork';

  const apply = async (force = false) => {
    if (!chatId || !ready || !selectedReply || busy || runningBlocked) return;
    setBusy(true);
    setError('');
    try {
      const res = await runRewind(chatId, selectedReply, inclusive, mode, force);
      setResult(res);
      // A rewind can restore some files and then stop; keep the dialog open to show what happened.
      if (res.ok) closeRewindDialog();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog.Root open={!!chatId} onOpenChange={open => { if (!open) closeRewindDialog(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup
          initialFocus={listRef}
          aria-label="Rewind chat and checkpoints"
          className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[min(660px,86vh)] w-[min(660px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden"
        >
          <div className="flex items-center justify-between border-b border-line py-2.5 pr-2 pl-4">
            <div className="min-w-0">
              <Dialog.Title className="flex items-center gap-2 font-display text-[15px] font-semibold">
                <History size={15} className="text-muted" aria-hidden="true" />
                Rewind chat and checkpoints
              </Dialog.Title>
              {chatTitle && <p className="mt-0.5 truncate text-xs text-muted">{chatTitle}</p>}
            </div>
            <Dialog.Close render={<IconButton label="Close (Esc)" />}><X size={15} aria-hidden="true" /></Dialog.Close>
          </div>

          {/* Only the turns scroll: what the rewind does, and to which files, stays in view under them. */}
          <div ref={listRef} tabIndex={-1} onFocus={e => { if (e.target === e.currentTarget) chosen()?.focus({ preventScroll: true }); }} className="min-h-24 flex-1 overflow-y-auto overscroll-contain p-4 outline-none">
            {loading && <p className="text-sm text-muted">Reading the turns…</p>}
            {ready && turns.length === 0 && (
              <p className="text-sm text-muted">This chat has no completed turns to rewind yet.</p>
            )}
            {ready && turns.length > 0 && (
              <div className="flex flex-col gap-1.5" role="radiogroup" aria-label="Choose a turn"
                onKeyDown={e => {
                  const to = tabKey(e.key === 'ArrowDown' ? 'ArrowRight' : e.key === 'ArrowUp' ? 'ArrowLeft' : e.key, selectedIdx, turns.length);
                  if (to != null) { e.preventDefault(); choose(to); }
                }}>
                {turns.map((t, i) => {
                  const active = t.reply_id === selectedReply;
                  return (
                    <button
                      key={t.reply_id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      tabIndex={active ? 0 : -1}
                      onClick={() => choose(i)}
                      className={cx(
                        'flex items-start gap-2.5 rounded-lg border px-3 py-2 text-left transition-colors',
                        active ? 'border-accent bg-select' : 'border-line bg-surface hover:bg-raised',
                      )}
                    >
                      <span className="mt-0.5 shrink-0 font-mono text-xs text-muted tabular-nums">#{t.index + 1}</span>
                      <div className="min-w-0 flex-1">
                        <p className="truncate text-sm text-text">{t.user_preview || '(empty prompt)'}</p>
                        <div className="mt-0.5 flex flex-wrap items-center gap-2 text-xs text-muted">
                          {t.time != null && <span className="tabular-nums">{when(t.time)}</span>}
                          {t.has_checkpoint && (
                            <span className="inline-flex items-center gap-1 text-text-2">
                              <FileCode2 size={11} aria-hidden="true" />
                              {t.checkpoint_files.length} {t.checkpoint_files.length === 1 ? 'file' : 'files'} edited
                            </span>
                          )}
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          {ready && turns.length > 0 && (
            <div data-rewind-options className="flex max-h-[36vh] shrink-0 flex-col gap-2.5 overflow-y-auto border-t border-line px-4 py-3">
              {preview.running && (
                <p className="rounded-lg border border-auto/35 bg-auto/10 px-3 py-2 text-xs text-auto">
                  Gemini is working in this chat. Only a new chat from here is possible until the reply ends.
                </p>
              )}
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Segmented<'before' | 'after'>
                  label="Rewind boundary"
                  value={inclusive ? 'after' : 'before'}
                  onChange={v => { setInclusive(v === 'after'); setResult(null); }}
                  items={[
                    { value: 'before', label: 'Before this turn' },
                    { value: 'after', label: 'After this turn' },
                  ]}
                />
                <Segmented<RewindMode>
                  label="Rewind mode"
                  value={mode}
                  onChange={v => { setMode(v); setResult(null); }}
                  items={MODES.map(m => ({ value: m.value, label: m.label }))}
                />
              </div>
              <p className="text-xs text-muted">
                {MODES.find(m => m.value === mode)?.hint}
              </p>
              {(mode === 'both' || mode === 'code_only') && (
                <div className="rounded-lg border border-line bg-fill px-3 py-2">
                  <p className="text-xs font-medium text-text-2">
                    {affectedFiles.length
                      ? `Files rolled back (${affectedFiles.length}):`
                      : 'No file checkpoints in this range.'}
                  </p>
                  {affectedFiles.length > 0 && (
                    <ul className="mt-1 max-h-20 overflow-y-auto font-mono text-xs text-muted">
                      {affectedFiles.map(f => <li key={f} className="truncate">{f}</li>)}
                    </ul>
                  )}
                </div>
              )}
            </div>
          )}
          {(error || (result && !result.ok)) && (
            <div role="status" className="flex max-h-48 shrink-0 flex-col gap-2 overflow-y-auto border-t border-line px-4 py-3">
              {result && !result.ok && (
                <div className="rounded-lg border border-auto/40 bg-auto/10 px-3 py-2.5 text-xs">
                  <p className="font-medium text-auto">{result.message ?? (result.applied
                    ? 'Some files were restored, then the rewind stopped. Check the files below and rewind again.'
                    : 'Some files changed outside these turns. No files or messages were modified.')}</p>
                  {result.files.length > 0 && (
                    <ul className="mt-1.5 flex flex-col gap-1 font-mono">
                      {result.files.map(f => (
                        <li key={f.path} className="flex items-center gap-1.5">
                          {f.status === 'conflict'
                            ? <AlertTriangle size={12} className="shrink-0 text-auto" />
                            : f.status === 'error'
                              ? <AlertTriangle size={12} className="shrink-0 text-bad" />
                              : f.status === 'removed'
                                ? <Trash2 size={12} className="shrink-0 text-muted" />
                                : <Check size={12} className="shrink-0 text-ok" />}
                          <span className="truncate text-text">{f.path}</span>
                          <span className="ml-auto shrink-0 pl-2 font-sans text-muted">{f.error ?? REWIND_ROW[f.status]}</span>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              )}
              {error && <p role="alert" className="text-xs text-bad">{error}</p>}
            </div>
          )}

          <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
            <Button variant="ghost" disabled={busy} onClick={closeRewindDialog}>Cancel</Button>
            {hasConflicts && (
              <Button disabled={busy} onClick={() => void apply(true)}>
                <AlertTriangle size={13} className="text-auto" />
                Replace conflicting files anyway
              </Button>
            )}
            <Button
              variant="primary"
              disabled={busy || !ready || !selectedReply || runningBlocked}
              onClick={() => void apply(false)}
            >
              {mode === 'fork' ? <GitFork size={13} /> : <RotateCcw size={13} />}
              {busy ? 'Working…' : mode === 'fork' ? 'New chat from here' : 'Rewind'}
            </Button>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
