// The tray icon's menu, in the app's own look (the core opens this page in a small frameless window
// on right-click and destroys it when it loses focus). Nothing else of the app loads here.
import { useEffect, useRef, useState } from 'react';
import { AppWindow, Hand, Power } from 'lucide-react';
import { bridge, type WaitingChat } from './tauri';
import { Mark } from './ui';

const act = (action: 'open' | 'quit' | 'close') => { bridge.invoke('tray_action', { action }).catch(() => {}); };

/** The popup stays within the 400 px the core allows it. */
const MAX_SHOWN = 6;

/** Chats that wait for the user (an approval, question, plan or step), newest first. */
function useWaiting() {
  const [chats, setChats] = useState<WaitingChat[]>([]);
  useEffect(() => {
    const read = () => { bridge.invoke('tray_waiting').then(setChats, () => {}); };
    // Subscribed before the first read, so no change falls between them.
    void Promise.resolve(bridge.listen('tray-waiting-changed', read)).then(read);
  }, []);
  return [chats, setChats] as const;
}

export function Tray() {
  const box = useRef<HTMLDivElement>(null);
  const [waiting, setWaiting] = useWaiting();
  // The window fits the menu, also when the waiting chats change.
  useEffect(() => {
    const h = box.current?.offsetHeight;
    if (h) bridge.invoke('tray_resize', { height: h }).catch(() => {});
  }, [waiting]);
  const open = (chat: string) => {
    // The wait may have ended meanwhile: then the list is read again.
    bridge.invoke('tray_action', { action: 'open-chat', chat }).catch(() => { bridge.invoke('tray_waiting').then(setWaiting, () => {}); });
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
  const item = 'flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-sm outline-none hover:bg-raised focus-visible:bg-raised';
  return (
    <div ref={box} role="menu" tabIndex={-1} aria-label="Progravity" className="flex flex-col gap-px bg-surface p-1.5 outline-none select-none">
      <div className="flex items-center gap-2 px-2.5 pt-1 pb-2 text-xs font-medium text-muted"><Mark size={13} />Progravity</div>
      {waiting.length > 0 && (
        <>
          <div className="px-2.5 pb-1 text-xs text-muted">Waiting for you</div>
          {waiting.slice(0, MAX_SHOWN).map(w => (
            <button key={w.chat} type="button" role="menuitem" className={item} onClick={() => open(w.chat)}>
              <Hand size={15} className="shrink-0 text-auto" /><span className="min-w-0 truncate">{w.title || 'Untitled chat'}</span>
            </button>
          ))}
          {waiting.length > MAX_SHOWN && <div className="px-2.5 py-1 text-xs text-muted">{waiting.length - MAX_SHOWN} more in the app</div>}
          <div className="mx-2 my-1 h-px bg-line" role="separator" />
        </>
      )}
      <button type="button" role="menuitem" className={item} onClick={() => act('open')}><AppWindow size={15} className="text-text-2" />Open Progravity</button>
      <div className="mx-2 my-1 h-px bg-line" role="separator" />
      <button type="button" role="menuitem" className={item} onClick={() => act('quit')}><Power size={15} className="text-text-2" />Quit</button>
    </div>
  );
}
