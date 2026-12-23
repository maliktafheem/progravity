// Command palette (Ctrl+K): jump to any chat (including archived) or to a message in one, or run an app action.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Dialog } from '@base-ui/react/dialog';
import {
  Archive, BookOpen, Clock, FileSearch2, FlaskConical, Folder, FolderOpen, FolderPlus, Gauge, GitBranch, GitFork, Globe, Hand, HardDrive, History, Info, Keyboard, MessageSquare, MessageSquareText, Monitor, Moon,
  PanelLeft, Play, Search, Settings, Shield, ShieldCheck, Shrink, SlidersHorizontal, SquarePen, SquareTerminal, Sun, Target, UnfoldVertical, Users,
} from 'lucide-react';
import type { ChatSummary, FoundMessage } from './tauri';
import { Excerpt, useSearch } from './Found';
import { age, dayText, fileCount, filesText, orderedChats, PLAIN, rankPalette, waitingChats, type PaletteMatchable } from './logic';
import {
  addContextFolder, jumpToChat, jumpToNextWaiting, MAX_CONTEXT_FOLDERS, newChat, openDataFolder, openGoalSetup, openHandoffDialog, openFound, openHarnessStart, openRewindDialog, openSettings, openWorktreeCreate, openWorktreeHandoff, reviewChanges,
  setPalette, setTheme, showGemini, switchProject, toggleExpandedWork, toggleSidebar, toggleTerminal, useApp,
} from './store';
import { cx } from './ui';

const EMPTY_ARCHIVED: ChatSummary[] = [];
const MESSAGES = 'In messages';

interface PaletteItem extends PaletteMatchable {
  id: string;
  group: 'Actions' | 'Chats' | 'Projects' | typeof MESSAGES;
  icon: typeof Search;
  shortcut?: string;
  badge?: string;
  tone?: string;
  excerpt?: FoundMessage['excerpt'];
  run: () => void;
}

