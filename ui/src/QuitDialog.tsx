// The question before Progravity closes while Gemini or a command still works (quit.rs asks for it).
import { useRef, useState } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { quitText } from './logic';
import { answerQuit, useApp } from './store';
import { Button, Sheet } from './ui';

export function QuitDialog() {
  const work = useApp(s => s.quitAsked);
  const [quitting, setQuitting] = useState<'' | 'stop' | 'leave'>('');
  const keep = useRef<HTMLButtonElement>(null);
  const answer = async (how: '' | 'stop' | 'leave') => { setQuitting(how); await answerQuit(!!how, how === 'leave'); setQuitting(''); };
  const runners = work?.runners ?? [];
  return (
    // Focus starts on the answer that loses nothing.
    <Sheet open={!!work} onClose={() => void answer('')} busy={!!quitting} initialFocus={keep} title="Quit Progravity?" className="w-[min(500px,calc(100vw-32px))]"
      buttons={<>
        <Button className="text-bad" disabled={!!quitting} onClick={() => void answer('stop')}>{quitting === 'stop' ? 'Quitting…' : !runners.length ? 'Quit anyway' : runners.length === 1 ? 'Stop it and quit' : 'Stop them and quit'}</Button>
        {runners.length > 0 && <Button disabled={!!quitting} onClick={() => void answer('leave')}>{quitting === 'leave' ? 'Quitting…' : runners.length === 1 ? 'Leave it running and quit' : 'Leave them running and quit'}</Button>}
        <Button ref={keep} variant="primary" disabled={!!quitting} onClick={() => void answer('')}>{runners.length ? 'Don’t quit' : 'Keep running'}</Button>
      </>}>
      {work && <Dialog.Description render={<div className="flex flex-col gap-2.5" />}>
        {quitText(work).map(line => <p key={line}>{line}</p>)}
        {runners.length > 0 && <ul className="flex max-h-28 flex-col gap-1 overflow-y-auto font-mono text-[12.5px] text-text-2">
          {runners.map((c, i) => <li key={i} className="break-all">{c}</li>)}
        </ul>}
      </Dialog.Description>}
    </Sheet>
  );
}
