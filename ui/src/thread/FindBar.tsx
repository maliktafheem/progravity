// Find in chat (Ctrl+F) highlight scanner and floating bar.
import { useEffect, useRef, useState, type RefObject } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronDown, ChevronUp, Search, X } from 'lucide-react';
import { findQuery, plainPlaces, plainText } from '../logic';
import { useApp } from '../store';
import { IconButton } from '../ui';

// A match may run across styled pieces (Gemini streams a sentence in many) but not out of its block
// (a step's detail lines are blocks too).
const BLOCK = 'p, li, pre, td, th, h1, h2, h3, h4, h5, h6, blockquote, summary, [data-step], [data-error], div, .mono-block > span';

/** Each place one of `words` (see `plainText`) shows in the text under `root`, in reading order. Nothing unless
 *  all of them do. */
export function findRanges(root: Node, words: string[]): Range[] {
  const nodes: Text[] = [], starts: number[] = [], places: (number[] | null)[] = [];
  let text = '', block: Element | null = null;
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode() as Text | null; n; n = walk.nextNode() as Text | null) {
    const el = n.parentElement;
    // Text that is not drawn is skipped, except inside a shut step, which opens when its match is reached.
    if (!el || (!el.getClientRects().length && !el.closest('details:not([open])'))) continue;
    const b = el.closest(BLOCK);
    if (b !== block) { text += '\u0000'; block = b; }
    const plain = plainPlaces(n.data);
    starts.push(text.length); nodes.push(n); places.push(plain.at);
    text += plain.text;
  }
  const hits = words.map(w => { const at: number[] = []; for (let i = text.indexOf(w); i >= 0; i = text.indexOf(w, i + w.length)) at.push(i); return at; });
  if (!hits.every(at => at.length)) return [];
  const found = hits.flatMap((at, w) => at.map(i => ({ from: i, to: i + words[w].length }))).sort((a, b) => a.from - b.from || b.to - a.to);
  // Where the character at `i` of the text stands in its own node.
  const place = (k: number, i: number) => { const at = places[k]; return at ? at[i - starts[k]] ?? nodes[k].data.length : i - starts[k]; };
  const out: Range[] = [];
  let k = 0;
  for (const { from, to } of found) {
    while (k + 1 < nodes.length && starts[k + 1] <= from) k++;
    let e = k;
    while (e + 1 < nodes.length && starts[e + 1] < to) e++;
    const r = document.createRange();
    r.setStart(nodes[k], place(k, from)); r.setEnd(nodes[e], place(e, to));
    out.push(r);
  }
  return out;
}

const message = (body: Element, at: number) => body.querySelector(`[data-message="${at}"]`);

/** Find in chat (Ctrl+F): a small bar over the thread; every match is marked with the browser's own
 *  highlights (the chat's text is not changed), Enter and Shift+Enter move between them, Esc closes.
 *  A search in the messages opens it too (`foundAt`): it starts at the message that was found, and marks each
 *  word in every message that has them all. `moved`: the bar has scrolled the thread. */
