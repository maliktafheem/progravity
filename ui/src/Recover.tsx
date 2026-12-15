// Putting a turn right afterwards: undo the file edits of a reply, and settle a message whose
// delivery is uncertain (Gemini may or may not have received it). See ADR 0010.
import { useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { Check, CircleHelp, Copy, Minus, RotateCcw, Send, Trash2, TriangleAlert, X } from 'lucide-react';
import type { Message, UndoFile } from './tauri';
import { checkDelivery, markDelivered, resendMessage, restoreRemoved, undoEdits, useApp } from './store';
import { Button, cx } from './ui';
import { slashes } from './logic';

/** The core's own text for an uncertain delivery (receipt.rs); the card says it, so the error line does not. */
export const UNCERTAIN = 'Delivery uncertain. Gemini may have received this message. Check the conversation before sending it again.';

const EDIT_TOOLS = ['edit_file', 'write_file'];

/** The project files a reply's own steps edited or wrote, in the order it first touched them. */
export function editedFiles(m: Message): string[] {
  const out: string[] = [];
  for (const t of m.tools ?? []) {
    // An image save_image or generate_image saved: where it went, not the path asked for.
    if (t.ok && t.saved) { if (!out.includes(t.saved)) out.push(t.saved); continue; }
    const path = t.args?.path;
    if (t.ok && EDIT_TOOLS.includes(t.name) && typeof path === 'string' && !out.includes(path)) out.push(path);
  }
  return out;
}

/** A row of the Undo result. `returned`: a file the reply created, deleted by Undo, then put back with Put back. */
type Row = UndoFile | { path: string; status: 'returned'; error?: never; kept?: never };

const STATUS: Record<Row['status'], { icon: typeof Check; tone: string; text: string }> = {
  restored: { icon: Check, tone: 'text-ok', text: 'Restored to how it was before this reply' },
  returned: { icon: Check, tone: 'text-ok', text: 'Put back as this reply made it' },
  unchanged: { icon: Minus, tone: 'text-muted', text: 'Already as before' },
  conflict: { icon: TriangleAlert, tone: 'text-auto', text: 'Changed since this reply, so it was kept' },
  error: { icon: X, tone: 'text-bad', text: 'Could not be put back' },
  removed: { icon: Trash2, tone: 'text-muted', text: 'Deleted, since this reply created it. A copy is kept for 30 days.' },
};

export function undoSummary(files: Row[]): string {
  const n = (s: Row['status']) => files.filter(f => f.status === s).length;
  const parts = [n('restored') && `${n('restored')} restored`, n('removed') && `${n('removed')} deleted`, n('returned') && `${n('returned')} put back`, n('conflict') && `${n('conflict')} kept`, n('error') && `${n('error')} failed`].filter(Boolean);
  return parts.length ? `Undo: ${parts.join(', ')}.` : 'Every file was already as it was before this reply.';
}

/** Focus goes back to the control that opened an inline confirmation once it closes (design.md). */
const refocus = (el: RefObject<HTMLElement | null>) => requestAnimationFrame(() => el.current?.focus());
const escape = (cancel: () => void) => (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); cancel(); } };

const quiet = 'inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-xs text-muted transition-colors hover:bg-fill hover:text-text disabled:opacity-50';
const panel = 'mt-2 flex flex-col gap-2.5 rounded-xl border border-line-2 px-3.5 py-3 text-[13px]';

