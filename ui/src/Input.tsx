// What Gemini waits for from the user (a question, a plan to approve) and the messages waiting for
// Gemini (queued and steering). Never folded away; Gemini holds its card for as long as it takes.
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { flushSync } from 'react-dom';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { ArrowDown, ArrowUp, Check, Clock, ChevronDown, ChevronRight, Copy, CornerDownRight, FileText, Image as ImageIcon, Layers, MessageSquareText, Pencil, Play, RotateCcw, Send, Square, X } from 'lucide-react';
import type { InputRequest, Perm, PlanEdit, Queued, Question, QuestionAnswer, StepRequest, ToolEvent } from './tauri';
import { afterLimit, appendDraft, hasUsage, waitText, joinable, PERM_ICON, PERMS, planSteps, queueMove, clock, researchPlan, showUnseen, typesText, type QueueKey, type ResearchStep } from './logic';
import { answerQuestion, copyText, decideAgents, decidePlan, decideStep, dismissRequest, editQueued, joinQueued, keep, keepQueuedEdit, moveQueued, openFile, researchCancel, researchChange, researchStart, resumeQueue, setDraft, steerQueued, takeMedia, useApp } from './store';
import { PauseAction, usePause } from './QueuePause';
import { BarRow, Button, cx, focusLost, IconButton, keepFocus, onTabKeys, StatusMark, Tip, useKept } from './ui';

