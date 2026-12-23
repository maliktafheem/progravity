// The question before Progravity closes while Gemini or a command still works (quit.rs asks for it).
import { useRef, useState } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { quitText } from './logic';
import { answerQuit, useApp } from './store';
import { Button } from './ui';

export function QuitDialog() {
  const work = useApp(s => s.quitAsked);
  const [quitting, setQuitting] = useState(false);
  const keep = useRef<HTMLButtonElement>(null);
  const answer = async (quit: boolean) => { setQuitting(quit); await answerQuit(quit); setQuitting(false); };
  return (
    <Dialog.Root open={!!work} onOpenChange={open => { if (!open && !quitting) void answer(false); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        {/* Focus starts on the answer that loses nothing. */}
        <Dialog.Popup initialFocus={keep}
          className="pop fixed top-1/2 left-1/2 z-50 flex w-[min(440px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          <div className="flex flex-col gap-1.5 px-4 pt-4 pb-4">
            <Dialog.Title className="font-display text-[15px] font-semibold">Quit Progravity?</Dialog.Title>
            {work && <Dialog.Description className="text-[13.5px] leading-relaxed text-text-2">{quitText(work)}</Dialog.Description>}
          </div>
          <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">
            <Button className="text-bad" disabled={quitting} onClick={() => void answer(true)}>{quitting ? 'Quitting…' : 'Quit anyway'}</Button>
            <Button ref={keep} variant="primary" disabled={quitting} onClick={() => void answer(false)}>Keep running</Button>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
