// The sidebar holds projects and their chats only. Everything else lives in Settings.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Toolbar } from '@base-ui/react/toolbar';
import { Archive, ArchiveRestore, ChevronRight, Ellipsis, FlaskConical, Folder, FolderInput, FolderPlus, GitBranch, GitFork, History, MessageSquare, Pencil, Pin, PinOff, Search, Settings, SquarePen, Trash, TriangleAlert, X } from 'lucide-react';
import type { ChatSummary, Project } from './tauri';
import { FoundInMessages, useSearch } from './Found';
import { age, bulkPlan, COLUMNS, connView, hasUsage, matchesSearch, PERM_ICON, PERM_TONE, PERMS, pickRange, PLAIN, resetText, togglePick, waitingChats } from './logic';
import { addProject, clearPicked, deleteChat, newChat, openHandoffDialog, openRewindDialog, openSettings, openWorktreeCreate, openWorktreeHandoff, organizeChat, organizePicked, prefs, removeProject, selectChat, selectProject, showGemini, useApp, openHarnessStart } from './store';
import { Button, cx, IconButton, Kbd, Tip } from './ui';
import { AccountMenu } from './Accounts';

const DOT: Record<string, string> = { ok: 'bg-ok', busy: 'bg-accent animate-pulse', you: 'bg-auto', bad: 'bg-bad' };

/** An inline "are you sure" row: Escape or Cancel goes back. `note` says what can be brought back. */
function Confirm({ text, note, action, onDo, onCancel, indent }: { text: string; note?: string; action: string; onDo: () => void; onCancel: () => void; indent: string }) {
  return (
    <div role="group" aria-label={note ? `${text} ${note}` : text} onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); onCancel(); } }}
      className={cx('flex min-h-8 flex-wrap items-center justify-end gap-1 rounded-lg bg-bad/8 py-1 pr-1 text-sm', indent)}>
      <span className={cx('min-w-0 leading-snug text-bad', note ? 'basis-full pt-0.5 pr-1' : 'flex-1')}>{text}{note && <span className="mt-0.5 block text-xs text-text-2">{note}</span>}</span>
      <button type="button" className="rounded-md px-2 py-0.5 text-xs font-medium text-bad hover:bg-bad/15" onClick={onDo} autoFocus>{action}</button>
      <button type="button" className="rounded-md px-2 py-0.5 text-xs text-text-2 hover:bg-raised" onClick={onCancel}>Cancel</button>
    </div>
  );
}

/** A chat's own menu: rename, pin, move to another project, archive, delete. A chat without a project
 *  can move into one, taking its files along; a project's chat never moves out to Chats. */