/** `code` spans of a plan step, the rest as text. */
export function StepText({ text }: { text: string }) {
  return text.split(/(`[^`]+`)/).map((part, i) =>
    part.length > 2 && part.startsWith('`') && part.endsWith('`') ? <code key={i} className="rounded bg-fill px-1 py-px font-mono text-[12.5px]">{part.slice(1, -1)}</code> : <span key={i}>{part}</span>);
}

/** Adds `text` to the end of the message box's draft and puts the caret after it. */
export function toComposer(text: string) {
  setDraft(appendDraft(useApp.getState().draft, text));
  const box = document.getElementById('prompt') as HTMLTextAreaElement | null;
  box?.focus();
  requestAnimationFrame(() => box?.setSelectionRange(box.value.length, box.value.length));
}

/** A field that takes focus with its caret after the text, as when the first letter was typed on the card. */
const caretAtEnd = (e: { currentTarget: HTMLInputElement | HTMLTextAreaElement }) => { const n = e.currentTarget.value.length; e.currentTarget.setSelectionRange(n, n); };

/** Typing on a card outside a text field: `start` takes the first letter (and opens the answer field). */
const onType = (start: (key: string) => void) => (e: KeyboardEvent) => {
  const t = e.target as HTMLElement;
  if (t.closest('input[type="text"], input:not([type]), textarea, [role="menu"]') || !typesText(e)) return;
  e.preventDefault();
  start(e.key);
};

/** What Gemini waits for you to answer. `sent`: you did, and Gemini reads it now. */
function Need({ title, extra, children, label, sent, onKeyDown }: { sent?: boolean; title: string; extra?: ReactNode; children: ReactNode; label: string; onKeyDown?: (e: KeyboardEvent) => void }) {
  const card = useRef<HTMLElement>(null);
  // The control in the card that last had focus. When an answer, Skip or a decision disables it or
  // takes it away (the card turns to "Answer sent"), focus goes to the message box, not to nowhere.
  const held = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const h = held.current;
    if (h && (!h.isConnected || (h as HTMLButtonElement).disabled) && focusLost(document.activeElement)) {
      held.current = null;
      document.getElementById('prompt')?.focus();
    }
  });
  // Answered elsewhere, or the turn ended: the card goes, and focus in it goes to the message box.
  useLayoutEffect(() => {
    const el = card.current;
    return () => { if (el?.contains(document.activeElement)) document.getElementById('prompt')?.focus(); };
  }, []);
  return (
    <section ref={card} data-ask aria-label={label} onKeyDown={onKeyDown}
      onFocus={e => { held.current = e.target; }}
      onBlur={e => { if (e.relatedTarget && !card.current?.contains(e.relatedTarget)) held.current = null; }}
      className={cx('my-4 flex flex-col gap-3 rounded-[14px] border px-5 py-4 text-sm', sent ? 'border-line-2' : 'ask')}>
      <div className="flex min-h-6 flex-wrap items-center gap-x-3 gap-y-1.5">
        {sent && <StatusMark status="ok" />}
        <h3 className={sent ? 'text-sm font-semibold' : 'font-display text-md font-semibold tracking-[-0.01em]'}>{title}</h3>
        {extra && <span className="ml-auto">{extra}</span>}
      </div>
      {children}
    </section>
  );
}

const WAITS = 'Gemini waits until you answer';

interface Draft { options: number[]; other: string; otherOn: boolean }
const ready = (d: Draft) => d.options.length > 0 || (d.otherOn && !!d.other.trim());

function QuestionBody({ q, d, onChange, name, focusOther }: { q: Question; d: Draft; onChange: (d: Draft) => void; name: string; focusOther: boolean }) {
  const multi = !!q.multiSelect;
  const toggle = (i: number) => onChange(multi
    ? { ...d, options: d.options.includes(i) ? d.options.filter(x => x !== i) : [...d.options, i].sort((a, b) => a - b) }
    : { ...d, options: [i], otherOn: false });
  const row = 'flex cursor-pointer items-start gap-3 rounded-[10px] border border-line-2 bg-panel px-3.5 py-2.5 hover:bg-raised has-checked:border-accent has-checked:bg-raised';
  const box = 'mt-[3px]';
  return (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-2.5 text-base text-text">{q.question}</legend>
      {q.options.map((o, i) => (
        <label key={i} className={row}>
          <input type={multi ? 'checkbox' : 'radio'} name={name} className={box} checked={d.options.includes(i)} onChange={() => toggle(i)} />
          <span className="min-w-0">
            <span className="font-semibold">{o.label}</span>
            {o.description && <span className="mt-0.5 block text-text-2">{o.description}</span>}
          </span>
        </label>
      ))}
      <label className={row}>
        <input type={multi ? 'checkbox' : 'radio'} name={name} className={box} checked={d.otherOn} aria-label="Something else"
          onChange={() => onChange(multi ? { ...d, otherOn: !d.otherOn } : { ...d, options: [], otherOn: true })} />
        <span className="min-w-0 flex-1 text-sm">
          {d.otherOn ? (
            <input autoFocus={focusOther} data-other name={`${name}-other`} value={d.other} onChange={e => onChange({ ...d, other: e.target.value })} maxLength={2000} placeholder="Type your own answer"
              onFocus={caretAtEnd}
              onKeyDown={e => {
                if (e.key !== 'Escape' || !d.other.trim()) return;
                e.preventDefault(); e.stopPropagation();
                toComposer(d.other);
                onChange({ ...d, other: '', otherOn: false });
              }}
              aria-label="Your own answer" aria-description="Esc moves what you typed to the message box" className="-my-1 h-7 w-full rounded-md border border-line-2 bg-surface px-2 text-sm outline-none focus:border-accent" />
          ) : <span className="text-text-2">Something else</span>}
        </span>
      </label>
    </fieldset>
  );
}

/** The answer being written to the open chat's request: kept until the core says the request is gone. */
function useAnswer<T extends object>(id: string, empty: T): [T, (change: (now: T) => Partial<T>) => void] {
  const chat = useApp(s => s.chat);
  const [mine, setMine] = useKept<T & { id: string }>(`ask:${chat}`, { ...empty, id });
  const own = (now: T & { id: string }) => (now.id === id ? now : { ...empty, id });
  return [own(mine), change => setMine(now => ({ ...own(now), ...change(own(now)) }))];
}

function QuestionCard({ req }: { req: Extract<InputRequest, { kind: 'question' }> }) {
  const [{ drafts, at }, change] = useAnswer(req.id, { drafts: req.questions.map((): Draft => ({ options: [], other: '', otherOn: false })), at: 0 });
  // The answer field takes focus once the user works in this card, not when the card comes back with it open.
  const touched = useRef(false);
  const setDrafts = (next: (ds: Draft[]) => Draft[]) => { touched.current = true; change(now => ({ drafts: next(now.drafts) })); };
  const setAt = (i: number) => { touched.current = true; change(() => ({ at: i })); };
  const [busy, setBusy] = useState(false);
  const body = useRef<HTMLDivElement>(null);
  const staged = req.staged != null;
  const last = at === req.questions.length - 1;
  // Next shows the next question and puts focus on its first choice (Next itself may now be disabled).
  const next = () => { flushSync(() => setAt(at + 1)); body.current?.querySelector<HTMLElement>('input')?.focus(); };
  const submit = async () => {
    setBusy(true);
    const answers: QuestionAnswer[] = drafts.map(d => ({ options: d.options, ...(d.otherOn && d.other.trim() ? { other: d.other.trim() } : {}) }));
    // The core can reopen this same request if Gemini rejects the staged decision.
    try { await answerQuestion(req.id, answers); } finally { setBusy(false); }
  };
  const nav = req.questions.length > 1 && (
    <span className="flex flex-wrap gap-1.5" role="tablist" aria-label="Questions" onKeyDown={e => onTabKeys(e, at, req.questions.length, setAt)}>
      {req.questions.map((q, i) => (
        <button key={i} type="button" role="tab" aria-selected={i === at} tabIndex={i === at ? 0 : -1} onClick={() => setAt(i)}
          className={cx('flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-sm', i === at ? 'bg-nav font-semibold text-text' : 'text-text-2 hover:bg-fill hover:text-text')}>
          {q.header}{ready(drafts[i]) && <Check size={13} className="text-ok" aria-label="answered" />}
        </button>
      ))}
    </span>
  );
  if (staged) {
    return <Need sent label="Your answer" title="Answer sent"><p className="text-text-2">Gemini is receiving your answer.</p></Need>;
  }
  return (
    <Need label="Gemini asks" title={req.questions.length > 1 ? 'Gemini asks' : req.questions[0].header || 'Gemini asks'} extra={nav}
      onKeyDown={onType(key => {
        // Typing on an option is the user's own answer ("Other"); a single choice gives up its picked option.
        const d = drafts[at];
        const multi = !!req.questions[at].multiSelect;
        setDrafts(ds => ds.map((x, i) => (i === at ? { options: multi ? d.options : [], other: d.other + key, otherOn: true } : x)));
        // Already open: its field takes focus (a newly opened one focuses itself).
        if (d.otherOn) requestAnimationFrame(() => document.querySelector<HTMLInputElement>(`[data-ask] input[data-other][name="${req.id}-${at}-other"]`)?.focus());
      })}>
      <div ref={body}>
        <QuestionBody key={at} q={req.questions[at]} d={drafts[at]} name={`${req.id}-${at}`} focusOther={touched.current}
          onChange={d => setDrafts(ds => ds.map((x, i) => (i === at ? d : x)))} />
      </div>
      <div className="flex flex-wrap items-center gap-2 pt-0.5">
        {last ? (
          <Button variant="you" disabled={busy || !drafts.every(ready)} onClick={() => void submit()}><Send size={13} />Send answer</Button>
        ) : (
          <Button variant="you" disabled={!ready(drafts[at])} onClick={next}>Next</Button>
        )}
        <Button variant="ghost" disabled={busy} onClick={() => void dismissRequest(req.id)}>Skip</Button>
        <span className="ml-auto text-sm text-muted">{req.away_at ? `At ${clock(req.away_at)} the recommended choice counts` : WAITS}</span>
      </div>
    </Need>
  );
}

function PlanCard({ req }: { req: Extract<InputRequest, { kind: 'plan' }> }) {
  const [sending, setBusy] = useState(false);
  const [editor, setEditor] = useState<number | null>(null);
  const busy = sending || editor !== null;
  const [{ keep, feedback, editing, edits = {} }, change] = useAnswer<{ keep: boolean; feedback: string; editing?: boolean; edits?: Record<number, Partial<PlanEdit>> }>(req.id, { keep: false, feedback: '' });
  // As on a question: focus and the view follow what the user opens here, not a card that comes back.
  const touched = useRef(false);
  const setKeep = (on: boolean) => { touched.current = true; change(() => ({ keep: on })); };
  const setFeedback = (next: (now: string) => string) => change(now => ({ feedback: next(now.feedback) }));
  // The feedback box opens under the steps: bring it and its buttons into view, as the deny reason does (live 2026-12-14).
  const keepForm = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (keep && touched.current) keepForm.current?.scrollIntoView({ block: 'nearest' }); }, [keep]);
  const steps = planSteps(req.plan);
  const edited = steps.map((text, i): PlanEdit => ({ text, ...edits[i] }));
  const changed = edited.some((s, i) => s.out || !!s.note?.trim() || s.text.trim() !== steps[i].trim());
  const left = edited.filter(s => !s.out).length;
  const edit = (i: number, to: Partial<PlanEdit> | null) => change(now => { const { [i]: before, ...rest } = now.edits ?? {}; return { edits: to ? { ...rest, [i]: { ...before, ...to } } : rest }; });
  // A way to approve chosen in the menu: focus goes to the message box, not back to the menu's
  // button, which is disabled until the card turns to "Decision sent".
  const chosen = useRef(false);
  const decide = async (permission: Exclude<Perm, 'plan'> | null) => {
    setBusy(true);
    try { await decidePlan(req.id, permission, permission ? null : feedback.trim() || null, changed ? edited.map(s => ({ ...s, text: s.text.trim() })) : undefined); } finally { setBusy(false); }
  };
  if (req.staged != null) {
    return <Need sent label="Plan decision" title="Decision sent"><p className="text-text-2">Gemini is receiving your decision.</p></Need>;
  }
  return (
    <Need label="Plan ready for approval" title="Plan ready for approval"
      onKeyDown={keep || busy ? undefined : onType(key => { setFeedback(f => f + key); setKeep(true); })}>
      <ol className="flex list-decimal flex-col gap-1.5 pl-6 text-base marker:text-muted">
        {edited.map((s, i) => <PlanStepRow key={i} n={i + 1} step={s} original={steps[i]} editing={!!editing && editor === null} onWriting={open => setEditor(open ? i : null)} last={left === 1 && !s.out} onEdit={to => edit(i, to)} />)}
      </ol>
      {keep ? (
        <div ref={keepForm} className="flex flex-col gap-2">
          <label htmlFor={`fb-${req.id}`} className="font-medium">What should change?</label>
          <textarea id={`fb-${req.id}`} autoFocus={touched.current} rows={3} maxLength={4000} value={feedback} onChange={e => { const text = e.target.value; setFeedback(() => text); }} onFocus={caretAtEnd}
            aria-description="Esc moves what you typed to the message box"
            onKeyDown={e => {
              if (e.key !== 'Escape') return;
              e.preventDefault(); e.stopPropagation();
              if (feedback.trim()) toComposer(feedback);
              setFeedback(() => ''); setKeep(false);
            }}
            className="resize-y rounded-lg border border-line-2 bg-surface px-2.5 py-1.5 text-sm outline-none focus:border-accent" />
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="you" disabled={busy} onClick={() => void decide(null)}>Send, and keep planning</Button>
            <Button variant="ghost" disabled={busy} onClick={() => setKeep(false)}>Back</Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          <span className="inline-flex">
            <Button variant="you" disabled={busy} className="rounded-r-none" onClick={() => void decide('ask')}>Approve {changed ? 'with your changes, in Ask first' : 'and continue in Ask first'}</Button>
            <Menu.Root>
              <Menu.Trigger disabled={busy} aria-label="Other ways to approve"
                className="inline-flex h-8 items-center rounded-r-lg border-l border-white/25 bg-you px-1.5 text-white hover:bg-[color-mix(in_srgb,var(--you)_88%,#000)] disabled:opacity-45">
                <ChevronDown size={14} />
              </Menu.Trigger>
              <Menu.Portal>
                <Menu.Positioner side="bottom" align="end" alignOffset={-120} sideOffset={6} className="z-50 outline-none">
                  <Menu.Popup className="pop w-[360px] max-w-[calc(100vw-16px)] py-1.5" finalFocus={() => (chosen.current ? document.getElementById('prompt') : true)}>
                    {(['accept_edits', 'auto', 'full_access'] as const).map(p => {
                      const I = PERM_ICON[p];
                      return (
                        <Menu.Item key={p} className="menu-item items-start" style={{ gridTemplateColumns: '22px 1fr' }} onClick={() => { chosen.current = true; void decide(p); }}>
                          <I size={14} className={cx('mt-0.5', p === 'full_access' ? 'text-bad' : 'text-text-2')} />
                          <span className="text-sm">Approve and continue in {PERMS[p].label}<span className="mt-0.5 block text-xs text-muted">{PERMS[p].text}</span></span>
                        </Menu.Item>
                      );
                    })}
                  </Menu.Popup>
                </Menu.Positioner>
              </Menu.Portal>
            </Menu.Root>
          </span>
          <Button disabled={busy} onClick={() => setKeep(true)}>Ask for changes</Button>
          <Button variant="ghost" disabled={busy} aria-pressed={!!editing} onClick={() => change(now => ({ editing: !now.editing }))}>{editing ? 'Done' : 'Edit steps'}</Button>
          <span className="ml-auto text-sm text-muted">Gemini waits until you decide</span>
        </div>
      )}
    </Need>
  );
}

/** One step of a plan. The user can change its words, cross it out or add a note, and approve the plan like that. */
function PlanStepRow({ n, step, original, editing, last, onEdit, onWriting }: { onWriting: (open: boolean) => void; n: number; step: PlanEdit; original: string; editing: boolean; last: boolean; onEdit: (to: Partial<PlanEdit> | null) => void }) {
  const [writing, setWriting] = useState<'text' | 'note' | null>(null);
  const [typed, setTyped] = useState('');
  const row = useRef<HTMLLIElement>(null);
  const start = (what: 'text' | 'note') => { setTyped(what === 'text' ? step.text : step.note ?? ''); setWriting(what); onWriting(true); };
  const back = () => { const what = writing; setWriting(null); onWriting(false); requestAnimationFrame(() => row.current?.querySelector<HTMLElement>(`[data-edit="${what}"]`)?.focus()); };
  const save = () => {
    // A step without words is no step: it stays as it was.
    if (writing === 'text') { if (typed.trim()) onEdit({ text: typed }); } else onEdit({ note: typed.trim() || undefined });
    back();
  };
  const field = (label: string, hint?: string) => (
    <span className="mt-1 mb-1.5 flex flex-col gap-2">
      <textarea autoFocus aria-label={label} placeholder={hint} rows={Math.min(6, Math.max(2, typed.split('\n').length))} maxLength={4000} value={typed} onChange={e => setTyped(e.target.value)} onFocus={caretAtEnd}
        onKeyDown={e => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); back(); }
          if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); save(); }
        }}
        className="w-full resize-y rounded-lg border border-line-2 bg-surface px-2.5 py-1.5 text-sm outline-none focus:border-accent" />
      <span className="flex gap-2"><Button className="btn-sm" onClick={save}>Save</Button><Button variant="ghost" className="btn-sm" onClick={back}>Cancel</Button></span>
    </span>
  );
  const own = step.text.trim() !== original.trim();
  return (
    <li ref={row} className="pl-1">
      {writing === 'text' ? field(`Step ${n}`) : (
        <span className="flex items-start gap-2">
          <span className={cx('min-w-0 flex-1', step.out && 'text-muted line-through')}><StepText text={step.text} />{own && !step.out && <span className="ml-1.5 text-xs text-muted">changed by you</span>}</span>
          {editing && <span className="-my-0.5 flex shrink-0 items-center">
            {!step.out && <IconButton data-edit="text" label={`Change step ${n}`} className="size-7" onClick={() => start('text')}><Pencil size={13} /></IconButton>}
            {!step.out && <IconButton data-edit="note" label={`Add a note to step ${n}`} className="size-7" onClick={() => start('note')}><MessageSquareText size={13} /></IconButton>}
            {(own || step.note) && !step.out && <IconButton label={`Step ${n} as Gemini wrote it`} className="size-7" onClick={() => onEdit(null)}><RotateCcw size={13} /></IconButton>}
            {!last && <IconButton label={step.out ? `Put step ${n} back` : `Cross out step ${n}`} className="size-7" onClick={() => onEdit({ out: !step.out })}>{step.out ? <RotateCcw size={13} /> : <X size={13} />}</IconButton>}
          </span>}
        </span>
      )}
      {writing === 'note' ? field(`Your note on step ${n}`, 'What Gemini should mind here') : step.note && !step.out && <span className="mb-1 flex items-start gap-1.5 text-sm text-text-2"><MessageSquareText size={12} className="mt-1 shrink-0 text-muted" aria-hidden="true" /><span className="sr-only">Your note: </span>{step.note}</span>}
    </li>
  );
}

/** The subagents Gemini proposes for a big job. The user leaves some out and starts the rest. */
function AgentsCard({ req }: { req: Extract<InputRequest, { kind: 'agents' }> }) {
  const [{ out }, change] = useAnswer(req.id, { out: [] as number[] });
  const [busy, setBusy] = useState(false);
  const atOnce = useApp(s => s.core?.settings.subagents ?? 1);
  const list = req.agents;
  const keep = list.flatMap((_, i) => (out.includes(i) ? [] : [i]));
  const decide = async (keep: number[] | null) => {
    setBusy(true);
    try { await decideAgents(req.id, keep); } finally { setBusy(false); }
  };
  return (
    <Need label="Subagents to start" title={list.length === 1 ? 'Start this subagent?' : `Start these ${list.length} subagents?`}
      onKeyDown={onType(key => toComposer(key))}>
      <ol className="flex flex-col divide-y divide-line rounded-[10px] border border-line-2 bg-panel">
        {list.map((a, i) => {
          const waits = (a.after ?? []).filter(b => keep.includes(b)).map(b => list[b].name);
          const without = (a.after ?? []).filter(b => !keep.includes(b)).map(b => list[b].name);
          const model = [a.model, a.level].filter(Boolean).join(' ');
          const on = keep.includes(i);
          return (
            <li key={i} className="flex items-start gap-3 px-3.5 py-2.5">
              <input id={`${req.id}-${i}`} type="checkbox" checked={on} disabled={busy} onChange={() => change(now => ({ out: on ? [...now.out, i] : now.out.filter(x => x !== i) }))} className="mt-px" />
              <div className="min-w-0 flex-1">
                <p className="flex flex-wrap items-baseline gap-x-2 text-sm">
                  <label htmlFor={`${req.id}-${i}`} className={cx('font-semibold', on ? 'text-text' : 'text-muted line-through')}>{a.name}</label>
                  {on && waits.length > 0 && <span className="text-xs text-muted">after {waits.join(' and ')}</span>}
                  {a.reads_only && <span className="text-xs text-muted">reads only</span>}
                  {on && without.length > 0 && <span className="text-xs text-text-2">without {without.join(' and ')}</span>}
                </p>
                <details className="group mt-0.5 text-text-2">
                  <summary className="flex cursor-pointer list-none items-start gap-1 hover:text-text">
                    <ChevronRight size={12} aria-hidden="true" className="mt-[3px] shrink-0 transition-transform group-open:rotate-90" />
                    <span className="min-w-0 truncate group-open:hidden">{a.brief.split('\n')[0]}</span><span className="hidden group-open:inline">What it is told</span>
                  </summary>
                  <p className="mt-1 max-h-60 overflow-y-auto pl-4 whitespace-pre-wrap break-words text-text-2">{a.brief}</p>
                  {model && <p className="mt-1 pl-4">{model}</p>}
                </details>
              </div>
            </li>
          );
        })}
      </ol>
      <div className="flex flex-wrap items-center gap-2 pt-0.5">
        <Button variant="you" disabled={busy || !keep.length} onClick={() => void decide(keep)}><Play size={13} />{list.length === 1 ? 'Start' : keep.length === list.length ? `Start all ${list.length}` : `Start ${keep.length || ''}`.trim()}</Button>
        <Button variant="ghost" disabled={busy} onClick={() => void decide(null)}>Not now</Button>
        <span className="ml-auto text-sm text-muted">{keep.length > atOnce ? `${atOnce === 1 ? 'One works' : `${atOnce} work`} at a time` : 'Nothing runs before you press Start'}</span>
      </div>
    </Need>
  );
}

/** A step only the user can do: Gemini hands over one exact command; Progravity never runs it. */
export function StepCard({ req }: { req: StepRequest }) {
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const { command, workdir, expected_files: files } = req.step;
  const copy = () => copyText(command).then(ok => { if (ok) { setCopied(true); setTimeout(() => setCopied(false), 1200); } });
  const decide = async (d: 'done' | 'skip') => { setBusy(true); try { await decideStep(req.id, d); } finally { setBusy(false); } };
  if (req.staged != null) {
    return <Need sent label="Your step" title="Answer sent"><p className="text-text-2">Gemini is receiving your answer.</p></Need>;
  }
  return (
    <Need label="A step for you" title="A step for you to do">
      <p className="text-base">Run this yourself, then tell Gemini. Progravity never runs it.</p>
      <div className="overflow-hidden rounded-[10px] border border-line bg-code">
        <div className="flex h-9 items-center justify-between gap-3 border-b border-line pr-1.5 pl-3.5 text-sm text-text-2">
          <Tip label={workdir && workdir !== '.' ? `${req.folder}\\${workdir}` : req.folder}><span className="min-w-0 truncate">in {workdir && workdir !== '.' ? <span className="font-mono">{workdir}</span> : 'the project folder'}</span></Tip>
          <button type="button" onClick={() => void copy()} className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2 hover:bg-fill hover:text-text">
            {copied ? <Check size={13} /> : <Copy size={13} />}{copied ? 'Copied' : 'Copy'}
          </button>
        </div>
        <pre className="overflow-x-auto px-3.5 py-2.5 font-mono text-[12.5px] leading-5 whitespace-pre-wrap break-all">{showUnseen(command)}</pre>
      </div>
      {files.length > 0 && (
        <div className="text-text-2">
          <p>Afterwards these should exist:</p>
          <ul className="mt-1 flex flex-col gap-0.5 font-mono text-[12.5px]">{files.map(f => <li key={f} className="break-all">{f}</li>)}</ul>
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2 pt-0.5">
        <Button variant="you" disabled={busy} onClick={() => void decide('done')}><Check size={13} />Mark as done</Button>
        <Button variant="ghost" disabled={busy} onClick={() => void decide('skip')}>Skip</Button>
        <span className="ml-auto text-sm text-muted">{WAITS}</span>
      </div>
    </Need>
  );
}

/** Gemini's words in a plan step, with its `names` set as code. */
function PlanText({ text }: { text: string }) {
  return <>{text.split(/(`[^`]+`)/).map((p, i) => p.startsWith('`') && p.endsWith('`') && p.length > 2
    ? <code key={i} className="rounded bg-fill px-1 font-mono text-[12.5px]">{p.slice(1, -1)}</code> : p)}</>;
}

