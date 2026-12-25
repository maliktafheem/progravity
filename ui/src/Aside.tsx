// A side question (chat/aside.rs): asked about the open chat and answered on the message box, also while Gemini works.
// Neither the question nor the answer becomes part of the chat.
import { useEffect, useState } from 'react';
import { ArrowUp, Check, ChevronLeft, ChevronRight, Copy, CornerDownLeft, MessageCircleQuestion, X } from 'lucide-react';
import { askAside, closeAside, setDraft, showAside, stopAside, useApp } from './store';
import { blocksMarkdown } from './logic';
import { Blocks } from './Thread';
import { Button, FIELD, IconButton, StatusMark, cx } from './ui';

const toBox = () => document.getElementById('prompt') as HTMLTextAreaElement | null;

export function AsideCard() {
  const chat = useApp(s => s.chat), shown = useApp(s => (s.chat ? s.asides[s.chat] : undefined));
  const [next, setNext] = useState('');
  const [copied, setCopied] = useState(false);
  const aside = shown?.list[shown.at], count = shown?.list.length ?? 0;
  useEffect(() => { setNext(''); }, [chat]);
  useEffect(() => { setCopied(false); }, [aside?.id]);
  if (!chat || !shown) return null;
  const asking = shown.list.some(a => a.state === 'asking');
  const ask = async () => { if (next.trim() && await askAside(next)) setNext(''); };
  const copy = () => navigator.clipboard.writeText(blocksMarkdown(aside!.blocks)).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); }, () => {});
  /** Into the message box, where the user can write what should come of it. */
  const use = () => {
    const quote = `From a side question, “${aside!.question}”:\n${blocksMarkdown(aside!.blocks).split('\n').map(l => (l ? `> ${l}` : '>')).join('\n')}\n\n`;
    const draft = useApp.getState().draft;
    setDraft(draft.trim() ? `${draft.replace(/\s+$/, '')}\n\n${quote}` : quote);
    closeAside(chat);
    const box = toBox();
    box?.focus();
    requestAnimationFrame(() => box?.setSelectionRange(box.value.length, box.value.length));
  };
  return (
    <section aria-label="Side question" data-aside className="border-t border-line text-sm first:border-t-0"
      onKeyDown={e => { if (e.key === 'Escape' && !e.nativeEvent.isComposing) { e.preventDefault(); e.stopPropagation(); closeAside(chat); toBox()?.focus(); } }}>
      <div className="flex min-h-10 items-center gap-2.5 pr-1.5 pl-3.5">
        <MessageCircleQuestion size={14} className="mx-px shrink-0 text-muted" aria-hidden="true" />
        <h3 className="shrink-0 font-semibold text-text">Side question</h3>
        <span className="min-w-0 flex-1 truncate text-muted">Not added to the chat</span>
        {count > 1 && (
          <span className="flex shrink-0 items-center">
            <IconButton label="Earlier side question" className="size-7" disabled={shown.at === 0} onClick={() => showAside(chat, shown.at - 1)}><ChevronLeft size={14} /></IconButton>
            <span className="text-xs text-muted tabular-nums">{shown.at + 1} of {count}</span>
            <IconButton label="Later side question" className="size-7" disabled={shown.at === count - 1} onClick={() => showAside(chat, shown.at + 1)}><ChevronRight size={14} /></IconButton>
          </span>
        )}
        <IconButton label="Close (Esc)" onClick={() => { closeAside(chat); toBox()?.focus(); }}><X size={14} /></IconButton>
      </div>
      {aside && (
        <div className="px-3.5 pb-2">
          <p data-aside-question className="line-clamp-3 font-medium text-text [overflow-wrap:anywhere]">{aside.question}</p>
          {/* A new answer is read from its start. */}
          <div key={aside.id} tabIndex={0} role="region" aria-label="Answer" aria-busy={aside.state === 'asking'} aria-live="polite" className="mt-1.5 max-h-[26vh] overflow-y-auto text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-accent">
            {aside.blocks.length > 0 && <Blocks blocks={aside.blocks} />}
            {aside.state === 'failed' && <p className="text-bad">{aside.error}</p>}
            {aside.state === 'stopped' && <p className="text-muted">You stopped it.</p>}
          </div>
          <div className="mt-1.5 flex min-h-7 items-center gap-1">
            {aside.state === 'asking' ? <>
              <span role="status" className="flex items-center gap-2 text-text-2"><StatusMark status="work" size={14} />{aside.blocks.length ? 'Gemini is writing' : 'Gemini reads the chat'}</span>
              <Button variant="ghost" className="btn-sm ml-1" onClick={() => void stopAside(chat, aside.id)}>Stop</Button>
            </> : aside.state === 'answered' ? <>
              <Button variant="ghost" className="btn-sm -ml-2" onClick={use}><CornerDownLeft size={12} aria-hidden="true" />Put in the message box</Button>
              <Button variant="ghost" className="btn-sm" onClick={() => void copy()}>{copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}{copied ? 'Copied' : 'Copy'}</Button>
              {aside.model && <span className="ml-auto truncate pr-1 text-xs text-muted">{aside.model}</span>}
            </> : <Button className="btn-sm" disabled={asking} onClick={() => void askAside(aside.question)}>Ask again</Button>}
          </div>
        </div>
      )}
      <form className="flex items-center gap-1.5 px-3.5 pb-3" onSubmit={e => { e.preventDefault(); void ask(); }}>
        <label htmlFor="aside" className="sr-only">Your side question</label>
        <input id="aside" value={next} onChange={e => setNext(e.target.value)} maxLength={8000} autoComplete="off"
          placeholder={aside ? 'Ask another' : 'Ask about this chat'} className={cx(FIELD, 'min-w-0 flex-1')} />
        <IconButton type="submit" label={asking ? 'One at a time: wait for the answer, or stop it' : 'Ask'} disabled={!next.trim() || asking}><ArrowUp size={15} /></IconButton>
      </form>
    </section>
  );
}