function ChatMenu({ c, running, onRename, onDelete }: { c: ChatSummary; running: boolean; onRename: () => void; onDelete: () => void }) {
  const others = useApp(useShallow(s => s.projects.filter(p => p.id !== c.project && !p.plain)));
  const plain = c.project === PLAIN;
  const developer = useApp(s => s.developer);
  // Rename and Delete replace the row with a field or a confirmation that takes the focus itself;
  // the menu must not hand it back to its (then gone) button, which would land in the message box.
  const swap = useRef(false);
  const swapTo = (f: () => void) => () => { swap.current = true; f(); };
  return (
    <Menu.Root>
      <Menu.Trigger aria-label={`More for ${c.title || 'this chat'}`}
        className="invisible absolute top-0.5 right-0.5 inline-flex size-7 items-center justify-center rounded-md text-muted group-hover:visible group-focus-within:visible hover:bg-raised hover:text-text data-popup-open:visible data-popup-open:bg-raised">
        <Ellipsis size={14} />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner side="bottom" align="end" sideOffset={4} className="z-50 outline-none">
          <Menu.Popup finalFocus={() => !swap.current} className="pop w-[220px] py-1.5">
            <Menu.Item className="menu-item text-sm" onClick={swapTo(onRename)}><Pencil size={14} className="mt-0.5" />Rename</Menu.Item>
            {!c.archived && (
              <Menu.Item className="menu-item text-sm" onClick={() => void organizeChat({ pinned: !c.pinned }, c.id)}>
                {c.pinned ? <PinOff size={14} className="mt-0.5" /> : <Pin size={14} className="mt-0.5" />}{c.pinned ? 'Unpin' : 'Pin'}
              </Menu.Item>
            )}
            <Menu.SubmenuRoot>
              <Menu.SubmenuTrigger className="menu-item text-sm" disabled={running || !!c.worktree || !others.length}
                style={{ gridTemplateColumns: '16px 1fr auto' }}>
                <FolderInput size={14} className="mt-0.5" />
                <span>Move to project{(running || c.worktree || plain) && <span className="block text-xs text-muted">{running ? 'Not while Gemini works in it.' : c.worktree ? 'Remove worktree first.' : others.length ? 'Its files go with it.' : 'Add a project first.'}</span>}</span>
                <ChevronRight size={14} className="mt-0.5 text-muted" />
              </Menu.SubmenuTrigger>
              <Menu.Portal>
                <Menu.Positioner side="right" align="start" sideOffset={2} className="z-50 outline-none">
                  <Menu.Popup className="pop max-h-[min(360px,var(--available-height))] w-[220px] overflow-y-auto py-1.5">
                    {others.map(p => (
                      <Menu.Item key={p.id} className="menu-item text-sm" onClick={() => void organizeChat({ project: p.id }, c.id)}>
                        <Folder size={14} className="mt-0.5" /><span className="truncate">{p.name}</span>
                      </Menu.Item>
                    ))}
                  </Menu.Popup>
                </Menu.Positioner>
              </Menu.Portal>
            </Menu.SubmenuRoot>
            {c.worktree && (
              <Menu.Item className="menu-item text-sm" disabled={running} onClick={() => openWorktreeHandoff(c.id)}>
                <GitBranch size={14} className="mt-0.5" aria-hidden="true" />
                <span>Worktree handoff…{running && <span className="block text-xs text-muted">Not while Gemini works in it.</span>}</span>
              </Menu.Item>
            )}
            {developer && !plain && (
              <Menu.Item className="menu-item text-sm" onClick={() => void openHarnessStart(c.id, c.project)}>
                <FlaskConical size={14} className="mt-0.5" aria-hidden="true" />Tune the harness with this task
              </Menu.Item>
            )}
            <Menu.Item className="menu-item text-sm" onClick={() => openHandoffDialog(c.id, 'fork')}>
              <GitFork size={14} className="mt-0.5" aria-hidden="true" />Continue in a new chat…
            </Menu.Item>
            <Menu.Item className="menu-item text-sm" onClick={() => openRewindDialog(c.id)}>
              <History size={14} className="mt-0.5" aria-hidden="true" />Rewind chat &amp; checkpoints
            </Menu.Item>
            <Menu.Item className="menu-item text-sm" onClick={() => void organizeChat({ archived: !c.archived }, c.id)}>
              {c.archived ? <ArchiveRestore size={14} className="mt-0.5" /> : <Archive size={14} className="mt-0.5" />}{c.archived ? 'Unarchive' : 'Archive'}
            </Menu.Item>
            <Menu.Separator className="mx-1 my-1.5 h-px bg-line" />
            {/* A running chat cannot be deleted: its reply is still being saved into it. */}
            <Menu.Item className="menu-item text-sm text-bad" disabled={running} onClick={swapTo(onDelete)}>
              <Trash size={14} className="mt-0.5" />
              <span>Delete{running && <span className="block text-xs text-muted">Not while Gemini works in it.</span>}</span>
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

function RenameRow({ c, done }: { c: ChatSummary; done: () => void }) {
  const [title, setTitle] = useState(c.title);
  // Enter or Escape closes the field, and the blur that may follow must not save (again).
  const closed = useRef(false);
  const close = (keep: boolean) => {
    if (closed.current) return;
    closed.current = true;
    const t = title.trim();
    if (keep && t && t !== c.title) void organizeChat({ rename: t }, c.id);
    done();
  };
  return (
    <input aria-label="Chat title" autoFocus value={title} maxLength={200} onFocus={e => e.target.select()}
      onChange={e => setTitle(e.target.value)} onBlur={() => close(true)}
      onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); close(true); } else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(false); } }}
      className="h-8 w-full rounded-lg border border-accent bg-surface pr-2 pl-7 text-sm text-text outline-none" />
  );
}

