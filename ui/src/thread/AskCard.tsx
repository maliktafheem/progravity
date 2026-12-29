// Approval card for tool calls waiting on the user inside the conversation thread.
import { flushSync } from 'react-dom';
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { ChevronDown, ChevronRight, Clock, Folder, ListChecks, MessageSquareText, Puzzle, SquareTerminal, TriangleAlert, type LucideIcon } from 'lucide-react';
import { PLAIN, askView, firstUse, ruleCoverage, ruleLabel, showUnseen } from '../logic';
import { approve, useApp, writeWhy, type ShownAsk } from '../store';
import { Button, IconButton, cx } from '../ui';
import { Lines } from './Markdown';

function Countdown({ due, stays }: { due?: number; stays?: boolean }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!due) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [due]);
  if (!due) return <>Gemini waits less than a minute for this answer.</>;
  const s = Math.max(0, Math.ceil((due - now) / 1000));
  if (stays) return <span className="tabular-nums">{s ? `Gemini waits ${s} s for this. Later answers count too.` : 'Gemini goes on without this. Your answer still counts.'}</span>;
  return <span className={cx('tabular-nums', s > 0 && s <= 15 && 'font-medium text-text')}>{s ? `Answer within ${s} s, or it does not run.` : 'Nobody answered in time, so it did not run.'}</span>;
}

/** A long text on the approval card: a box that scrolls until it is opened whole, and that always says how
 *  many lines are still below. `onBelow` hears that number, 0 once its end has been on screen. */
