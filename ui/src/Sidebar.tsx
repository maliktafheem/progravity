// The sidebar: the ways to start and to find something, what waits for the user, and the projects with their chats.
import { memo, useEffect, useMemo, useRef, useState, type ReactElement } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Toolbar } from '@base-ui/react/toolbar';
import { Archive, ArchiveRestore, Bell, ChevronRight, Clock, Ellipsis, ExternalLink, FlaskConical, Folder, FolderInput, FolderOpen, FolderPlus, GitBranch, GitFork, History, House, Pencil, Pin, PinOff, Search, Settings, SquarePen, Trash, X } from 'lucide-react';
import type { ChatSummary, Project } from './tauri';
import { Bar, Brand, SidebarToggle } from './Chrome';
import { age, bulkPlan, chatMark, COLUMNS, CONN_MARK, connView, otherChats, PERM_ICON, PERMS, pickRange, PLAIN, togglePick, waitingChats } from './logic';
import { addProject, needsYou, scheduleMissed, worksIn, clearPicked, deleteChat, jumpToChat, newChat, openHandoffDialog, openProjectFolder, openRewindDialog, openSettings, openWorktreeCreate, openWorktreeHandoff, organizeChat, organizePicked, prefs, removeProject, selectChat, selectProject, setPalette, useApp, openHarnessStart, openMain, setMain } from './store';
import { Button, cx, IconButton, StatusMark, Tip } from './ui';
import { AccountMenu } from './Accounts';
import { StartMain } from './MainChat';
import { ConnHelp } from './Launch';

/** The right end of a row: what it shows gives way to its menu while the pointer or focus is on the row. */
const ASIDE = 'shrink-0 group-focus-within:invisible group-hover:invisible group-has-data-popup-open:invisible';

/** An inline "are you sure" row: Escape or Cancel goes back. `note` says what can be brought back. */
export function Confirm({ text, note, action, onDo, onCancel, className }: { text: string; note?: string; action: string; onDo: () => void; onCancel: () => void; className?: string }) {
  return (
    <div role="group" aria-label={note ? `${text} ${note}` : text} onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); onCancel(); } }}
      className={cx('flex flex-wrap items-center justify-end gap-1.5 rounded-lg border border-line-2 bg-panel p-2.5 text-sm', className)}>
      <span className="min-w-0 basis-full pb-1 font-semibold text-text">{text}{note && <span className="mt-1 block text-xs font-normal text-text-2">{note}</span>}</span>
      <Button className="btn-sm" onClick={onCancel}>Cancel</Button>
      <Button className="btn-sm text-bad" onClick={onDo} autoFocus>{action}</Button>
    </div>
  );
}

/** A chat's own menu: rename, pin, move to another project, archive, delete. A chat without a project
 *  can move into one, taking its files along; a project's chat never moves out to Chats.
 *  Popup body mounts only while open so 200 sidebar rows never mount 200 store-subscribed menu portals. */
export function ChatMenu({ c, main, running, onRename, onDelete, className }: { c: ChatSummary; main?: boolean; running: boolean; onRename: () => void; onDelete: () => void; className?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <Menu.Root open={open} onOpenChange={setOpen}>
      <Menu.Trigger aria-label={`More for ${c.title || 'this chat'}`}
        className={cx('icon-btn', className)}>
        <Ellipsis size={16} />
      </Menu.Trigger>
      {open && <ChatMenuBody c={c} main={main} running={running} onRename={onRename} onDelete={onDelete} />}
    </Menu.Root>
  );
}