/** A research plan's numbered steps, each with its lettered sub-steps under it. */
function PlanList({ steps, className }: { steps: ResearchStep[]; className?: string }) {
  return (
    <ol className={cx('flex list-decimal flex-col pl-5 leading-snug marker:text-muted', className)}>
      {steps.map((s, i) => (
        <li key={i} className="pl-1">
          <PlanText text={s.text} />
          {s.subs.length > 0 && <ol className="mt-0.5 flex list-[lower-alpha] flex-col gap-0.5 pl-5 text-text-2 marker:text-muted">{s.subs.map((x, j) => <li key={j} className="pl-0.5"><PlanText text={x} /></li>)}</ol>}
        </li>
      ))}
    </ol>
  );
}

/** A deep research under the reply that asked for it (research.rs). Its plan waits here for Start,
 *  a change in plain words, or Cancel; then one quiet line follows it to the report. */
export function ResearchCard({ reply, ev }: { reply: string; ev: ToolEvent }) {
  const r = ev.research!;
  const usage = useApp(s => s.usage);
  const key = `research:${r.id}`;
  const [change, setChange] = useKept(key, '');
  const [busy, setBusy] = useState(false);
  const [stopping, setStopping] = useState(false);
  const act = async (f: () => Promise<unknown>) => { setBusy(true); try { await f(); } finally { setBusy(false); } };
  const { title, steps } = researchPlan(r.plan ?? '');
  const waits = r.state === 'plan' || r.state === 'changing';
  useEffect(() => { if (!waits) keep(key); }, [waits, key]);
  if (waits) {
    const changing = r.state === 'changing';
    const used = hasUsage(usage) ? ` Gemini usage now ${usage.current.used}%.` : '';
    const send = () => {
      const text = change.trim();
      if (text) void act(async () => { if (await researchChange(reply, r.id, text)) setChange(''); });
    };
    return (
      <Need label="Research plan" title={changing ? 'Changing the research plan' : 'Research plan'}>
        {title && <p className="-mt-1 text-base font-medium">{title}</p>}
        <PlanList steps={steps} className={cx('gap-1.5 text-base', changing && 'opacity-60')} />
        {!!r.files?.length && <p className="text-text-2">It also reads {r.files.map((f, i) => <span key={f}>{i > 0 && ', '}<span className="font-mono">{f}</span></span>)}.</p>}
        {!!r.changes?.length && <p className="text-text-2">Changed: {r.changes.map(c => `“${c}”`).join(', then ')}</p>}
        {r.question && (
          <details className="group">
            <summary className="flex w-fit cursor-pointer list-none items-center gap-1 text-text-2 hover:text-text"><ChevronRight size={12} aria-hidden="true" className="transition-transform group-open:rotate-90" />What the research was told</summary>
            <p className="mt-1.5 rounded-lg bg-fill px-2.5 py-1.5 leading-relaxed whitespace-pre-wrap text-text-2">{r.question}</p>
          </details>
        )}
        {r.error && <p role="alert" className="text-bad">{r.error}</p>}
        <form className="flex items-center gap-2" onSubmit={e => { e.preventDefault(); send(); }}>
          <label htmlFor={`change-${r.id}`} className="sr-only">Change the plan</label>
          <input id={`change-${r.id}`} value={change} maxLength={4000} disabled={busy || changing} onChange={e => setChange(e.target.value)}
            placeholder={changing ? 'Gemini is rewriting the plan…' : 'Change something, such as “also cover Linux, skip pricing”'}
            className="h-9 min-w-0 flex-1 rounded-lg border border-line-2 bg-surface px-3 text-sm outline-none placeholder:text-muted focus:border-accent disabled:opacity-60" />
          {change.trim() && <Button type="submit" disabled={busy || changing}><CornerDownRight size={13} />Change</Button>}
        </form>
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          <Button variant="you" disabled={busy || changing} onClick={() => void act(() => researchStart(reply, r.id))}><Play size={13} />Start research</Button>
          <Button variant="ghost" disabled={busy} onClick={() => void act(() => researchCancel(reply, r.id))}>Cancel</Button>
          <span className="ml-auto text-xs text-muted tabular-nums">{r.eta ? `${r.eta.replace(/\.$/, '')}.` : 'Runs 5 to 60 minutes.'} Counts toward your usage.{used}</span>
        </div>
      </Need>
    );
  }
  const working = r.state === 'planning' || r.state === 'starting' || r.state === 'running';
  const text = r.state === 'cancelled' ? 'Cancelled' : ev.summary || (r.state === 'planning' ? 'Writing a research plan' : 'Researching');
  return (
    <div data-research={r.state} className="card-surface my-4 flex flex-col gap-1.5 rounded-xl px-4 py-2.5">
      <div className={cx('flex min-h-7 gap-2.5 text-sm', r.state === 'failed' ? 'items-start' : 'items-center')}>
        <StatusMark status={working ? 'work' : r.state === 'done' ? 'ok' : r.state === 'failed' ? 'bad' : 'hold'} className={cx(r.state === 'failed' && 'mt-0.5')} />
        {/* A failure says what to do next, so it wraps instead of being cut off. */}
        <span className={cx('min-w-0 flex-1', r.state === 'failed' ? 'break-words' : 'truncate')}>
          <span className="font-medium">Deep research</span>{' '}
          <span className={cx(working ? 'text-work' : r.state === 'failed' ? 'text-bad' : 'text-muted')}>{text}</span>
        </span>
        {r.state === 'done' && ev.saved && <Button className="btn-sm" onClick={() => void openFile(ev.saved!)}><FileText size={13} />Open report</Button>}
        {working && r.state !== 'planning' && (stopping
          ? <span className="flex items-center gap-1.5">
              <Button className="btn-sm text-bad" disabled={busy} onClick={() => void act(() => researchCancel(reply, r.id))}>Stop it</Button>
              <Button variant="ghost" className="btn-sm" onClick={() => setStopping(false)}>Keep</Button>
            </span>
          : <Tip label="Stops the research and deletes its Gemini chat"><Button variant="ghost" className="btn-sm" onClick={() => setStopping(true)}><Square size={11} />Stop</Button></Tip>)}
      </div>
      {steps.length > 0 && r.state !== 'cancelled' && (
        <details className="group pl-[26px]">
          <summary className="flex w-fit cursor-pointer list-none items-center gap-1 text-muted hover:text-text"><ChevronRight size={12} aria-hidden="true" className="transition-transform group-open:rotate-90" />Plan{title ? `: ${title}` : ''}</summary>
          <PlanList steps={steps} className="mt-1.5 gap-1 text-text-2" />
        </details>
      )}
    </div>
  );
}