export function FindBar({ box, moved }: { box: RefObject<HTMLDivElement | null>; moved: () => void }) {
  const { find, foundAt } = useApp(useShallow(s => ({ find: s.find, foundAt: s.foundAt })));
  // What the bar shows; `found` holds the ranges and the current one between renders.
  const [shown, setShown] = useState({ at: 0, count: 0 });
  const found = useRef({ ranges: [] as Range[], at: 0 });
  const q = findQuery(find);
  /** Marks the current match; `jump` (the words changed, or Enter) brings it into view. */
  const mark = (jump: boolean) => {
    const f = found.current;
    if (f.at >= f.ranges.length) f.at = 0;
    setShown(s => (s.at === f.at && s.count === f.ranges.length ? s : { at: f.at, count: f.ranges.length }));
    const r = f.ranges[f.at], view = box.current;
    if (!r || !view) { CSS.highlights.delete('find-now'); return; }
    // Above every match's tint, whichever highlight was registered last.
    const now = new Highlight(r);
    now.priority = 1;
    CSS.highlights.set('find-now', now);
    if (!jump) return;
    const el = r.startContainer.parentElement;
    for (let d = el?.closest('details:not([open])'); d; d = d.closest('details:not([open])')) d.setAttribute('open', '');
    // First any box inside the thread that scrolls on its own (a step's lines, code, a wide table),
    // then the thread, with the match a third of the way down.
    for (let b = el; b && b !== view; b = b.parentElement) {
      if (b.scrollHeight <= b.clientHeight && b.scrollWidth <= b.clientWidth) continue;
      // Not a clipped one-line label (its overflow is hidden): that would stay shifted.
      const s = getComputedStyle(b);
      if (!/auto|scroll/.test(s.overflowX + s.overflowY)) continue;
      const a = r.getBoundingClientRect(), f = b.getBoundingClientRect();
      if (a.top < f.top || a.bottom > f.bottom) b.scrollTop += a.top - f.top - b.clientHeight / 3;
      if (a.left < f.left || a.right > f.right) b.scrollLeft += a.left - f.left - b.clientWidth / 3;
    }
    const rect = r.getBoundingClientRect(), frame = view.getBoundingClientRect();
    if (rect.top < frame.top + 56 || rect.bottom > frame.bottom - 16) view.scrollTop += rect.top - frame.top - frame.height / 3;
    // At once, or a render before the scroll event takes a thread that was at its end back there.
    moved();
  };
  // After the commit, so folds that hold a match are already open; then again whenever the thread's
  // text changes (a reply streams, a fold opens or shuts), at most every 200 ms, without moving the view.
  useEffect(() => {
    const view = box.current, body = view?.querySelector('[data-thread-body]');
    const words = foundAt?.words ?? (q ? [q] : []);
    // The message to go to first: an older one may still have to be read (Earlier.tsx).
    let target = foundAt?.message ?? null;
    const scan = (jump: boolean) => {
      const before = found.current.ranges[found.current.at];
      const ranges = found.current.ranges = !body || !words.length ? [] : words.length === 1 ? findRanges(body, words)
        : [...body.querySelectorAll('[data-message]')].flatMap(m => findRanges(m, words));
      if (ranges.length) CSS.highlights.set('find', new Highlight(...ranges)); else CSS.highlights.delete('find');
      const aim = target != null && body ? message(body, target) : null;
      if (aim) {
        target = null;
        // The line the search showed, or the first match in the message.
        const own = ranges.filter(r => aim.contains(r.startContainer)), line = foundAt!.line;
        const shows = (r: Range) => plainText(r.startContainer.parentElement?.closest(BLOCK)?.textContent ?? '').replace(/\s+/g, ' ').includes(line);
        const at = ranges.indexOf(own.find(shows) ?? own[0]);
        found.current.at = Math.max(0, at);
        mark(at >= 0);
        // Its match is in something the thread cuts short, as a list of files: show the message.
        const top = aim.firstElementChild?.getBoundingClientRect().top;
        if (at < 0 && top != null) { view!.scrollTop += top - view!.getBoundingClientRect().top - 56; moved(); }
        return;
      }
      // The match the user is at stays the current one when others come in above it.
      const same = jump || !before ? -1 : ranges.findIndex(r => r.startContainer === before.startContainer && r.startOffset === before.startOffset);
      if (same >= 0) found.current.at = same;
      mark(jump && target == null);
    };
    found.current = { ranges: [], at: 0 };
    scan(true);
    if (!words.length || !body) return;
    let timer = 0;
    const watch = new MutationObserver(() => { if (!timer) timer = window.setTimeout(() => { timer = 0; scan(false); }, target == null ? 200 : 0); });
    watch.observe(body, { childList: true, subtree: true, characterData: true });
    return () => { watch.disconnect(); clearTimeout(timer); };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `mark` and `moved` read only refs and setters.
  }, [q, foundAt, box]);
  useEffect(() => () => { CSS.highlights.delete('find'); CSS.highlights.delete('find-now'); }, []);
  if (find === null) return null;
  const { at, count } = shown;
  const go = (step: number) => { if (count) { found.current.at = (found.current.at + step + count) % count; mark(true); } };
  const close = () => { useApp.setState({ find: null, foundAt: null }); document.getElementById('prompt')?.focus(); };
  return (
    // Esc closes from any of its controls, not only the field.
    // The field has no outline of its own: the bar's border shows where focus is. It never runs wider
    // than the chat, so the field shrinks first in a narrow window or at large text.
    <div role="search" className="absolute top-2 right-5 z-10 flex max-w-[calc(100%-2.5rem)] items-center gap-0.5 rounded-xl border border-line bg-surface py-1 pr-1 pl-2.5 shadow-[var(--pop-shadow)] focus-within:border-accent"
      onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } }}>
      <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
      <input id="find" aria-label="Find in chat" placeholder="Find in chat" value={find} autoFocus spellCheck={false}
        onChange={e => useApp.setState({ find: e.target.value, foundAt: null })}
        onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); go(e.shiftKey ? -1 : 1); } }}
        className="w-44 min-w-0 bg-transparent px-1.5 text-sm outline-none placeholder:text-muted" />
      <span className="min-w-[68px] pr-1 text-right text-xs text-muted tabular-nums" aria-live="polite">
        {q ? (count ? `${at + 1} of ${count}` : 'No matches') : ''}
      </span>
      <IconButton label="Previous match (Shift+Enter)" tipSide="bottom" disabled={!count} onClick={() => go(-1)}><ChevronUp size={15} /></IconButton>
      <IconButton label="Next match (Enter)" tipSide="bottom" disabled={!count} onClick={() => go(1)}><ChevronDown size={15} /></IconButton>
      <IconButton label="Close (Esc)" tipSide="bottom" onClick={close}><X size={15} /></IconButton>
    </div>
  );
}
