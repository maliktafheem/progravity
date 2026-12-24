// Background work (chat/wake.rs): what the thread and the strip show when Gemini goes on by itself.
import { ChevronRight, Info, Play, X } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import type { CommandSummary, WakeNews, Wakes } from './tauri';
import { clock } from './logic';
import { endWatch, letGeminiGoOn, useApp } from './store';
import { PauseAction, usePause } from './QueuePause';
import { BarRow, Button, StatusMark, Tip } from './ui';

/** The app sent the message that starts here, because background work has news: quiet lines in its own words,
 *  never a bubble of the user's. A line with output opens it. */
export function WakeLine({ news }: { news: WakeNews[] }) {
  return (
    <div data-wake data-app-note className="mb-3 flex flex-col gap-1.5 text-sm text-text-2">
      {news.map((n, i) => {
        const line = (
          <span className="min-w-0 break-words"><span className="sr-only">Progravity: </span>{n.text}{i === news.length - 1 && ' Gemini goes on.'}</span>
        );
        if (!n.output) return <p key={i} className="flex min-w-0 items-start gap-2.5"><Info size={14} className="mt-0.5 shrink-0" aria-hidden="true" />{line}</p>;
        return (
          <details key={i} className="group/wake min-w-0">
            <summary className="flex w-fit max-w-full list-none items-start gap-2.5 rounded hover:text-text [&::-webkit-details-marker]:hidden">
              <Info size={14} className="mt-0.5 shrink-0" aria-hidden="true" />{line}
              <span className="flex shrink-0 items-center gap-0.5 font-medium text-text-2">Output<ChevronRight size={12} aria-hidden="true" className="transition-transform group-open/wake:rotate-90" /></span>
            </summary>
            <pre tabIndex={0} aria-label={`Output: ${n.text}`} className="mt-1.5 mb-1 ml-6 max-h-60 overflow-auto rounded-lg border border-line bg-code px-3 py-2 font-mono text-[12.5px] leading-5 whitespace-pre-wrap text-text-2">{n.output}</pre>
          </details>
        );
      })}
    </div>
  );
}

const HELD: Record<Exclude<NonNullable<Wakes['held']>, 'paused'>, (row: number) => string> = {
  row: n => `Gemini went on by itself ${n} times. Its next result waits for you.`,
  usage: () => 'Most of your 5-hour Gemini limit is used. The next background result waits until it resets, or for you.',
  failed: () => 'The last reply did not finish, so the next background result waits for you.',
  account: () => 'Another Google account is in use now. Continue takes the background result there, in a new Gemini conversation.',
};

/** The open chat's background result waits for the user: why, and Continue. */
export function WakeWaits() {
  const { chat, held, row } = useApp(useShallow(s => ({ chat: s.chat, held: s.chat ? s.wakes[s.chat]?.held : null, row: s.chat ? s.wakes[s.chat]?.row ?? 0 : 0 })));
  const pause = usePause();
  if (!chat || !held) return null;
  // Continue cannot open a paused queue: what does is offered instead.
  const paused = held === 'paused' ? pause ?? { why: '', label: '', go: null } : null;
  return (
    <BarRow role="status" data-wake-waits mark={<StatusMark status="hold" />}
      actions={paused ? <PauseAction pause={paused} /> : <Button className="btn-sm" onClick={() => { document.getElementById('prompt')?.focus(); void letGeminiGoOn(chat); }}><Play size={12} />Continue</Button>}>
      {paused || held === 'paused' ? `The next background result waits, because the queue is paused. ${paused?.why ?? ''}` : HELD[held](row)}
    </BarRow>
  );
}

/** Under a running command in the strip: what Gemini waits for there, with a way to end only a watch. */
export function InBackground({ c }: { c: CommandSummary }) {
  const on = useApp(s => s.core?.settings.wakeChats ?? true);
  if (!c.watch) return <p className="-mt-1 pr-3 pb-2 pl-10 text-xs text-muted">{on ? 'In the background. Gemini goes on when it ends.' : 'In the background. Its result goes with your next message.'}</p>;
  const until = clock(c.watch.until);
  return (
    <div className="flex min-w-0 items-center gap-2 -mt-1 pr-1.5 pb-1.5 pl-10 text-xs text-muted">
      {/* A long pattern is cut, never the time. */}
      <p className="flex min-w-0 flex-1 gap-1 whitespace-nowrap"><span>Watching for</span><Tip label={c.watch.text}><span className="min-w-0 truncate font-mono">{c.watch.text}</span></Tip><span>until {until}</span></p>
      {/* The line changes with it, so its focus goes to the message box. */}
      <button type="button" aria-label={`End the watch of ${c.command}`} onClick={() => { document.getElementById('prompt')?.focus(); void endWatch(c.id); }}
        className="btn btn-ghost btn-sm shrink-0"><X size={11} aria-hidden="true" />End watch</button>
    </div>
  );
}
