// What a search finds inside the chats (chat/search.rs), for Ctrl+K.
import { useEffect, useState, type ReactNode } from 'react';
import { bridge, type FoundMessage } from './tauri';
import { searchable } from './logic';
import { useApp } from './store';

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

/** Looks for `query` in every chat's messages. */
export function useSearch(query: string): Search {
  const words = searchable(query) ? query.trim() : '';
  const [got, setGot] = useState({ words: '', hits: [] as FoundMessage[], more: false, error: '' });
  // A chat that was deleted since is not offered, and one that was renamed has its new name.
  const chats = useApp(s => s.chats), archived = useApp(s => s.archived);
  useEffect(() => {
    if (!words) setGot(g => (g.words ? { words: '', hits: [], more: false, error: '' } : g));
    if (!words) return;
    let current = true, timer = 0;
    const look = () => bridge.invoke('chat_find', { query: words }).then(found => {
      if (!current) return;
      if (found) setGot({ words, hits: found.hits, more: found.more, error: '' });
      // Older messages are read a little with each search. Null: a search from elsewhere came between.
      if (!found || found.more) timer = window.setTimeout(look, found ? 0 : 2 * WAIT);
    }, e => { if (current) setGot({ words, hits: [], more: false, error: String(e) }); });
    timer = window.setTimeout(look, WAIT);
    return () => { current = false; clearTimeout(timer); };
  }, [words]);

  const known = new Map([...chats, ...(archived ?? [])].map(c => [c.id, c]));
  // The archived chats are read after the start: until then the core's word on them counts.
  const hits = got.hits.flatMap(h => { const chat = known.get(h.chat.id) ?? (archived ? null : h.chat); return chat ? [{ ...h, chat }] : []; });
  const busy = !!words && got.words !== words;
  const note = !words ? '' : got.error && !busy ? got.error : busy ? (hits.length ? '' : 'Searching…') : got.more ? 'Searching older messages…'
    : !hits.length ? 'No messages match.' : got.hits.length >= MOST ? `The newest ${MOST} chats are shown. Add a word to find others.` : '';
  const what = `${hits.length === 1 ? 'chat has' : 'chats have'} ${hits.some(h => h.words) ? 'these words' : 'a message that matches'}`, count = `${hits.length} ${what}.`;
  return { on: !!words, hits, words: got.words, note, failed: !!got.error && !busy, said: !words || busy || got.more ? '' : hits.length ? count : note };
}

/** One line of a message, with the matches marked. */
export const Excerpt = ({ parts }: { parts: FoundMessage['excerpt'] }): ReactNode =>
  parts.map(([text, hit], i) => (hit ? <mark key={i}>{text}</mark> : text));
