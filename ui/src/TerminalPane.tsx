// Integrated ConPTY project terminal pane (Tier 1 #4), toggled with Ctrl+`.
import { memo, useEffect, useMemo, useRef, useState, type ClipboardEvent, type KeyboardEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { AtSign, ChevronDown, GitBranch, Maximize2, Minimize2, RotateCw, SquareTerminal, Trash2, X } from 'lucide-react';
import { commandRunning, encodeTerminalKey, mentionOutput, terminalReaderWithCursor, type TermSpan, type TermTone } from './terminal';
import { toComposer } from './Input';
import { findChat, PLAIN } from './logic';
import { clearTerminal, closeTerminal, openTerminal, resizeTerminal, showNotice, terminalBusy, toggleTerminal, useApp, writeTerminal } from './store';
import { Button, cx, IconButton } from './ui';

const TONE_CLASS: Record<TermTone, string> = {
  bad: 'text-bad',
  ok: 'text-ok',
  auto: 'text-work',
  accent: 'text-accent',
  plan: 'text-text-2',
  muted: 'text-muted',
  text: 'text-text',
};

const BG_CLASS: Record<TermTone, string> = {
  bad: 'bg-bad/20',
  ok: 'bg-ok/20',
  auto: 'bg-work/20',
  accent: 'bg-accent/20',
  plan: 'bg-nav',
  muted: 'bg-fill',
  text: 'bg-text/15',
};

/** `value`, at most once per frame without starving during continuous output. Another `of` shows at once. */
function usePerFrame(value: string, of: unknown): string {
  const [shown, setShown] = useState({ value, of });
  const latest = useRef({ value, of });
  const frame = useRef<number | null>(null);
  latest.current = { value, of };

  useEffect(() => {
    if (frame.current != null) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = null;
      setShown(latest.current);
    });
  }, [value, of]);

  useEffect(() => () => {
    if (frame.current != null) {
      cancelAnimationFrame(frame.current);
      frame.current = null;
    }
  }, []);

  return shown.of === of ? shown.value : value;
}

const spanClass = (sp: TermSpan) => cx(
  sp.tone && TONE_CLASS[sp.tone],
  sp.bg && BG_CLASS[sp.bg],
  sp.inverse && 'bg-text text-code',
  sp.bold && 'font-semibold',
  sp.dim && 'opacity-65',
  sp.underline && 'underline',
);