/** The chats in the sidebar's order, as shown (folded projects and sections left out). */
const shownChats = () => [...document.querySelectorAll<HTMLElement>('[data-chat-row]')].map(el => el.dataset.chatRow!);

/** Ctrl-click (or Ctrl+Space) adds or removes a chat; Shift-click (or Shift+Space) picks a run of them. */
function pick(id: string, range: boolean) {
  if (range) useApp.setState(s => ({ picked: pickRange(shownChats(), s.pickFrom ?? s.chat, id), pickFrom: s.pickFrom ?? s.chat }));
  else useApp.setState(s => ({ picked: togglePick(s.picked, id, s.chat, shownChats()), pickFrom: id }));
}

const BAR_BUTTON = 'inline-flex size-7 shrink-0 items-center justify-center rounded-md text-text-2 transition-colors hover:bg-raised hover:text-text data-disabled:opacity-50 data-popup-open:bg-raised';

/** Shown while chats are picked: Move to project, Archive (or Unarchive when all are archived) and Clear.
 *  One Tab stop; Left and Right move between its buttons and wrap around (Base UI Toolbar). */
function PickedBar() {
  const { picked, all: allProjects, chats, archived, running } = useApp(useShallow(s => ({ picked: s.picked, all: s.projects, chats: s.chats, archived: s.archived, running: s.running })));
  if (!picked.length) return null;
  const projects = allProjects.filter(p => !p.plain);
  const all = [...chats, ...(archived ?? [])];
  const restore = bulkPlan(all, picked, running, 'archive').restore;
  const n = picked.length === 1 ? '1 chat selected' : `${picked.length} chats selected`;
  return (
    <Toolbar.Root aria-label="Selected chats" className="mt-2 flex h-8 items-center gap-0.5 rounded-lg border border-line bg-surface pr-0.5 pl-2.5 text-xs">
      <span role="status" className="min-w-0 flex-1 truncate text-text-2">{n}</span>
      <Menu.Root>
        <Tip label="Move to project"><Menu.Trigger render={<Toolbar.Button />} aria-label="Move to project" disabled={!projects.length} className={BAR_BUTTON}>
          <FolderInput size={14} />
        </Menu.Trigger></Tip>
        <Menu.Portal>
          <Menu.Positioner side="bottom" align="end" sideOffset={4} className="z-50 outline-none">
            <Menu.Popup className="pop max-h-[min(360px,var(--available-height))] w-[220px] overflow-y-auto py-1.5">
              {projects.map(p => (
                <Menu.Item key={p.id} className="menu-item text-sm" onClick={() => void organizePicked('move', p.id)}>
                  <Folder size={14} className="mt-0.5" /><span className="truncate">{p.name}</span>
                </Menu.Item>
              ))}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      <Tip label={restore ? 'Unarchive' : 'Archive'}>
        <Toolbar.Button aria-label={restore ? 'Unarchive' : 'Archive'} className={BAR_BUTTON} onClick={() => void organizePicked('archive')}>
          {restore ? <ArchiveRestore size={14} /> : <Archive size={14} />}
        </Toolbar.Button>
      </Tip>
      <Tip label="Clear selection (Esc)">
        <Toolbar.Button aria-label="Clear selection (Esc)" className={BAR_BUTTON} onClick={clearPicked}><X size={14} /></Toolbar.Button>
      </Tip>
    </Toolbar.Root>
  );
}

/** A chat in Auto or Full access says so; the modes that ask first stay unmarked. */
function LooseMode({ c }: { c: ChatSummary }) {
  if (c.archived || (c.permission !== 'auto' && c.permission !== 'full_access')) return null;
  const Icon = PERM_ICON[c.permission], name = `${PERMS[c.permission].label} mode`;
  return (
    <Tip label={name}>
      <span role="img" aria-label={name} data-loose className={cx('shrink-0', PERM_TONE[c.permission])}><Icon size={12} aria-hidden="true" /></span>
    </Tip>
  );
}