/** The open chat's question, plan or list of subagents. Keyed by request, so a new card starts with fresh choices. */
export function RequestCard({ req }: { req: InputRequest }) {
  if (req.kind === 'agents') return <AgentsCard key={req.id} req={req} />;
  return req.kind === 'plan' ? <PlanCard key={req.id} req={req} /> : <QuestionCard key={req.id} req={req} />;
}

/** What a waiting message is; an ordinary one goes out when the reply ends. */
const KIND_LABEL: Record<Queued['kind'], string> = { message: 'Next', steer: 'With the next step', answer: 'Your answer', media: 'Gemini asked to see' };

const act = 'inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted hover:bg-fill hover:text-text disabled:pointer-events-none disabled:opacity-40';
const queueRow = 'group flex min-h-9 min-w-0 flex-wrap items-center gap-x-2.5 border-t border-line py-1 pr-1.5 pl-3.5 text-sm text-text-2 first:border-t-0';

/** Files Gemini asked to see (view_media). Gemini's page takes nothing during a reply, so they go
 *  with the next message by themselves; the user can take them into their own message instead. */
function MediaRow({ q, running, paused }: { q: Queued; running: boolean; paused: boolean }) {
  const files = q.files ?? [];
  const [taking, setTaking] = useState(false);
  const row = useRef<HTMLLIElement>(null);
  // The row goes once its files are taken or dropped: focus goes to the message box.
  const take = async () => { keepFocus(row.current); setTaking(true); try { await takeMedia(q.id); } finally { setTaking(false); } };
  return (
    <li ref={row} className={queueRow}>
      <span className="flex min-w-0 flex-[1_1_14rem] items-center gap-2.5">
        <ImageIcon size={14} className="mx-px shrink-0 text-muted" />
        <span className="shrink-0 text-muted">{KIND_LABEL.media}</span>
        <Tip label={files.join('\n')}><span className="min-w-0 truncate text-text">{files.join(', ')}</span></Tip>
      </span>
      <span className="ml-auto flex max-w-full items-center gap-0.5">
        {running && <span className="px-1.5 text-xs text-muted">Sent when this reply ends</span>}
        {paused && <Button variant="ghost" className="btn-sm" onClick={() => void resumeQueue()}>Send now</Button>}
        <Tip label={running ? 'Keep them for a message you write; send it when Gemini has finished' : 'Keep them for a message you write'}>
          <Button variant="ghost" className="btn-sm" disabled={taking} onClick={() => void take()}>Add to my message</Button>
        </Tip>
        <Tip label="Don't send these files">
          <button type="button" className={act} aria-label="Don't send these files" onClick={() => { keepFocus(row.current); void editQueued(q.id, null); }}><X size={14} /></button>
        </Tip>
      </span>
    </li>
  );
}

