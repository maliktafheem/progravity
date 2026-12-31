// Putting a turn right afterwards: undo the file edits of a reply, and settle a message whose
// delivery is uncertain (Gemini may or may not have received it).
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from 'react';
import { Check, Copy, RotateCcw, Send } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import type { Message, UndoFile } from './tauri';
import { checkDelivery, copyText, markDelivered, resendMessage, projectWorks, restoreRemoved, undoEdits, useApp, workingChats, worksIn } from './store';
import { Button, cx, StatusMark, Trouble, type Status } from './ui';
import { isUndone, perFile, slashes } from './logic';

/** The core's own text for an uncertain delivery (receipt.rs); the card says it, so the error line does not. */
export const UNCERTAIN = 'Delivery uncertain. Gemini may have received this message. Check the conversation before sending it again.';

const EDIT_TOOLS = ['edit_file', 'write_file', 'delete_file'];

/** The project files a reply's own steps edited, wrote, moved or deleted, in the order it first touched them. */
export function editedFiles(m: Message): string[] {
  const out: string[] = [];
  const add = (p: unknown) => { if (typeof p === 'string' && !out.includes(p)) out.push(p); };
  for (const t of (m.tools ?? []).flatMap(perFile)) {
    // An image save_image or generate_image saved: where it went, not the path asked for.
    if (t.ok && t.saved) { add(t.saved); continue; }
    if (!t.ok) continue;
    if (EDIT_TOOLS.includes(t.name)) add(t.args?.path);
    else if (t.name === 'edit_many_files' && Array.isArray(t.args?.files)) {
      for (const item of t.args.files as { path?: unknown }[]) add(item?.path);
    } else if (t.name === 'move_file') {
      add(t.args?.from);
      add(t.args?.to);
    }
  }
  return out;
}

/** A row of the Undo result. `returned`: a file the reply created, deleted by Undo, then put back with Put back. */
type Row = UndoFile | { path: string; status: 'returned'; error?: never; kept?: never };

const STATUS: Record<Row['status'], { mark: Status; text: string }> = {
  restored: { mark: 'ok', text: 'Restored to how it was before this reply' },
  returned: { mark: 'ok', text: 'Put back as this reply made it' },
  unchanged: { mark: 'ok', text: 'Already as before' },
  conflict: { mark: 'you', text: 'Something else changed it too, so it was kept' },
  error: { mark: 'bad', text: 'Could not be put back' },
  removed: { mark: 'hold', text: 'Deleted, since this reply created it. A copy is kept for 30 days.' },
};

export function undoSummary(files: Row[]): string {
  const n = (s: Row['status']) => files.filter(f => f.status === s).length;
  const parts = [n('restored') && `${n('restored')} restored`, n('removed') && `${n('removed')} deleted`, n('returned') && `${n('returned')} put back`, n('conflict') && `${n('conflict')} kept`, n('error') && `${n('error')} failed`].filter(Boolean);
  return parts.length ? `Undo: ${parts.join(', ')}.` : 'Every file was already as it was before this reply.';
}

/** Focus goes back to the control that opened an inline confirmation once it closes. */
const refocus = (el: RefObject<HTMLElement | null>) => requestAnimationFrame(() => el.current?.focus());
const escape = (cancel: () => void) => (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); cancel(); } };

const panel = 'flex flex-col gap-2.5 px-4 py-3.5';

