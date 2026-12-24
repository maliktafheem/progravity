// Two ways on from a long chat, each with the summary Gemini would get: shorten this chat (its next
// message starts a fresh Gemini conversation), Continue in a new chat starts another one from it.
import { useEffect, useRef, useState, type RefObject } from 'react';
import { bridge, type HandoffPreview } from './tauri';
import { findChat, tokenCount } from './logic';
import { closeHandoffDialog, compactChat, forkChat, openHandoffDialog, useApp } from './store';
import { Button, cx, FIELD, Sheet } from './ui';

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
  return (
    <Sheet open={!!target} onClose={closeHandoffDialog} initialFocus={first} className="w-[min(640px,calc(100vw-32px))]"
      title={compact ? "Shorten this chat's memory" : 'Continue in a new chat'}
      buttons={<>
        {compact && target && (
          <Button variant="ghost" className="mr-auto -ml-3" disabled={!!busy} onClick={() => { openHandoffDialog(target.chat, 'fork'); requestAnimationFrame(() => first.current?.focus()); }}>
            Continue in a new chat instead
          </Button>
        )}
        <Button variant="ghost" disabled={!!busy} onClick={closeHandoffDialog}>Cancel</Button>
        {compact ? <Button variant="primary" disabled={!!busy} onClick={() => void runCompact()}>{busy === 'compact' ? 'Shortening…' : 'Shorten it'}</Button>
          : <Button variant="primary" disabled={loading || !!busy || !previewReady || !text.trim()} onClick={() => void runFork()}>{busy === 'fork' ? 'Starting…' : 'Start the new chat'}</Button>}
      </>}>
      <p>
        {compact ? 'Everything stays here for you to read. Your next message starts a fresh Gemini conversation, and Gemini gets the summary below in place of the whole chat.'
          : 'This chat stays as it is. The new one starts a fresh Gemini conversation with the summary below.'}
        {preview && <span className="mt-1 block text-muted tabular-nums">About {tokenCount(preview.tokens)} tokens now, about {tokenCount(preview.preamble_tokens)} in the summary{preview.has_snapshot ? ', which has Gemini\u2019s own notes in it' : ''}.</span>}
      </p>
      {compact ? (
        <div className="flex flex-col gap-1.5">
          <label htmlFor="compact-notes" className="text-text">What Gemini should keep in mind <span className="text-muted">(optional)</span></label>
          <input id="compact-notes" ref={first as RefObject<HTMLInputElement>} value={notes} onChange={e => setNotes(e.target.value)} maxLength={2000}
            onKeyDown={e => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) { e.preventDefault(); void runCompact(); } }}
            placeholder="For example: focus on the parser edge case next" className={FIELD} />
        </div>
      ) : (
        <div className="flex flex-col gap-1.5">
          <label htmlFor="fork-title" className="text-text">Name of the new chat</label>
          <input id="fork-title" value={title} onChange={e => setTitle(e.target.value)} maxLength={160} className={FIELD} />
        </div>
      )}
      <div className="flex flex-col gap-1.5">
        <label htmlFor="handoff-summary" className="text-text">
          {compact ? <>The summary as it is now <span className="text-muted">(to read)</span></> : <>What Gemini starts with <span className="text-muted">(change it as you like)</span></>}
        </label>
        <textarea id="handoff-summary" ref={compact ? undefined : first as RefObject<HTMLTextAreaElement>} rows={compact ? 11 : 13}
          value={loading ? 'Writing the summary…' : compact ? preview?.preamble ?? '' : text} readOnly={loading || compact} onChange={e => setText(e.target.value)}
          className={cx(FIELD, 'h-auto min-h-[140px] resize-y px-3 py-2.5 leading-relaxed', compact && 'bg-code text-text-2')} />
      </div>
      {error && <p role="alert" className="text-bad">{error}</p>}
    </Sheet>
  );
}