function ChatRow({ c, now, withProject }: { c: ChatSummary; now: number; withProject?: boolean }) {
  // Pinned and archived chats sit outside their project, so they name it.
  const project = useApp(s => withProject ? s.projects.find(p => p.id === c.project)?.name : undefined);
  const { active, isRunning, waiting, picked } = useApp(useShallow(s => ({ active: s.chat === c.id, isRunning: s.running === c.id, waiting: waitingChats([c], s.running, s.running === c.id ? s.live : null, s.asks).length > 0, picked: s.picked.includes(c.id) })));
  // A reply that ended while you were elsewhere; working and waiting say more, so they come first.
  const unread = !!c.unread && !active && !isRunning && !waiting && !c.unread_file;
  const [mode, setMode] = useState<'' | 'confirm' | 'rename'>('');
  // A cut title shows in full as a tooltip; one that fits needs none.
  const [cut, setCut] = useState(false);
  const row = useRef<HTMLButtonElement>(null);
  // Cancel puts focus back on the row (its menu button is hidden until the row has focus), unless
  // the field closed because the user went on to something else.
  const back = () => {
    setMode('');
    requestAnimationFrame(() => { if (document.activeElement === document.body) row.current?.focus(); });
  };
  if (mode === 'confirm') {
    return (
      <li>
        <Confirm text={c.unread_file ? 'Take it off the list?' : c.worktree ? 'Delete here and in Gemini, worktree too?' : c.project === PLAIN ? 'Delete here and in Gemini, files too?' : 'Delete here and in Gemini?'}
          note={c.unread_file ? 'Its file stays in Progravity’s data folder.' : c.worktree ? 'You can bring the chat back here for 30 days, without its worktree.' : 'You can bring it back here for 30 days.'} action="Delete" indent="pl-7" onDo={() => void deleteChat(c.id)} onCancel={back} />
      </li>
    );
  }
  if (mode === 'rename') return <li><RenameRow c={c} done={back} /></li>;
  return (
    <li className="group relative">
      <Tip label={c.title} side="right" disabled={!cut}><button
        ref={row}
        type="button"
        onPointerEnter={e => { const t = e.currentTarget.querySelector<HTMLElement>('[data-title]'); setCut(!!t && t.scrollWidth > t.clientWidth); }}
        data-chat-row={c.id}
        onClick={e => {
          if (e.ctrlKey || e.metaKey || e.shiftKey) { e.preventDefault(); pick(c.id, e.shiftKey); return; }
          clearPicked(); selectProject(c.project); void selectChat(c.id);
        }}
        onKeyDown={e => {
          if (e.key === 'F2') { e.preventDefault(); setMode('rename'); }
          else if (e.key === ' ' && (e.ctrlKey || e.shiftKey)) { e.preventDefault(); pick(c.id, e.shiftKey); }
        }}
        aria-current={active ? 'page' : undefined}
        data-picked={picked ? '' : undefined}
        className={cx('flex h-8 w-full items-center gap-2 rounded-lg pr-2 pl-7 text-left text-sm transition-[background-color,color,box-shadow] duration-100',
          picked ? 'bg-accent/12 text-text shadow-[inset_0_0_0_1px_var(--accent)]' : active ? 'bg-nav font-medium text-text' : 'text-text-2 hover:bg-fill hover:text-text')}
      >
        {picked && <span className="sr-only">Selected: </span>}
        {(isRunning || waiting) && <span role="img" data-dot={waiting ? 'waiting' : undefined} className={cx('absolute left-3', waiting ? 'size-[7px] rounded-full bg-auto' : 'gem-dot')} aria-label={waiting ? 'Waiting for you' : 'Working'} />}
        {c.unread_file && !isRunning && !waiting && <Tip label="This chat could not be read"><span role="img" aria-label="This chat could not be read" className="absolute left-2.5 text-auto"><TriangleAlert size={12} aria-hidden="true" /></span></Tip>}
        {unread && <span role="img" data-dot="unread" className="absolute left-3 size-[7px] rounded-full bg-text-2" aria-label="New reply" />}
        <span data-title className={cx('min-w-0 flex-1 truncate', unread && 'font-medium text-text')}>{c.title || 'Untitled chat'}</span>
        <LooseMode c={c} />
        {c.worktree && (
          <Tip label={`Worktree: ${c.worktree.branch}`}>
            <span role="img" aria-label={`Worktree ${c.worktree.branch}`} className="shrink-0 text-accent group-focus-within:invisible group-hover:invisible">
              <GitBranch size={12} aria-hidden="true" />
            </span>
          </Tip>
        )}
        {project && <span className="max-w-[40%] shrink-0 truncate text-xs text-muted group-focus-within:invisible group-hover:invisible">{project}</span>}
        <span className="text-xs text-muted tabular-nums group-focus-within:invisible group-hover:invisible">{age(c.updated, now)}</span>
      </button></Tip>
      <ChatMenu c={c} running={isRunning} onRename={() => setMode('rename')} onDelete={() => setMode('confirm')} />
    </li>
  );
}

