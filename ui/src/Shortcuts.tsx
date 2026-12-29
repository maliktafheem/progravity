// Keyboard shortcuts sheet (Ctrl+/ and Settings, About), kept separate from Settings.tsx
// so opening Ctrl+/ is instant without pulling the lazy Settings bundle.
import { useEffect, useRef, useState } from 'react';
import { Search } from 'lucide-react';
import { keyRowsFor } from './logic';
import { useApp } from './store';
import { cx, Sheet } from './ui';

// What each key does, in groups. Ctrl+/ shows them.
const KEYS: [string, string, string][] = [
  ['Ctrl N', 'New chat', 'Chats'], ['Ctrl K', 'Search chats, files, settings and actions', 'Chats'], ['Ctrl Tab', 'Next chat (Shift for the previous one)', 'Chats'],
  ['Ctrl 1–9', 'Go to chat 1 to 9', 'Chats'], ['Ctrl Alt A', 'Go to the next chat that waits for you', 'Chats'], ['F2', 'Rename a chat, in the sidebar', 'Chats'],
  ['Ctrl Click', 'Select several chats in the sidebar (Shift Click for a run)', 'Chats'], ['Ctrl Z', 'Undo the last archive, or a message taken out of the queue', 'Chats'],
  ['Ctrl Enter', 'Send (Enter too, unless turned off in General)', 'Message box'], ['Shift Enter', 'New line', 'Message box'], ['↑', 'Your last message again, in an empty message box', 'Message box'],
  ['@', 'Mention a file', 'Message box'], ['/', 'Use a command, at the start of a message', 'Message box'], ['!', 'Run a shell command yourself, at the start of a message', 'Message box'],
  ['Ctrl Shift M', 'What Gemini may do (the mode)', 'Message box'], ['Ctrl Shift I', 'Model and thinking', 'Message box'], ['1–9', 'Pick a row in an open mode or model menu', 'Message box'],
  ['Enter', 'Tell Gemini now, in the middle of its reply', 'While Gemini works'], ['Tab', 'Send when this reply ends', 'While Gemini works'],
  ['Alt ↑', 'Move a waiting message up', 'While Gemini works'], ['Alt ↓', 'Move a waiting message down', 'While Gemini works'],
  ['Ctrl Enter', 'Allow what Gemini asks for, with an empty message box', 'While Gemini works'], ['Esc', 'Deny what Gemini asks for, with an empty message box', 'While Gemini works'],
  ['Ctrl F', 'Find in this chat', 'In a chat'], ['Ctrl O', 'Show or hide the steps of all replies', 'In a chat'], ['Esc Esc', 'Go back to an earlier point', 'In a chat'],
  ['Ctrl `', 'Show or hide the terminal', 'Window'], ['Ctrl B', 'Show or hide the sidebar', 'Window'], ['F6', 'Move between sidebar, chat, message box and panel (Shift for back)', 'Window'],
  ['Ctrl =', 'Larger text', 'Window'], ['Ctrl −', 'Smaller text', 'Window'], ['Ctrl 0', 'Text at 100%', 'Window'],
  ['Ctrl ,', 'Settings', 'Window'], ['Esc', 'Close Settings', 'Window'], ['Ctrl /', 'This list of shortcuts', 'Window'],
];

function KeyRows({ query }: { query: string }) {
  const rows = keyRowsFor(KEYS, query);
  if (!rows.length) return <p role="status" className="px-4 py-3 text-sm text-muted">No shortcut matches &quot;{query.trim()}&quot;.</p>;
  return rows.map(([k, what, group], i) => (
    <div key={k + what}>
      {group !== rows[i - 1]?.[2] && <h3 className={cx('px-4 pb-1 text-sm font-semibold', i ? 'pt-4' : 'pt-1.5')}>{group}</h3>}
      <div className="flex items-center justify-between gap-6 px-4 py-1.5 text-sm">
        <span className="text-text-2">{what}</span>
        <span className="flex shrink-0 gap-1">{k.split(' ').map((p, j) => <kbd key={j} className="min-w-6 text-center text-text-2">{p}</kbd>)}</span>
      </div>
    </div>
  ));
}

/** The shortcut sheet (Ctrl+/ and Settings, About), with a search by what a key does or by the keys. */
export function ShortcutSheet() {
  const open = useApp(s => s.keys);
  const box = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState('');
  useEffect(() => { if (!open) setQuery(''); }, [open]);
  return (
    // Focus goes to the search, not to Close and its tooltip; Tab moves on to the list, which scrolls with the arrow keys.
    <Sheet open={open} onClose={() => useApp.setState({ keys: false })} initialFocus={box} still title="Keyboard shortcuts" className="h-[min(640px,calc(100vh-48px))] w-[min(520px,calc(100vw-32px))]">
      <div className="mx-5 mb-3 flex h-8 shrink-0 items-center gap-2 rounded-lg border border-line-2 bg-surface px-2.5 focus-within:border-control">
        <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
        <input ref={box} type="search" aria-label="Search shortcuts" placeholder="Search by action or keys" value={query} spellCheck={false}
          onChange={e => setQuery(e.target.value)} className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted" />
      </div>
      <div tabIndex={0} role="region" aria-label="Shortcuts" className="quiet-scroll min-h-0 flex-1 overflow-y-auto border-t border-line px-1 py-2 focus-visible:-outline-offset-2"><KeyRows query={query} /></div>
    </Sheet>
  );
}