function ChatMenuBody({ c, main, running, onRename, onDelete }: { c: ChatSummary; main?: boolean; running: boolean; onRename: () => void; onDelete: () => void }) {
  const others = useApp(useShallow(s => s.projects.filter(p => p.id !== c.project && !p.plain)));
  const plain = c.project === PLAIN;
  const developer = useApp(s => s.developer);
  // Rename and Delete replace the row with a field or a confirmation that takes the focus itself;
  // the menu must not hand it back to its (then gone) button, which would land in the message box.
  const swap = useRef(false);
  const swapTo = (f: () => void) => () => { swap.current = true; f(); };
  return (
    <Menu.Portal>
      <Menu.Positioner side="bottom" align="end" sideOffset={4} className="z-50 outline-none">
        <Menu.Popup finalFocus={() => !swap.current} className="pop w-[272px] py-1.5">
          <Menu.Item className="menu-item" style={{ gridTemplateColumns: '16px 1fr auto' }} onClick={swapTo(onRename)}><Pencil size={14} className="mt-0.5" />Rename<span className="text-xs text-muted">F2</span></Menu.Item>
          {!c.archived && !plain && (
            <Menu.Item className="menu-item" onClick={() => void setMain(c.project, main ? null : c.id)}>
              <House size={14} className="mt-0.5" aria-hidden="true" />
              <span>{main ? 'Make it an ordinary chat' : 'Make it the main chat'}{!main && <span className="block text-xs text-muted">Clicking the project opens it.</span>}</span>
            </Menu.Item>
          )}
          {!c.archived && !main && (
            <Menu.Item className="menu-item" onClick={() => void organizeChat({ pinned: !c.pinned }, c.id)}>
              {c.pinned ? <PinOff size={14} className="mt-0.5" /> : <Pin size={14} className="mt-0.5" />}{c.pinned ? 'Unpin' : 'Pin'}
            </Menu.Item>
          )}
          <Menu.SubmenuRoot>
            <Menu.SubmenuTrigger className="menu-item" disabled={running || !!c.worktree || !others.length}
              style={{ gridTemplateColumns: '16px 1fr auto' }}>
              <FolderInput size={14} className="mt-0.5" />
              <span>Move to project{(running || c.worktree || plain) && <span className="block text-xs text-muted">{running ? 'Not while Gemini works in it.' : c.worktree ? 'Remove its worktree first.' : others.length ? 'Its files go with it.' : 'Add a project first.'}</span>}</span>
              <ChevronRight size={14} className="mt-0.5 text-muted" />
            </Menu.SubmenuTrigger>
            <Menu.Portal>
              <Menu.Positioner side="right" align="start" sideOffset={2} className="z-50 outline-none">
                <Menu.Popup className="pop max-h-[min(360px,var(--available-height))] w-[220px] overflow-y-auto py-1.5">
                  {others.map(p => (
                    <Menu.Item key={p.id} className="menu-item" onClick={() => void organizeChat({ project: p.id }, c.id)}>
                      <Folder size={14} className="mt-0.5" /><span className="truncate">{p.name}</span>
                    </Menu.Item>
                  ))}
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.SubmenuRoot>
          {c.worktree && (
            <Menu.Item className="menu-item" disabled={running} onClick={() => openWorktreeHandoff(c.id)}>
              <GitBranch size={14} className="mt-0.5" aria-hidden="true" />
              <span>Bring the worktree back{running && <span className="block text-xs text-muted">Not while Gemini works in it.</span>}</span>
            </Menu.Item>
          )}
          {developer && !plain && (
            <Menu.Item className="menu-item" onClick={() => void openHarnessStart(c.id, c.project)}>
              <FlaskConical size={14} className="mt-0.5" aria-hidden="true" />Tune the harness with this task
            </Menu.Item>
          )}
          <Menu.Item className="menu-item" onClick={() => openRewindDialog(c.id)}>
            <History size={14} className="mt-0.5" aria-hidden="true" />Go back to an earlier point
          </Menu.Item>
          <Menu.Item className="menu-item" onClick={() => openHandoffDialog(c.id, 'fork')}>
            <GitFork size={14} className="mt-0.5" aria-hidden="true" />Continue in a new chat
          </Menu.Item>
          <Menu.Item className="menu-item" onClick={() => void organizeChat({ archived: !c.archived }, c.id)}>
            {c.archived ? <ArchiveRestore size={14} className="mt-0.5" /> : <Archive size={14} className="mt-0.5" />}{c.archived ? 'Unarchive' : 'Archive'}
          </Menu.Item>
          <Menu.Separator className="mx-3 my-1.5 h-px bg-line" />
          {/* A running chat cannot be deleted: its reply is still being saved into it. */}
          <Menu.Item className="menu-item text-bad" disabled={running} onClick={swapTo(onDelete)}>
            <Trash size={14} className="mt-0.5" />
            <span>Delete{running && <span className="block text-xs text-muted">Not while Gemini works in it.</span>}</span>
          </Menu.Item>
        </Menu.Popup>
      </Menu.Positioner>
    </Menu.Portal>
  );
}