/** Undo in the receipt of a finished reply that has a checkpoint: `start` asks first, then `view` shows each file. */
export function useUndo(m: Message): { idle: boolean; opener: RefObject<HTMLButtonElement | null>; start: () => void; view: ReactNode } {
  const [phase, setPhase] = useState<'idle' | 'confirm' | 'force'>('idle');
  const [busy, setBusy] = useState(false);
  const [files, setFiles] = useState<Row[] | null>(null);
  // The core refuses to undo while a reply runs in the same project (it could be editing the same files).
  const { blocked, here } = useApp(useShallow(s => ({ blocked: projectWorks(s) || s.sending, here: worksIn(s, s.chat) })));
  const opener = useRef<HTMLButtonElement>(null);
  const replace = useRef<HTMLButtonElement>(null);
  const result = useRef<HTMLElement>(null);
  const edited = editedFiles(m).filter(f => !isUndone(m, f));
  const run = async (replace?: string[]) => {
    setBusy(true);
    try {
      const r = await undoEdits(m.id!, replace);
      // Replacing one file leaves what was said about the others.
      if (r) { setFiles(before => [...(before ?? []).map(b => r.find(f => f.path === b.path) ?? b), ...r.filter(f => !before?.some(b => b.path === f.path))]); setPhase('idle'); refocus(result); }
    } finally { setBusy(false); }
  };
  // What it asks or says opens at the foot of the reply, so it comes into view whole.
  useEffect(() => { result.current?.scrollIntoView({ block: 'nearest' }); }, [phase, files]);
  const cancel = () => { setPhase('idle'); refocus(opener); };
  // Undo leaves the receipt once nothing is left to undo: then the focus goes to the receipt.
  const done = () => {
    const receipt = result.current?.closest<HTMLElement>('[data-receipt]');
    setFiles(null);
    requestAnimationFrame(() => (opener.current ?? receipt)?.focus());
  };
  // A file this reply created was deleted with a copy kept; Put back writes the copy where it was.
  const putBack = async (path: string, kept: string) => {
    setBusy(true);
    try {
      if (await restoreRemoved(kept)) setFiles(fs => fs && fs.map(f => (f.path === path ? { path, status: 'returned' } : f)));
    } finally { setBusy(false); }
  };
  const conflicts = files?.filter(f => f.status === 'conflict') ?? [];

  const made = (view: ReactNode) => ({ idle: view == null, opener, start: () => setPhase('confirm'), view });
  if (phase === 'confirm') {
    return made(
      <section ref={result} aria-label="Undo file edits" className={panel} onKeyDown={escape(cancel)}>
        <p className="font-semibold">Undo the file edits from this reply?</p>
        <p className="text-text-2">
          {edited.length ? 'These files go back to how they were before it:' : 'The files it edited go back to how they were before it.'}
        </p>
        {edited.length > 0 && <ul className="flex flex-col gap-0.5 font-mono text-[12.5px]">{edited.map(f => <li key={f} className="break-all">{f}</li>)}</ul>}
        <p className="text-text-2">A file changed since is kept as it is. Commands this reply ran are not undone.</p>
        <div className="flex items-center gap-2">
          <Button variant="primary" autoFocus disabled={busy || blocked} onClick={() => void run()}><RotateCcw size={13} />Undo edits</Button>
          <Button variant="ghost" disabled={busy} onClick={cancel}>Keep the edits</Button>
          {blocked && <span className="text-xs text-muted">{here ? 'Wait until Gemini finishes its reply.' : 'Wait until the other chat in this project is done.'}</span>}
        </div>
      </section>,
    );
  }
  if (files) {
    return made(
      <section ref={result} tabIndex={-1} aria-label="Undo results" className={cx(panel, 'outline-none')}>
        <p role="status" className="font-semibold">{undoSummary(files)}</p>
        <ul className="flex flex-col gap-1.5">
          {files.map(f => (
            <li key={f.path} className="grid grid-cols-[16px_1fr_auto] items-start gap-x-2.5">
              <StatusMark status={STATUS[f.status].mark} className="mt-px" />
              <span className="min-w-0">
                <span className="font-mono text-[12.5px] break-all">{slashes(f.path)}</span>
                <span className="block text-muted">{f.error ?? STATUS[f.status].text}</span>
              </span>
              {f.status === 'removed' && <Button variant="ghost" className="btn-sm" disabled={busy || blocked} onClick={() => void putBack(f.path, f.kept)}>Put back</Button>}
            </li>
          ))}
        </ul>
        {phase === 'force' ? (
          <div className="flex flex-col gap-2 border-t border-line pt-2.5" onKeyDown={escape(() => { setPhase('idle'); refocus(replace); })}>
            <p className="text-text-2">Replace {conflicts.length === 1 ? 'this file' : `these ${conflicts.length} files`} with how {conflicts.length === 1 ? 'it was' : 'they were'} before this reply? Changes that you or a command made in {conflicts.length === 1 ? 'it' : 'them'} are lost.</p>
            <div className="flex items-center gap-2">
              <Button variant="primary" autoFocus disabled={busy || blocked} onClick={() => void run(conflicts.map(f => f.path))}>Replace</Button>
              <Button variant="ghost" disabled={busy} onClick={() => { setPhase('idle'); refocus(replace); }}>Cancel</Button>
            </div>
          </div>
        ) : (
          <div className="flex items-center gap-2">
            {conflicts.length > 0 && <Button ref={replace} disabled={busy} onClick={() => setPhase('force')}>Replace anyway</Button>}
            <Button variant="ghost" onClick={done}>Done</Button>
          </div>
        )}
      </section>,
    );
  }
  return made(null);
}

/** The card on a reply whose message may or may not have reached Gemini. Nothing is sent again by itself. */
export function DeliveryCard({ m, prompt, files }: { m: Message; prompt: string; files: number }) {
  // Looking in Gemini needs its page to itself; deciding here needs only this chat to be at rest.
  const { blocked, others } = useApp(useShallow(s => ({ blocked: worksIn(s, s.chat) || s.sending, others: workingChats(s).some(id => id !== s.chat) })));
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
  const copy = () => copyText(prompt).then(ok => { if (ok) { setCopied(true); setTimeout(() => setCopied(false), 1200); } });
  return (
    <Trouble status="you" label="Did this message arrive?" title="Did this message arrive?" safe="Nothing is sent again unless you say so."
      actions={confirm ? (
        <div ref={ask} className="flex flex-wrap items-center gap-2" onKeyDown={escape(cancel)}>
          <p className="w-full text-text">Send this message again? Gemini may run its tools twice.</p>
          <Button variant="you" disabled={busy || blocked || !filesReady} onClick={() => void act(async () => { await resendMessage(reply, files); setConfirm(false); })}><Send size={13} />Send again</Button>
          <Button variant="ghost" disabled={busy} onClick={cancel}>Cancel</Button>
          {!filesReady && <span className="text-xs text-muted">Attach {files === 1 ? 'the file' : `the ${files} files`} first ({attached} attached).</span>}
        </div>
      ) : (
        <>
          <Button variant="you" disabled={busy || blocked || others} onClick={() => void check()}>Check in Gemini</Button>
          <Button ref={again} disabled={busy || blocked} onClick={open}>Send again…</Button>
          <Button variant="ghost" disabled={busy || blocked} onClick={() => void act(() => markDelivered(reply))}>It arrived</Button>
          <Button variant="ghost" onClick={() => void copy()}>{copied ? <Check size={13} /> : <Copy size={13} />}{copied ? 'Copied' : 'Copy message'}</Button>
        </>
      )}>
      <p>The connection dropped while it was sent, so Gemini may have it already. Look in the conversation before you send it again.</p>
      {files > 0 && <p>To send it again, first attach the same {files === 1 ? 'file' : `${files} files`} in the message box.</p>}
      {others && !blocked && <p>Gemini works in another chat. You can look in the conversation once it is done there.</p>}
      {note && <p role="status" className="text-text">{note}</p>}
    </Trouble>
  );
}