/** Moving queued messages: Move up and Move down on a row, and Alt+Up or
 *  Alt+Down anywhere in it. `own`: past this chat's messages only, as the chat's list above the message
 *  box shows them; else in the send order across chats (Up next). Focus stays on the control that had
 *  it, in the moved row, and a screen reader hears the new place. */
export function useQueueMove(own: boolean) {
  const items = useApp(s => s.queue?.items);
  const [said, setSaid] = useState('');
  const moved = useRef<{ key: QueueKey; focus: string | null } | null>(null);
  useEffect(() => {
    const m = moved.current;
    if (!m || !items) return;
    const peers = own ? items.filter(q => q.chat === m.key.chat) : items;
    const at = peers.findIndex(q => q.chat === m.key.chat && q.id === m.key.id);
    if (at < 0) return; // this read is older than the move: the next one comes with queue-changed
    moved.current = null;
    setSaid(`Moved to place ${at + 1} of ${peers.length}`);
    const row = [...document.querySelectorAll('[data-queue-id]')].find(r => r.getAttribute('data-queue-id') === m.key.id);
    const controls = [m.focus, 'row', 'up', 'down'].filter(Boolean).map(f => row?.querySelector<HTMLElement>(`[data-qf="${f}"]:not(:disabled)`));
    controls.find(Boolean)?.focus();
  }, [items, own]);
  const can = (key: QueueKey, dir: -1 | 1) => !!items && queueMove(items, key, dir, own) !== undefined;
  const move = async (key: QueueKey, dir: -1 | 1) => {
    if (!items) return;
    const before = queueMove(items, key, dir, own);
    if (before === undefined) return;
    const focus = (document.activeElement as HTMLElement | null)?.closest('[data-qf]')?.getAttribute('data-qf') ?? null;
    moved.current = { key, focus };
    if (!(await moveQueued(key.chat, key.id, before))) moved.current = null;
  };
  /** On the row: Alt+Up and Alt+Down move it. */
  const onKeyDown = (key: QueueKey) => (e: KeyboardEvent) => {
    if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
    e.preventDefault(); e.stopPropagation();
    void move(key, e.key === 'ArrowUp' ? -1 : 1);
  };
  const status = <span role="status" className="sr-only">{said}</span>;
  return { can, move, onKeyDown, status };
}

