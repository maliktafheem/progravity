// Go back to an earlier point of a chat (Esc twice, /rewind, a reply's button or the search): tools/checkpoints.rs.
import { useEffect, useMemo, useRef, useState } from 'react';
import { bridge, type Commands, type RewindMode, type RewindPreview, type RewindResult } from './tauri';
import { filesText, findChat, moment, tabKey, upper } from './logic';
import { closeRewindDialog, runRewind, useApp } from './store';
import { Button, cx, Segmented, Sheet, StatusMark, type Status } from './ui';

/** A file's row after an attempt that stopped, in words. The core's preflight also reports `ready`. */
const REWIND_ROW: Record<string, { mark: Status; word: string }> = {
  ready: { mark: 'todo', word: 'not changed yet' }, restored: { mark: 'ok', word: 'put back' }, unchanged: { mark: 'ok', word: 'already as before' },
  conflict: { mark: 'you', word: 'changed since' }, error: { mark: 'bad', word: 'failed' }, removed: { mark: 'hold', word: 'deleted, copy kept 30 days' },
};


const MODES: { value: RewindMode; label: string }[] = [
  { value: 'both', label: 'Files and chat' }, { value: 'code_only', label: 'Files only' }, { value: 'conversation_only', label: 'Chat only' },
  { value: 'fork', label: 'Neither, start a new chat here' },
];

/** What going back does, with this chat's numbers. */
export function rewindText(mode: RewindMode, gone: number, files: number): string {
  if (mode === 'fork') return 'A new chat goes on from this point. This chat and your files stay as they are.';
  const chat = gone ? `${gone === 1 ? 'The reply' : `${gone} replies`} after this point ${gone === 1 ? 'leaves' : 'leave'} this chat` : 'No reply leaves this chat';
  const back = files ? `${filesText(files)} ${files === 1 ? 'goes' : 'go'} back to how ${files === 1 ? 'it was' : 'they were'} then` : 'no file was changed after it';
  if (mode === 'conversation_only') return `${chat}. Your files stay as they are.`;
  if (mode === 'code_only') return `${back[0].toUpperCase()}${back.slice(1)}. The chat stays as it is.`;
  return `${chat}, and ${back}.`;
}

type Restored = Commands['restore_reply_files'][1];

/** The folder as it was before a reply's first command (git/restore.rs): what differs now, then all of it put back
 *  at once. Going back itself only knows the files that Gemini edited. */
