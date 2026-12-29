// The message box that a shortcut opens over any program (ask.rs), in a small window of its own that goes when it is
// closed. What is written here starts a new chat, as the message box of the app would. Nothing else of the app loads.
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Tooltip } from '@base-ui/react/tooltip';
import { ArrowUp, Check, ChevronDown, Folder, MessageSquareText } from 'lucide-react';
import { bridge } from './tauri';
import { enterSends, isNewChatPerm, PERM_ICON, PERMS, permTone, PLAIN, type ModeChoice, type NewChatPerm } from './logic';
import { prefs } from './theme';
import { Button, cx, IconButton, Mark, Tip } from './primitives';

const DRAFT = 'progravity.askDraft', PROJECT = 'progravity.askProject';

/** The mode a new chat starts in, as the app has it (store.ts `startPerm`). */
function perm(): NewChatPerm {
  const [chosen, last] = [prefs.get<unknown>('progravity.newChatMode', 'last'), prefs.get<unknown>('progravity.perm', null)];
  return isNewChatPerm(chosen) ? chosen : isNewChatPerm(last) ? last : 'ask';
}

export function Ask() {
  const root = useRef<HTMLDivElement>(null), box = useRef<HTMLTextAreaElement>(null), list = useRef<HTMLUListElement>(null);
  const [text, setText] = useState(() => prefs.get<string>(DRAFT, ''));
  const [projects, setProjects] = useState<{ id: string; name: string }[]>([]);
  const [project, setProject] = useState(() => prefs.get<string>(PROJECT, prefs.get<string | null>('progravity.project', null) ?? PLAIN));
  const [choosing, setChoosing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [sent, setSent] = useState<{ chat: string; waits: boolean; tells: boolean } | null>(null);
  const [holdClose, setHoldClose] = useState(false);
  const lastHeight = useRef(0);
  const mode = perm(), ModeIcon = PERM_ICON[mode];
  const all = [{ id: PLAIN, name: 'No project' }, ...projects];
  const here = all.find(p => p.id === project) ?? all[0];
  const close = () => { void bridge.invoke('ask_close').catch(() => {}); };

  useEffect(() => { bridge.invoke('ask_state').then(s => setProjects(s.projects), e => setError(String(e))); }, []);
  useEffect(() => { box.current?.focus(); box.current?.setSelectionRange(text.length, text.length); /* once */ }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => { prefs.set(DRAFT, text); }, [text]);
  // The box grows with its text up to ten lines, and the window with the box (only when height changes).
  useLayoutEffect(() => {
    const el = box.current;
    if (el) { el.style.height = 'auto'; el.style.height = `${Math.min(el.scrollHeight, 220)}px`; }
    const h = root.current?.offsetHeight;
    if (h && h !== lastHeight.current) {
      lastHeight.current = h;
      bridge.invoke('ask_resize', { height: h }).catch(() => {});
    }
  });
  useEffect(() => { if (choosing) (list.current?.querySelector<HTMLElement>('[aria-selected="true"]') ?? list.current?.querySelector('button'))?.focus(); }, [choosing]);
  // Sent: the box has done its work; pause auto-close while hovered or focused.
  useEffect(() => {
    if (!sent || holdClose) return;
    const t = setTimeout(close, 3500);
    return () => clearTimeout(t);
  }, [sent, holdClose]);

  const send = async (open: boolean) => {
    if (!text.trim() || busy) return;
    setBusy(true); setError('');
    const choice = prefs.get<ModeChoice>('progravity.mode', {});
    try {
      const went = await bridge.invoke('ask_send', { project: here.id, text, mode: choice.mode ?? null, level: choice.level ?? null, permission: mode });
      prefs.set(PROJECT, here.id); prefs.set(DRAFT, '');
      if (open) await bridge.invoke('ask_open', { chat: went.chat });
      else { setText(''); setSent(went); }
    } catch (e) { setError(String(e)); }
    setBusy(false);
  };
  const pick = (id: string) => { setProject(id); setChoosing(false); box.current?.focus(); };

  return (
    <Tooltip.Provider delay={400}>
    <div ref={root} role="dialog" aria-label="Ask Gemini" className="bg-pop outline-none"
      onMouseEnter={() => { if (sent) setHoldClose(true); }}
      onMouseLeave={() => setHoldClose(false)}
      onFocus={() => { if (sent) setHoldClose(true); }}
      onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setHoldClose(false); }}
      onKeyDown={e => {
        if (e.key !== 'Escape' || e.nativeEvent.isComposing) return;
        e.preventDefault();
        if (choosing) { setChoosing(false); box.current?.focus(); } else close();
      }}>
      {sent ? (
        <div className="flex h-14 items-center gap-3 px-4 text-sm" role="status">
          <Check size={16} className="shrink-0 text-ok" aria-hidden="true" />
          <span className="min-w-0 flex-1">{sent.waits ? 'Sent. It starts when the work that runs now is done.' : sent.tells ? 'Sent. A notification tells you when Gemini is done.' : 'Sent. The answer comes in the app.'}</span>
          <Button className="btn-sm" autoFocus onClick={() => void bridge.invoke('ask_open', { chat: sent.chat }).catch(() => {})}>Open chat</Button>
        </div>
      ) : (
        <>
          <div data-tauri-drag-region className="flex items-start gap-3 px-4 pt-3.5">
            <span className="pointer-events-none mt-[3px] shrink-0"><Mark size={18} /></span>
            <textarea ref={box} id="prompt" rows={1} value={text} aria-label="Message Gemini" placeholder="Ask Gemini" disabled={busy}
              onChange={e => { setText(e.target.value); setError(''); }}
              onKeyDown={e => {
                if (e.nativeEvent.isComposing || e.key !== 'Enter') return;
                if (e.altKey) { e.preventDefault(); void send(true); return; }
                if (enterSends({ ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, alt: e.altKey }, prefs.get<boolean>('progravity.enterSends', true) !== false)) { e.preventDefault(); void send(false); }
              }}
              className="min-w-0 flex-1 resize-none bg-transparent text-base leading-6 outline-none placeholder:text-muted" />
          </div>
          {error && <p role="alert" className="px-4 pt-2 text-sm text-bad">{error}</p>}
          <div className="flex h-12 items-center gap-1 px-2.5">
            <button type="button" aria-haspopup="listbox" aria-expanded={choosing} aria-label={`Project: ${here.name}`} onClick={() => setChoosing(c => !c)}
              className="btn btn-ghost btn-sm min-w-0 max-w-[260px]">
              {here.id === PLAIN ? <MessageSquareText size={14} className="shrink-0" /> : <Folder size={14} className="shrink-0" />}
              <span className="truncate">{here.name}</span><ChevronDown size={12} className="shrink-0 text-muted" />
            </button>
            <Tip label="The mode new chats start in. Settings, General changes it."><span className="flex items-center gap-1.5 px-2 text-sm text-muted"><ModeIcon size={14} className={permTone(mode)} />{PERMS[mode].label}</span></Tip>
            <span className="ml-auto pr-1 text-xs text-muted">Alt+Enter opens the chat too</span>
            <IconButton label="Send" disabled={busy || !text.trim()} onClick={() => void send(false)} className="size-8 rounded-full! bg-text! text-panel! disabled:bg-fill! disabled:text-muted!"><ArrowUp size={16} /></IconButton>
          </div>
          {choosing && (
            <ul ref={list} role="listbox" aria-label="Project" className="max-h-56 overflow-y-auto border-t border-line p-1.5"
              onKeyDown={e => {
                if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return;
                e.preventDefault();
                const items = [...(list.current?.querySelectorAll('button') ?? [])], at = items.indexOf(document.activeElement as HTMLButtonElement);
                items[e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : (at + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length]?.focus();
              }}>
              {all.map(p => (
                <li key={p.id} role="presentation">
                  <button type="button" role="option" aria-selected={p.id === here.id} onClick={() => pick(p.id)}
                    className={cx('flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-sm outline-none hover:bg-nav focus-visible:bg-nav', p.id === here.id && 'font-medium')}>
                    {p.id === PLAIN ? <MessageSquareText size={14} className="shrink-0 text-muted" /> : <Folder size={14} className="shrink-0 text-muted" />}
                    <span className="min-w-0 flex-1 truncate">{p.name}</span>{p.id === here.id && <Check size={14} className="shrink-0" />}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </div>
    </Tooltip.Provider>
  );
}
