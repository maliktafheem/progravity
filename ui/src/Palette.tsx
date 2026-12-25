// Search (Ctrl+K): any chat (archived ones too) or a message in one, a project, a setting, or something to do.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Dialog } from '@base-ui/react/dialog';
import {
  House, Archive, FileSearch2, FileText, FlaskConical, Folder, FolderOpen, FolderPlus, GitBranch, GitFork, Globe, Hand, History, Keyboard, MessageCircleQuestion, MessageSquare, MessageSquareText, Monitor, Moon,
  PanelLeft, Search, Settings, Shrink, SquarePen, SquareTerminal, Sun, Target, UnfoldVertical,
} from 'lucide-react';
import type { ChatSummary, FoundMessage } from './tauri';
import { Excerpt, useSearch } from './Found';
import { age, dayText, fileCount, filesText, orderedChats, PLAIN, rankPalette, waitingChats, type PaletteMatchable } from './logic';
import {
  openAside, openMain, findFiles, openFile,
  addContextFolder, jumpToChat, jumpToNextWaiting, MAX_CONTEXT_FOLDERS, newChat, openDataFolder, openGoalSetup, openHandoffDialog, openFound, openHarnessStart, openRewindDialog, openSettings, openWorktreeCreate, openWorktreeHandoff, reviewChanges,
  setPalette, setTheme, showGemini, switchProject, toggleExpandedWork, toggleSidebar, toggleTerminal, useApp, workingChats,
} from './store';
import { SECTIONS, SETTINGS } from './settingsMeta';
import { cx, StatusMark, type Status } from './ui';

const EMPTY_ARCHIVED: ChatSummary[] = [];
const MESSAGES = 'In messages', SPREAD = 'In different messages of a chat';

interface PaletteItem extends PaletteMatchable {
  id: string;
  group: 'Chats' | 'Files' | 'What you can do' | 'Projects' | 'Settings' | typeof MESSAGES | typeof SPREAD;
  /** Only listed once something is typed. */
  quiet?: boolean;
  icon: typeof Search;
  shortcut?: string;
  badge?: string;
  mark?: Status;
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
        <Dialog.Backdrop className="scrim" />
        <Dialog.Popup initialFocus={inputRef} aria-label="Search"
          className="pop fixed top-[12%] left-1/2 z-50 flex max-h-[min(560px,76vh)] w-[min(600px,calc(100vw-32px))] -translate-x-1/2 flex-col overflow-hidden">
          <Dialog.Title className="sr-only">Search</Dialog.Title>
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
  const workIds = useApp(useShallow(workingChats));
  const waitingIds = useApp(useShallow(s => waitingChats(s.chats, s.running, s.live, s.asks, s.others)));

