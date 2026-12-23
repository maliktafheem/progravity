// What a search finds inside the chats (chat/search.rs), for the sidebar and Ctrl+K.
import { useEffect, useState, type ReactNode } from 'react';
import { Archive } from 'lucide-react';
import { bridge, type FoundMessage } from './tauri';
import { dayText, searchable } from './logic';
import { openFound, useApp } from './store';
import { Tip } from './ui';

/** After the last key, before the search starts. */
const WAIT = 150;
/** The most chats one search lists (chat/search.rs). */
const MOST = 50;

export interface Search {
  /** Whether there is something to look for. */
  on: boolean;
  hits: FoundMessage[];
  /** The words `hits` were found for: while the user types on, the last ones stay until the next come. */
  words: string;
  /** How it stands, in words ('' when the hits say it all). */
  note: string;
  failed: boolean;
  /** The same for a screen reader, which also hears how many there are. */
  said: string;
}

/** Looks for `query` in every chat's messages. `on`: not while another list that searches is over this one.
 *  `again`: another number looks once more. */
export function useSearch(query: string, on = true, again = 0): Search {
  const words = searchable(query) ? query.trim() : '';
  const [got, setGot] = useState({ words: '', hits: [] as FoundMessage[], more: false, error: '' });
  // A chat that was deleted since is not offered, and one that was renamed has its new name.
  const chats = useApp(s => s.chats), archived = useApp(s => s.archived);
  useEffect(() => {
    if (!words) setGot(g => (g.words ? { words: '', hits: [], more: false, error: '' } : g));
    if (!words || !on) return;
    let current = true, timer = 0;
    const look = () => bridge.invoke('chat_find', { query: words }).then(found => {
      if (!current) return;
      if (found) setGot({ words, hits: found.hits, more: found.more, error: '' });
      // Older messages are read a little with each search. Null: a search from elsewhere came between.
      if (!found || found.more) timer = window.setTimeout(look, found ? 0 : 2 * WAIT);
    }, e => { if (current) setGot({ words, hits: [], more: false, error: String(e) }); });
    timer = window.setTimeout(look, WAIT);
    return () => { current = false; clearTimeout(timer); };
  }, [words, on, again]);

  const known = new Map([...chats, ...(archived ?? [])].map(c => [c.id, c]));
  // The archived chats are read after the start: until then the core's word on them counts.
  const hits = got.hits.flatMap(h => { const chat = known.get(h.chat.id) ?? (archived ? null : h.chat); return chat ? [{ ...h, chat }] : []; });
  const busy = !!words && got.words !== words;
  const note = !words ? '' : got.error && !busy ? got.error : busy ? (hits.length ? '' : 'Searching…') : got.more ? 'Searching older messages…'
    : !hits.length ? 'No messages match.' : got.hits.length >= MOST ? `The newest ${MOST} chats are shown. Add a word to find others.` : '';
  const count = hits.length === 1 ? '1 chat has a message that matches.' : `${hits.length} chats have a message that matches.`;
  return { on: !!words, hits, words: got.words, note, failed: !!got.error && !busy, said: !words || busy || got.more ? '' : hits.length ? count : note };
}

/** One line of a message, with the matches marked. */
export const Excerpt = ({ parts }: { parts: FoundMessage['excerpt'] }): ReactNode =>
  parts.map(([text, hit], i) => (hit ? <mark key={i}>{text}</mark> : text));

/** The sidebar's list under the chats that match by their title. */
export function FoundInMessages({ search }: { search: Search }) {
  const projects = useApp(s => s.projects);
  const now = Date.now();
  return (
    <section className="mt-2 mb-2">
      {/* Always there, so a screen reader hears it change. */}
      <p role="status" className="sr-only">{search.said}</p>
      {search.on && <>
        <p id="found-in" className="flex h-7 items-center pl-2 text-xs font-medium text-muted">In messages</p>
        {search.hits.length > 0 && (
          <ul aria-labelledby="found-in" className="flex flex-col gap-px">
            {search.hits.map(h => {
              const title = h.chat.title || 'Untitled chat', project = projects.find(p => p.id === h.chat.project);
              return (
                <li key={h.chat.id}>
                  <Tip side="right" label={[title, project && !project.plain ? project.name : '', h.chat.archived ? 'Archived' : ''].filter(Boolean).join('\n')}>
                    <button type="button" data-found={h.chat.id} onClick={() => void openFound(h, search.words)}
                      className="flex w-full flex-col gap-0.5 rounded-lg py-1.5 pr-2 pl-7 text-left text-text-2 hover:bg-fill hover:text-text">
                      <span className="flex w-full items-center gap-2 text-sm">
                        <span className="min-w-0 flex-1 truncate">{title}</span>
                        {h.chat.archived && <span role="img" aria-label="Archived" className="shrink-0 text-muted"><Archive size={12} aria-hidden="true" /></span>}
                        <span className="shrink-0 text-xs text-muted tabular-nums">{dayText(h.time, now)}</span>
                      </span>
                      <span dir="auto" className="line-clamp-2 w-full text-xs leading-relaxed break-words text-muted"><Excerpt parts={h.excerpt} /></span>
                    </button>
                  </Tip>
                </li>
              );
            })}
          </ul>
        )}
        {search.note && <p aria-hidden={search.note === search.said || undefined} role={search.failed ? 'alert' : undefined} className={search.failed ? 'px-2 py-1 text-xs text-bad' : 'px-2 py-1 text-xs text-muted'}>{search.note}</p>}
      </>}
    </section>
  );
}
