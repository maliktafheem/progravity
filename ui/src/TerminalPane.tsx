// Integrated ConPTY project terminal pane (Tier 1 #4), toggled with Ctrl+`.
import { memo, useEffect, useMemo, useRef, useState, type ClipboardEvent, type KeyboardEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { AtSign, GitBranch, Maximize2, Minimize2, RotateCw, SquareTerminal, Trash2, X } from 'lucide-react';
import { commandRunning, encodeTerminalKey, mentionOutput, terminalReader, type TermSpan, type TermTone } from './terminal';
import { toComposer } from './Input';
import { findChat, PLAIN } from './logic';
import { clearTerminal, closeTerminal, openTerminal, resizeTerminal, showNotice, terminalBusy, toggleTerminal, useApp, writeTerminal } from './store';
import { Button, cx, IconButton } from './ui';

const TONE_CLASS: Record<TermTone, string> = {
  bad: 'text-bad',
  ok: 'text-ok',
  auto: 'text-auto',
  accent: 'text-accent',
  plan: 'text-plan',
  muted: 'text-muted',
  text: 'text-text',
};

/** `value`, at most once per frame: output can come faster than it can be drawn. Another `of` shows at once. */
function usePerFrame(value: string, of: unknown): string {
  const [shown, setShown] = useState({ value, of });
  useEffect(() => {
    const frame = requestAnimationFrame(() => setShown({ value, of }));
    return () => cancelAnimationFrame(frame);
  }, [value, of]);
  return shown.of === of ? shown.value : value;
}

const Line = memo(({ row }: { row: TermSpan[] }) => (
  <span className="block min-h-[19px]">
    {row.length === 0 ? ' ' : row.map((sp, j) => (
      <span
        key={j}
        className={cx(
          sp.tone && TONE_CLASS[sp.tone],
          sp.bold && 'font-semibold',
          sp.dim && 'opacity-65',
          sp.underline && 'underline',
        )}
      >
        {sp.text}
      </span>
    ))}
  </span>
));

export function TerminalPane() {
  const { open, project, projectName, worktreeChat, worktreeBranch, session, noFolder } = useApp(useShallow(s => {
    const c = findChat(s, s.chat);
    const wt = c && c.project === s.project ? c.worktree : undefined;
    return {
      open: s.terminalOpen,
      project: s.project,
      projectName: s.projects.find(p => p.id === s.project)?.name ?? '',
      // A worktree chat and a chat without a project each have their own folder.
      worktreeChat: c && c.project === s.project && (wt || c.project === PLAIN) ? c.id : undefined,
      // A new chat without a project has no folder until its first message.
      noFolder: s.project === PLAIN && !(c && c.project === PLAIN),
      worktreeBranch: wt?.branch ?? '',
      session: s.project ? (s.terminals[s.project] ?? null) : null,
    };
  }));
  const [tall, setTall] = useState(false);
  // Closing a shell whose output does not end at a bare prompt asks first: a command may still run.
  const [asking, setAsking] = useState(false);
  const viewRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const lastSize = useRef<{ cols: number; rows: number }>({ cols: 100, rows: 16 });

  const measure = () => {
    const el = viewRef.current;
    if (!el) return { cols: 100, rows: 16 };
    const cols = Math.max(20, Math.min(300, Math.floor((el.clientWidth - 24) / 7.5)));
    const rows = Math.max(5, Math.min(120, Math.floor((el.clientHeight - 16) / 19)));
    return { cols, rows };
  };

  // Open (or re-attach to) this project's or worktree's ConPTY session when the pane opens or workspace changes.
  useEffect(() => {
    if (!open || !project || noFolder) return;
    const { cols, rows } = measure();
    lastSize.current = { cols, rows };
    void openTerminal(project, cols, rows, false, worktreeChat);
    requestAnimationFrame(() => viewRef.current?.focus());
  }, [open, project, worktreeChat, noFolder]);

  const workspaceMatched = !!session && !session.error && (session.chat ?? null) === (worktreeChat ?? null);

  // Keep ConPTY dimensions matched to the visible viewport on resize.
  useEffect(() => {
    if (!open || !project || !workspaceMatched || !session?.running || !viewRef.current) return;
    const el = viewRef.current;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const ro = new ResizeObserver(() => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        const next = measure();
        if (next.cols !== lastSize.current.cols || next.rows !== lastSize.current.rows) {
          lastSize.current = next;
          void resizeTerminal(project, session.id, next.cols, next.rows);
        }
      }, 100);
    });
    ro.observe(el);
    return () => { ro.disconnect(); if (timer) clearTimeout(timer); };
  }, [open, project, workspaceMatched, session?.id, session?.running, tall]);

  const [read] = useState(terminalReader);
  const output = usePerFrame(workspaceMatched ? session.buffer : '', workspaceMatched && session.id);
  const lines = useMemo(() => read(output, lastSize.current.rows), [read, output]);
  const mention = () => {
    const text = mentionOutput(session?.buffer ?? '');
    if (text) toComposer(text); else showNotice('The terminal has no output to mention yet.');
  };

  useEffect(() => {
    const el = viewRef.current;
    if (el && followRef.current) el.scrollTop = el.scrollHeight;
  }, [lines, open]);

  if (!open || !project) return null;

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key === '`') return; // let global toggle handle Ctrl+`
    if (e.ctrlKey && !e.altKey && e.key.toLowerCase() === 'v') return; // let onPaste handle Ctrl+V
    if (!workspaceMatched || !session?.running) return;
    const sel = window.getSelection();
    const hasSelection = !!(sel && !sel.isCollapsed && viewRef.current?.contains(sel.anchorNode));
    const encoded = encodeTerminalKey(e, hasSelection);
    if (encoded == null) return;
    e.preventDefault();
    e.stopPropagation();
    followRef.current = true;
    void writeTerminal(project, session.id, encoded);
  };

  const onPaste = (e: ClipboardEvent<HTMLDivElement>) => {
    if (!workspaceMatched || !session?.running) return;
    const text = e.clipboardData.getData('text/plain');
    if (!text) return;
    e.preventDefault();
    followRef.current = true;
    void writeTerminal(project, session.id, text.replace(/\r?\n/g, '\r'));
  };

  const restart = () => {
    const { cols, rows } = measure();
    lastSize.current = { cols, rows };
    void openTerminal(project, cols, rows, true, worktreeChat);
    requestAnimationFrame(() => viewRef.current?.focus());
  };

  const stopAndClose = () => { setAsking(false); void closeTerminal(project, session!.id); toggleTerminal(); };
  const askClose = async () => {
    const id = session?.id;
    const busy = id == null ? null : await terminalBusy(project, id);
    if (id !== useApp.getState().terminals[project]?.id) return; // the session changed meanwhile
    if (commandRunning(busy, useApp.getState().terminals[project]?.buffer ?? '')) setAsking(true);
    else stopAndClose();
  };

  return (
    <section
      aria-label={`Terminal for ${projectName || 'project'}`}
      className={cx('flex shrink-0 flex-col border-t border-line bg-code', tall ? 'h-[380px]' : 'h-[220px]')}
    >
      <div className="flex h-8 shrink-0 items-center gap-2 border-b border-line bg-surface px-3 text-xs">
        <SquareTerminal size={13} className="shrink-0 text-muted" aria-hidden="true" />
        <span className="font-medium text-text">Terminal</span>
        {projectName && <span className="truncate text-muted">{projectName}</span>}
        {worktreeBranch && (
          <span className="inline-flex max-w-[180px] items-center gap-1 rounded-full bg-accent/10 px-1.5 py-px font-mono text-[11px] text-accent">
            <GitBranch size={10} className="shrink-0" aria-hidden="true" />
            <span className="truncate">{worktreeBranch}</span>
          </span>
        )}
        {workspaceMatched && (
          <span className={cx('rounded-full px-1.5 py-px text-[11px] font-medium',
            session.running ? 'bg-ok/10 text-ok' : 'bg-fill text-muted')}>
            {session.running ? 'Running' : `Exited${session.exit_code != null ? ` (${session.exit_code})` : ''}`}
          </span>
        )}
        {asking && workspaceMatched && session.running ? (
          <span role="group" aria-label="Stop the shell and close the terminal?" className="ml-auto flex min-w-0 items-center gap-1"
            onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); setAsking(false); viewRef.current?.focus(); } }}>
            <span className="min-w-0 truncate text-bad">A command may still be running. Stop it and close?</span>
            <button type="button" autoFocus className="rounded-md px-2 py-0.5 font-medium text-bad hover:bg-bad/15" onClick={stopAndClose}>Stop and close</button>
            <button type="button" className="rounded-md px-2 py-0.5 text-text-2 hover:bg-raised" onClick={() => { setAsking(false); viewRef.current?.focus(); }}>Cancel</button>
          </span>
        ) : (
        <span className="ml-auto flex items-center gap-0.5">
          {workspaceMatched && (
            <IconButton label="Mention output in your next message" className="size-6" onClick={mention}>
              <AtSign size={12} aria-hidden="true" />
            </IconButton>
          )}
          {workspaceMatched && (
            <IconButton label="Clear terminal" className="size-6" onClick={() => void clearTerminal(project, session.id)}>
              <Trash2 size={12} aria-hidden="true" />
            </IconButton>
          )}
          <IconButton label="Restart terminal" className="size-6" onClick={restart}>
            <RotateCw size={12} aria-hidden="true" />
          </IconButton>
          <IconButton label={tall ? 'Compact terminal height' : 'Expand terminal height'} className="size-6" onClick={() => setTall(t => !t)}>
            {tall ? <Minimize2 size={12} aria-hidden="true" /> : <Maximize2 size={12} aria-hidden="true" />}
          </IconButton>
          {workspaceMatched && session.running && (
            <IconButton label="Stop and close terminal" className="size-6 hover:text-bad" onClick={() => void askClose()}>
              <X size={13} aria-hidden="true" />
            </IconButton>
          )}
          {(!workspaceMatched || !session.running) && (
            <IconButton label="Hide terminal (Ctrl+`)" className="size-6" onClick={toggleTerminal}>
              <X size={13} aria-hidden="true" />
            </IconButton>
          )}
        </span>
        )}
      </div>
      <div
        ref={viewRef}
        role="region"
        aria-label="Terminal output and input"
        tabIndex={0}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
        onScroll={e => {
          const el = e.currentTarget;
          followRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        className="min-h-0 flex-1 overflow-auto px-3 py-2 font-mono text-[12.5px] leading-[19px] text-text outline-none focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-inset"
      >
        {noFolder ? (
          <p className="text-muted">The terminal opens in this chat's own folder after its first message.</p>
        ) : session?.error ? (
          <p role="alert" className="text-bad">{session.error}</p>
        ) : !workspaceMatched ? (
          <p className="text-muted">Starting terminal...</p>
        ) : (
          <pre className="m-0 whitespace-pre-wrap break-words font-mono">
            {lines.map((row, i) => <Line key={i} row={row} />)}
          </pre>
        )}
        {workspaceMatched && !session.running && (
          <p className="mt-2 flex items-center gap-2 font-sans text-xs text-muted">
            The shell exited{session.exit_code != null ? ` with code ${session.exit_code}` : ''}. Its output stays here.
            <Button className="h-6 px-2 text-xs" onClick={restart}><RotateCw size={12} aria-hidden="true" />Restart</Button>
          </p>
        )}
      </div>
    </section>
  );
}
