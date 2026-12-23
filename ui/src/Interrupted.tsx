// The start-up list of interrupted chats (flow feature 13): every chat whose last reply the app closed on,
// each with Resume and Keep paused. Nothing resumes by itself: a resume spends Gemini usage.
import { Pause, Play, X } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import { interruptedChats, interruptedHeading } from './logic';
import { hideInterrupted, keepPaused, openInterrupted, resumeChat, resumeQueue, useApp } from './store';
import { Button, IconButton, keepFocus } from './ui';

async function resume(id: string) {
  if (!(await openInterrupted(id))) return;
  // After a restart the queue is paused too: Resume here unpauses it when it holds only this chat's
  // messages, or the Continue would wait behind the pause. Other chats' messages keep waiting for the queue's own Resume.
  const q = useApp.getState().queue;
  if (q?.paused && q.items.every(i => i.chat === id)) await resumeQueue();
  resumeChat(id);
}

export function InterruptedChats() {
  const { chats, hidden, held } = useApp(useShallow(s => ({ chats: s.chats, hidden: s.interruptedHidden, held: s.held })));
  const list = interruptedChats(chats);
  if (hidden || !list.length) return null;
  return (
    <section aria-label="Interrupted chats" data-interrupted
      className="pointer-events-auto flex flex-col gap-2 rounded-xl border border-line bg-surface p-3.5 text-sm shadow-[var(--pop-shadow)]">
      <div className="flex items-start gap-2">
        <Pause size={15} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />
        <div className="min-w-0 flex-1">
          <h3 className="font-medium text-text">{interruptedHeading(list.length)}</h3>
          <p className="text-xs text-muted">Gemini was still working. Nothing goes on until you choose Resume.</p>
        </div>
        <IconButton label="Hide until the next start" className="-mt-1 -mr-1 size-7" onClick={hideInterrupted}><X size={14} /></IconButton>
      </div>
      <ul className="flex max-h-44 flex-col overflow-y-auto">
        {list.map(c => (
          <li key={c.id} className="flex min-w-0 items-center gap-1 rounded-lg py-0.5 pl-6">
            <span className="min-w-0 flex-1 truncate text-text-2">{c.title}</span>
            {held.some(h => h.chat === c.id) ? <span className="flex h-7 shrink-0 items-center px-2 text-xs text-muted">Resumes once Gemini is ready</span> : <>
              <Button variant="ghost" className="h-7 shrink-0 px-2 text-xs" onClick={() => void keepPaused([c.id])} aria-label={`Keep paused: ${c.title}`}>Keep paused</Button>
              <Button variant="ghost" className="h-7 shrink-0 px-2 text-xs text-text" onClick={() => { keepFocus(document.activeElement?.closest('li')); void resume(c.id); }} aria-label={`Resume: ${c.title}`}><Play size={12} />Resume</Button>
            </>}
          </li>
        ))}
      </ul>
      {list.length > 1 && (
        <div className="flex justify-end">
          <Button variant="ghost" className="h-7 px-2 text-xs" onClick={() => void keepPaused(list.map(c => c.id))}>Keep all paused</Button>
        </div>
      )}
    </section>
  );
}