export function CommandPalette() {
  const open = useApp(s => s.palette);
  const inputRef = useRef<HTMLInputElement>(null);
  return (
    <Dialog.Root open={open} onOpenChange={next => {
      setPalette(next);
      if (!next && useApp.getState().view === 'chat') requestAnimationFrame(() => document.getElementById('prompt')?.focus());
    }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup initialFocus={inputRef} aria-label="Command palette"
          className="pop fixed top-[14%] left-1/2 z-50 flex max-h-[min(520px,72vh)] w-[min(540px,calc(100vw-32px))] -translate-x-1/2 flex-col overflow-hidden">
          <Dialog.Title className="sr-only">Command palette</Dialog.Title>
          <Items inputRef={inputRef} />
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** The search and its list. Mounted only while the palette is open: shut, it reads and builds nothing. */
function Items({ inputRef }: { inputRef: RefObject<HTMLInputElement | null> }) {
  const { projects, chats, archived, chat, project, running, expandedWork, sidebar, git, terminalOpen, developer } = useApp(useShallow(s => ({
    projects: s.projects, chats: s.chats, archived: s.archived ?? EMPTY_ARCHIVED, chat: s.chat, project: s.project,
    running: s.running, expandedWork: s.expandedWork, sidebar: s.sidebar, git: s.git, terminalOpen: s.terminalOpen,
    developer: s.developer,
  })));
  const [query, setQuery] = useState('');
  // The chosen row by its id: results that come in later do not move the choice.
  const [picked, setPicked] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const waitingIds = useApp(useShallow(s => waitingChats(s.chats, s.running, s.live, s.asks)));

  const items = useMemo<PaletteItem[]>(() => {
    const now = Date.now();
    const projectName = new Map(projects.map(p => [p.id, p.name]));
    const waiting = new Set(waitingIds);
    const close = () => setPalette(false);

    const currentChat = chat ? (chats.find(c => c.id === chat) ?? archived.find(c => c.id === chat)) : undefined;
    const activeWt = currentChat && currentChat.project === project ? currentChat.worktree : undefined;
    const currentProject = project ? projects.find(p => p.id === project) : undefined;
    const contextCount = currentProject?.context_folders?.length ?? 0;

    const actions: PaletteItem[] = [
      ...(projects.length ? [{
        id: 'act-new-chat', group: 'Actions' as const, icon: SquarePen, title: 'New chat',
        subtitle: currentProject?.plain ? 'Without a project' : project ? `In ${projectName.get(project) ?? 'current project'}` : undefined,
        shortcut: 'Ctrl N', keywords: 'create start conversation',
        run: () => { close(); void newChat(); },
      }] : []),
      ...(!currentProject?.plain ? [{
        id: 'act-new-plain-chat', group: 'Actions' as const, icon: SquarePen, title: 'New chat without a project',
        subtitle: 'A quick question or one-off work, with a folder of its own', keywords: 'create start conversation plain quick no project',
        run: () => { close(); void newChat(PLAIN); },
      }] : []),
      ...(project && !currentProject?.plain && contextCount < MAX_CONTEXT_FOLDERS ? [{
        id: 'act-context-folder', group: 'Actions' as const, icon: FolderPlus, title: 'Attach read-only context folder...',
        subtitle: `Let Gemini read another folder alongside ${projectName.get(project) ?? 'current project'} (${contextCount}/${MAX_CONTEXT_FOLDERS})`,
        keywords: 'context reference folder monorepo read only attach',
        run: () => { close(); void addContextFolder(project); },
      }] : []),
      ...(project && git?.repo ? [{
        id: 'act-new-worktree', group: 'Actions' as const, icon: GitBranch, title: 'New worktree chat',
        subtitle: `Isolated Git checkout for ${projectName.get(project) ?? 'current project'}`,
        keywords: 'git worktree branch isolated checkout',
        run: () => openWorktreeCreate(project),
      }] : []),
      ...(chat && activeWt && running !== chat ? [{
        id: 'act-worktree-handoff', group: 'Actions' as const, icon: GitBranch, title: 'Worktree handoff / remove',
        subtitle: `Apply, merge, or remove worktree ${activeWt.branch}`,
        keywords: 'git worktree apply merge patch detach cleanup',
        run: () => openWorktreeHandoff(chat),
      }] : []),
      ...(git?.repo && git.uncommitted.length > 0 ? [{
        id: 'act-review-uncommitted', group: 'Actions' as const, icon: FileSearch2, title: 'Review my changes (uncommitted)',
        subtitle: `Read-only review of ${filesText(fileCount(git.uncommitted))}`,
        keywords: 'git diff code review findings check',
        run: () => { close(); void reviewChanges('uncommitted'); },
      }] : []),
      ...(git?.repo && git.base && git.vs_base && git.vs_base.files.length > 0 ? [{
        id: 'act-review-base', group: 'Actions' as const, icon: FileSearch2, title: `Review my changes (vs ${git.base})`,
        subtitle: `Read-only review of ${git.vs_base.files.length} changed ${git.vs_base.files.length === 1 ? 'file' : 'files'}`,
        keywords: 'git diff branch code review findings',
        run: () => { close(); void reviewChanges('base'); },
      }] : []),
      ...(chat ? [{
        id: 'act-rewind', group: 'Actions' as const, icon: History, title: 'Rewind chat & checkpoints (/rewind)',
        subtitle: 'Roll back file edits and conversation history to an earlier turn, or start a new chat from there',
        shortcut: 'Esc Esc', keywords: 'undo checkpoint rollback history timeline',
        run: () => openRewindDialog(chat),
      }, {
        id: 'act-compact', group: 'Actions' as const, icon: Shrink, title: 'Compact this chat (/compact)',
        subtitle: 'Your next message starts a fresh Gemini conversation with a summary of it',
        keywords: 'handoff shorten summarize reset context',
        run: () => openHandoffDialog(chat, 'compact'),
      }, {
        id: 'act-fork', group: 'Actions' as const, icon: GitFork, title: 'Continue in a new chat',
        subtitle: 'Start another chat from a summary of this one, which you can change',
        keywords: 'fork branch split copy handoff',
        run: () => openHandoffDialog(chat, 'fork'),
      }] : []),
      ...(waiting.size > 0 ? [{
        id: 'act-next-waiting', group: 'Actions' as const, icon: Hand, title: 'Jump to next waiting chat',
        subtitle: `${waiting.size} ${waiting.size === 1 ? 'chat waits' : 'chats wait'} for your answer`,
        shortcut: 'Ctrl Alt A', tone: 'text-auto', keywords: 'approval question plan',
        run: () => { close(); void jumpToNextWaiting(); },
      }] : []),
      {
        id: 'act-density', group: 'Actions', icon: UnfoldVertical,
        title: expandedWork ? 'Fold reply work steps' : 'Expand reply work steps',
        subtitle: expandedWork ? 'Collapse tool steps under finished replies by default' : 'Show tool steps open under finished replies by default',
        shortcut: 'Ctrl O', keywords: 'density steps trace toggle',
        run: () => { close(); toggleExpandedWork(); },
      },
      {
        id: 'act-sidebar', group: 'Actions', icon: PanelLeft,
        title: sidebar ? 'Hide the sidebar' : 'Show the sidebar',
        shortcut: 'Ctrl B', keywords: 'panel navigation',
        run: () => { close(); toggleSidebar(); },
      },
      ...(project && project !== PLAIN && developer ? [{
        id: 'act-harness', group: 'Actions' as const, icon: FlaskConical,
        title: 'Tune the harness with this task',
        subtitle: chat ? 'Try edits to AGENTS.md and .agents on this chat\'s task, in a sandboxed copy' : 'Try edits to AGENTS.md and .agents on a task, in a sandboxed copy',
        keywords: 'harness2 harness agents.md skills rules improve tune experiment',
        run: () => { close(); void openHarnessStart(chat ?? null); },
      }] : []),
      ...(project ? [{
        id: 'act-goal', group: 'Actions' as const, icon: Target,
        title: 'Start a goal (/goal)',
        subtitle: 'Gemini keeps working on it until it is done or has used its turns',
        keywords: 'goal autonomous budget multi turn verify',
        run: () => { close(); openGoalSetup(useApp.getState().draft.trim()); },
      }] : []),
      ...(project ? [{
        id: 'act-terminal', group: 'Actions' as const, icon: SquareTerminal,
        title: terminalOpen ? 'Hide project terminal' : 'Open project terminal',
        shortcut: 'Ctrl `', keywords: 'shell powershell conpty console',
        run: () => { close(); toggleTerminal(); },
      }] : []),
      ...(chat ? [{
        id: 'act-find', group: 'Actions' as const, icon: Search, title: 'Find in this chat',
        shortcut: 'Ctrl F', keywords: 'search text message',
        run: () => {
          close();
          useApp.setState({ find: '' });
          requestAnimationFrame(() => document.getElementById('find')?.focus());
        },
      }] : []),
      {
        id: 'act-shortcuts', group: 'Actions', icon: Keyboard, title: 'Keyboard shortcuts',
        shortcut: 'Ctrl /', keywords: 'keys help hotkeys',
        run: () => { close(); useApp.setState({ keys: true }); },
      },
      {
        id: 'act-gemini', group: 'Actions', icon: Globe, title: 'Show Gemini window',
        subtitle: 'Open the Google sign-in / Gemini window',
        keywords: 'browser sign in captcha',
        run: () => { close(); showGemini(); },
      },
      {
        id: 'act-data-folder', group: 'Actions', icon: FolderOpen, title: 'Open app data folder',
        subtitle: '%USERPROFILE%\\.progravity',
        keywords: 'explorer files logs storage',
        run: () => { close(); void openDataFolder(); },
      },
      {
        id: 'act-theme-system', group: 'Actions', icon: Monitor, title: 'Theme: Follow Windows',
        keywords: 'appearance dark light color',
        run: () => { close(); setTheme('system'); },
      },
      {
        id: 'act-theme-light', group: 'Actions', icon: Sun, title: 'Theme: Light',
        keywords: 'appearance bright day',
        run: () => { close(); setTheme('light'); },
      },
      {
        id: 'act-theme-dark', group: 'Actions', icon: Moon, title: 'Theme: Dark',
        keywords: 'appearance night',
        run: () => { close(); setTheme('dark'); },
      },
      { id: 'act-set-general', group: 'Actions', icon: SlidersHorizontal, title: 'Settings: General', shortcut: 'Ctrl ,', keywords: 'preferences notifications zoom', run: () => openSettings('general') },
      { id: 'act-set-accounts', group: 'Actions', icon: Users, title: 'Settings: Accounts', keywords: 'google switch profile', run: () => openSettings('accounts') },
      { id: 'act-set-permissions', group: 'Actions', icon: ShieldCheck, title: 'Settings: Permissions', keywords: 'allow deny rules always command web mcp', run: () => openSettings('permissions') },
      { id: 'act-set-instructions', group: 'Actions', icon: BookOpen, title: 'Settings: Instructions, Hooks & MCP', keywords: 'agents.md memory skills commands rules hooks mcp servers', run: () => openSettings('instructions') },
      { id: 'act-set-actions', group: 'Actions', icon: Play, title: 'Settings: Actions', keywords: 'checks scripts build test', run: () => openSettings('actions') },
      { id: 'act-set-schedules', group: 'Actions', icon: Clock, title: 'Settings: Schedules', keywords: 'automations cron recurring tasks', run: () => openSettings('schedules') },
      { id: 'act-set-connection', group: 'Actions', icon: Globe, title: 'Settings: Connection & Local Bridge', keywords: 'relay cloudflare tunnel cli tui mcp acp bridge pipe', run: () => openSettings('connection') },
      { id: 'act-set-usage', group: 'Actions', icon: Gauge, title: 'Settings: Usage', keywords: 'limits quota', run: () => openSettings('usage') },
      { id: 'act-set-storage', group: 'Actions', icon: HardDrive, title: 'Settings: Storage', keywords: 'disk space size leftovers undo clean', run: () => openSettings('storage') },
      { id: 'act-set-privacy', group: 'Actions', icon: Shield, title: 'Settings: Privacy', keywords: 'data notice google risk', run: () => openSettings('privacy') },
      { id: 'act-set-about', group: 'Actions', icon: Info, title: 'Settings: About', keywords: 'version update report problem', run: () => openSettings('about') },
    ];

    const chatItems: PaletteItem[] = [
      ...orderedChats(chats).map(c => ({
        id: `chat-${c.id}`, group: 'Chats' as const, icon: c.worktree ? GitBranch : MessageSquare,
        title: c.title || 'Untitled chat',
        subtitle: c.worktree ? `${projectName.get(c.project) ?? 'Project'}, worktree ${c.worktree.branch}` : projectName.get(c.project),
        keywords: `${projectName.get(c.project) ?? ''} ${c.pinned ? 'pinned' : ''} ${c.worktree ? `worktree ${c.worktree.branch}` : ''}`,
        badge: waiting.has(c.id) ? 'Waiting' : running === c.id ? 'Working' : age(c.updated, now),
        tone: waiting.has(c.id) ? 'text-auto' : running === c.id ? 'text-run' : undefined,
        run: () => { close(); void jumpToChat(c); },
      })),
      ...archived.map(c => ({
        id: `arch-${c.id}`, group: 'Chats' as const, icon: Archive,
        title: c.title || 'Untitled chat',
        subtitle: `${projectName.get(c.project) ?? 'Project'}, archived`,
        keywords: `${projectName.get(c.project) ?? ''} archived`,
        badge: age(c.updated, now),
        run: () => { close(); void jumpToChat(c); },
      })),
    ];

    const projectItems: PaletteItem[] = projects.filter(p => !p.plain).map(p => ({
      id: `proj-${p.id}`, group: 'Projects' as const, icon: Folder,
      title: p.name, subtitle: p.path, keywords: 'switch project folder',
      badge: p.id === project ? 'Open' : undefined,
      run: () => { close(); void switchProject(p.id); },
    }));

    return [...chatItems, ...actions, ...projectItems];
  }, [projects, chats, archived, chat, project, running, waitingIds, expandedWork, sidebar, git, terminalOpen, developer]);

  const search = useSearch(query);
  const named = useMemo(() => {
    if (!query.trim()) {
      // Show up to 6 recent chats first, then actions and projects so the empty palette is scannable.
      const recentChats = items.filter(i => i.group === 'Chats').slice(0, 6);
      const rest = items.filter(i => i.group !== 'Chats');
      return [...recentChats, ...rest];
    }
    return rankPalette(items, query);
  }, [items, query]);
  // The chats with a message that matches come under those that match by their title, or last.
  const found = search.hits.map((h): PaletteItem => ({
    id: `found-${h.chat.id}`, group: MESSAGES, icon: h.chat.archived ? Archive : MessageSquareText, title: h.chat.title || 'Untitled chat',
    excerpt: h.excerpt, badge: `${h.chat.archived ? 'Archived, ' : ''}${dayText(h.time, Date.now())}`,
    run: () => { setPalette(false); void openFound(h, search.words); },
  }));
  const chatsEnd = named.findLastIndex(i => i.group === 'Chats') + 1 || named.length;
  const filtered = [...named.slice(0, chatsEnd), ...found, ...named.slice(chatsEnd)];

  const clamped = filtered.length ? Math.max(0, filtered.findIndex(i => i.id === picked)) : -1;
  const active = clamped >= 0 ? filtered[clamped] : null;

  const activeId = active?.id;
  useEffect(() => {
    if (activeId) listRef.current?.querySelector<HTMLElement>(`[data-palette-id="${CSS.escape(activeId)}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [activeId]);

  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    const go = (at: number) => { e.preventDefault(); setPicked(filtered.at(at)?.id ?? null); };
    if (e.key === 'ArrowDown') go((clamped + 1) % (filtered.length || 1));
    else if (e.key === 'ArrowUp') go(clamped - 1);
    else if (e.key === 'Home') go(0);
    else if (e.key === 'End') go(-1);
    else if (e.key === 'Enter' && active) { e.preventDefault(); active.run(); }
  };

  return (
    <>
      <div className="flex items-center gap-2.5 border-b border-line px-3.5 py-2.5">
        <Search size={15} className="shrink-0 text-muted" aria-hidden="true" />
        <input
          ref={inputRef}
          role="combobox"
          aria-expanded={true}
          aria-controls="palette-list"
          aria-activedescendant={active ? `palette-opt-${active.id}` : undefined}
          aria-label="Search chats, messages and commands"
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={e => { setQuery(e.target.value); setPicked(null); }}
          onKeyDown={onKey}
          placeholder="Find a chat, a message or a command…"
          className="min-w-0 flex-1 bg-transparent text-sm text-text outline-none placeholder:text-muted"
        />
        <kbd>Esc</kbd>
      </div>
      <div ref={listRef} id="palette-list" role="listbox" aria-label="Results" className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-1.5">
        {filtered.length === 0 ? (
          <p className="px-3 py-6 text-center text-sm text-muted">{!search.on ? 'No matching chats or commands.' : search.note === search.said ? 'No chats, messages or commands match.' : search.note}</p>
        ) : (
          filtered.map((item, idx) => {
            const Icon = item.icon;
            const selected = idx === clamped;
            const prevGroup = idx > 0 ? filtered[idx - 1].group : null;
            return (
              <div key={item.id}>
                {item.group !== prevGroup && (
                  <div className="px-2.5 pt-2 pb-1 text-[11px] font-medium text-muted">{item.group}</div>
                )}
                <button
                  id={`palette-opt-${item.id}`}
                  data-palette-id={item.id}
                  type="button"
                  role="option"
                  tabIndex={-1}
                  aria-selected={selected}
                  data-highlighted={selected || undefined}
                  onMouseEnter={() => setPicked(item.id)}
                  onClick={item.run}
                  className={cx('flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-sm transition-colors',
                    selected ? 'bg-raised text-text' : 'text-text-2 hover:bg-fill hover:text-text')}
                >
                  <Icon size={14} className={cx('shrink-0', item.tone ?? 'text-muted')} aria-hidden="true" />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">{item.title}</span>
                    {item.subtitle && <span className="block truncate text-xs text-muted">{item.subtitle}</span>}
                    {item.excerpt && <span dir="auto" className="block truncate text-xs text-muted"><Excerpt parts={item.excerpt} /></span>}
                  </span>
                  {item.badge && <span className={cx('shrink-0 text-xs tabular-nums', item.tone ?? 'text-muted')}>{item.badge}</span>}
                  {item.shortcut && (
                    <span className="flex shrink-0 gap-1">
                      {item.shortcut.split(' ').map(k => <kbd key={k} className="rounded border border-line-2 bg-panel px-1 py-0.5 text-[11px] text-muted">{k}</kbd>)}
                    </span>
                  )}
                </button>
              </div>
            );
          })
        )}
        {filtered.length > 0 && search.note && (
          <div className={cx('px-2.5 text-xs', search.failed ? 'text-bad' : 'text-muted')}>
            {!search.hits.length && <div className="pt-2 pb-1 text-[11px] font-medium text-muted">{MESSAGES}</div>}
            <div className="py-1">{search.note}</div>
          </div>
        )}
      </div>
      <p role="status" className="sr-only">{search.failed ? search.note : search.said}</p>
      <div className="flex items-center justify-between border-t border-line px-3.5 py-1.5 text-[11px] text-muted">
        <span className="flex items-center gap-2">
          <Settings size={12} aria-hidden="true" />
          Arrow keys to choose, Enter to run
        </span>
        <span className="max-[559px]:hidden">Ctrl+Tab cycles chats</span>
      </div>
    </>
  );
}