/** The Move up and Move down buttons of a queued row (see `useQueueMove`). */
export function MoveButtons({ k, mover, className, wrap }: { k: QueueKey; mover: ReturnType<typeof useQueueMove>; className: string; wrap?: string }) {
  // A message with nowhere to go (the only one) shows no arrows at all.
  if (!mover.can(k, -1) && !mover.can(k, 1)) return null;
  return (
    <span className={wrap ?? 'contents'}>
      <Tip label="Move up (Alt+↑)"><button type="button" data-qf="up" className={className} aria-label="Move up" aria-keyshortcuts="Alt+ArrowUp" disabled={!mover.can(k, -1)}
        onClick={() => void mover.move(k, -1)}><ArrowUp size={12} /></button></Tip>
      <Tip label="Move down (Alt+↓)"><button type="button" data-qf="down" className={className} aria-label="Move down" aria-keyshortcuts="Alt+ArrowDown" disabled={!mover.can(k, 1)}
        onClick={() => void mover.move(k, 1)}><ArrowDown size={12} /></button></Tip>
    </span>
  );
}

function QueuedRow({ q, first, canEdit, running, chat, mover }: { q: Queued; first?: boolean; canEdit: boolean; running: boolean; chat: string; mover: ReturnType<typeof useQueueMove> }) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(q.text);
  // The app's own message about background work: the user can move or remove it, not reword it.
  const news = q.background?.wake?.map(n => n.text).join(' ');
  const row = useRef<HTMLLIElement>(null);
  // The message can go out while it is being changed: what was written then goes to the message box.
  const edit = useRef<string | null>(null);
  edit.current = editing && text.trim() !== q.text.trim() ? text : null;
  useEffect(() => () => { if (edit.current != null) keepQueuedEdit(chat, q.id, edit.current); }, [chat, q.id]);
  // Saving or cancelling the edit gives focus back to the row's Edit button.
  const done = (save: boolean) => {
    if (save) void editQueued(q.id, text.trim());
    flushSync(() => setEditing(false));
    row.current?.querySelector<HTMLElement>('[data-edit]')?.focus();
  };
  if (editing) {
    return (
      <li ref={row} className={queueRow}>
        <input autoFocus value={text} onChange={e => setText(e.target.value)} aria-label="Queued message"
          onKeyDown={e => {
            // preventDefault: otherwise the same Enter presses the Edit button that now has focus, and the edit reopens.
            if (e.key === 'Enter' && text.trim()) { e.preventDefault(); done(true); }
            // Esc here cancels the edit only, not a dialog or a rewind behind it.
            if (e.key === 'Escape') { e.preventDefault(); done(false); }
          }}
          className="h-7 min-w-0 flex-1 rounded-md border border-line-2 bg-surface px-2 text-sm text-text outline-none focus:border-accent" />
        <Button className="btn-sm" disabled={!text.trim()} onClick={() => done(true)}>Save</Button>
        <Button variant="ghost" className="btn-sm" onClick={() => done(false)}>Cancel</Button>
      </li>
    );
  }
  // Steering now or removing it takes the row away: focus goes to the message box.
  const away = (go: () => unknown) => { keepFocus(row.current); void go(); };
  return (
    <li ref={row} data-queue-id={q.id} onKeyDown={canEdit ? mover.onKeyDown({ chat, id: q.id }) : undefined}
      className={queueRow}>
      {/* The text shares its label's line and is cut there; only its buttons may wrap, and only when 14 rem do not fit beside them. */}
      <span className="flex min-w-0 flex-[1_1_14rem] items-center gap-2.5">
        <CornerDownRight size={14} className="mx-px shrink-0 text-muted" />
        <span className="shrink-0 text-muted">{afterLimit(q) ? 'After the limit' : news ? 'Background work' : q.kind === 'message' && !first ? 'Then' : KIND_LABEL[q.kind]}</span>
        <Tip label={news ?? q.text}><span data-queued-text className="min-w-0 truncate text-text">{news ?? q.text}</span></Tip>
      </span>
      {canEdit && (
        <span className="ml-auto flex max-w-full items-center">
          {/* The arrows show while the pointer or focus is on the row, so a waiting message stays calm to read. */}
          <MoveButtons k={{ chat, id: q.id }} mover={mover} wrap="hidden group-focus-within:contents group-hover:contents" className={act} />
          {q.kind === 'message' && !news && running && <Button variant="ghost" className="btn-sm" onClick={() => away(() => steerQueued(q.id))}>Tell Gemini now</Button>}
          {q.kind === 'message' && !news && <button type="button" data-edit data-qf="edit" className={act} aria-label="Edit queued message" onClick={() => { setText(q.text); setEditing(true); }}><Pencil size={13} /></button>}
          <button type="button" data-qf="remove" className={act} aria-label="Remove from the queue" onClick={() => away(() => editQueued(q.id, null))}><X size={14} /></button>
        </span>
      )}
    </li>
  );
}

