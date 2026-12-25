// The start of a long chat. The app keeps a chat's newest 200 messages in it; older ones are saved beside
// it and read back here on request, a page at a time, to read only. A search that found one of them shows the
// page around it, with what lies between that page and the chat still to be read.
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { History } from 'lucide-react';
import { bridge, type Message } from './tauri';
import { Button, focusLost } from './ui';

interface Page { from: number; messages: Message[]; at?: number[] }

/** Messages in a page, as the core sends them, and how many of them follow the one a search found. */
const PAGE = 50, AFTER = 20;

/** `total`: how many messages left the chat. `row` draws one as the thread does. `target`: a message that a search
 *  found, counted from the chat's first one. Give it the chat as its key. */
export function Earlier({ chat, total, target, box, row }: {
  chat: string; total: number; target: { message: number } | null; box: RefObject<HTMLDivElement | null>;
  row: (m: Message, prompt: Message | undefined, next: Message | undefined) => ReactNode;
}) {
  const [pages, setPages] = useState<Page[]>([]);
  // The end of what is shown: messages that leave the chat later follow it.
  const [end, setEnd] = useState(total);
  // Messages between that end and the chat are not shown yet, because a search went further back.
  const [gap, setGap] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const from = pages[0]?.from ?? total;
  // How far the view was from the end before a page came in above it.
  const place = useRef<number | null>(null);
  const start = useRef<HTMLParagraphElement>(null);
  const problem = useRef<HTMLParagraphElement>(null);
  const show = () => {
    if (busy) return;
    setBusy(true); setError('');
    bridge.invoke('chat_earlier', { chat, before: from }).then(page => {
      const el = box.current;
      if (el) place.current = el.scrollHeight - el.scrollTop;
      if (!pages.length) setEnd(from);
      setPages(p => [page, ...p]);
    }, e => setError(String(e))).finally(() => setBusy(false));
  };
  const showNewer = () => {
    if (busy) return;
    const next = Math.min(total, end + PAGE);
    setBusy(true); setError('');
    bridge.invoke('chat_earlier', { chat, before: next, after: end }).then(page => {
      setPages(p => [...p, page]); setEnd(next); setGap(next < total);
    }, e => setError(String(e))).finally(() => setBusy(false));
  };
  // What a search found, when it is not on the page yet (find in chat scrolls to it once it is).
  useEffect(() => {
    if (!target || target.message >= total || (pages.length && target.message >= from && target.message < end)) return;
    let current = true;
    const to = Math.min(total, target.message + AFTER);
    setError('');
    bridge.invoke('chat_earlier', { chat, before: to }).then(page => {
      if (!current) return;
      setPages([page]); setEnd(to); setGap(to < total);
    }, e => { if (current) { setError(String(e)); requestAnimationFrame(() => problem.current?.scrollIntoView({ block: 'center' })); } });
    return () => { current = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once for each message a search opens.
  }, [target]);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && place.current !== null) el.scrollTop = el.scrollHeight - place.current;
    place.current = null;
    // The button is gone with the first page: focus goes to what took its place.
    if (pages.length && from === 0 && document.activeElement === document.body) start.current?.focus({ preventScroll: true });
  }, [pages, from, box]);
  // So is the other button once nothing is missing any more: the conversation takes the focus.
  const hadGap = useRef(false);
  useLayoutEffect(() => {
    if (hadGap.current && !gap && focusLost(document.activeElement)) box.current?.focus({ preventScroll: true });
    hadGap.current = gap;
  }, [gap, box]);
  // A new turn moved more messages out: they join, so nothing is missing in between.
  const shown = pages.length > 0;
  useEffect(() => {
    if (!shown || gap || end >= total) return;
    let current = true;
    bridge.invoke('chat_earlier', { chat, before: total, after: end }).then(page => {
      if (!current) return;
      setPages(p => [...p, page]); setEnd(total);
    }, e => { if (current) setError(String(e)); });
    return () => { current = false; };
  }, [chat, shown, gap, end, total]);

  const all = pages.flatMap(p => p.messages.map((m, i) => ({ m, at: p.at?.[i] ?? p.from + i })));
  return (
    <>
      <div className="mb-6 flex flex-col items-center gap-1.5 text-center">
        {from > 0
          ? <Button variant="ghost" aria-busy={busy} onClick={show}><History size={14} aria-hidden="true" />Show earlier messages ({from})</Button>
          : <p ref={start} tabIndex={-1} className="text-xs text-muted outline-none">The start of this chat</p>}
        {error && <p ref={problem} role="alert" className="text-xs text-bad">{error}</p>}
      </div>
      {all.map(({ m, at }, i) => (
        <div key={`${chat}:${at}`} data-message={at} className="contents">{row(m, all[i - 1]?.m.role === 'user' ? all[i - 1].m : undefined, all[i + 1]?.m)}</div>
      ))}
      {gap && (
        <div className="mb-6 flex justify-center border-y border-line py-2">
          <Button variant="ghost" aria-busy={busy} onClick={showNewer}><History size={14} aria-hidden="true" />Show the messages in between ({total - end})</Button>
        </div>
      )}
    </>
  );
}