/** So many chats of a list are drawn at first, and with each Show more. A row costs time with every change of the
 *  list, and a history has no upper limit. */
const ROWS = 50;

/** The newest chats of a list, the open one wherever it stands, and the rest on request. */
function ChatRows({ chats, now, withProject }: { chats: ChatSummary[]; now: number; withProject?: boolean }) {
  const [limit, setLimit] = useState(ROWS);
  const at = useApp(s => (chats.length > limit ? chats.findIndex((c, i) => i >= limit && c.id === s.chat) : -1));
  const left = chats.length - limit;
  return (
    <>
      {chats.slice(0, limit).map(c => <ChatRow key={c.id} c={c} now={now} withProject={withProject} />)}
      {at >= 0 && <ChatRow key={chats[at].id} c={chats[at]} now={now} withProject={withProject} />}
      {left > 0 && (
        <li>
          <button type="button" data-more-chats onClick={() => setLimit(limit + ROWS)} className="flex h-7 w-full items-center rounded-lg pl-7 text-left text-xs text-muted hover:bg-fill hover:text-text">
            {left > ROWS ? `Show ${ROWS} more (${left} left)` : `Show ${left} more`}
          </button>
        </li>
      )}
    </>
  );
}

/** A heading with its chats: Pinned at the top, Archived (folded) at the end. */
function ChatSection({ label, chats, now, open, toggle, withProject }: { label: string; chats: ChatSummary[]; now: number; open: boolean; toggle?: () => void; withProject?: boolean }) {
  if (!chats.length) return null;
  return (
    <section className="mb-2">
      {toggle ? (
        <button type="button" onClick={toggle} aria-expanded={open}
          className="flex h-7 w-full items-center gap-1 rounded-lg pr-2 pl-2 text-left text-xs font-medium text-muted hover:bg-fill hover:text-text-2">
          <span className="flex-1">{label} <span className="font-normal tabular-nums">{chats.length}</span></span>
          <ChevronRight size={13} className={cx('shrink-0 transition-transform', open && 'rotate-90')} />
        </button>
      ) : <p className="flex h-7 items-center pl-2 text-xs font-medium text-muted">{label}</p>}
      {open && <ul className="mt-0.5 flex flex-col gap-px"><ChatRows chats={chats} now={now} withProject={withProject} /></ul>}
    </section>
  );
}

