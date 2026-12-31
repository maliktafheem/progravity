// What a reply left behind, under it: the files it changed, whether anything checked them, and the commands that
// Undo does not take back. Every line comes from a recorded step or result, never from Gemini's own words.
import { useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from 'react';
import { ExternalLink, FilePen, RotateCcw, SquareTerminal } from 'lucide-react';
import { bridge, type Message, type RunReport } from './tauri';
import { PLAIN, documentKind, fileName, filesText, mediaLabel, replyDiff, replyReceipt, type Changed } from './logic';
import { allowCheck, openCheck, openFile, openOutside, openSettings, reviewReply, showDiff, useApp } from './store';
import { StepText } from './Input';
import { useUndo } from './Recover';
import { DocumentIcon } from './Looks';
import { Button, cx, IconButton, StatusMark, Tip } from './ui';

/** Lines added and removed. */
export function Lined({ add, del, className }: { add: number; del: number; className?: string }) {
  if (!add && !del) return null;
  return <span className={cx('shrink-0 text-xs tabular-nums', className)}>{add > 0 && <span className="text-ok">+{add}</span>}{add > 0 && del > 0 && ' '}{del > 0 && <span className="text-bad">−{del}</span>}</span>;
}

/** A path with its name first: the folder gives way when there is no room. */
export function PathName({ path, className }: { path: string; className?: string }) {
  const name = fileName(path), folder = path.slice(0, path.length - name.length).replace(/[\\/]$/, '');
  return (
    <span className={cx('flex min-w-0 items-baseline gap-2', className)}>
      <span className="min-w-0 truncate text-text">{name}</span>
      {folder && <span className="min-w-0 shrink-[9999] truncate text-xs text-muted">{folder}</span>}
    </span>
  );
}

function FileRow({ m, f }: { m: Message; f: Changed }) {
  // A document opens as what it is: a picture, pages, a table, formatted text.
  const file = !f.undone && (f.image || f.made || f.fresh);
  // A picture has no lines to show, and its file is gone.
  if (f.undone && f.image) return <li className="flex h-7 items-center gap-2 px-2"><PathName path={f.path} className="flex-1" /><span className="shrink-0 text-xs text-muted">undone</span></li>;
  return (
    <li className="group/file flex items-center rounded-md hover:bg-fill">
      <Tip label={file ? (f.made ? `${f.path}: new or changed while Gemini worked` : f.path) : `${f.path}: open what this reply changed`}>
        <button type="button" className="flex h-7 min-w-0 flex-1 items-center gap-2 px-2 text-left"
          onClick={() => (file ? void openFile(f.path) : showDiff('reply', f.path, replyDiff(m, f.path), m.id))}>
          {file && <DocumentIcon path={f.path} className="shrink-0 text-muted" />}
          <PathName path={f.path} className="flex-1" />
          {f.undone ? <span className="shrink-0 text-xs text-muted">undone</span> : file ? <span className="shrink-0 text-xs text-muted">{f.image ? mediaLabel(f.path) : documentKind(f.path)?.word}</span> : <Lined add={f.add} del={f.del} />}
        </button>
      </Tip>
      {file && <IconButton label={`Open ${fileName(f.path)} in its own program`} className="size-7" onClick={() => void openOutside(f.path)}><ExternalLink size={13} /></IconButton>}
    </li>
  );
}

function Row({ icon, label, children, action }: { icon: ReactNode; label: string; children: ReactNode; action?: ReactNode }) {
  return (
    <div className="grid min-h-11 grid-cols-[16px_84px_minmax(0,1fr)_auto] items-center gap-x-2.5 py-1.5 pr-2 pl-4 max-[559px]:grid-cols-[16px_minmax(0,1fr)_auto]">
      <span className="flex justify-center text-muted" aria-hidden="true">{icon}</span>
      <span className="text-text-2 max-[559px]:sr-only">{label}</span>
      <div className="min-w-0">{children}</div>
      <div className="flex shrink-0 items-center gap-1">{action}</div>
    </div>
  );
}

/** `undo`: the reply has a checkpoint. `onStep`: shows a step of the reply, with its output open. */
export function Receipt({ m, undo, onStep, here: hereProp }: { m: Message; undo: boolean; onStep: (step: number) => void; here?: boolean }) {
  const saved = useApp(s => s.checks);
  // The panel's Reply view reads the open chat's messages; Thread passes `here` directly to avoid scanning messages per receipt.
  const inOpenChat = useApp(s => (hereProp !== undefined ? hereProp : s.messages.some(x => x.id === m.id)));
  const here = hereProp ?? inOpenChat;
  // A project whose checks do not run by themselves yet.
  const offer = useApp(s => !!s.project && s.project !== PLAIN && !s.projects.find(p => p.id === s.project)?.auto_check);
  const r = useMemo(() => replyReceipt(m, saved, Date.now()), [m, saved]);
  const back = useUndo(m);
  const [all, setAll] = useState(false);
  const left = r.files.filter(f => !f.undone).length, gone = r.files.length - left;
  // Nothing of it is left to undo.
  const canUndo = undo && (left > 0 || (!gone && !m.undone));
  const changed = r.files.length > 0 || canUndo;
  if (!changed && !r.checks.length) return null;
  const shown = all || r.files.length <= 4 ? r.files : r.files.slice(0, 3);
  const diffs = r.files.some(f => !f.image && !f.made);
  const [other, ...more] = r.ran;
  return (
    <div role="group" data-receipt tabIndex={-1} aria-label="What this reply did" className="card-surface mt-5 divide-y outline-none divide-line overflow-hidden rounded-xl text-sm">
      {changed && (
        <div role="group" aria-label="Files this reply changed">
          <Row icon={gone && !left ? <RotateCcw size={14} /> : <FilePen size={14} />} label={gone && !left ? 'Undone' : 'Changed'}
            action={<>
              {canUndo && back.idle && <Button ref={back.opener} variant="ghost" className="btn-sm" onClick={back.start}><RotateCcw size={13} aria-hidden="true" />Undo</Button>}
              {diffs && here && <Button className="btn-sm" onClick={() => reviewReply(m)}>Review</Button>}
            </>}>
            <span className="flex flex-wrap items-baseline gap-x-2">
              {left ? filesText(left) : gone ? `${filesText(gone)}, put back as before this reply` : 'Files in this project'}
              {left > 1 && <Lined add={r.add} del={r.del} />}
              {left > 0 && gone > 0 && <span className="text-text-2">{gone} undone</span>}
            </span>
          </Row>
          {shown.length > 0 && (
            <ul className="pr-2 pb-2 pl-[34px]">
              {shown.map(f => <FileRow key={f.path} m={m} f={f} />)}
              {shown.length < r.files.length && (
                <li><button type="button" onClick={() => setAll(true)} className="h-7 w-full rounded-md px-2 text-left text-muted hover:bg-fill hover:text-text">Show {r.files.length - shown.length} more</button></li>
              )}
            </ul>
          )}
        </div>
      )}
      {r.checks.map(c => (
        <Row key={c.text} icon={<StatusMark status={c.auto === 'running' ? 'work' : c.tone} size={14} />}
          label={c.auto === 'running' ? 'Checking' : c.auto === 'refused' ? 'Not checked' : c.unfinished ? 'Not finished' : c.tone === 'bad' ? 'Failed' : 'Checked'}
          action={c.auto === 'refused' ? here && m.auto_check?.fingerprint && <Button className="btn-sm" onClick={() => void allowCheck(m.id!, m.auto_check!.fingerprint!)}>Allow and run</Button>
            : (c.check || c.step >= 0) && <Button variant="ghost" className="btn-sm" onClick={() => (c.check ? void openCheck(c.check) : onStep(c.step))}>Output</Button>}>
          <span className="flex min-w-0 flex-wrap items-baseline gap-x-1.5"><Tip label={c.text}><code className="max-w-full truncate font-mono text-[12.5px]">{c.text}</code></Tip><span className="text-text-2">{c.said}</span></span>
        </Row>
      ))}
      {r.unchecked && (
        <Row icon={<StatusMark status="todo" size={14} />} label="Not checked"
          action={offer && here && <Button variant="ghost" className="btn-sm" onClick={() => openSettings('actions', 'Check after edits')}>Set up a check</Button>}><span className="text-text-2">No test or build ran after the last edit</span></Row>
      )}
      {changed && other && (
        <Row icon={<SquareTerminal size={14} />} label="Also ran" action={<Button variant="ghost" className="btn-sm" onClick={() => onStep(other.step)}>Details</Button>}>
          <span className="flex min-w-0 flex-wrap items-baseline gap-x-1.5">
            <Tip label={r.ran.map(x => x.text).join('\n')}><code className="max-w-full truncate font-mono text-[12.5px]">{other.text}</code></Tip>
            <span className="text-text-2">{more.length > 0 && `and ${more.length} more`}{gone ? (more.length ? '. Undo did not take them back' : 'which Undo did not take back') : undo && (more.length ? '. Undo does not take them back' : 'which Undo does not take back')}</span>
          </span>
        </Row>
      )}
      {back.view}
    </div>
  );
}

/** What a long task did, under its last reply. `ended`: when that reply ended, or null while the chat works. It comes a moment later than the reply: `shown` keeps
    a reader at the end there. */
export function TaskReport({ chat, ended, shown }: { chat: string; ended: number | null; shown: () => void }) {
  // A question that opens or closes, and work that goes on by itself after all, change it.
  const state = useApp(s => JSON.stringify([ended, s.input?.request?.id, s.wakes[chat]?.pending, s.wakes[chat]?.held]));
  const [report, setReport] = useState<RunReport | null>(null);
  useEffect(() => {
    let current = true;
    setReport(null);
    if (ended !== null) void bridge.invoke('chat_report', { chat }).then(r => { if (current) setReport(r); }, () => {});
    return () => { current = false; };
  }, [chat, ended, state]);
  useLayoutEffect(() => { if (report) shown(); }, [report]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!report) return null;
  return (
    <section data-report aria-label="What this task did" className="card-surface mt-5 rounded-xl px-4 py-3.5 text-sm">
      <h3 className="font-semibold">This took {report.took}</h3>
      <ul className="mt-2 flex flex-col gap-1.5 text-text-2">
        {report.lines.map((line, i) => <li key={i} className={cx('break-words', i === 0 && 'text-text')}><StepText text={line} /></li>)}
      </ul>
    </section>
  );
}