  const items = useMemo<PaletteItem[]>(() => {
    const now = Date.now();
    const projectName = new Map(projects.map(p => [p.id, p.plain ? 'Without a project' : p.name]));
    const waiting = new Set(waitingIds), works = new Set(workIds);
    const close = () => setPalette(false);

    const currentChat = chat ? (chats.find(c => c.id === chat) ?? archived.find(c => c.id === chat)) : undefined;
    const activeWt = currentChat && currentChat.project === project ? currentChat.worktree : undefined;
    const currentProject = project ? projects.find(p => p.id === project) : undefined;
    const contextCount = currentProject?.context_folders?.length ?? 0;

    const actions: PaletteItem[] = [
      ...(projects.length ? [{
        id: 'act-new-chat', group: 'What you can do' as const, icon: SquarePen, title: 'New chat',
        subtitle: currentProject?.plain ? 'Without a project' : project ? projectName.get(project) : undefined,
        shortcut: 'Ctrl N', keywords: 'create start conversation',
        run: () => { close(); void newChat(); },
      }] : []),
      ...(currentProject && !currentProject.plain ? [{
        id: 'act-main-chat', group: 'What you can do' as const, icon: House, title: 'Main chat',
        subtitle: currentProject.name, keywords: 'open project home goal',
        run: () => { close(); void openMain(currentProject.id); },
      }] : []),
      ...(!currentProject?.plain ? [{
        id: 'act-new-plain-chat', group: 'What you can do' as const, icon: SquarePen, title: 'New chat without a project',
        subtitle: 'For a quick question', keywords: 'create start conversation plain quick no project',
        run: () => { close(); void newChat(PLAIN); },
      }] : []),
      ...(waiting.size > 0 ? [{
        id: 'act-next-waiting', group: 'What you can do' as const, icon: Hand, title: 'Go to the next chat that waits for you',
        subtitle: `${waiting.size} ${waiting.size === 1 ? 'waits' : 'wait'}`,
        shortcut: 'Ctrl Alt A', keywords: 'approval question plan jump',
        run: () => { close(); void jumpToNextWaiting(); },
      }] : []),
      ...(git?.repo && git.uncommitted.length > 0 ? [{
        id: 'act-review-uncommitted', group: 'What you can do' as const, icon: FileSearch2, title: 'Review what is not committed yet',
        subtitle: filesText(fileCount(git.uncommitted)),
        keywords: 'git diff code review my changes findings check uncommitted',
        run: () => { close(); void reviewChanges('uncommitted'); },
      }] : []),
      ...(git?.repo && git.base && git.vs_base && git.vs_base.files.length > 0 ? [{
        id: 'act-review-base', group: 'What you can do' as const, icon: FileSearch2, title: `Review this branch against ${git.base}`,
        subtitle: filesText(git.vs_base.files.length),
        keywords: 'git diff branch code review my changes findings vs',
        run: () => { close(); void reviewChanges('base'); },
      }] : []),
      ...(project ? [{
        id: 'act-goal', group: 'What you can do' as const, icon: Target, title: 'Work toward a goal',
        subtitle: 'Goes on by itself until it is done', keywords: 'goal /goal autonomous budget multi turn verify start',
        run: () => { close(); openGoalSetup(useApp.getState().draft.trim()); },
      }, {
        id: 'act-terminal', group: 'What you can do' as const, icon: SquareTerminal, title: terminalOpen ? 'Hide the terminal' : 'Open the terminal',
        shortcut: 'Ctrl `', keywords: 'shell powershell conpty console project',
        run: () => { close(); toggleTerminal(); },
      }] : []),
      ...(chat ? [{
        id: 'act-aside', group: 'What you can do' as const, icon: MessageCircleQuestion, title: 'Ask a side question',
        subtitle: 'Also while Gemini works. Not added to the chat', keywords: '/btw /side question beside aside quick ask',
        run: () => { close(); void openAside(); },
      }, {
        id: 'act-find', group: 'What you can do' as const, icon: Search, title: 'Find in this chat',
        shortcut: 'Ctrl F', keywords: 'search text message',
        run: () => {
          close();
          useApp.setState({ find: '' });
          requestAnimationFrame(() => document.getElementById('find')?.focus());
        },
      }, {
        id: 'act-rewind', group: 'What you can do' as const, icon: History, title: 'Go back to an earlier point',
        shortcut: 'Esc Esc', keywords: 'undo checkpoint rollback history timeline rewind /rewind files chat',
        run: () => openRewindDialog(chat),
      }, {
        id: 'act-compact', group: 'What you can do' as const, icon: Shrink, title: "Shorten this chat's memory",
        subtitle: 'Gemini goes on from a summary', keywords: 'handoff summarize reset context compact /compact tokens',
        run: () => openHandoffDialog(chat, 'compact'),
      }, {
        id: 'act-fork', group: 'What you can do' as const, icon: GitFork, title: 'Continue in a new chat',
        subtitle: 'From a summary of this one', keywords: 'fork branch split copy handoff',
        run: () => openHandoffDialog(chat, 'fork'),
      }] : []),
      ...(project && git?.repo ? [{
        id: 'act-new-worktree', group: 'What you can do' as const, icon: GitBranch, title: 'New chat in a worktree',
        subtitle: 'Its own copy of the files, on its own branch', keywords: 'git worktree branch isolated checkout',
        run: () => openWorktreeCreate(project),
      }] : []),
      ...(chat && activeWt && running !== chat ? [{
        id: 'act-worktree-handoff', group: 'What you can do' as const, icon: GitBranch, title: 'Bring the worktree back',
        subtitle: activeWt.branch, keywords: 'git worktree apply merge patch detach cleanup handoff remove',
        run: () => openWorktreeHandoff(chat),
      }] : []),
      ...(project && !currentProject?.plain && contextCount < MAX_CONTEXT_FOLDERS ? [{
        id: 'act-context-folder', group: 'What you can do' as const, icon: FolderPlus, title: 'Let Gemini read another folder', quiet: true,
        subtitle: `Next to ${projectName.get(project) ?? 'this project'}, to read only`,
        keywords: 'context reference folder monorepo read only attach',
        run: () => { close(); void addContextFolder(project); },
      }] : []),
      ...(project && project !== PLAIN && developer ? [{
        id: 'act-harness', group: 'What you can do' as const, icon: FlaskConical, quiet: true,
        title: 'Tune the harness with this task', subtitle: 'In a sandboxed copy',
        keywords: 'harness2 harness agents.md skills rules improve tune experiment',
        run: () => { close(); void openHarnessStart(chat ?? null); },
      }] : []),
      {
        id: 'act-density', group: 'What you can do', icon: UnfoldVertical, quiet: true,
        title: expandedWork ? 'Fold the steps under finished replies' : 'Show the steps under finished replies',
        shortcut: 'Ctrl O', keywords: 'density work steps trace toggle expand collapse',
        run: () => { close(); toggleExpandedWork(); },
      },
      {
        id: 'act-sidebar', group: 'What you can do', icon: PanelLeft, quiet: true, title: sidebar ? 'Hide the sidebar' : 'Show the sidebar',
        shortcut: 'Ctrl B', keywords: 'panel navigation',
        run: () => { close(); toggleSidebar(); },
      },
      {
        id: 'act-shortcuts', group: 'What you can do', icon: Keyboard, title: 'Keyboard shortcuts',
        shortcut: 'Ctrl /', keywords: 'keys help hotkeys',
        run: () => { close(); useApp.setState({ keys: true }); },
      },
      {
        id: 'act-gemini', group: 'What you can do', icon: Globe, title: 'Show the Gemini window', quiet: true, keywords: 'browser google sign in captcha',
        run: () => { close(); showGemini(); },
      },
      {
        id: 'act-data-folder', group: 'What you can do', icon: FolderOpen, title: "Open Progravity's data folder", quiet: true, subtitle: '%USERPROFILE%\\.progravity',
        keywords: 'explorer files logs storage app',
        run: () => { close(); void openDataFolder(); },
      },
      ...([['system', Monitor, 'Look like Windows', ''], ['light', Sun, 'Light look', 'bright day'], ['dark', Moon, 'Dark look', 'night']] as const).map(([t, icon, title, more]) => ({
        id: `act-theme-${t}`, group: 'What you can do' as const, icon, title, quiet: true, keywords: `theme appearance color dark light ${more}`,
        run: () => { close(); setTheme(t); },
      })),
      { id: 'act-settings', group: 'What you can do', icon: Settings, title: 'Settings', shortcut: 'Ctrl ,', keywords: 'preferences options', run: () => openSettings() },
    ];

    // Every page of Settings, and every setting by its own name.
    const pages = new Map(SECTIONS.map(s => [s.id, s]));
    const settings: PaletteItem[] = [
      ...SECTIONS.map(s => ({ id: `set-${s.id}`, group: 'Settings' as const, icon: s.icon, title: s.label, quiet: true, keywords: `settings ${s.subtitle}`, run: () => openSettings(s.id) })),
      ...SETTINGS.filter(([id, name]) => pages.get(id)!.label !== name).map(([id, name, words]) => ({
        id: `set-${id}-${name}`, group: 'Settings' as const, icon: pages.get(id)!.icon, title: name, subtitle: pages.get(id)!.label, quiet: true, keywords: `settings ${words}`,
        run: () => openSettings(id, name),
      })),
    ];

    const chatItems: PaletteItem[] = [
      ...orderedChats(chats).map(c => ({
        id: `chat-${c.id}`, group: 'Chats' as const, icon: c.worktree ? GitBranch : MessageSquare,
        title: c.title || 'Untitled chat',
        subtitle: c.worktree ? `${projectName.get(c.project) ?? 'Project'}, worktree ${c.worktree.branch}` : projectName.get(c.project),
        keywords: `${projectName.get(c.project) ?? ''} ${c.pinned ? 'pinned' : ''} ${c.worktree ? `worktree ${c.worktree.branch}` : ''}`,
        badge: waiting.has(c.id) ? 'Waits for you' : works.has(c.id) ? 'Working' : age(c.updated, now),
        mark: waiting.has(c.id) ? 'you' as const : works.has(c.id) ? 'work' as const : undefined,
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

    return [...chatItems, ...actions, ...projectItems, ...settings];
  }, [projects, chats, archived, chat, project, running, waitingIds, workIds, expandedWork, sidebar, git, terminalOpen, developer]);

  const search = useSearch(query);
  // Search files in the open project (debounced) so Ctrl+K opens project files directly in the panel.
  const [matchedFiles, setMatchedFiles] = useState<string[]>([]);
  const canSearchFiles = !!project && project !== PLAIN;
  useEffect(() => {
    const q = query.trim();
    if (!canSearchFiles || !q) { setMatchedFiles([]); return; }
    let stale = false;
    const id = setTimeout(() => {
      void findFiles(q).then(list => { if (!stale) setMatchedFiles((list ?? []).slice(0, 8)); }).catch(() => {});
    }, 90);
    return () => { stale = true; clearTimeout(id); };
  }, [query, canSearchFiles]);

  const named = useMemo(() => {
    if (!query.trim()) {
      // The latest chats first, then what can be done here; the rest comes with the first letter.
      return [...items.filter(i => i.group === 'Chats').slice(0, 5), ...items.filter(i => i.group !== 'Chats' && !i.quiet)];
    }
    // Grouped, the group with the best match first.
    const ranked = rankPalette(items, query);
    const groups = [...new Set(ranked.map(i => i.group))];
    return groups.flatMap(g => ranked.filter(i => i.group === g));
  }, [items, query]);
  const fileItems: PaletteItem[] = useMemo(() => matchedFiles.map(path => {
    const norm = path.replace(/\\/g, '/');
    const slash = norm.lastIndexOf('/');
    const title = slash >= 0 ? norm.slice(slash + 1) : norm;
    const subtitle = slash >= 0 ? norm.slice(0, slash) : undefined;
    return {
      id: `file-${path}`,
      group: 'Files',
      icon: FileText,
      title,
      subtitle,
      run: () => { setPalette(false); void openFile(path); },
    };
  }), [matchedFiles]);
  // The chats with a message that matches come under those that match by their title, or last.
  const found = search.hits.map((h): PaletteItem => ({
    id: `found-${h.chat.id}`, group: h.words ? SPREAD : MESSAGES, icon: h.chat.archived ? Archive : MessageSquareText, title: h.chat.title || 'Untitled chat',
    excerpt: h.excerpt, badge: `${h.chat.archived ? 'Archived, ' : ''}${dayText(h.time, Date.now())}`,
    run: () => { setPalette(false); void openFound(h, h.words ?? search.words); },
  }));
  const chatsEnd = named.findLastIndex(i => i.group === 'Chats') + 1 || named.length;
  const filtered = [...named.slice(0, chatsEnd), ...found, ...fileItems, ...named.slice(chatsEnd)];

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
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        <Search size={16} className="shrink-0 text-muted" aria-hidden="true" />
        <input
          ref={inputRef}
          role="combobox"
          aria-expanded={true}
          aria-controls="palette-list"
          aria-activedescendant={active ? `palette-opt-${active.id}` : undefined}
          aria-label="Search chats, messages, settings and things to do"
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={e => { setQuery(e.target.value); setPicked(null); }}
          onKeyDown={onKey}
          placeholder="Search chats, messages, settings and things to do"
          className="min-w-0 flex-1 bg-transparent text-base text-text outline-none placeholder:text-muted"
        />
        <kbd>Esc</kbd>
      </div>
      <div ref={listRef} id="palette-list" role="listbox" aria-label="Results" className="quiet-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 pb-2">
        {filtered.length === 0 ? (
          <p className="px-3 py-8 text-center text-sm text-text-2">{!search.on ? 'No chat, setting or action has these words.' : search.note === search.said ? 'No chat, message, setting or action has these words.' : search.note}</p>
        ) : (
          filtered.map((item, idx) => {
            const Icon = item.icon;
            const selected = idx === clamped;
            return (
              <div key={item.id}>
                {item.group !== filtered[idx - 1]?.group && <div className="px-2.5 pt-3 pb-1 text-xs font-medium text-muted">{item.group}</div>}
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
                  className={cx('flex min-h-8 w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-sm', selected ? 'bg-nav' : 'hover:bg-fill')}
                >
                  {item.mark ? <StatusMark status={item.mark} size={15} /> : <Icon size={15} className="shrink-0 text-muted" aria-hidden="true" />}
                  <span className="min-w-0 flex-1">
                    <span className="flex min-w-0 items-baseline gap-2.5">
                      <span className="min-w-0 truncate text-text">{item.title}</span>
                      {item.subtitle && <span className="min-w-0 flex-1 truncate text-xs text-muted">{item.subtitle}</span>}
                    </span>
                    {item.excerpt && <span dir="auto" className="mt-0.5 block truncate text-xs text-text-2"><Excerpt parts={item.excerpt} /></span>}
                  </span>
                  {item.badge && <span className={cx('shrink-0 text-xs tabular-nums', item.mark ? 'text-text-2' : 'text-muted')}>{item.badge}</span>}
                  {item.shortcut && <span className="flex shrink-0 gap-1">{item.shortcut.split(' ').map((k, i) => <kbd key={i}>{k}</kbd>)}</span>}
                </button>
              </div>
            );
          })
        )}
        {filtered.length > 0 && search.note && (
          <div className={cx('px-2.5 text-xs', search.failed ? 'text-bad' : 'text-muted')}>
            {!search.hits.length && <div className="pt-3 pb-1 font-medium text-muted">{MESSAGES}</div>}
            <div className="py-1">{search.note}</div>
          </div>
        )}
      </div>
      <p role="status" className="sr-only">{search.failed ? search.note : search.said}</p>
    </>
  );
}