function ProjectItem({ p, chats, now, open, toggle }: { p: Project; chats: ChatSummary[]; now: number; open: boolean; toggle: () => void }) {
  const current = useApp(s => s.project === p.id);
  const total = useApp(s => s.chats.filter(c => c.project === p.id).length);
  // Removing the project deletes its archived chats too.
  const all = useApp(s => total + (s.archived ?? []).filter(c => c.project === p.id).length);
  const hasRunning = useApp(s => s.chats.some(c => c.id === s.running && c.project === p.id));
  const [confirm, setConfirm] = useState(false);
  const head = useRef<HTMLButtonElement>(null);
  if (confirm) {
    return (
      <section>
        <Confirm indent="pl-2" action="Remove" onDo={() => void removeProject(p.id)}
          text={`Remove ${p.name}${all ? ` and delete its ${all === 1 ? 'chat' : `${all} chats`} here and in Gemini` : ''}?`}
          note={`${all ? `You can bring ${all === 1 ? 'the chat' : 'the chats'} back here for 30 days. ` : ''}Its schedules, named actions and permission rules go for good. Your files stay where they are.`}
          onCancel={() => { setConfirm(false); requestAnimationFrame(() => head.current?.focus()); }} />
      </section>
    );
  }
  return (
    <section>
      <div className="group flex h-8 items-center gap-1 rounded-lg pr-1 hover:bg-fill">
        <Tip label={p.path}><button ref={head} type="button" onClick={toggle} aria-expanded={open}
          className="flex h-full min-w-0 flex-1 items-center gap-1.5 pl-2 text-left text-sm">
          <ChevronRight size={14} className={cx('shrink-0 text-muted transition-transform', open && 'rotate-90')} />
          <span className={cx('truncate font-medium', current ? 'text-text' : 'text-text-2')}>{p.name}</span>
        </button></Tip>
        <IconButton label={`New chat in ${p.name}`} onClick={() => void newChat(p.id)} className="invisible group-hover:visible group-focus-within:visible" tipSide="right">
          <SquarePen size={13} />
        </IconButton>
        <Menu.Root>
          <Menu.Trigger aria-label={`More for ${p.name}`}
            className="invisible inline-flex size-7 items-center justify-center rounded-md text-muted group-hover:visible group-focus-within:visible hover:bg-raised hover:text-text data-popup-open:visible">
            <Ellipsis size={14} />
          </Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner side="bottom" align="start" sideOffset={4} className="z-50 outline-none">
              <Menu.Popup className="pop w-[260px] py-1.5">
                <Tip label={p.path}><p className="truncate px-3.5 pt-1 pb-2 font-mono text-xs text-muted">{p.path}</p></Tip>
                <Menu.Item className="menu-item text-sm" onClick={() => void newChat(p.id)}>
                  <SquarePen size={14} className="mt-0.5" />New chat
                </Menu.Item>
                <Menu.Item className="menu-item text-sm" onClick={() => openWorktreeCreate(p.id)}>
                  <GitBranch size={14} className="mt-0.5" aria-hidden="true" />
                  <span>New worktree chat<span className="block text-xs text-muted">Isolated Git checkout on a new branch</span></span>
                </Menu.Item>
                {/* Removing a project deletes its chats from the app, so it is confirmed, and not while one of them runs. */}
                <Menu.Item className="menu-item text-sm text-bad" disabled={hasRunning} onClick={() => setConfirm(true)}>
                  <X size={14} className="mt-0.5" />
                  <span>Remove from list<span className="block text-xs text-muted">{hasRunning ? 'Not while Gemini works in one of its chats.' : 'Its chats are deleted too; the folder stays on disk.'}</span></span>
                </Menu.Item>
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
      </div>
      {open && (
        <ul className="mt-0.5 mb-2 flex flex-col gap-px">
          {chats.length ? <ChatRows chats={chats} now={now} /> : <li className="py-1 pl-7 text-xs text-muted">{total ? 'Its chats are pinned above' : 'No chats yet'}</li>}
        </ul>
      )}
    </section>
  );
}

/** Chats without a project: quick questions and one-off work, each in a folder of its own. */
function PlainChats({ chats, now, open, toggle, searching }: { chats: ChatSummary[]; now: number; open: boolean; toggle: () => void; searching: boolean }) {
  const current = useApp(s => s.project === PLAIN);
  const total = useApp(s => s.chats.filter(c => c.project === PLAIN).length);
  if (searching && !chats.length) return null;
  return (
    <section className="mt-2">
      <div className="group flex h-8 items-center gap-1 rounded-lg pr-1 hover:bg-fill">
        <Tip label="Chats without a project. Each keeps its files in a folder of its own."><button type="button" onClick={toggle} aria-expanded={open}
          className="flex h-full min-w-0 flex-1 items-center gap-1.5 pl-2 text-left text-sm">
          <ChevronRight size={14} className={cx('shrink-0 text-muted transition-transform', open && 'rotate-90')} />
          <span className={cx('truncate font-medium', current ? 'text-text' : 'text-text-2')}>Chats</span>
        </button></Tip>
        <IconButton label="New chat without a project" onClick={() => void newChat(PLAIN)} tipSide="right">
          <SquarePen size={13} />
        </IconButton>
      </div>
      {open && (
        <ul className="mt-0.5 mb-2 flex flex-col gap-px">
          {chats.length ? <ChatRows chats={chats} now={now} />
            : <li className="flex items-center gap-1.5 py-1 pl-7 text-xs text-muted"><MessageSquare size={12} aria-hidden="true" />{total ? 'Its chats are pinned above' : 'Ask anything, no folder needed'}</li>}
        </ul>
      )}
    </section>
  );
}

function useNow(ms: number) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => { const id = setInterval(() => setNow(Date.now()), ms); return () => clearInterval(id); }, [ms]);
  return now;
}