/** Messages waiting for Gemini, above the message box: steering first (they go in sooner), then the queue. */
export function QueueList() {
  const { input, running, chat, waits } = useApp(useShallow(s => ({ input: s.input, running: s.running, chat: s.chat, waits: waitText(s.queue, s.chat) })));
  const mover = useQueueMove(true);
  const paused = usePause(input?.paused ?? null);
  // The reply that goes on after the usage limit says so itself (Thread.tsx), as long as nothing else waits here.
  if (!input || !chat || (input.queue.every(q => afterLimit(q) && !paused) && !input.steering.length)) return null;
  const here = running != null && running === chat, together = joinable(input.queue);
  return (
    <section aria-label="Waiting messages" className="border-t border-line first:border-t-0">
      {waits && !paused && input.queue.length > 0 && <BarRow data-held mark={<Clock size={14} />}>{waits}.</BarRow>}
      {paused && <BarRow mark={<StatusMark status="hold" />} actions={<PauseAction pause={paused} />}>Waiting messages are paused. {paused.why}</BarRow>}
      <ul className="border-t border-line first:border-t-0">
        {input.steering.map(q => <QueuedRow key={q.id} q={q} canEdit={false} running={here} chat={chat} mover={mover} />)}
        {input.queue.map((q, i) => q.kind === 'media'
          ? <MediaRow key={q.id} q={q} running={here} paused={!here && !!paused && i === 0} />
          : <QueuedRow key={q.id} q={q} first={i === 0} canEdit running={here} chat={chat} mover={mover} />)}
      </ul>
      {together > 1 && (
        <div className="flex min-h-9 items-center gap-2.5 border-t border-line py-1 pr-1.5 pl-3.5 text-sm text-muted">
          <Layers size={14} className="mx-px shrink-0" />
          <span className="min-w-0 flex-1 truncate">{together} messages, {together} replies</span>
          <Tip label="One reply answers them all, which uses less of your limit"><Button variant="ghost" className="btn-sm" onClick={() => { document.getElementById('prompt')?.focus(); void joinQueued(chat); }}>Send as one</Button></Tip>
        </div>
      )}
      {mover.status}
    </section>
  );
}
