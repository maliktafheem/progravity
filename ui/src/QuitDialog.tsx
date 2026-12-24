// The question before Progravity closes while Gemini or a command still works (quit.rs asks for it).
import { useRef, useState } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { quitText } from './logic';
import { answerQuit, useApp } from './store';
import { Button, Sheet } from './ui';

export function QuitDialog() {
  const work = useApp(s => s.quitAsked);
  const [quitting, setQuitting] = useState(false);
  const keep = useRef<HTMLButtonElement>(null);
  const answer = async (quit: boolean) => { setQuitting(quit); await answerQuit(quit); setQuitting(false); };
  return (
    // Focus starts on the answer that loses nothing.
    <Sheet open={!!work} onClose={() => void answer(false)} busy={quitting} initialFocus={keep} title="Quit Progravity?" className="w-[min(440px,calc(100vw-32px))]"
      buttons={<>
        <Button className="text-bad" disabled={quitting} onClick={() => void answer(true)}>{quitting ? 'Quitting…' : 'Quit anyway'}</Button>
        <Button ref={keep} variant="primary" disabled={quitting} onClick={() => void answer(false)}>Keep running</Button>
      </>}>
      {work && <Dialog.Description render={<p />}>{quitText(work)}</Dialog.Description>}
    </Sheet>
  );
}
