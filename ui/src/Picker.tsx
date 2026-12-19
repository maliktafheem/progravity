// The composer's picker: `@` finds a project file to mention (Gemini gets its path and reads it
// itself), `/` at the start lists saved commands. Arrow keys move, Enter or Tab picks, Escape closes.
import { useEffect, useState, type KeyboardEvent, type RefObject } from 'react';
import { FileText, SquareSlash } from 'lucide-react';
import { applyPick, pickerAt, type PickAt } from './logic';
import { addMention, findFiles, loadPrompts, setDraft, useApp } from './store';
import type { PromptInfo } from './tauri';
import { cx } from './ui';

interface Item { value: string; label: string; hint?: string; extra?: string }
const COMPACT: PromptInfo = { name: 'compact', description: 'Start a fresh Gemini conversation with a summary of this chat', 'argument-hint': 'notes', scope: 'builtin' };
const REWIND: PromptInfo = { name: 'rewind', description: 'Rewind code checkpoints and conversation history to an earlier turn', scope: 'builtin' };
const GOAL: PromptInfo = { name: 'goal', description: 'Run a multi-turn objective with turn budget & verification', 'argument-hint': 'objective', scope: 'builtin' };
const IMAGINE: PromptInfo = { name: 'imagine', description: 'Generate an image with Gemini (shows quota before confirming)', 'argument-hint': 'prompt', scope: 'builtin' };
const MUSIC: PromptInfo = { name: 'music', description: 'Generate music with Gemini (shows quota before confirming)', 'argument-hint': 'prompt', scope: 'builtin' };
const VIDEO: PromptInfo = { name: 'video', description: 'Generate a video with Gemini (shows quota before confirming)', 'argument-hint': 'prompt', scope: 'builtin' };
const RESEARCH: PromptInfo = { name: 'deepresearch', description: 'Research a question in depth with Gemini Deep Research; the report is saved in the project (shows quota before confirming)', 'argument-hint': 'question', scope: 'builtin' };

export function usePicker(box: RefObject<HTMLTextAreaElement | null>, draft: string) {
  const [at, setAt] = useState<PickAt | null>(null);
  const [items, setItems] = useState<Item[]>([]);
  const [active, setActive] = useState(0);
  // Escape closes the picker until the text changes.
  const [closedAt, setClosedAt] = useState<string | null>(null);
  const prompts = useApp(s => s.prompts);
  const sync = () => {
    const el = box.current;
    if (el) setAt(pickerAt(el.value, el.selectionStart ?? el.value.length));
  };
  useEffect(sync, [draft]);
  const kind = at?.kind, query = at?.query;
  useEffect(() => {
    if (kind === 'cmd') {
      if (!prompts) { void loadPrompts(); return; }
      const q = query ?? '';
      // /compact, /rewind, /goal, /imagine, /video, /music and /deepresearch are app-owned commands, not saved prompts.
      const builtins = useApp.getState().chat ? [COMPACT, REWIND, GOAL, IMAGINE, VIDEO, MUSIC, RESEARCH] : [GOAL, IMAGINE, VIDEO, MUSIC, RESEARCH];
      const all = [...builtins, ...prompts];
      const hits = all.filter(p => p.name.includes(q)).sort((a, b) => Number(!b.name.startsWith(q)) - Number(!a.name.startsWith(q)));
      setItems(hits.map(p => ({ value: p.name, label: `/${p.name}`, hint: p.description ?? undefined, extra: p['argument-hint'] ?? (p.scope === 'builtin' ? undefined : p.scope) })));
      setActive(0);
      return;
    }
    if (kind !== 'file') { setItems([]); return; }
    let stale = false;
    const t = setTimeout(async () => {
      const paths = await findFiles(query ?? '');
      if (!stale) { setItems(paths.map(p => ({ value: p, label: p }))); setActive(0); }
    }, query ? 90 : 0);
    return () => { stale = true; clearTimeout(t); };
  }, [kind, query, prompts]);
  const open = !!at && items.length > 0 && closedAt !== draft;
  const choose = (i: number) => {
    const it = items[i], el = box.current;
    if (!it || !at || !el) return;
    const r = applyPick(el.value, at, it.value);
    if (at.kind === 'file') addMention(it.value);
    setDraft(r.text);
    setAt(null);
    requestAnimationFrame(() => { el.focus(); el.setSelectionRange(r.caret, r.caret); });
  };
  /** True when the picker used the key. */
  const onKey = (e: KeyboardEvent): boolean => {
    if (!open || e.ctrlKey || e.altKey || e.metaKey) return false;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const n = items.length;
      setActive(a => (a + (e.key === 'ArrowDown' ? 1 : n - 1)) % n);
      return true;
    }
    if ((e.key === 'Enter' && !e.shiftKey) || (e.key === 'Tab' && !e.shiftKey)) { choose(active); return true; }
    if (e.key === 'Escape') { setClosedAt(draft); return true; }
    return false;
  };
  return { open, items, active, kind, setActive, choose, onKey, sync };
}

export function PickerList({ p }: { p: ReturnType<typeof usePicker> }) {
  if (!p.open) return null;
  const Icon = p.kind === 'cmd' ? SquareSlash : FileText;
  return (
    <div className="pop absolute right-0 bottom-full left-0 z-30 mb-2 overflow-hidden py-1.5">
      <p className="px-3.5 pb-1 text-xs text-muted">{p.kind === 'cmd' ? 'Commands' : 'Mention a file: Gemini gets its path and reads it'}</p>
      <ul role="listbox" aria-label={p.kind === 'cmd' ? 'Commands' : 'Files'} className="max-h-[280px] overflow-y-auto">
        {p.items.map((it, i) => (
          <li key={it.value} role="option" aria-selected={i === p.active}>
            <button type="button" tabIndex={-1} onMouseDown={e => e.preventDefault()} onMouseEnter={() => p.setActive(i)} onClick={() => p.choose(i)}
              className={cx('flex w-full items-center gap-2.5 px-3.5 py-1.5 text-left text-sm', i === p.active && 'bg-raised')}>
              <Icon size={14} className="shrink-0 text-muted" />
              <span className={cx('min-w-0 truncate', p.kind === 'file' ? 'text-left font-mono text-[12.5px]' : 'font-medium')} dir={p.kind === 'file' ? 'rtl' : undefined}>
                {p.kind === 'file' ? <bdi>{it.label}</bdi> : it.label}
              </span>
              {it.hint && <span className="min-w-0 truncate text-xs text-muted">{it.hint}</span>}
              {it.extra && <span className="ml-auto shrink-0 text-xs text-muted">{it.extra}</span>}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
