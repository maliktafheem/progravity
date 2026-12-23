// Settings -> Storage: the chats the user deleted, for 30 days (chat/bin.rs). Restore puts one back where it
// was; what goes from here is gone for good.
import { useEffect, useRef, useState } from 'react';
import { Check, RotateCcw } from 'lucide-react';
import { binWhen, fileSize, PLAIN } from './logic';
import { bringBack, jumpToChat, loadStorage, showNotice, useApp } from './store';
import { Group } from './Settings';
import { bridge, type BinEntry, type ChatSummary } from './tauri';
import { Button, cx, keepFocus } from './ui';

/** Rows shown before "Show all". */
const FIRST = 8;
const SMALL = 'h-7 px-2.5 text-xs';

export function DeletedChats() {
  const projects = useApp(s => s.projects);
  const [entries, setEntries] = useState<BinEntry[] | null>(null);
  /** Chats restored from here, which keep their row until the page closes: it says where they are. */
  const [back, setBack] = useState<Record<string, ChatSummary>>({});
  const [asks, setAsks] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [all, setAll] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const read = () => bridge.invoke('bin_list', {}).then(setEntries, e => showNotice(String(e)));
  useEffect(() => { void read(); }, []);
  const now = Date.now();
  const run = async (f: () => Promise<void>) => { setBusy(true); try { await f(); } finally { setBusy(false); } };
  // The button with the focus goes with its row: the next one, or the list itself, takes it.
  const focusNext = () => box.current?.querySelector<HTMLElement>('button:not([disabled])') ?? box.current;
  const restore = (e: BinEntry) => run(async () => {
    const got = await bringBack([e.id]);
    const chat = got?.chats[0];
    if (!chat) return;
    setBack(b => ({ ...b, [e.id]: chat }));
    keepFocus(box.current, () => box.current?.querySelector<HTMLElement>(`[data-open-chat="${chat.id}"]`));
    void loadStorage();
  });
  const remove = (ids: string[]) => run(async () => {
    setAsks(null);
    try { await bridge.invoke('bin_delete', { ids }); } catch (e) { showNotice(String(e)); }
    keepFocus(box.current, focusNext);
    await read();
    void loadStorage();
  });
  const left = (entries ?? []).filter(e => !back[e.id]);
  const shown = all ? entries ?? [] : (entries ?? []).slice(0, FIRST);
  const more = (entries?.length ?? 0) - shown.length;
  const many = (n: number) => (n === 1 ? '1 chat' : `${n} chats`);
  return (
    <Group title="Deleted chats" note="A deleted chat is gone from Gemini at once. Here it stays for 30 days with its messages, images and files. One you restore goes on in a new Gemini conversation.">
      <div ref={box} tabIndex={-1} aria-label="Deleted chats" role="group" className="divide-y divide-line outline-none">
        {!entries && <p className="px-4 py-3.5 text-sm text-muted">Reading…</p>}
        {entries && !entries.length && <p className="px-4 py-3.5 text-sm text-muted">Nothing here. A chat you delete can be brought back from here for 30 days.</p>}
        {shown.map(e => {
          const chat = back[e.id], title = e.title || 'Untitled chat';
          const where = chat ? (chat.project === PLAIN ? 'Chats' : projects.find(p => p.id === chat.project)?.name ?? 'its project') : null;
          return (
            <div key={e.id} data-bin-row={e.id} className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-2.5">
              <div className="min-w-0 flex-[1_1_260px]">
                <p className={cx('truncate text-sm', chat ? 'text-muted' : 'text-text')}>{title}</p>
                {asks === e.id
                  ? <p className="mt-0.5 text-xs text-bad">Delete for good? It cannot be brought back.</p>
                  : chat ? <p className="mt-0.5 flex items-center gap-1.5 text-xs text-text-2"><Check size={12} className="shrink-0 text-ok" aria-hidden="true" />Back in {where}</p>
                  : <p className="mt-0.5 text-xs text-muted">{e.subagent ? 'Subagent in ' : ''}{e.project ?? 'Chats'}, {binWhen(e, now)}, {fileSize(e.bytes)}{e.subagents > 0 && ` with ${e.subagents === 1 ? '1 subagent' : `${e.subagents} subagents`}`}</p>}
              </div>
              <div className="flex shrink-0 gap-1.5">
                {chat ? <Button className={SMALL} data-open-chat={chat.id} onClick={() => void jumpToChat(chat)}>Open<span className="sr-only"> {title}</span></Button>
                  : asks === e.id ? <>
                    <Button variant="ghost" className={SMALL} onClick={() => { setAsks(null); keepFocus(box.current, () => box.current?.querySelector<HTMLElement>(`[data-bin-row="${e.id}"] button`)); }}>Cancel</Button>
                    <Button key="sure" className={cx(SMALL, 'text-bad')} autoFocus disabled={busy} onClick={() => void remove([e.id])}>Delete for good</Button>
                  </> : <>
                    <Button className={SMALL} disabled={busy} onClick={() => void restore(e)}><RotateCcw size={12} aria-hidden="true" />Restore<span className="sr-only"> {title}</span></Button>
                    <Button variant="ghost" className={SMALL} disabled={busy} onClick={() => setAsks(e.id)}>Delete now<span className="sr-only"> {title}</span></Button>
                  </>}
              </div>
            </div>
          );
        })}
        {(more > 0 || left.length > 0) && (
          <div className="flex flex-wrap items-center gap-2 px-4 py-2.5">
            {more > 0 && <Button variant="ghost" className={SMALL} onClick={() => setAll(true)}>Show all {entries!.length}</Button>}
            {asks === 'all' && <p className="min-w-0 flex-1 text-right text-xs text-bad">Delete {many(left.length)} for good? {left.length === 1 ? 'It' : 'They'} cannot be brought back.</p>}
            <div className="ml-auto flex gap-1.5">
              {asks === 'all' ? <>
                <Button variant="ghost" className={SMALL} onClick={() => { setAsks(null); keepFocus(box.current, () => box.current?.querySelector<HTMLElement>('[data-empty-bin]')); }}>Cancel</Button>
                <Button key="sure" className={cx(SMALL, 'text-bad')} autoFocus disabled={busy} onClick={() => void remove(left.map(e => e.id))}>Delete for good</Button>
              </> : left.length > 0 && <Button variant="ghost" className={SMALL} data-empty-bin disabled={busy} onClick={() => setAsks('all')}>Empty bin…</Button>}
            </div>
          </div>
        )}
      </div>
    </Group>
  );
}
