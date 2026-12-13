// Structured handoff preview & "Fork into a fresh conversation" dialog (Tier 2 #7).
import { useEffect, useRef, useState } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { GitFork, Shrink, X } from 'lucide-react';
import { bridge, type HandoffPreview } from './tauri';
import { tokenCount } from './logic';
import { closeHandoffDialog, compactChat, forkChat, useApp } from './store';
import { Button, IconButton } from './ui';

export function HandoffDialog() {
  const target = useApp(s => s.handoffDialog);
  const chatTitle = useApp(s => (target ? s.chats.find(c => c.id === target.chat)?.title : undefined));
  const [preview, setPreview] = useState<HandoffPreview | null>(null);
  const [previewFor, setPreviewFor] = useState<string | null>(null);
  const [text, setText] = useState('');
  const [title, setTitle] = useState('');
  const [notes, setNotes] = useState('');
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<'' | 'fork' | 'compact'>('');
  const [error, setError] = useState('');
  const areaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (!target) {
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
    setTitle(chatTitle ? `${chatTitle} (fork)` : '');
    bridge.invoke('chat_handoff_preview', { chat: target.chat })
      .then(res => {
        if (stale) return;
        setPreview(res);
        setPreviewFor(target.chat);
        setText(res.preamble);
      })
      .catch(e => {
        if (!stale) setError(String(e));
      })
      .finally(() => {
        if (!stale) setLoading(false);
      });
    return () => { stale = true; };
  }, [target, chatTitle]);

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
    await compactChat(notes.trim() || null, target.chat);
    setBusy('');
    closeHandoffDialog();
  };

  return (
    <Dialog.Root open={!!target} onOpenChange={open => { if (!open) closeHandoffDialog(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup initialFocus={areaRef} aria-label="Handoff preview and fork"
          className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[min(640px,85vh)] w-[min(640px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          <div className="flex items-center justify-between border-b border-line py-2.5 pr-2 pl-4">
            <div className="min-w-0">
              <Dialog.Title className="font-display text-[15px] font-semibold">
                {target?.mode === 'fork' ? 'Fork into a fresh conversation' : 'Handoff summary preview'}
              </Dialog.Title>
              {preview && (
                <p className="mt-0.5 text-xs text-muted tabular-nums">
                  From about {tokenCount(preview.tokens)} tokens · Summary ~{tokenCount(preview.preamble_tokens)} tokens{preview.has_snapshot ? ' · includes Gemini notes' : ''}
                </p>
              )}
            </div>
            <Dialog.Close render={<IconButton label="Close (Esc)" />}><X size={15} aria-hidden="true" /></Dialog.Close>
          </div>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4">
            <div className="flex flex-col gap-1">
              <label htmlFor="fork-title" className="text-xs font-medium text-text-2">Forked chat title</label>
              <input
                id="fork-title"
                value={title}
                onChange={e => setTitle(e.target.value)}
                maxLength={160}
                placeholder="Title for the forked chat"
                className="h-8 rounded-lg border border-line-2 bg-panel px-2.5 text-sm text-text outline-none focus:border-accent"
              />
            </div>
            <div className="flex min-h-0 flex-1 flex-col gap-1">
              <label htmlFor="handoff-summary" className="text-xs font-medium text-text-2">
                Editable handoff summary (used as context for the first turn of the forked chat)
              </label>
              <textarea
                id="handoff-summary"
                ref={areaRef}
                rows={12}
                value={loading ? 'Building handoff summary...' : text}
                readOnly={loading}
                onChange={e => setText(e.target.value)}
                className="min-h-[200px] flex-1 resize-y rounded-lg border border-line-2 bg-code p-3 font-mono text-xs leading-relaxed text-text outline-none focus:border-accent"
              />
            </div>
            {target?.mode === 'compact' && (
              <div className="flex flex-col gap-1">
                <label htmlFor="compact-focus-notes" className="text-xs font-medium text-text-2">
                  Optional focus notes for /compact in this chat
                </label>
                <input
                  id="compact-focus-notes"
                  value={notes}
                  onChange={e => setNotes(e.target.value)}
                  maxLength={2000}
                  placeholder="For example: focus on the parser edge case next"
                  className="h-8 rounded-lg border border-line-2 bg-panel px-2.5 text-sm text-text outline-none focus:border-accent"
                />
              </div>
            )}
            {error && <p role="alert" className="text-xs text-bad">{error}</p>}
          </div>
          <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
            <Button variant="ghost" disabled={!!busy} onClick={closeHandoffDialog}>Cancel</Button>
            {target?.mode === 'compact' && (
              <Button disabled={loading || !!busy} onClick={() => void runCompact()}>
                <Shrink size={13} aria-hidden="true" />{busy === 'compact' ? 'Scheduling...' : 'Compact this chat'}
              </Button>
            )}
            <Button variant="primary" disabled={loading || !!busy || !previewReady || !text.trim()} onClick={() => void runFork()}>
              <GitFork size={13} aria-hidden="true" />{busy === 'fork' ? 'Forking...' : 'Fork into new chat'}
            </Button>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
