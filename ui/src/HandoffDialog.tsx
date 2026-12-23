// Two ways on from a long chat, each with the summary Gemini would get: Compact shortens this chat (its next
// message starts a fresh Gemini conversation), Continue in a new chat starts another one from it.
import { useEffect, useRef, useState, type RefObject } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { GitFork, Shrink, X } from 'lucide-react';
import { bridge, type HandoffPreview } from './tauri';
import { findChat, tokenCount } from './logic';
import { closeHandoffDialog, compactChat, forkChat, openHandoffDialog, useApp } from './store';
import { Button, cx, IconButton } from './ui';

export function HandoffDialog() {
  const target = useApp(s => s.handoffDialog);
  const chatTitle = useApp(s => findChat(s, target?.chat)?.title);
  const [preview, setPreview] = useState<HandoffPreview | null>(null);
  const [previewFor, setPreviewFor] = useState<string | null>(null);
  const [text, setText] = useState('');
  const [title, setTitle] = useState('');
  const [notes, setNotes] = useState('');
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<'' | 'fork' | 'compact'>('');
  const [error, setError] = useState('');
  const first = useRef<HTMLElement>(null);
  // Read once per opening: a chat that gets its title meanwhile must not take back what was typed.
  const chat = target?.chat ?? null;

  useEffect(() => {
    if (!chat) {
      setPreview(null);
      setPreviewFor(null);
      setText('');
      setError('');
      setNotes('');
      setLoading(false);
      return;
    }
    let stale = false;
    setPreview(null);
    setPreviewFor(null);
    setText('');
    setLoading(true);
    setError('');
    setNotes('');
    setTitle(chatTitle ? `${chatTitle} (continued)` : '');
    bridge.invoke('chat_handoff_preview', { chat })
      .then(res => {
        if (stale) return;
        setPreview(res);
        setPreviewFor(chat);
        setText(res.preamble);
      })
      .catch(e => {
        if (!stale) setError(String(e));
      })
      .finally(() => {
        if (!stale) setLoading(false);
      });
    return () => { stale = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the title counts as it was at the opening.
  }, [chat]);

  const previewReady = !!target && previewFor === target.chat;

  const runFork = async () => {
    if (!target || !previewReady || !text.trim() || busy) return;
    setBusy('fork');
    setError('');
    const fail = await forkChat(target.chat, text.trim(), title.trim() || null);
    setBusy('');
    if (fail) setError(fail);
    else closeHandoffDialog();
  };

  const runCompact = async () => {
    if (!target || busy) return;
    setBusy('compact');
    setError('');
    const done = await compactChat(notes.trim() || null, target.chat, setError);
    setBusy('');
    if (done) closeHandoffDialog();
  };

  const compact = target?.mode === 'compact';
  const field = 'h-8 rounded-lg border border-line-2 bg-panel px-2.5 text-sm text-text outline-none focus:border-accent';
  return (
    <Dialog.Root open={!!target} onOpenChange={open => { if (!open) closeHandoffDialog(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup initialFocus={first}
          className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[min(640px,85vh)] w-[min(640px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          <div className="flex items-center justify-between border-b border-line py-2.5 pr-2 pl-4">
            <div className="min-w-0">
              <Dialog.Title className="font-display text-[15px] font-semibold">
                {compact ? 'Compact this chat' : 'Continue in a new chat'}
              </Dialog.Title>
              {preview && (
                <p className="mt-0.5 text-xs text-muted tabular-nums">
                  From about {tokenCount(preview.tokens)} tokens to a summary of about {tokenCount(preview.preamble_tokens)}{preview.has_snapshot ? ', with Gemini notes' : ''}
                </p>
              )}
            </div>
            <Dialog.Close render={<IconButton label="Close (Esc)" />}><X size={15} aria-hidden="true" /></Dialog.Close>
          </div>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4">
            <p className="text-xs leading-relaxed text-text-2">
              {compact ? 'The chat stays as it is here. Your next message starts a fresh Gemini conversation with a summary of it.'
                : 'This chat stays as it is. The new one starts a fresh Gemini conversation with the summary below.'}
            </p>
            {compact ? (
              <div className="flex flex-col gap-1">
                <label htmlFor="compact-notes" className="text-xs font-medium text-text-2">What Gemini should keep in mind (optional)</label>
                <input id="compact-notes" ref={first as RefObject<HTMLInputElement>} value={notes} onChange={e => setNotes(e.target.value)} maxLength={2000}
                  onKeyDown={e => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) { e.preventDefault(); void runCompact(); } }}
                  placeholder="For example: focus on the parser edge case next" className={field} />
              </div>
            ) : (
              <div className="flex flex-col gap-1">
                <label htmlFor="fork-title" className="text-xs font-medium text-text-2">Title of the new chat</label>
                <input id="fork-title" value={title} onChange={e => setTitle(e.target.value)} maxLength={160} className={field} />
              </div>
            )}
            <div className="flex min-h-0 flex-1 flex-col gap-1">
              <label htmlFor="handoff-summary" className="text-xs font-medium text-text-2">
                {compact ? 'The summary as it is now, to read' : 'What Gemini gets as its start, to change as you like'}
              </label>
              <textarea
                id="handoff-summary"
                ref={compact ? undefined : first as RefObject<HTMLTextAreaElement>}
                rows={compact ? 9 : 12}
                value={loading ? 'Building the summary…' : compact ? preview?.preamble ?? '' : text}
                readOnly={loading || compact}
                onChange={e => setText(e.target.value)}
                className={cx('min-h-[140px] flex-1 resize-y rounded-lg border border-line-2 bg-code p-3 font-mono text-xs leading-relaxed outline-none focus:border-accent', compact ? 'text-text-2' : 'text-text')}
              />
            </div>
            {error && <p role="alert" className="text-xs text-bad">{error}</p>}
          </div>
          <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
            {compact && target && (
              <Button variant="ghost" className="mr-auto -ml-2" disabled={!!busy} onClick={() => { openHandoffDialog(target.chat, 'fork'); requestAnimationFrame(() => first.current?.focus()); }}>
                <GitFork size={13} aria-hidden="true" />Continue in a new chat instead
              </Button>
            )}
            <Button variant="ghost" disabled={!!busy} onClick={closeHandoffDialog}>Cancel</Button>
            {compact ? (
              <Button variant="primary" disabled={!!busy} onClick={() => void runCompact()}>
                <Shrink size={13} aria-hidden="true" />{busy === 'compact' ? 'Compacting…' : 'Compact'}
              </Button>
            ) : (
              <Button variant="primary" disabled={loading || !!busy || !previewReady || !text.trim()} onClick={() => void runFork()}>
                <GitFork size={13} aria-hidden="true" />{busy === 'fork' ? 'Starting…' : 'Continue in a new chat'}
              </Button>
            )}
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