function Clipped({ open, onOpen, onBelow, children }: { open: boolean; onOpen: () => void; onBelow: (n: number) => void; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const [below, setBelow] = useState(0);
  const ended = useRef(false);
  const measure = () => {
    const el = box.current;
    if (!el) return;
    const end = el.getBoundingClientRect().bottom;
    const n = open || el.scrollHeight - el.clientHeight - el.scrollTop <= 2 ? 0
      : Math.max(1, [...el.querySelectorAll('.mono-block > span, li')].filter(l => l.getBoundingClientRect().bottom > end + 2).length);
    if (!n) ended.current = true;
    setBelow(n);
    onBelow(ended.current ? 0 : n);
  };
  const latest = useRef(measure);
  latest.current = measure;
  useLayoutEffect(() => { measure(); }, [open, children]);
  // A narrower window or panel, or larger text, wraps the lines anew.
  useEffect(() => { const o = new ResizeObserver(() => latest.current()); o.observe(box.current!); return () => o.disconnect(); }, []);
  return (
    <div className="overflow-hidden rounded-[10px] border border-line bg-code">
      <div ref={box} data-clip onScroll={measure} className={cx('[&>.mono-block]:!rounded-none [&>.mono-block]:!border-0', !open && 'max-h-65 overflow-y-auto')}>{children}</div>
      {below > 0 && (
        <button type="button" onClick={onOpen} className="flex w-full items-center gap-1.5 border-t border-line bg-fill px-3 py-1.5 text-left text-xs font-medium text-text-2 hover:text-text">
          <ChevronDown size={13} aria-hidden="true" />Show {below} more {below === 1 ? 'line' : 'lines'}
        </button>
      )}
    </div>
  );
}

/** One thing to know before the answer, with a small sign of what it is about. */
export function Fact({ icon: Icon, children, className, ...p }: { icon: LucideIcon; children: ReactNode; className?: string } & Record<`data-${string}`, unknown>) {
  return <li {...p} className={cx('flex items-start gap-2.5', className)}><Icon size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" /><span className="min-w-0 break-words">{children}</span></li>;
}

/** Gemini's request to use a tool, asked here because Gemini's own page is hidden. */
export function AskCard({ ask }: { ask: ShownAsk }) {
  // The same call keeps its arguments' identity while a reason is typed.
  const name = useApp(s => (ask.worker ? s.agents.find(a => a.handle === ask.worker)?.name : undefined));
  const v = useMemo(() => askView(ask, name), [ask.id, ask.args, name]); // eslint-disable-line react-hooks/exhaustive-deps
  const plain = useApp(s => s.project === PLAIN);
  const [answered, setAnswered] = useState(false);
  const submittingRef = useRef(false);
  const cardRef = useRef<HTMLElement>(null);
  // The core did not take the answer (a rule that could not be saved): the call still waits for one.
  const [failed, setFailed] = useState('');
  // The answered buttons turn disabled: focus held in the card goes back to the composer, not to nowhere.
  const answer = async (allow: boolean, remember?: boolean) => {
    if (submittingRef.current) return;
    submittingRef.current = true;
    if (cardRef.current?.contains(document.activeElement)) document.getElementById('prompt')?.focus();
    setAnswered(true); setFailed('');
    const error = await approve(ask.id, allow, undefined, remember);
    if (error) { submittingRef.current = false; setAnswered(false); setFailed(error); }
  };
  // "Deny and tell Gemini why": a one-line reason goes back to Gemini with the denial.
  const why = ask.why ?? null;
  const setWhy = (next: string | null) => writeWhy(ask.id, next);
  // The field takes focus when it is opened here, not when the card comes back with it open.
  const whyOpened = useRef(false);
  const [whyError, setWhyError] = useState('');
  const whyRef = useRef<HTMLInputElement>(null);
  const whyOpener = useRef<HTMLButtonElement>(null);
  // The thread follows only its own renders: the opened form (or its error line) is brought into view.
  const whyForm = useRef<HTMLFormElement>(null);
  const whyOpen = why != null;
  useLayoutEffect(() => { if (whyOpened.current) whyForm.current?.scrollIntoView({ block: 'nearest' }); }, [whyOpen, whyError]);
  // Closing the field puts focus back on the button that opened it.
  const closeWhy = () => { setWhy(null); setWhyError(''); requestAnimationFrame(() => whyOpener.current?.focus()); };
  const denyWithReason = async () => {
    const reason = why?.trim();
    if (!reason) return;
    // Read before the buttons turn disabled: a disabled button drops focus.
    const held = cardRef.current?.contains(document.activeElement);
    setAnswered(true);
    const error = await approve(ask.id, false, reason);
    if (!error) { if (held) document.getElementById('prompt')?.focus(); return; }
    setAnswered(false); setWhyError(error);
    if (held) whyRef.current?.focus();
  };
  // The core can settle the call while the card has focus (it expired, or Stop): focus goes to the
  // composer, not to nowhere, so what the user types next is not lost.
  useLayoutEffect(() => {
    const card = cardRef.current;
    return () => { if (card?.contains(document.activeElement)) document.getElementById('prompt')?.focus(); };
  }, []);
  // Ctrl+Enter allows and Esc denies, also from an empty composer, and focus stays where it is: a bare
  // Enter never approves, so a reflex second Enter after sending cannot run a command. Only the first
  // open approval answers, and only while it is in view; a key press on one out of view brings it in.
  // It also allows only what has been on screen: a long text opens whole first, and the card's own top and
  // end come into view, one press at a time. (A click on Allow is the user's own choice, beside the count.)
  const [whole, setWhole] = useState(false);
  const below = useRef({ preview: 0, rest: 0 });
  const seen = useRef({ top: false, end: false });
  const look = () => {
    const th = document.getElementById('thread')?.getBoundingClientRect(), c = cardRef.current?.getBoundingClientRect();
    if (!th || !c) return;
    if (c.top >= th.top - 1 && c.top <= th.bottom) seen.current.top = true;
    if (c.bottom <= th.bottom + 1 && c.bottom >= th.top) seen.current.end = true;
  };
  useEffect(() => {
    // After the thread's own scroll to a card that just arrived.
    const frame = requestAnimationFrame(look);
    document.addEventListener('scroll', look, { capture: true, passive: true });
    return () => { cancelAnimationFrame(frame); document.removeEventListener('scroll', look, { capture: true }); };
  }, []);
  const showWhole = () => {
    flushSync(() => setWhole(true));
    seen.current.end = false;
    // The thread is told, or it would still think it is at its end and follow it.
    document.getElementById('thread')?.dispatchEvent(new Event('scroll'));
  };
  const [again, setAgain] = useState(false);
  /** Brings what was not on screen yet into view; false when everything has been. */
  const showUnread = () => {
    look();
    const { top, end } = seen.current, clipped = !whole && below.current.preview + below.current.rest > 0;
    if (top && end && !clipped) return false;
    flushSync(() => setAgain(true));
    if (top && clipped) showWhole();
    cardRef.current?.scrollIntoView({ block: top ? 'end' : 'start' });
    look();
    return true;
  };
  // Guessed for the first drawing, so the key hints on the buttons do not make the card taller after the
  // thread has scrolled to its end. Re-checks whenever this card answers or another approval arrives/leaves.
  const askCount = useApp(s => (s.chat && s.asks[s.chat]?.length) || 0);
  const [first, setFirst] = useState(() => !document.querySelector('[data-approval]:not([data-answered])'));
  useLayoutEffect(() => { setFirst(!answered && document.querySelector('[data-approval]:not([data-answered])') === cardRef.current); }, [answered, askCount]);
  useEffect(() => {
    if (answered || whyOpen) return;
    const onKey = (e: KeyboardEvent) => {
      const allow = e.key === 'Enter' && e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
      const deny = e.key === 'Escape' && !e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
      if ((!allow && !deny) || e.defaultPrevented || e.isComposing) return;
      if (document.querySelector('[data-popup-open], [role="dialog"], [role="menu"]')) return;
      const card = cardRef.current, at = document.activeElement;
      if (document.querySelector('[data-approval]:not([data-answered])') !== card) return;
      const inCard = !!at && !!card?.contains(at);
      const idle = !at || at === document.body || (at.id === 'prompt' && !useApp.getState().draft.trim());
      if (!card || (!inCard && !idle)) return;
      e.preventDefault(); e.stopPropagation();
      const th = document.getElementById('thread')?.getBoundingClientRect(), c = card.getBoundingClientRect();
      if (th && (c.bottom < th.top + 40 || c.top > th.bottom - 40)) { card.scrollIntoView({ block: 'nearest' }); return; }
      if (allow && (e.repeat || showUnread())) return;
      void answer(allow);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- answer and showUnread read refs/latest props for ask.id.
  }, [answered, whyOpen, whole, ask.id]);
  const onKey = (e: React.KeyboardEvent) => {
    // Esc with the reason field open closes it; it never denies without the reason.
    if (e.key === 'Escape' && !answered) { e.preventDefault(); e.stopPropagation(); if (!whyOpen) void answer(false); else closeWhy(); }
    else if ((e.target as HTMLElement).closest('form')) return; // typing in the reason form stays there
    else if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey && e.key !== ' ') document.getElementById('prompt')?.focus();
  };
  return (
    <section ref={cardRef} data-ask data-approval data-answered={answered || undefined} onKeyDown={onKey} className="ask my-4 overflow-clip rounded-[14px] border text-sm" aria-label={ask.worker ? `Approval needed for ${ask.worker}` : 'Approval needed'}>
      <div className="flex flex-col gap-3 px-5 pt-4 pb-4">
        <h3 className="font-display text-md font-semibold tracking-[-0.01em] break-words">{v.title}</h3>
        {v.purpose && <p data-purpose dir="auto" className="text-base break-words text-text"><span className="text-text-2">Gemini says: </span>{v.purpose}</p>}
        {v.path && <p className="font-mono text-[12.5px] break-all text-text">{v.path}</p>}
        {v.session && <p className="font-mono text-[12.5px] text-text-2">command session {v.session}</p>}
        {/* Always wrapped: a long command never hides its end (what follows && or a pipe) off to the side. */}
        {v.preview.length > 0 && <Clipped open={whole} onOpen={showWhole} onBelow={n => { below.current.preview = n; }}><Lines lines={v.preview} wrap /></Clipped>}
        <ul className="flex flex-col gap-2 text-text-2">
          {v.notes.map(n => <Fact key={n} icon={TriangleAlert} className="font-medium text-text">{n}</Fact>)}
          {v.workdir && <Fact icon={Folder}>Runs in <span className="font-mono text-[12.5px] break-all">{v.workdir}</span></Fact>}
          {v.starts && <Fact icon={SquareTerminal}><span className="font-mono text-[12.5px] break-all">{v.starts}</span></Fact>}
          {ask.new_programs?.length ? <Fact icon={Puzzle} data-first-use>{firstUse(ask.new_programs, plain)}</Fact> : null}
          {v.limit && <Fact icon={Clock}>{v.limit}</Fact>}
          {v.remember && <Fact icon={ListChecks}>Allow and remember runs this exact action without asking until it, or a file it reads, changes.</Fact>}
          {!v.remember && v.held && v.suggestRule && <Fact icon={ListChecks}>{ruleCoverage(v.suggestRule, plain)}</Fact>}
          {v.held && (ask.waits ? <Fact icon={Clock}>Gemini did not wait for this. When you allow it, Progravity runs it and tells Gemini.</Fact>
            : <Fact icon={Clock}><Countdown due={ask.due} stays={ask.stays} /></Fact>)}
        </ul>
        {v.rest.length > 0 && (
          <Clipped open={whole} onOpen={showWhole} onBelow={n => { below.current.rest = n; }}>
            <ul className="px-3 py-2 font-mono text-[12.5px] break-all whitespace-pre-wrap text-text-2">
              {v.rest.map(r => <li key={r}>{r}</li>)}
            </ul>
          </Clipped>
        )}
        {v.held && (
          <details className="group">
            <summary className="flex w-fit list-none items-center gap-1 rounded text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
              <ChevronRight size={14} className="-ml-0.5 transition-transform group-open:rotate-90" aria-hidden="true" />Show the exact call
            </summary>
            <pre className="mono-block mt-2 max-h-65 px-3 py-2">{showUnseen(JSON.stringify(v.args, null, 2))}</pre>
          </details>
        )}
        {failed && <p role="alert" className="text-bad">{failed}</p>}
        {again && !answered && <p role="status" className="text-text">There was more to read, shown now. Press Ctrl+Enter again to allow it.</p>}
      </div>
      {whyOpen ? (
        <form ref={whyForm} className="ask-foot sticky bottom-0 flex flex-col gap-2 border-t border-line px-5 py-3" onSubmit={e => { e.preventDefault(); void denyWithReason(); }}>
          <label htmlFor={`why-${ask.id}`} className="font-medium">Tell Gemini why, or what to do instead</label>
          {/* Read-only, not disabled, while it is sent: a disabled field drops focus. */}
          <input ref={whyRef} id={`why-${ask.id}`} autoFocus={whyOpened.current} maxLength={500} value={why} readOnly={answered}
            onChange={e => { setWhy(e.target.value); setWhyError(''); }}
            aria-invalid={!!whyError} aria-describedby={whyError ? `why-error-${ask.id}` : undefined}
            placeholder="For example: use the test fixture instead of the real file"
            className="h-9 rounded-lg border border-line-2 bg-surface px-3 text-sm outline-none focus:border-accent" />
          {whyError && <p id={`why-error-${ask.id}`} role="alert" className="text-bad">{whyError}</p>}
          <div className="flex gap-2">
            <Button type="submit" variant="you" disabled={answered || !why.trim()}>Deny and tell Gemini</Button>
            <Button variant="ghost" disabled={answered} onClick={closeWhy}>Cancel</Button>
          </div>
        </form>
      ) : (
      // Sticky: on a card taller than the view (long command, high zoom) the buttons stay reachable.
      <div className="ask-foot sticky bottom-0 flex flex-wrap items-center gap-2 border-t border-line px-5 py-3">
        <Button variant="you" disabled={answered} onClick={() => void answer(true)} aria-keyshortcuts={first ? 'Control+Enter' : undefined}>{v.remember || (v.held && v.suggestRule) ? 'Allow once' : 'Allow'}{first && <kbd className="border-0! p-0!">Ctrl+Enter</kbd>}</Button>
        {v.remember && <Button disabled={answered} onClick={() => void answer(true, true)}>Allow and remember</Button>}
        {!v.remember && v.held && v.suggestRule && (
          <Button className="max-w-full" disabled={answered} onClick={() => void answer(true, true)}><span className="truncate">{ruleLabel(v.suggestRule, plain)}</span></Button>
        )}
        <span className="ml-auto flex items-center">
          <Button variant="ghost" className="text-bad hover:text-bad" disabled={answered} onClick={() => void answer(false)} aria-keyshortcuts={first ? 'Escape' : undefined}>Deny{first && <kbd>Esc</kbd>}</Button>
          <IconButton ref={whyOpener} label="Deny and tell Gemini why" disabled={answered} onClick={() => { whyOpened.current = true; setWhy(''); }}><MessageSquareText size={15} /></IconButton>
        </span>
      </div>
      )}
    </section>
  );
}
