// A new chat: one question, the message box, where the work happens, and then what needs the user in the other
// chats, or else a few suggestions from what the app knows about the project.
import { useEffect, useMemo, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { BookOpen, Bug, ChevronDown, CircleX, Copy, FileCode, FileSearch2, FileText, Folder, FolderPlus, GitBranch, History, Image, MessageSquare, Telescope, Zap, type LucideIcon } from 'lucide-react';
import { bridge, type ChatSummary } from './tauri';
import { fileCount, latestPlan, newChatSuggestions, otherChats, PLAIN, planLine, waitingChats, withSuggestion, type OtherChat, type Suggestion } from './logic';
import { addProject, boxPerm, jumpToChat, keepPaused, moveNewChat, openSettings, openWorktreeCreate, prefs, reviewChanges, selectChat, setDraft, useApp } from './store';
import { Choice, Composer } from './Composer';
import { resume } from './Interrupted';
import { ProjectGoal, useMainProject } from './MainChat';
import { Button, StatusMark, Tip } from './ui';

const ICONS: Record<Suggestion['key'], LucideIcon> = {
  review: FileSearch2, check: CircleX, agents: FileText, continue: History, explore: BookOpen, bugs: Bug,
  research: Telescope, image: Image, script: FileCode,
};

const FASTER_STARTS_HIDDEN = 'progravity.fasterStartsHidden';

/** Until a stable address is set up, every start re-links Gemini through a new quick tunnel (about a
 *  minute). This invites the user to the one-time setup in Settings, Connection; Not now hides it. */
function FasterStarts() {
  const relay = useApp(s => s.relay);
  const [hidden, setHidden] = useState(() => prefs.get(FASTER_STARTS_HIDDEN, false));
  if (relay || hidden) return null;
  return (
    <section aria-label="Faster starts" className="mt-8 flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-line pt-4 text-sm">
      <Zap size={16} className="shrink-0 text-muted" aria-hidden="true" />
      <p className="min-w-0 flex-[1_1_260px] text-text-2"><span className="font-semibold text-text">Start in a second instead of a minute.</span> A free address on your own Cloudflare account takes about 3 minutes to set up, once.</p>
      <span className="flex gap-1 max-[559px]:pl-7">
        <Button className="btn-sm" onClick={() => openSettings('connection')}>Set it up</Button>
        <Button variant="ghost" className="btn-sm" onClick={() => { prefs.set(FASTER_STARTS_HIDDEN, true); setHidden(true); }}>Not now</Button>
      </span>
    </section>
  );
}

const PICK = 'inline-flex h-[30px] min-w-0 items-center gap-[7px] rounded-lg px-2 text-sm text-text-2 transition-colors hover:bg-fill hover:text-text data-popup-open:bg-nav';

/** Where the chat will work: the project, its branch, and whether in a copy of its own. */
function Place() {
  const { projects, project, branch } = useApp(useShallow(s => ({ projects: s.projects, project: s.project, branch: s.git?.repo ? s.git.branch : null })));
  const p = projects.find(x => x.id === project);
  return (
    <div className="mt-1 flex flex-wrap items-center gap-x-1">
      <Menu.Root>
        <Menu.Trigger className={PICK} aria-label={`Project: ${p?.plain ? 'none' : p?.name ?? 'none'}`}>
          {p?.plain ? <MessageSquare size={14} className="shrink-0" aria-hidden="true" /> : <Folder size={14} className="shrink-0" aria-hidden="true" />}
          <span className="truncate">{p?.plain ? 'Without a project' : p?.name ?? 'Choose a project'}</span><ChevronDown size={14} className="shrink-0 text-muted" aria-hidden="true" />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner side="bottom" align="start" sideOffset={6} className="z-50 outline-none">
            <Menu.Popup aria-label="Project" className="pop max-h-[min(400px,var(--available-height))] w-[300px] overflow-y-auto py-1.5">
              <Menu.RadioGroup value={project ?? ''} onValueChange={v => void moveNewChat(v as string)}>
                {projects.filter(x => !x.plain).map(x => <Choice key={x.id} value={x.id} label={x.name} hint={x.path} icon={<Folder size={14} />} />)}
                <Choice value={PLAIN} label="Without a project" hint="Its files stay in a folder of its own" icon={<MessageSquare size={14} />} />
              </Menu.RadioGroup>
              <Menu.Separator className="mx-3 my-1.5 h-px bg-line" />
              <Menu.Item className="menu-item" onClick={() => void addProject()}><FolderPlus size={14} className="mt-0.5" />Add a project folder</Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      {branch && project && !p?.plain && <>
        <span className="inline-flex min-w-0 items-center gap-[7px] px-2 text-sm text-text-2"><GitBranch size={14} className="shrink-0" aria-hidden="true" /><span className="truncate">{branch}</span></span>
        <Tip label="Gemini works in a copy of the files, on a branch of its own"><button type="button" onClick={() => openWorktreeCreate(project)} className={PICK}><Copy size={14} className="shrink-0" aria-hidden="true" />Use a separate copy</button></Tip>
      </>}
    </div>
  );
}

const OTHER_ACTION = { you: 'Open', bad: 'Continue', hold: 'Open', work: 'Open', new: 'Read', todo: 'Open' } as const;
/** So many of the other chats show; the sidebar has them all. */
const MOST_OTHERS = 4;

/** Only a reply that the app's end cut off goes on from here; one that failed says why in its chat. */
const action = (status: OtherChat['status'], chat: ChatSummary) => (status === 'bad' && !chat.interrupted ? 'Open' : OTHER_ACTION[status]);

/** What goes on in the other chats, so that a start of the app begins with what needs the user. */
function OtherChats({ list }: { list: OtherChat[] }) {
  const held = useApp(s => s.held);
  return (
    <section aria-labelledby="other-chats" className="mt-10 text-sm">
      <h2 id="other-chats" className="mb-2 px-2 font-semibold">In your other chats</h2>
      <ul>
        {list.slice(0, MOST_OTHERS).map(({ chat, status, line }) => (
          <li key={chat.id} data-other-chat={chat.id} className="flex min-h-12 flex-wrap items-center gap-x-3 gap-y-1 border-t border-line px-2 py-2">
            <StatusMark status={status} />
            <span className="flex min-w-0 flex-[1_1_240px] flex-wrap items-baseline gap-x-3">
              <span className="max-w-full truncate font-medium">{chat.title || 'Untitled chat'}</span><span className="min-w-0 truncate text-text-2">{line}</span>
            </span>
            {chat.interrupted && status === 'bad' && held.some(h => h.chat === chat.id) ? <span className="text-xs text-muted">Goes on once Gemini is ready</span> : <>
              {chat.interrupted && status === 'bad' && <Button variant="ghost" className="btn-sm" aria-label={`Leave it: ${chat.title}`} onClick={() => void keepPaused([chat.id])}>Leave it</Button>}
              <Button variant={status === 'you' ? 'you' : 'secondary'} className="btn-sm" aria-label={`${action(status, chat)}: ${chat.title}`} onClick={() => void (chat.interrupted && status === 'bad' ? resume(chat.id) : jumpToChat(chat))}>{action(status, chat)}</Button>
            </>}
          </li>
        ))}
      </ul>
      {list.length > MOST_OTHERS && <p className="border-t border-line px-2 pt-2 text-xs text-muted">{list.length - MOST_OTHERS} more in the sidebar</p>}
    </section>
  );
}

function choose(s: Suggestion, all: Suggestion[]) {
  if (s.key === 'review') return void reviewChanges('uncommitted');
  if (s.chat) return void selectChat(s.chat);
  if (!s.text) return;
  setDraft(withSuggestion(useApp.getState().draft, s.text, all.flatMap(x => x.text ?? [])));
  const box = document.getElementById('prompt') as HTMLTextAreaElement | null;
  box?.focus();
  requestAnimationFrame(() => box?.setSelectionRange(box.value.length, box.value.length));
}

export function NewChat() {
  // Every value here must be a primitive or a store reference: a fresh object would never compare equal
  // and would re-render forever.
  const { project, plain, name, uncommitted, failedCheck, lastChat, firstChat } = useApp(useShallow(s => ({
    project: s.project,
    plain: !!s.projects.find(p => p.id === s.project)?.plain,
    // Only while it is true: the line below names the mode.
    firstChat: s.chats.length === 0 && boxPerm(s) === 'ask',
    name: s.projects.find(p => p.id === s.project)?.name ?? 'your project',
    uncommitted: s.git?.repo ? fileCount(s.git.uncommitted) : 0,
    failedCheck: s.checks?.find(c => c.state === 'failed')?.name ?? null,
    lastChat: s.chats.filter(c => c.project === s.project && !c.archived && c.id !== s.chat)
      .reduce<typeof s.chats[number] | null>((a, c) => (!a || c.updated > a.updated ? c : a), null),
  })));
  const main = !!useMainProject();
  // A project without an instructions file (AGENTS.md, GEMINI.md or CLAUDE.md) is offered one.
  const [noAgents, setNoAgents] = useState(false);
  useEffect(() => {
    setNoAgents(false);
    // A chat without a project has no project instructions to offer.
    if (!project || plain) return;
    let live = true;
    bridge.invoke('agent_files_status', { project })
      .then(st => { if (live) setNoAgents(!st.files.some(f => f.scope === 'project')); })
      .catch(() => {});
    return () => { live = false; };
  }, [project, plain]);
  const suggestions = useMemo(() => newChatSuggestions({ uncommitted, failedCheck, noAgents, lastChat, now: Date.now(), plain }),
    [uncommitted, failedCheck, noAgents, lastChat, plain]);
  const { chats, running, asks, stands, chat, atWork, liveWaiting, liveStep } = useApp(useShallow(s => ({
    chats: s.chats,
    running: s.running,
    asks: s.asks,
    stands: s.stands,
    chat: s.chat,
    atWork: s.others,
    liveWaiting: !!(s.live?.ask || (s.live?.offer && !s.live.offer.automatic && !s.live.offer.answered)),
    liveStep: planLine(latestPlan([], s.live?.tools)),
  })));
  const liveProxy = useMemo(() => (liveWaiting ? { ask: {} } : null), [liveWaiting]);
  const others = otherChats(chats, {
    waiting: waitingChats(chats, running, liveProxy, asks, atWork),
    running,
    others: atWork,
    step: id => (id === running ? liveStep : planLine(latestPlan([], atWork[id]?.live?.tools))),
    stands,
    open: chat,
    now: Date.now(),
  });
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="m-auto w-full max-w-[792px] pt-4 pb-14 max-[559px]:pb-4">
        <div className="px-6 max-[559px]:px-4">
          <h1 className="font-display text-xl tracking-[-0.015em]">{main ? `What do you want to reach in ${name}?` : 'What should Gemini work on?'}</h1>
          {main && <>
            <p className="mt-2 max-w-[62ch] text-text-2">This is the main chat of the project. Gemini answers small things right here. For bigger work it starts subagents, which show in the side panel and report back, so you can go on writing.</p>
            <ProjectGoal centered />
          </>}
        </div>
        <div className="mt-5"><Composer /></div>
        <div className="px-6 max-[559px]:px-4">
          <Place />
          {firstChat && <p className="mt-2 px-2 text-xs text-muted">Ask first is on: Gemini asks before it changes a file or runs a command. You can undo a reply&apos;s edits.</p>}
          {others.length ? <OtherChats list={others} /> : (
            <ul className="mt-9 flex flex-col" aria-label="Suggestions">
              {suggestions.map(s => {
                const Icon = ICONS[s.key];
                return (
                  <li key={s.key} className="border-t border-line first:border-t-0">
                    <button type="button" onClick={() => choose(s, suggestions)}
                      className="flex h-10 w-full min-w-0 items-center gap-3 rounded-lg px-2 text-left text-sm text-text-2 transition-colors hover:bg-fill hover:text-text">
                      <Icon size={16} className="shrink-0 text-muted" aria-hidden="true" />
                      <span className="min-w-0 truncate">{s.label}</span>
                      {s.meta && <span className="ml-auto shrink-0 pl-3 text-xs text-muted">{s.meta}</span>}
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          <FasterStarts />
        </div>
      </div>
    </div>
  );
}
