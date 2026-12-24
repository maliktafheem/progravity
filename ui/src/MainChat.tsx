// A project's main chat: its row at the top of the project in the sidebar, and the project's goal above the conversation.
import { useRef, useState } from 'react';
import { Flag, House, Pencil } from 'lucide-react';
import type { Project } from './tauri';
import { openMain, saveProjectGoal, useApp } from './store';
import { IconButton, Tip, cx } from './ui';

/** Longer goals are refused by the core too (main_chat.rs). */
const MAX_GOAL = 300;

/** The project whose main chat is open. */
export const useMainProject = () => useApp(s => (s.chat ? s.projects.find(p => p.main_chat === s.chat && s.chats.some(c => c.id === s.chat && c.project === p.id)) : undefined));

/** The row of a project that has no main chat yet: a click makes one. */
export function StartMain({ p }: { p: Project }) {
  return (
    <li>
      <button type="button" data-main-row={p.id} onClick={() => void openMain(p.id)}
        className="flex h-8 w-full items-center gap-2 rounded-[7px] px-2 text-left text-sm text-text-2 transition-colors hover:bg-fill hover:text-text">
        <House size={14} className="shrink-0" aria-hidden="true" />Main chat
      </button>
    </li>
  );
}

/** What the project is for, in one line. Gemini knows it in the main chat. */
export function ProjectGoal({ centered }: { centered?: boolean }) {
  const p = useMainProject();
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState('');
  const open = useRef<HTMLButtonElement>(null);
  const busy = useRef(false);
  if (!p) return null;
  const edit = () => { busy.current = false; setError(''); setText(p.goal ?? ''); };
  // Taking the field away blurs it, which must not save what Escape dropped.
  const close = () => { busy.current = true; setText(null); requestAnimationFrame(() => open.current?.focus()); };
  const save = async () => {
    if (busy.current || text == null) return;
    if (text.trim() === (p.goal ?? '')) return close();
    busy.current = true;
    const failed = await saveProjectGoal(p.id, text);
    busy.current = false;
    if (failed) setError(failed); else close();
  };
  return (
    <div data-project-goal className={cx('text-sm', centered ? 'mt-3 flex w-full max-w-[520px] flex-col' : 'shrink-0 border-b border-line px-6 py-1.5 max-[559px]:px-4')}>
      <div className={cx('flex w-full items-center gap-2', !centered && 'mx-auto max-w-[744px]')}>
        <Flag size={14} className="shrink-0 text-muted" aria-hidden="true" />
        {text != null ? (
          <input aria-label="Goal of this project" autoFocus value={text} maxLength={MAX_GOAL} placeholder="Such as: get the shop ready for launch"
              onChange={e => setText(e.target.value)} onBlur={() => void save()}
              onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); void save(); } else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } }}
              className="h-7 min-w-0 flex-1 rounded-md border border-line-2 bg-surface px-2 text-text outline-none focus:border-accent/55" />
        ) : p.goal ? (
          <>
            <span className="shrink-0 text-muted">Project goal</span>
            <Tip label={p.goal}><span className="min-w-0 truncate font-medium text-text">{p.goal}</span></Tip>
            <IconButton ref={open} label="Change the goal" className="size-7" onClick={edit}><Pencil size={14} /></IconButton>
          </>
        ) : (
          <button ref={open} type="button" onClick={edit} className="btn-text text-accent hover:underline">Set a goal for {p.name}</button>
        )}
      </div>
      {error && <p role="alert" className="mt-1 text-xs text-bad">{error}</p>}
    </div>
  );
}