/** Gemini's own usage limits, as its usage page shows them; a click opens the details in Settings. */
function UsageBlock() {
  const usage = useApp(s => s.usage);
  if (!hasUsage(usage)) {
    if (!usage?.stale) return null;
    return (
      <Tip label={"Could not read Gemini's usage limits (details in Settings)"}><button type="button" onClick={() => openSettings('usage')}
        className="flex items-baseline justify-between rounded-lg px-2 py-2 text-left text-xs hover:bg-fill">
        <span className="text-text-2">Gemini usage</span>
        <span className="text-muted">Not updated</span>
      </button></Tip>
    );
  }
  const used = Math.min(100, usage.current.used);
  const high = used >= 80;
  const reset = resetText(usage.current.resets);
  const week = usage.weekly && usage.weekly.used >= 0 ? usage.weekly.used : null;
  return (
    <Tip label={usage.stale ? "Gemini's usage limits could not be refreshed after the last reply" : "Gemini's usage limits (details in Settings)"}><button type="button" onClick={() => openSettings('usage')}
      className="flex flex-col gap-1.5 rounded-lg px-2 py-2 text-left text-xs hover:bg-fill">
      <span className="flex items-baseline justify-between">
        <span className="text-text-2">Gemini usage</span>
        <span className={cx('tabular-nums', high ? 'font-medium text-auto' : 'text-text-2')}>
          {usage.current.used}%{usage.stale && <span className="ml-1 font-normal text-muted">(not updated)</span>}
        </span>
      </span>
      <span data-meter className="h-1.5 overflow-hidden rounded-full bg-line" aria-hidden="true">
        <span data-meter-fill className={cx('block h-full rounded-full', high ? 'bg-auto' : 'bg-text-2')} style={{ width: `${used}%` }} />
      </span>
      {(reset || week != null) && (
        <span className="flex justify-between gap-2 text-muted">
          <span className="truncate">{reset}</span>
          {week != null && <span className="shrink-0 tabular-nums">This week {week}%</span>}
        </span>
      )}
    </button></Tip>
  );
}

// One empty list for "not read yet": a new [] in a selector would change on every read and loop forever.
const NO_CHATS: ChatSummary[] = [];

