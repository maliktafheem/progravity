// The tray icon's menu, in the app's own look (the core opens this page in a small frameless window
// on right-click and destroys it when it loses focus). Nothing else of the app loads here.
import { useEffect, useRef, useState } from 'react';
import { AppWindow, MessageSquarePlus, Power } from 'lucide-react';
import { bridge, type StandingChat } from './tauri';
import { Mark, StatusMark } from './primitives';

const act = (action: 'open' | 'quit' | 'close' | 'ask') => { bridge.invoke('tray_action', { action }).catch(() => {}); };

/** The popup stays within the 520 px the core allows it. */
const MAX_SHOWN = 6;

/** The chats that are not at rest, those the user is needed in first. */
function useChats() {
  const [chats, setChats] = useState<StandingChat[]>([]);
  useEffect(() => {
    let alive = true;
    let off: (() => void) | undefined;
    const read = () => { bridge.invoke('tray_chats').then(c => { if (alive) setChats(c); }, () => {}); };
    // Subscribed before the first read, so no change falls between them.
    void Promise.resolve(bridge.listen('tray-chats-changed', read)).then(u => {
      if (typeof u === 'function') { if (!alive) (u as () => void)(); else off = u as () => void; }
      if (alive) read();
    });
    return () => { alive = false; off?.(); };
  }, []);
  return [chats, setChats] as const;
}

const PARTS = [['you', 'Waiting for you', 'you'], ['failed', 'Did not finish', 'bad'], ['works', 'Working', 'work']] as const;

export function Tray() {
  const box = useRef<HTMLDivElement>(null);
  const [chats, setChats] = useChats();
  const shown = chats.filter(c => PARTS.some(([is]) => is === c.is)), rows = shown.slice(0, MAX_SHOWN);
  // The window fits the menu, also when the chats change.
  useEffect(() => {
    const h = box.current?.offsetHeight;
    if (h) bridge.invoke('tray_resize', { height: h }).catch(() => {});
  }, [chats]);
  const open = (chat: string) => {
    // It may be at rest meanwhile: then the list is read again.
    bridge.invoke('tray_action', { action: 'open-chat', chat }).catch(() => { bridge.invoke('tray_chats').then(setChats, () => {}); });
  };
  useEffect(() => {
    // Focus the menu, not its first item: opened with the mouse, nothing looks chosen yet.
    box.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') act('close');
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        const items = [...(box.current?.querySelectorAll('button') ?? [])];
        const i = items.indexOf(document.activeElement as HTMLButtonElement);
        // Nothing focused yet: Down goes to the first item, Up to the last.
        const next = i < 0 ? (e.key === 'ArrowDown' ? 0 : items.length - 1) : (i + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
        items[next]?.focus();
        e.preventDefault();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  const item = 'flex min-h-8 w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-sm outline-none hover:bg-nav focus-visible:bg-nav';
  return (
    <div ref={box} role="menu" tabIndex={-1} aria-label="Progravity" className="flex flex-col gap-px bg-pop p-1.5 outline-none select-none">
      <div className="flex items-center gap-2 px-2.5 pt-1 pb-2 text-sm font-medium text-text-2"><Mark size={15} />Progravity</div>
      {rows.length > 0 && (
        <>
          {PARTS.map(([is, name, mark]) => rows.some(c => c.is === is) && (
            <div key={is} role="group" aria-label={name} className="pb-1">
              <div className="px-2.5 pb-1 text-xs text-muted" aria-hidden="true">{name}</div>
              {rows.filter(c => c.is === is).map(c => (
                <button key={c.chat} type="button" role="menuitem" className={item} onClick={() => open(c.chat)}>
                  <StatusMark status={mark} size={15} />
                  <span className="min-w-0 flex-1"><span className="block truncate">{c.title || 'Untitled chat'}</span><span className="block truncate text-xs text-muted">{c.why}</span></span>
                </button>
              ))}
            </div>
          ))}
          {shown.length > MAX_SHOWN && <div className="px-2.5 py-1 text-xs text-muted">{shown.length - MAX_SHOWN} more in the app</div>}
          <div className="mx-2 my-1 h-px bg-line" role="separator" />
        </>
      )}
      <button type="button" role="menuitem" className={item} onClick={() => act('open')}><AppWindow size={15} className="text-text-2" />Open Progravity</button>
      <button type="button" role="menuitem" className={item} onClick={() => act('ask')}><MessageSquarePlus size={15} className="text-text-2" />Ask Gemini</button>
      <div className="mx-2 my-1 h-px bg-line" role="separator" />
      <button type="button" role="menuitem" className={item} onClick={() => act('quit')}><Power size={15} className="text-text-2" />Quit</button>
    </div>
  );
}