/** "Undo file edits" under a finished reply that has a checkpoint: confirm, undo, then show each file. */
export function UndoEdits({ m }: { m: Message }) {
  const [phase, setPhase] = useState<'idle' | 'confirm' | 'force'>('idle');
  const [busy, setBusy] = useState(false);
  const [files, setFiles] = useState<Row[] | null>(null);
  // The core refuses to undo while a reply runs (it could be editing the same files).
  const blocked = useApp(s => !!s.running || s.sending);
  const opener = useRef<HTMLButtonElement>(null);
  const replace = useRef<HTMLButtonElement>(null);
  const result = useRef<HTMLElement>(null);
  const edited = editedFiles(m);
  const run = async (force: boolean) => {
    setBusy(true);
    try {
      const r = await undoEdits(m.id!, force);
      if (r) { setFiles(r); setPhase('idle'); refocus(result); }
    } finally { setBusy(false); }
  };
  const cancel = () => { setPhase('idle'); refocus(opener); };
  // A file this reply created was deleted with a copy kept; Put back writes the copy where it was.
  const putBack = async (path: string, kept: string) => {
    setBusy(true);
    try {
      if (await restoreRemoved(kept)) setFiles(fs => fs && fs.map(f => (f.path === path ? { path, status: 'returned' } : f)));
    } finally { setBusy(false); }
  };
  const conflicts = files?.filter(f => f.status === 'conflict') ?? [];

  if (phase === 'confirm') {
    return (
      <section aria-label="Undo file edits" className={panel} onKeyDown={escape(cancel)}>
        <p className="font-medium">Undo the file edits from this reply?</p>
        <p className="text-text-2">
          {edited.length ? 'These files go back to how they were before it:' : 'The files it edited go back to how they were before it.'}
        </p>
        {edited.length > 0 && <ul className="flex flex-col gap-0.5 font-mono text-xs">{edited.map(f => <li key={f} className="break-all">{f}</li>)}</ul>}
        <p className="text-xs text-muted">A file changed since is kept as it is. Commands this reply ran are not undone.</p>
        <div className="flex items-center gap-2">
          <Button variant="primary" autoFocus disabled={busy || blocked} onClick={() => void run(false)}><RotateCcw size={13} />Undo edits</Button>
          <Button variant="ghost" disabled={busy} onClick={cancel}>Cancel</Button>
          {blocked && <span className="text-xs text-muted">Wait until Gemini finishes its reply.</span>}
        </div>
      </section>
    );
  }
  if (files) {
    return (
      <section ref={result} tabIndex={-1} aria-label="Undo results" className={cx(panel, 'outline-none')}>
        <p className="font-medium">{undoSummary(files)}</p>
        <ul className="flex flex-col gap-1">
          {files.map(f => {
            const s = STATUS[f.status];
            const Icon = s.icon;
            return (
              <li key={f.path} className="grid grid-cols-[16px_1fr_auto] items-start gap-x-2">
                <Icon size={13} className={cx('mt-[3px]', s.tone)} />
                <span className="min-w-0">
                  <span className="font-mono text-xs break-all">{slashes(f.path)}</span>
                  <span className="block text-xs text-muted">{f.error ?? s.text}</span>
                </span>
                {f.status === 'removed' && <Button variant="ghost" className="h-7 px-2 text-xs" disabled={busy || blocked} onClick={() => void putBack(f.path, f.kept)}>Put back</Button>}
              </li>
            );
          })}
        </ul>
        {phase === 'force' ? (
          <div className="flex flex-col gap-2 border-t border-line pt-2.5" onKeyDown={escape(() => { setPhase('idle'); refocus(replace); })}>
            <p className="text-text-2">Replace {conflicts.length === 1 ? 'this file' : `these ${conflicts.length} files`} with how {conflicts.length === 1 ? 'it was' : 'they were'} before this reply? The changes made since are lost.</p>
            <div className="flex items-center gap-2">
              <Button variant="primary" autoFocus disabled={busy || blocked} onClick={() => void run(true)}>Replace</Button>
              <Button variant="ghost" disabled={busy} onClick={() => { setPhase('idle'); refocus(replace); }}>Cancel</Button>
            </div>
          </div>
        ) : (
          <div className="flex items-center gap-2">
            {conflicts.length > 0 && <Button ref={replace} disabled={busy} onClick={() => setPhase('force')}>Replace anyway</Button>}
            <Button variant="ghost" onClick={() => { setFiles(null); refocus(opener); }}>Done</Button>
          </div>
        )}
      </section>
    );
  }
  return (
    <div className="mt-1">
      <button ref={opener} type="button" className={quiet} onClick={() => setPhase('confirm')}><RotateCcw size={12} />Undo file edits</button>
    </div>
  );
}

/** The card on a reply whose message may or may not have reached Gemini. Nothing is sent again by itself. */
export function DeliveryCard({ m, prompt, files }: { m: Message; prompt: string; files: number }) {
  const blocked = useApp(s => !!s.running || s.sending);
  const attached = useApp(s => s.attachments.length);
  const filesReady = files === 0 || attached === files;
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const again = useRef<HTMLButtonElement>(null);
  const reply = m.id!;
  const ask = useRef<HTMLDivElement>(null);
  const cancel = () => { setConfirm(false); refocus(again); };
  // Send again may be disabled (files not attached yet): then Cancel takes the focus.
  const open = () => { setConfirm(true); requestAnimationFrame(() => ask.current?.querySelector<HTMLElement>('button:not(:disabled)')?.focus()); };
  const act = async (f: () => Promise<void>) => { setBusy(true); try { await f(); } finally { setBusy(false); } };
  const check = () => act(async () => {
    const shown = await checkDelivery(reply);
    if (shown != null) setNote(shown ? 'The conversation is open in the Gemini window. Look for your message and a reply to it.'
      : 'No conversation was recorded for this message, so the Gemini window shows your history. Look for the newest conversation.');
  });
  const copy = () => navigator.clipboard.writeText(prompt).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1200); }, () => {});
  return (
    <section aria-label="Delivery uncertain" className="mt-3 flex flex-col gap-2.5 rounded-xl border border-auto/35 bg-auto/[0.06] px-4 py-3">
      <div className="flex min-h-6 items-center gap-2.5 font-semibold">
        <CircleHelp size={15} className="text-auto" />
        <h3 className="text-sm">Delivery uncertain</h3>
      </div>
      <p className="text-[13.5px] leading-snug text-text-2">Gemini may have received this message. Check the conversation before sending it again.</p>
      {files > 0 && <p className="text-xs text-muted">To send it again, first attach the same {files === 1 ? 'file' : `${files} files`} in the message box.</p>}
      {note && <p className="text-xs text-text-2">{note}</p>}
      {confirm ? (
        <div ref={ask} className="flex flex-wrap items-center gap-2 border-t border-auto/25 pt-2.5" onKeyDown={escape(cancel)}>
          <p className="w-full text-[13px] text-text-2">Send this message again? Gemini may run its tools twice.</p>
          <Button variant="primary" disabled={busy || blocked || !filesReady} onClick={() => void act(async () => { await resendMessage(reply, files); setConfirm(false); })}><Send size={13} />Send again</Button>
          <Button variant="ghost" disabled={busy} onClick={cancel}>Cancel</Button>
          {!filesReady && <span className="text-xs text-muted">Attach {files === 1 ? 'the file' : `the ${files} files`} first ({attached} attached).</span>}
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <Button disabled={busy || blocked} onClick={() => void check()}>Check conversation</Button>
          <Button variant="ghost" onClick={() => void copy()}>{copied ? <Check size={13} /> : <Copy size={13} />}{copied ? 'Copied' : 'Copy prompt'}</Button>
          <Button variant="ghost" disabled={busy || blocked} onClick={() => void act(() => markDelivered(reply))}>Mark as delivered</Button>
          <Button ref={again} variant="ghost" disabled={busy || blocked} className="ml-auto" onClick={open}>Send again…</Button>
        </div>
      )}
    </section>
  );
}