const Line = memo(({ row, cursorCol }: { row: TermSpan[]; cursorCol?: number }) => {
  if (cursorCol == null) {
    return (
      <span className="block min-h-[19px]">
        {row.length === 0 ? ' ' : row.map((sp, j) => (
          <span key={j} className={spanClass(sp)}>{sp.text}</span>
        ))}
      </span>
    );
  }
  // Render a crisp cursor cell on the active line when focused & running.
  const out: React.ReactNode[] = [];
  let pos = 0;
  let placed = false;
  for (let j = 0; j < row.length; j++) {
    const sp = row[j];
    const start = pos;
    const end = pos + sp.text.length;
    pos = end;
    if (!placed && cursorCol >= start && cursorCol < end) {
      placed = true;
      const offset = cursorCol - start;
      if (offset > 0) out.push(<span key={`${j}a`} className={spanClass(sp)}>{sp.text.slice(0, offset)}</span>);
      out.push(<span key={`${j}c`} data-term-cursor className="bg-text text-code">{sp.text[offset]}</span>);
      if (offset + 1 < sp.text.length) out.push(<span key={`${j}b`} className={spanClass(sp)}>{sp.text.slice(offset + 1)}</span>);
    } else {
      out.push(<span key={j} className={spanClass(sp)}>{sp.text}</span>);
    }
  }
  if (!placed) {
    if (cursorCol > pos) out.push(' '.repeat(cursorCol - pos));
    out.push(<span key="end-cursor" data-term-cursor className="inline-block bg-text text-code">&nbsp;</span>);
  }
  return <span className="block min-h-[19px]">{out}</span>;
});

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
  const [focused, setFocused] = useState(false);
  const [termRows, setTermRows] = useState(16);
  const viewRef = useRef<HTMLDivElement>(null);
  const probeRef = useRef<HTMLSpanElement>(null);
  const followRef = useRef(true);
  const wasOpen = useRef(false);
  const lastSize = useRef<{ cols: number; rows: number }>({ cols: 100, rows: 16 });

  const measure = () => {
    const el = viewRef.current;
    if (!el) return { cols: 100, rows: 16 };
    const rect = probeRef.current?.getBoundingClientRect();
    const charW = rect && rect.width > 4 ? rect.width / 10 : 7.5;
    const lineH = rect && rect.height > 8 ? rect.height : 19;
    const cols = Math.max(20, Math.min(300, Math.floor((el.clientWidth - 32) / charW)));
    const rows = Math.max(5, Math.min(120, Math.floor((el.clientHeight - 20) / lineH)));
    return { cols, rows };
  };

  // Open (or re-attach to) this project's or worktree's ConPTY session when the pane opens or workspace changes.
  // Focus the terminal only when transitioning closed -> open so switching projects/worktrees does not steal focus.
  useEffect(() => {
    const justOpened = open && !wasOpen.current;
    wasOpen.current = open;
    if (!open || !project || noFolder) return;
    const { cols, rows } = measure();
    lastSize.current = { cols, rows };
    setTermRows(rows);
    void openTerminal(project, cols, rows, false, worktreeChat);
    if (justOpened) requestAnimationFrame(() => viewRef.current?.focus());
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
          setTermRows(next.rows);
          void resizeTerminal(project, session.id, next.cols, next.rows);
        }
      }, 100);
    });
    ro.observe(el);
    return () => { ro.disconnect(); if (timer) clearTimeout(timer); };
  }, [open, project, workspaceMatched, session?.id, session?.running, tall]);

  const [read] = useState(terminalReaderWithCursor);
  const output = usePerFrame(workspaceMatched ? session.buffer : '', workspaceMatched && session.id);
  const { lines, cursor } = useMemo(() => read(output, termRows), [read, output, termRows]);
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
    if (e.nativeEvent.isComposing) return;
    if (e.key === 'F6' && !e.ctrlKey && !e.altKey && !e.metaKey) return; // let F6/Shift+F6 move between regions (WCAG 2.1.2)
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
    setTermRows(rows);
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
      data-region="terminal"
      aria-label={`Terminal for ${projectName || 'project'}`}
      className={cx('flex shrink-0 flex-col border-t border-line bg-code', tall ? 'h-[60%]' : 'h-[240px]')}
    >
      <div className="flex h-10 shrink-0 items-center gap-2.5 border-b border-line bg-panel pr-2 pl-4 text-sm">
        <SquareTerminal size={15} className="shrink-0 text-muted" aria-hidden="true" />
        <span className="font-semibold text-text">Terminal</span>
        {projectName && <span className="truncate text-text-2">{projectName}</span>}
        {worktreeBranch && (
          <span className="flex max-w-[180px] items-center gap-1.5 text-text-2">
            <GitBranch size={13} className="shrink-0" aria-hidden="true" />
            <span className="truncate">{worktreeBranch}</span>
          </span>
        )}
        {workspaceMatched && (
          <span className="shrink-0 text-xs text-muted">{session.running ? 'Open' : `Closed${session.exit_code ? ` with code ${session.exit_code}` : ''}`}</span>
        )}
        {asking && workspaceMatched && session.running ? (
          <span role="group" aria-label="Stop the shell and close the terminal?" className="ml-auto flex min-w-0 items-center gap-1"
            onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); setAsking(false); viewRef.current?.focus(); } }}>
            <span className="mr-1 min-w-0 truncate">A command may still be running. Stop it and close?</span>
            <Button autoFocus className="btn-sm text-bad" onClick={stopAndClose}>Stop and close</Button>
            <Button variant="ghost" className="btn-sm" onClick={() => { setAsking(false); viewRef.current?.focus(); }}>Cancel</Button>
          </span>
        ) : (
        <span className="ml-auto flex items-center gap-0.5">
          {workspaceMatched && (
            <IconButton label="Put the output in your message" className="size-7" onClick={mention}>
              <AtSign size={14} aria-hidden="true" />
            </IconButton>
          )}
          {workspaceMatched && (
            <IconButton label="Clear the terminal" className="size-7" onClick={() => void clearTerminal(project, session.id)}>
              <Trash2 size={14} aria-hidden="true" />
            </IconButton>
          )}
          <IconButton label="Start the terminal again" className="size-7" onClick={restart}>
            <RotateCw size={14} aria-hidden="true" />
          </IconButton>
          <IconButton label={tall ? 'Make the terminal smaller' : 'Make the terminal taller'} className="size-7" onClick={() => setTall(t => !t)}>
            {tall ? <Minimize2 size={14} aria-hidden="true" /> : <Maximize2 size={14} aria-hidden="true" />}
          </IconButton>
          {workspaceMatched && session.running && (
            <>
              <IconButton label="Hide the terminal (Ctrl+`)" className="size-7" onClick={toggleTerminal}>
                <ChevronDown size={15} aria-hidden="true" />
              </IconButton>
              <IconButton label="Stop the shell and close the terminal" className="size-7" onClick={() => void askClose()}>
                <X size={15} aria-hidden="true" />
              </IconButton>
            </>
          )}
          {(!workspaceMatched || !session.running) && (
            <IconButton label="Hide the terminal (Ctrl+`)" className="size-7" onClick={toggleTerminal}>
              <X size={15} aria-hidden="true" />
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
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
        onScroll={e => {
          const el = e.currentTarget;
          followRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        className="relative min-h-0 flex-1 overflow-auto px-4 py-2.5 font-mono text-[12.5px] leading-[19px] text-text outline-none focus-visible:ring-1 focus-visible:ring-control focus-visible:ring-inset"
      >
        <span ref={probeRef} aria-hidden="true" className="pointer-events-none invisible absolute top-0 left-0 font-mono text-[12.5px] leading-[19px] whitespace-pre">MMMMMMMMMM</span>
        {noFolder ? (
          <p className="text-muted">The terminal opens in this chat's own folder after its first message.</p>
        ) : session?.error ? (
          <p role="alert" className="text-bad">{session.error}</p>
        ) : !workspaceMatched ? (
          <p className="text-muted">Starting the terminal</p>
        ) : (
          <pre className="m-0 whitespace-pre-wrap break-words font-mono">
            {lines.map((row, i) => <Line key={i} row={row} cursorCol={focused && session.running && i === cursor.row ? cursor.col : undefined} />)}
          </pre>
        )}
        {workspaceMatched && !session.running && (
          <p className="mt-3 flex items-center gap-3 font-sans text-sm text-text-2">
            The shell has closed{session.exit_code != null ? ` with code ${session.exit_code}` : ''}. Its output stays here.
            <Button className="btn-sm" onClick={restart}><RotateCw size={13} aria-hidden="true" />Start it again</Button>
          </p>
        )}
      </div>
    </section>
  );
}