export function RenameRow({ c, done, className }: { c: ChatSummary; done: () => void; className?: string }) {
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
      className={cx('h-8 w-full rounded-lg border border-accent bg-surface px-2 text-sm text-text outline-none', className)} />
  );
}

/** The chats in the sidebar's order, as shown (folded projects and sections left out). */
const shownChats = () => [...document.querySelectorAll<HTMLElement>('[data-chat-row]')].map(el => el.dataset.chatRow!);

/** Ctrl-click (or Ctrl+Space) adds or removes a chat; Shift-click (or Shift+Space) picks a run of them. */
function pick(id: string, range: boolean) {
  if (range) useApp.setState(s => ({ picked: pickRange(shownChats(), s.pickFrom ?? s.chat, id), pickFrom: s.pickFrom ?? s.chat }));
  else useApp.setState(s => ({ picked: togglePick(s.picked, id, s.chat, shownChats()), pickFrom: id }));
}

const BAR_BUTTON = 'icon-btn size-7 data-disabled:opacity-45';

/** Shown while chats are picked: Move to project, Archive (or Unarchive when all are archived) and Clear.
 *  One Tab stop; Left and Right move between its buttons and wrap around (Base UI Toolbar). */
function PickedBar() {
  const { picked, all: allProjects, chats, archived } = useApp(useShallow(s => ({ picked: s.picked, all: s.projects, chats: s.chats, archived: s.archived })));
  if (!picked.length) return null;
  const projects = allProjects.filter(p => !p.plain);
  const all = [...chats, ...(archived ?? [])];
  const restore = bulkPlan(all, picked, [], 'archive').restore;
  const n = picked.length === 1 ? '1 chat selected' : `${picked.length} chats selected`;
  return (
    <Toolbar.Root aria-label="Selected chats" className="mx-2 mb-1 flex h-9 shrink-0 items-center gap-0.5 rounded-lg border border-line-2 bg-panel pr-1 pl-2.5 text-xs">
      <span role="status" className="min-w-0 flex-1 truncate text-text-2">{n}</span>
      <Menu.Root>
        <Tip label="Move to project"><Menu.Trigger render={<Toolbar.Button />} aria-label="Move to project" disabled={!projects.length} className={BAR_BUTTON}>
          <FolderInput size={14} />
        </Menu.Trigger></Tip>
        <Menu.Portal>
          <Menu.Positioner side="bottom" align="end" sideOffset={4} className="z-50 outline-none">
            <Menu.Popup className="pop max-h-[min(360px,var(--available-height))] w-[220px] overflow-y-auto py-1.5">
              {projects.map(p => (
                <Menu.Item key={p.id} className="menu-item" onClick={() => void organizePicked('move', p.id)}>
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
      <span role="img" aria-label={name} data-loose className={cx(ASIDE, c.permission === 'full_access' ? 'text-bad' : 'text-muted')}><Icon size={13} aria-hidden="true" /></span>
    </Tip>
  );
}

const ChatRow = memo(function ChatRow({ c, now, withProject, main, inside }: { c: ChatSummary; now: number; withProject?: boolean; /** The main chat of its project. */ main?: boolean; /** Under its project's name. */ inside?: boolean }) {
  // Pinned and archived chats sit outside their project, so they name it.
  const project = useApp(s => withProject ? s.projects.find(p => p.id === c.project)?.name : undefined);
  const { active, isRunning, status, says, picked } = useApp(useShallow(s => {
    const liveHere = s.running === c.id ? s.live : null;
    const mark = chatMark(c, { waiting: waitingChats([c], s.running, liveHere, s.asks, s.others), running: s.running, others: s.others, stands: s.stands, open: s.chat, now: 0 });
    return { active: s.chat === c.id, isRunning: worksIn(s, c.id), status: mark?.status, says: mark?.says ?? '', picked: s.picked.includes(c.id) };
  }));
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
          note={c.unread_file ? 'Its file stays in Progravity’s data folder.' : c.worktree ? 'You can bring the chat back here for 30 days, without its worktree.' : 'You can bring it back here for 30 days.'} action="Delete" onDo={() => void deleteChat(c.id)} onCancel={back} />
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
        className={cx('flex h-8 w-full items-center gap-2 rounded-[7px] pr-2 text-left text-sm transition-colors duration-100', inside ? INDENT : 'pl-2',
          picked ? 'bg-accent/12 text-text shadow-[inset_0_0_0_1px_var(--accent)]' : active ? 'bg-nav text-text' : 'text-text-2 hover:bg-fill hover:text-text')}
      >
        {picked && <span className="sr-only">Selected: </span>}
        {main && <House size={14} className="shrink-0 text-muted" aria-hidden="true" />}
        <span data-title className={cx('min-w-0 flex-1 truncate', status === 'new' && 'font-semibold text-text')}>{c.title || 'Untitled chat'}</span>
        <LooseMode c={c} />
        {c.worktree && (
          <Tip label={`Worktree: ${c.worktree.branch}`}>
            <span role="img" aria-label={`Worktree ${c.worktree.branch}`} className={cx(ASIDE, 'text-muted')}><GitBranch size={13} aria-hidden="true" /></span>
          </Tip>
        )}
        {project && <span className={cx(ASIDE, 'max-w-[40%] truncate text-xs text-muted')}>{project}</span>}
        {status ? <Tip label={says}><span className={cx(ASIDE, 'flex')}><StatusMark status={status} label={says} /></span></Tip>
          : <span className={cx(ASIDE, 'text-xs text-muted tabular-nums')}>{age(c.updated, now)}</span>}
      </button></Tip>
      <ChatMenu c={c} main={main} running={isRunning} onRename={() => setMode('rename')} onDelete={() => setMode('confirm')}
        className="invisible absolute top-0.5 right-0.5 size-7 group-focus-within:visible group-hover:visible data-popup-open:visible" />
    </li>
  );
});

/** A project's chats stand under its name, not under its icon, so that the names stand out to their left. */
const INDENT = 'pl-[30px]';

/** So many chats of a list are drawn at first, and with each Show more. A row costs time with every change of the
 *  list, and a history has no upper limit. */
const ROWS = 50;

/** The newest chats of a list, the open one wherever it stands, and the rest on request. */
function ChatRows({ chats, now, withProject, inside }: { chats: ChatSummary[]; now: number; withProject?: boolean; inside?: boolean }) {
  const [limit, setLimit] = useState(ROWS);
  const at = useApp(s => (chats.length > limit ? chats.findIndex((c, i) => i >= limit && c.id === s.chat) : -1));
  const left = chats.length - limit;
  return (
    <>
      {chats.slice(0, limit).map(c => <ChatRow key={c.id} c={c} now={now} withProject={withProject} inside={inside} />)}
      {at >= 0 && <ChatRow key={chats[at].id} c={chats[at]} now={now} withProject={withProject} inside={inside} />}
      {left > 0 && (
        <li>
          <button type="button" data-more-chats onClick={() => setLimit(limit + ROWS)} className={cx('flex h-7 w-full items-center rounded-[7px] pr-2 text-left text-xs text-muted hover:bg-fill hover:text-text', inside ? INDENT : 'pl-2')}>
            {left > ROWS ? `Show ${ROWS} more (${left} left)` : `Show ${left} more`}
          </button>
        </li>
      )}
    </>
  );
}

/** The parts of the list: each starts under a hairline, and its name is the strongest line in it. */
const PART = 'mt-3 border-t border-line pt-2 first:mt-0';
const HEAD = 'group flex h-[30px] items-center gap-0.5 rounded-[7px] pr-0.5 text-sm font-semibold text-text';
const HOVER = 'invisible size-[26px] group-focus-within:visible group-hover:visible data-popup-open:visible';

/** The arrow of a project: it folds its chats, and only shows itself on the row the user is at. `icon` stands there otherwise. */
function Fold({ open, toggle, label, icon }: { open: boolean; toggle: () => void; label: string; icon: ReactElement }) {
  return (
    <button type="button" onClick={toggle} aria-expanded={open} aria-label={label} className="flex h-full w-[30px] shrink-0 items-center justify-center rounded-[7px] text-muted hover:text-text">
      <span className="group-focus-within:hidden group-hover:hidden" aria-hidden="true">{icon}</span>
      <ChevronRight size={14} className={cx('hidden transition-transform group-focus-within:block group-hover:block', open && 'rotate-90')} aria-hidden="true" />
    </button>
  );
}

const INSIDE = { you: 'A chat in it waits for you', work: 'Gemini works in it', bad: 'A reply in it did not finish', hold: 'Something in it waits until you continue', new: 'A new reply in it', todo: 'Something in it waits its turn' } as const;
/** A folded list still says that something in it waits, works, was cut off, holds a message or is unread: the most pressing one. */
function Inside({ chats, className }: { chats: ChatSummary[]; className?: string }) {
  const status = useApp(s => otherChats(chats, { waiting: waitingChats(chats, s.running, s.live, s.asks, s.others), running: s.running, others: s.others, stands: s.stands, open: null, now: 0 })[0]?.status);
  return status ? <Tip label={INSIDE[status]}><span className={cx('mr-1 flex', className)}><StatusMark status={status} label={INSIDE[status]} /></span></Tip> : null;
}

/** The name of a part of the list. It folds the part; its arrow shows on the row the user is at, and while it is folded. */
function PartName({ label, name, count, open, toggle }: { label: string; name?: string; count?: number; open: boolean; toggle: () => void }) {
  return (
    <button type="button" onClick={toggle} aria-expanded={open} aria-label={name} className="flex h-full min-w-0 flex-1 items-center gap-1.5 rounded-[7px] px-2 text-left hover:text-text">
      {label}{!!count && <span className="text-xs font-normal text-muted tabular-nums">{count}</span>}
      <ChevronRight size={12} className={cx('shrink-0 transition-transform', open ? 'invisible rotate-90 group-focus-within:visible group-hover:visible' : '')} aria-hidden="true" />
    </button>
  );
}

/** A part with chats of any project: Pinned at the top, Archived (folded) at the end. */
function ChatSection({ label, chats, now, open, toggle }: { label: string; chats: ChatSummary[]; now: number; open: boolean; toggle: () => void }) {
  if (!chats.length) return null;
  return (
    <section className={PART}>
      <div className={HEAD}>
        <PartName label={label} count={chats.length} open={open} toggle={toggle} />
        {!open && <Inside chats={chats} />}
      </div>
      {open && <ul className="flex flex-col gap-px"><ChatRows chats={chats} now={now} withProject /></ul>}
    </section>
  );
}

function ProjectItem({ p, chats, now, open, toggle }: { p: Project; chats: ChatSummary[]; now: number; open: boolean; toggle: () => void }) {
  const main = chats.find(c => c.id === p.main_chat);
  // Removing the project deletes its archived chats too.
  const all = useApp(s => s.chats.filter(c => c.project === p.id).length + (s.archived ?? []).filter(c => c.project === p.id).length);
  const hasRunning = useApp(s => s.chats.some(c => c.project === p.id && worksIn(s, c.id)));
  const [confirm, setConfirm] = useState(false);
  const head = useRef<HTMLButtonElement>(null);
  if (confirm) {
    return (
      <section className="mt-1.5">
        <Confirm action="Remove" onDo={() => void removeProject(p.id)}
          text={`Remove ${p.name}${all ? ` and delete its ${all === 1 ? 'chat' : `${all} chats`} here and in Gemini` : ''}?`}
          note={`${all ? `You can bring ${all === 1 ? 'the chat' : 'the chats'} back here for 30 days. ` : ''}Its schedules, named actions and permission rules go for good. Your files stay where they are.`}
          onCancel={() => { setConfirm(false); requestAnimationFrame(() => head.current?.focus()); }} />
      </section>
    );
  }
  return (
    <section className="mt-1.5 first:mt-0">
      <div className="group flex h-8 items-center rounded-[7px] pr-0.5 text-sm font-medium text-text">
        <Fold open={open} toggle={toggle} label={`Chats of ${p.name}`} icon={open ? <FolderOpen size={14} /> : <Folder size={14} />} />
        <Tip label={p.path}><button ref={head} type="button" onClick={() => { if (!open) toggle(); clearPicked(); void openMain(p.id); }}
          className="h-full min-w-0 flex-1 truncate text-left">{p.name}</button></Tip>
        {!open && <Inside chats={chats} className="group-focus-within:hidden group-hover:hidden" />}
        <Menu.Root>
          <Menu.Trigger aria-label={`More for ${p.name}`} className={cx('icon-btn', HOVER)}><Ellipsis size={14} /></Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner side="bottom" align="start" sideOffset={4} className="z-50 outline-none">
              <Menu.Popup className="pop w-[288px] py-1.5">
                <Menu.Item className="menu-item" onClick={() => void newChat(p.id)}>
                  <SquarePen size={14} className="mt-0.5" />New chat
                </Menu.Item>
                <Menu.Item className="menu-item" onClick={() => openWorktreeCreate(p.id)}>
                  <GitBranch size={14} className="mt-0.5" aria-hidden="true" />
                  <span>New chat in a worktree<span className="block text-xs text-muted">Its own copy of the files, on its own branch</span></span>
                </Menu.Item>
                <Menu.Item className="menu-item" onClick={() => void openProjectFolder(p.id)}>
                  <ExternalLink size={14} className="mt-0.5" aria-hidden="true" />
                  <span className="min-w-0">Open the folder<span className="block truncate font-mono text-xs text-muted">{p.path}</span></span>
                </Menu.Item>
                <Menu.Separator className="mx-3 my-1.5 h-px bg-line" />
                {/* Removing a project deletes its chats from the app, so it is confirmed, and not while one of them runs. */}
                <Menu.Item className="menu-item text-bad" disabled={hasRunning} onClick={() => setConfirm(true)}>
                  <X size={14} className="mt-0.5" />
                  <span>Remove from Progravity<span className="block text-xs text-muted">{hasRunning ? 'Not while Gemini works in one of its chats' : 'Deletes its chats, keeps its files'}</span></span>
                </Menu.Item>
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
        <IconButton label={`New chat in ${p.name}`} onClick={() => void newChat(p.id)} className={HOVER} tipSide="right"><SquarePen size={14} /></IconButton>
      </div>
      {open && (
        <ul className="flex flex-col gap-px">
          {main ? <ChatRow c={main} now={now} main /> : <StartMain p={p} />}
          <ChatRows chats={main ? chats.filter(c => c !== main) : chats} now={now} inside />
        </ul>
      )}
    </section>
  );
}

/** Chats without a project: quick questions and one-off work, each in a folder of its own. */
function PlainChats({ chats, now, open, toggle }: { chats: ChatSummary[]; now: number; open: boolean; toggle: () => void }) {
  const total = useApp(s => s.chats.filter(c => c.project === PLAIN).length);
  return (
    <section className={PART}>
      <div className={HEAD}>
        <Tip label="Chats without a project. Each keeps its files in a folder of its own"><PartName label="Chats" name="Chats without a project" open={open} toggle={toggle} /></Tip>
        {!open && <Inside chats={chats} />}
        <IconButton label="New chat without a project" onClick={() => void newChat(PLAIN)} tipSide="right" className="size-[26px]"><SquarePen size={14} /></IconButton>
      </div>
      {open && (
        <ul className="flex flex-col gap-px">
          {chats.length ? <ChatRows chats={chats} now={now} />
            : <li className="px-2 py-1 text-xs text-muted">{total ? 'Its chats are pinned above' : 'Ask anything, no folder needed'}</li>}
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

const NAV = 'flex h-8 w-full items-center gap-2.5 rounded-[7px] px-2 text-left text-sm text-text-2 transition-colors hover:bg-fill hover:text-text data-popup-open:bg-nav data-popup-open:text-text';

/** The chats that wait for the user, in one place. With one, a click goes there; with several, it lists them. */
function WaitingForYou() {
  const chats = useApp(useShallow(s => needsYou(s).map(id => s.chats.find(c => c.id === id)).filter(c => !!c)));
  const projects = useApp(s => s.projects);
  const row = <><Bell size={16} aria-hidden="true" /><span className="min-w-0 flex-1 truncate">Waiting for you</span></>;
  if (chats.length === 1) {
    return (
      <Tip label={`Open ${chats[0].title || 'Untitled chat'} (Ctrl+Alt+A)`} side="right">
        <button type="button" data-waiting-nav onClick={() => void jumpToChat(chats[0])} className={NAV}>{row}<Count n={1} /></button>
      </Tip>
    );
  }
  return (
    <Menu.Root>
      <Menu.Trigger data-waiting-nav className={NAV}>{row}{chats.length > 0 && <Count n={chats.length} />}</Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner side="right" align="start" sideOffset={6} className="z-50 outline-none">
          <Menu.Popup aria-label="Waiting for you" className="pop max-h-[min(420px,var(--available-height))] w-[300px] overflow-y-auto py-1.5">
            {chats.map(c => (
              <Menu.Item key={c.id} className="menu-item" onClick={() => void jumpToChat(c)}>
                <StatusMark status="you" className="mt-px" />
                <span className="min-w-0"><span className="block truncate">{c.title || 'Untitled chat'}</span><span className="block truncate text-xs text-muted">{projects.find(p => p.id === c.project && !p.plain)?.name ?? 'Without a project'}</span></span>
              </Menu.Item>
            ))}
            {!chats.length && <p className="px-4 py-2 text-sm text-text-2">Nothing waits for you.<span className="mt-1 block text-xs text-muted">When Gemini asks a question or needs your approval, in any chat, you find it here.</span></p>}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
const Count = ({ n }: { n: number }) => <span className="min-w-5 shrink-0 rounded-full bg-you px-1.5 text-center text-xs leading-[18px] font-semibold text-white tabular-nums">{n}</span>;

/** Compact switcher for chats actively running in parallel so multi-chat users can jump straight to any live run. */
function WorkingChats() {
  const chats = useApp(useShallow(s => {
    const ids = new Set<string>();
    if (s.running) ids.add(s.running);
    for (const id of Object.keys(s.others)) ids.add(id);
    for (const [id, at] of Object.entries(s.stands)) if (at.is === 'works') ids.add(id);
    for (const id of needsYou(s)) ids.delete(id); // "Waiting for you" has them
    if (ids.size === 0 || (ids.size === 1 && s.chat && ids.has(s.chat))) return [] as ChatSummary[];
    return [...ids].map(id => s.chats.find(c => c.id === id)).filter((c): c is ChatSummary => !!c);
  }));
  const projects = useApp(s => s.projects);
  if (!chats.length) return null;
  const row = <><StatusMark status="work" /><span className="min-w-0 flex-1 truncate">Working</span></>;
  const badge = <span className="min-w-5 shrink-0 rounded-full bg-fill px-1.5 text-center text-xs leading-[18px] font-semibold text-text-2 tabular-nums">{chats.length}</span>;
  if (chats.length === 1) {
    return (
      <Tip label={`Open ${chats[0].title || 'Untitled chat'}`} side="right">
        <button type="button" data-working-nav onClick={() => void jumpToChat(chats[0])} className={NAV}>{row}{badge}</button>
      </Tip>
    );
  }
  return (
    <Menu.Root>
      <Menu.Trigger data-working-nav className={NAV}>{row}{badge}</Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner side="right" align="start" sideOffset={6} className="z-50 outline-none">
          <Menu.Popup aria-label="Working chats" className="pop max-h-[min(420px,var(--available-height))] w-[300px] overflow-y-auto py-1.5">
            {chats.map(c => (
              <Menu.Item key={c.id} className="menu-item" onClick={() => void jumpToChat(c)}>
                <StatusMark status="work" className="mt-px" />
                <span className="min-w-0"><span className="block truncate">{c.title || 'Untitled chat'}</span><span className="block truncate text-xs text-muted">{projects.find(p => p.id === c.project && !p.plain)?.name ?? 'Without a project'}</span></span>
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

// One empty list for "not read yet": a new [] in a selector would change on every read and loop forever.
const NO_CHATS: ChatSummary[] = [];

export function Sidebar() {
  const missed = useApp(scheduleMissed);
  const { all, chats, conn, archived } = useApp(useShallow(s => ({ all: s.projects, chats: s.chats, conn: s.conn, archived: s.archived ?? NO_CHATS })));
  const projects = useMemo(() => all.filter(p => !p.plain), [all]);
  const width = useApp(s => s.widths.sidebar);
  const fresh = useApp(s => !s.chat);
  const [showArchived, setShowArchived] = useState(false);
  const [closed, setClosed] = useState<string[]>(() => prefs.get('progravity.closedProjects', []));
  const now = useNow(60_000);
  const toggle = (id: string) => {
    const next = closed.includes(id) ? closed.filter(x => x !== id) : [...closed, id];
    prefs.set('progravity.closedProjects', next);
    setClosed(next);
  };
  const mains = useMemo(() => new Set(all.map(p => p.main_chat)), [all]);
  const pinned = chats.filter(c => c.pinned && !mains.has(c.id));
  const cv = connView(conn || '');
  const isOpen = (id: string) => !closed.includes(id);
  return (
    // In a short window (large text) the chat list keeps some height and the sidebar scrolls as a whole.
    <aside data-region="sidebar" style={{ width, minWidth: COLUMNS.sidebar.min }} className="flex flex-col overflow-y-auto border-r border-line bg-frame" aria-label="Projects and chats"
      onKeyDown={e => { if (e.key === 'Escape' && !e.defaultPrevented && useApp.getState().picked.length) { e.preventDefault(); clearPicked(); } }}>
      <Bar className="justify-between pr-2 pl-4"><Brand /><SidebarToggle /></Bar>
      <div className="flex shrink-0 flex-col gap-px px-2 pt-1 pb-2">
        <button type="button" onClick={() => void newChat()} className={cx(NAV, fresh && 'bg-nav text-text')}><SquarePen size={16} aria-hidden="true" /><span className="min-w-0 flex-1 truncate">New chat</span><span className="text-xs text-muted">Ctrl N</span></button>
        <button type="button" aria-haspopup="dialog" onClick={() => setPalette(true)} className={NAV}><Search size={16} aria-hidden="true" /><span className="min-w-0 flex-1 truncate">Search</span><span className="text-xs text-muted">Ctrl K</span></button>
        <WaitingForYou />
        <WorkingChats />
        <button type="button" onClick={() => openSettings('schedules')} className={NAV}><Clock size={16} aria-hidden="true" /><span className="min-w-0 flex-1 truncate">Schedules</span>{missed && <StatusMark status="bad" label="A scheduled run did not finish" size={14} />}</button>
      </div>
      <PickedBar />
      <nav className="quiet-scroll min-h-24 flex-1 overflow-y-auto px-2 pt-1 pb-3" aria-label="Projects">
        <ChatSection label="Pinned" chats={pinned} now={now} open={isOpen('pinned')} toggle={() => toggle('pinned')} />
        <section className={PART}>
          <div className={HEAD}>
            <h2 className="min-w-0 flex-1 px-2">Projects</h2>
            {projects.length > 0 && <IconButton label="Add a project folder" onClick={() => void addProject()} tipSide="right" className="size-[26px]"><FolderPlus size={14} /></IconButton>}
          </div>
          {projects.map(p => (
            <ProjectItem key={p.id} p={p} chats={chats.filter(c => c.project === p.id && (!c.pinned || mains.has(c.id)))} now={now} open={isOpen(p.id)} toggle={() => toggle(p.id)} />
          ))}
          {!projects.length && (
            <button type="button" onClick={() => void addProject()} className="flex h-8 w-full items-center gap-2 rounded-[7px] px-2 text-left text-sm text-text-2 hover:bg-fill hover:text-text">
              <FolderPlus size={14} aria-hidden="true" />Add a project folder
            </button>
          )}
        </section>
        <PlainChats chats={chats.filter(c => c.project === PLAIN && !c.pinned)} now={now} open={isOpen(PLAIN)} toggle={() => toggle(PLAIN)} />
        <ChatSection label="Archived" chats={archived} now={now} open={showArchived} toggle={() => setShowArchived(!showArchived)} />
      </nav>
      <div className="flex shrink-0 flex-col border-t border-line px-2 py-2">
        {cv.state !== 'ok' && (
          <Tip label={conn}><div data-conn={cv.state} className="flex items-start gap-2.5 px-2 pt-1.5 pb-2.5 text-xs text-text-2">
            <StatusMark status={CONN_MARK[cv.state]} />
            <span className="flex min-w-0 flex-1 flex-col items-start gap-2">
              <span>{cv.text}</span>
              <ConnHelp cv={cv} />
            </span>
          </div></Tip>
        )}
        <div className="flex items-center gap-1">
          <div className="flex min-w-0 flex-1 flex-col"><AccountMenu connected={cv.state === 'ok' ? cv.text : undefined} /></div>
          <IconButton label="Settings (Ctrl ,)" tipSide="top" onClick={() => openSettings()} className="size-9"><Settings size={16} /></IconButton>
        </div>
      </div>
    </aside>
  );
}