export function Sidebar() {
  const { all, chats, conn, archived } = useApp(useShallow(s => ({ all: s.projects, chats: s.chats, conn: s.conn, archived: s.archived ?? NO_CHATS })));
  const projects = useMemo(() => all.filter(p => !p.plain), [all]);
  const widths = useApp(s => s.widths);
  const [showArchived, setShowArchived] = useState(false);
  const [q, setQ] = useState('');
  // Each time the user comes back to the field, its words are looked for again.
  const [visits, setVisits] = useState(0);
  const search = useSearch(q, !useApp(s => s.palette), visits);
  const [closed, setClosed] = useState<string[]>(() => prefs.get('progravity.closedProjects', []));
  const now = useNow(60_000);
  const toggle = (id: string) => {
    const next = closed.includes(id) ? closed.filter(x => x !== id) : [...closed, id];
    prefs.set('progravity.closedProjects', next);
    setClosed(next);
  };
  const shown = useMemo(() => (q.trim() ? chats.filter(c => matchesSearch(c, q)) : chats), [chats, q]);
  const shownArchived = useMemo(() => (q.trim() ? archived.filter(c => matchesSearch(c, q)) : archived), [archived, q]);
  const pinned = shown.filter(c => c.pinned);
  const cv = connView(conn || '');
  // The title bar's brand sits over this column at its real width: dragged, or squeezed by a small window.
  const column = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const el = column.current!, root = document.documentElement;
    const follow = () => root.style.setProperty('--sidebar-now', `${el.offsetWidth}px`);
    follow();
    const o = new ResizeObserver(follow);
    o.observe(el);
    return () => { o.disconnect(); root.style.removeProperty('--sidebar-now'); };
  }, []);
  return (
    // In a short window (large text) the chat list keeps some height and the sidebar scrolls as a whole.
    <aside ref={column} data-region="sidebar" style={{ width: widths.sidebar, minWidth: COLUMNS.sidebar.min }} className="flex flex-col overflow-y-auto px-2.5 pt-1.5 pb-2.5" aria-label="Projects and chats"
      onKeyDown={e => { if (e.key === 'Escape' && !e.defaultPrevented && useApp.getState().picked.length) { e.preventDefault(); clearPicked(); } }}>

      <button type="button" onClick={() => void newChat()}
        className="flex h-8 items-center gap-2.5 rounded-lg border border-line/80 bg-surface/65 px-2.5 text-sm font-medium text-text shadow-[var(--card-shadow)] transition-colors hover:border-line-2 hover:bg-surface">
        <SquarePen size={14} className="text-text-2" aria-hidden="true" />New chat<span className="ml-auto"><Kbd>Ctrl N</Kbd></span>
      </button>
      <label className="mt-2 flex h-8 items-center gap-2 rounded-lg border border-line/70 bg-fill/80 px-2.5 text-sm text-muted transition-colors focus-within:border-accent/55 focus-within:bg-surface hover:border-line-2">
        <Search size={14} aria-hidden="true" />
        <input
          id="search"
          aria-label="Search chats"
          autoComplete="off"
          spellCheck={false}
          value={q}
          onChange={e => setQ(e.target.value)}
          onFocus={() => setVisits(n => n + 1)}
          onKeyDown={e => { if (e.key === 'Escape') setQ(''); }}
          placeholder="Search chats…"
          className="min-w-0 flex-1 bg-transparent text-[13px] text-text outline-none placeholder:text-muted"
        />
        {q && <button type="button" aria-label="Clear search" onClick={() => setQ('')} className="text-muted hover:text-text"><X size={13} aria-hidden="true" /></button>}
      </label>

      <PickedBar />
      <nav className="quiet-scroll -mr-1.5 mt-4 min-h-24 flex-1 overflow-y-auto pr-1.5" aria-label="Projects">
        <ChatSection label="Pinned" chats={pinned} now={now} open withProject />
        <div className="mb-1 flex items-center justify-between pr-0.5 pl-2">
          <span className="text-xs font-medium text-muted">Projects</span>
          <IconButton label="Add project folder" onClick={() => void addProject()} tipSide="right"><FolderPlus size={14} /></IconButton>
        </div>
        {projects.map(p => {
          const list = shown.filter(c => c.project === p.id && !c.pinned);
          if (q.trim() && !list.length) return null;
          return <ProjectItem key={p.id} p={p} chats={list} now={now} open={!!q.trim() || !closed.includes(p.id)} toggle={() => toggle(p.id)} />;
        })}
        {!projects.length && !q.trim() && <p className="px-2 py-1 text-xs leading-relaxed text-muted">Add a folder to work on its files with Gemini.</p>}
        <PlainChats chats={shown.filter(c => c.project === PLAIN && !c.pinned)} now={now} searching={!!q.trim()}
          open={!!q.trim() || !closed.includes(PLAIN)} toggle={() => toggle(PLAIN)} />
        <ChatSection label="Archived" withProject chats={shownArchived} now={now} open={showArchived || !!q.trim()} toggle={() => setShowArchived(!showArchived)} />
        {q.trim() && !shown.length && !shownArchived.length && <p className="px-2 py-1 text-xs text-muted">No chat titles match.</p>}
        <FoundInMessages search={search} />
      </nav>

      <div className="mt-2 flex flex-col gap-0.5 border-t border-line pt-2">
        {cv.state !== 'ok' && (
          <Tip label={conn}><div data-conn={cv.state} className="flex min-h-8 items-center gap-2.5 px-2 text-xs text-text-2">
            <span className={cx('size-2 shrink-0 rounded-full', DOT[cv.state])} aria-hidden="true" />
            <span className="min-w-0 flex-1 leading-snug">{cv.text}</span>
            {cv.action && <Button className="h-6 px-2 text-xs" onClick={showGemini}>{cv.action}</Button>}
          </div></Tip>
        )}
        <UsageBlock />
        <div className="flex items-center gap-1">
          <div className="flex min-w-0 flex-1 flex-col"><AccountMenu connected={cv.state === 'ok' ? cv.text : undefined} /></div>
          <IconButton label="Settings (Ctrl ,)" tipSide="top" onClick={() => openSettings()} className="size-8 rounded-lg text-text-2">
            <Settings size={16} />
          </IconButton>
        </div>
      </div>
    </aside>
  );
}