function RestorePoint({ chat, reply, off }: { chat: string; reply: string; off: boolean }) {
  const [seen, setSeen] = useState<Restored | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { setSeen(null); setError(''); }, [chat, reply]);
  const run = async (f: () => Promise<Restored | null>) => {
    setBusy(true); setError('');
    try { setSeen(await f()); } catch (e) { setError(String(e)); } finally { setBusy(false); }
  };
  const look = () => bridge.invoke('restore_reply_files', { chat, reply });
  const put = (preview: string) => bridge.invoke('restore_reply_files', { chat, reply, confirm: preview });
  const undo = async (from: string) => {
    const back = await bridge.invoke('restore_reply_files', { chat, reply, undo: from });
    await bridge.invoke('restore_reply_files', { chat, reply, undo: from, confirm: back.preview });
    return null;
  };
  const n = seen?.files.length ?? 0;
  return (
    <div data-restore-point className="flex flex-col gap-2 rounded-lg border border-line px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <p role="status" className="min-w-0 flex-[1_1_18rem] text-text-2">
          {!seen ? 'Gemini also ran commands after this point. What they changed stays, unless you put it back here.'
            : seen.applied ? `${filesText(n)} ${n === 1 ? 'is' : 'are'} as before Gemini’s first command.`
            : n ? `${filesText(n)} ${n === 1 ? 'differs' : 'differ'} from before Gemini’s first command. Changes you made yourself are among them.` : 'Nothing in the folder differs from before Gemini’s first command.'}
        </p>
        {!seen && <Button className="btn-sm" disabled={busy || off} onClick={() => void run(look)}>{busy ? 'Comparing…' : 'See what changed'}</Button>}
        {seen && !seen.applied && n > 0 && <Button className="btn-sm" disabled={busy || off} onClick={() => void run(() => put(seen.preview))}>{busy ? 'Putting back…' : 'Put them back'}</Button>}
        {seen?.applied && <Button className="btn-sm" disabled={busy || off} onClick={() => void run(() => undo(seen.preview))}>Undo</Button>}
      </div>
      {seen && !seen.applied && n > 0 && <ul aria-label="Files that differ" tabIndex={0} className="max-h-24 overflow-y-auto font-mono text-[12.5px] text-text-2">
        {seen.files.map(f => <li key={f} className="truncate">{f}</li>)}
      </ul>}
      {seen && !seen.applied && seen.skipped.length > 0 && <p className="text-muted">Not kept, so not put back: {seen.skipped.slice(0, 6).join(', ')}{seen.skipped.length > 6 ? ` and ${seen.skipped.length - 6} more` : ''}.</p>}
      {error && <p role="alert" className="text-bad">{error}</p>}
    </div>
  );
}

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
        const from = useApp.getState().rewindFrom;
        setSelectedReply((res.turns.find(t => t.reply_id === from) ?? last)?.reply_id ?? null);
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

  const { affectedFiles, lost, point } = useMemo(() => {
    const after = selectedIdx < 0 ? [] : turns.slice(inclusive ? selectedIdx + 1 : selectedIdx);
    const all = (f: (t: (typeof turns)[number]) => string[]) => [...new Set(after.flatMap(f))].sort();
    return { affectedFiles: all(t => t.checkpoint_files), lost: all(t => t.unrestorable ?? []), point: after.find(t => t.restore_point)?.reply_id };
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

  const files = mode === 'both' || mode === 'code_only';
  const gone = selectedIdx < 0 ? 0 : turns.length - selectedIdx - (inclusive ? 1 : 0);
  return (
    <Sheet open={!!chatId} onClose={closeRewindDialog} busy={busy} initialFocus={listRef} still className="w-[min(660px,calc(100vw-32px))]"
      title="Go back to an earlier point" sub={chatTitle}
      buttons={<>
        <Button variant="ghost" disabled={busy} onClick={closeRewindDialog}>Cancel</Button>
        {hasConflicts && <Button className="text-bad" disabled={busy} onClick={() => void apply(true)}>Replace the changed files too</Button>}
        <Button variant="primary" disabled={busy || !ready || !selectedReply || runningBlocked} onClick={() => void apply(false)}>
          {busy ? 'Going back…' : mode === 'fork' ? 'Start a new chat here' : 'Go back'}
        </Button>
      </>}>
      {/* Only the replies scroll: what going back does, and to which files, stays in view under them. */}
      <div ref={listRef} data-sheet-list tabIndex={-1} onFocus={e => { if (e.target === e.currentTarget) chosen()?.focus({ preventScroll: true }); }} className="quiet-scroll min-h-24 flex-1 scroll-py-2 overflow-y-auto overscroll-contain border-t border-line px-3 py-2 outline-none">
        {loading && <p className="px-2 py-2 text-sm text-muted">Reading the chat…</p>}
        {ready && turns.length === 0 && <p className="px-2 py-2 text-sm text-text-2">There is nothing to go back to yet: Gemini has not finished a reply in this chat.</p>}
        {ready && turns.length > 0 && (
          <div className="flex flex-col gap-px" role="radiogroup" aria-label="Choose a point in the chat"
            onKeyDown={e => {
              const to = tabKey(e.key === 'ArrowDown' ? 'ArrowRight' : e.key === 'ArrowUp' ? 'ArrowLeft' : e.key, selectedIdx, turns.length);
              if (to != null) { e.preventDefault(); choose(to); }
            }}>
            {turns.map((t, i) => {
              const active = t.reply_id === selectedReply;
              return (
                <button key={t.reply_id} type="button" role="radio" aria-checked={active} tabIndex={active ? 0 : -1} onClick={() => choose(i)}
                  className={cx('flex items-start gap-3 rounded-lg px-2.5 py-2 text-left text-sm', active ? 'bg-nav' : 'hover:bg-fill')}>
                  <span aria-hidden="true" className={cx('mt-0.5 flex size-[15px] shrink-0 items-center justify-center rounded-full border', active ? 'border-accent' : 'border-control')}>
                    {active && <span className="size-[7px] rounded-full bg-accent" />}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-text">{t.user_preview || 'A message without text'}</span>
                    <span className="flex flex-wrap gap-x-3 text-xs text-muted">
                      {t.time != null && <span className="tabular-nums">{upper(moment(t.time))}</span>}
                      {t.has_checkpoint && <span>{filesText(t.checkpoint_files.length)} changed</span>}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </div>

      {ready && turns.length > 0 && (
        <div data-rewind-options className="flex max-h-[42vh] shrink-0 flex-col gap-3 overflow-y-auto border-t border-line px-5 py-4 text-sm">
          {preview.running && (
            <p className="flex items-start gap-2.5"><StatusMark status="work" className="mt-px" />Gemini is working in this chat. Until the reply ends, you can only start a new chat from here.</p>
          )}
          <div className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-2 max-[559px]:grid-cols-1">
            <span className="text-text-2">Go back to</span>
            <div><Segmented<'before' | 'after'> label="Where to go back to" value={inclusive ? 'after' : 'before'} onChange={v => { setInclusive(v === 'after'); setResult(null); }}
              items={[{ value: 'before', label: 'Before this message' }, { value: 'after', label: 'After its reply' }]} /></div>
            <span className="text-text-2">What goes back</span>
            <div><Segmented<RewindMode> label="What goes back" value={mode} onChange={v => { setMode(v); setResult(null); }} items={MODES} /></div>
          </div>
          <div>
            <p data-rewind-says className="text-text">{rewindText(mode, gone, affectedFiles.length)}</p>
            {files && affectedFiles.length > 0 && <>
              <ul aria-label="Files that go back" className="mt-1 max-h-20 overflow-y-auto font-mono text-[12.5px] text-text-2">
                {affectedFiles.map(f => <li key={f} className="truncate">{f}</li>)}
              </ul>
              <p className="mt-1 text-muted">If one of them changed since, nothing is touched and you are asked first.</p>
            </>}
            {files && lost.length > 0 && (
              <p data-rewind-lost className="mt-2 flex items-start gap-2.5 text-text"><StatusMark status="you" className="mt-px" />
                <span className="min-w-0 break-words">{lost.length === 1 ? 'One file Gemini changed stays' : `${lost.length} files Gemini changed stay`} as {lost.length === 1 ? 'it is' : 'they are'}, because the earlier text is not kept: <span className="font-mono text-[12.5px]">{lost.slice(0, 6).join(', ')}{lost.length > 6 ? ` and ${lost.length - 6} more` : ''}</span></span></p>
            )}
          </div>
          {files && point && chatId && <RestorePoint chat={chatId} reply={point} off={busy || preview.running} />}
        </div>
      )}
      {(error || (result && !result.ok)) && (
        <div role="status" className="flex max-h-48 shrink-0 flex-col gap-2 overflow-y-auto border-t border-line px-5 py-4 text-sm">
          {result && !result.ok && <>
            <p className="flex items-start gap-2.5 text-text"><StatusMark status={result.applied ? 'bad' : 'you'} className="mt-px" />
              {result.message ?? (result.applied ? 'Some files went back, then it stopped. Look at the files below and try again.'
                : 'Some of these files changed after Gemini edited them. Nothing was touched.')}</p>
            {result.files.length > 0 && (
              <ul className="flex flex-col gap-1">
                {result.files.map(f => (
                  <li key={f.path} className="flex items-center gap-2.5">
                    <StatusMark status={REWIND_ROW[f.status]?.mark ?? 'hold'} />
                    <span className="min-w-0 truncate font-mono text-[12.5px]">{f.path}</span>
                    <span className="ml-auto shrink-0 pl-2 text-muted">{f.error ?? REWIND_ROW[f.status]?.word}</span>
                  </li>
                ))}
              </ul>
            )}
          </>}
          {error && <p role="alert" className="text-bad">{error}</p>}
        </div>
      )}
    </Sheet>
  );
}
