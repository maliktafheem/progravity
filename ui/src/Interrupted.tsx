// The start-up list of interrupted chats (flow feature 13): every chat whose last reply the app closed on,
// each with Continue and Leave it. Nothing resumes by itself: a resume spends Gemini usage.
import { Play, X } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import { interruptedChats, interruptedHeading } from './logic';
import { hideInterrupted, keepPaused, openInterrupted, resumeChat, resumeQueue, useApp } from './store';
import { BarRow, Button, IconButton, keepFocus, StatusMark } from './ui';

export async function resume(id: string) {
  if (!(await openInterrupted(id))) return;
  // After a restart the queue is paused too: Continue here unpauses it when it holds only this chat's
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
    <BarRow aria-label="Interrupted chats" data-interrupted mark={<StatusMark status="hold" />}
      actions={<>
        {list.length > 1 && <Button variant="ghost" className="btn-sm" onClick={() => void keepPaused(list.map(c => c.id))}>Leave all</Button>}
        <IconButton label="Hide until the next start" onClick={hideInterrupted}><X size={14} /></IconButton>
      </>}
      more={(
        <ul className="flex max-h-44 flex-col overflow-y-auto pb-1.5">
          {list.map(c => (
            <li key={c.id} className="flex min-h-8 min-w-0 items-center gap-0.5 pr-1.5 pl-10">
              <span className="min-w-0 flex-1 truncate text-text">{c.title}</span>
              {held.some(h => h.chat === c.id) ? <span className="shrink-0 px-2 text-xs text-muted">Goes on once Gemini is ready</span> : <>
                <Button variant="ghost" className="btn-sm shrink-0" onClick={() => void keepPaused([c.id])} aria-label={`Leave it: ${c.title}`}>Leave it</Button>
                <Button className="btn-sm shrink-0" onClick={() => { keepFocus(document.activeElement?.closest('li')); void resume(c.id); }} aria-label={`Continue: ${c.title}`}><Play size={12} />Continue</Button>
              </>}
            </li>
          ))}
        </ul>
      )}>
      <h3 className="font-medium text-text">{interruptedHeading(list.length)}</h3>
      <p className="text-xs text-muted">Gemini was still working. Nothing goes on until you press Continue.</p>
    </BarRow>
  );
}
