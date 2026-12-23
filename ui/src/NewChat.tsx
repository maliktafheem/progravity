// A new chat: the message box in the middle (as in Claude and Codex), under one question, with a few
// suggestions taken from what the app knows about the project instead of generic examples.
import { useEffect, useMemo, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { BookOpen, Bug, CircleX, FileCode, FileSearch2, FileText, FolderPlus, GitBranch, History, Image, Telescope, Zap, type LucideIcon } from 'lucide-react';
import { bridge } from './tauri';
import { fileCount, newChatSuggestions, withSuggestion, type Suggestion } from './logic';
import { addProject, boxPerm, openSettings, prefs, reviewChanges, selectChat, setDraft, useApp } from './store';
import { Composer } from './Composer';
import { Button, Mark } from './ui';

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
    <section aria-label="Faster starts" className="mx-8 mt-5 flex items-start gap-3 rounded-xl border border-line-2 bg-surface p-3.5 shadow-[var(--card-shadow)] max-[559px]:mx-4">
      <Zap size={16} className="mt-0.5 shrink-0 text-accent" aria-hidden="true" />
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium text-text">Connect in a second, every time</p>
        <p className="mt-0.5 text-xs text-muted">Right now each start links Gemini again, which takes a minute or two. Set up a free address on your own Cloudflare account once (about 3 minutes) and every start after that is instant.</p>
        <div className="mt-2.5 flex gap-2">
          <Button variant="primary" onClick={() => openSettings('connection')}>Set it up</Button>
          <Button variant="ghost" onClick={() => { prefs.set(FASTER_STARTS_HIDDEN, true); setHidden(true); }}>Not now</Button>
        </div>
      </div>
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
  const { project, plain, name, branch, uncommitted, failedCheck, lastChat, firstChat } = useApp(useShallow(s => ({
    project: s.project,
    plain: !!s.projects.find(p => p.id === s.project)?.plain,
    // Only while it is true: the line below names the mode.
    firstChat: s.chats.length === 0 && boxPerm(s) === 'ask',
    name: s.projects.find(p => p.id === s.project)?.name ?? 'your project',
    branch: s.git?.repo ? s.git.branch : null,
    uncommitted: s.git?.repo ? fileCount(s.git.uncommitted) : 0,
    failedCheck: s.checks?.find(c => c.state === 'failed')?.name ?? null,
    lastChat: s.chats.filter(c => c.project === s.project && !c.archived && c.id !== s.chat)
      .reduce<typeof s.chats[number] | null>((a, c) => (!a || c.updated > a.updated ? c : a), null),
  })));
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
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="m-auto w-full max-w-[780px] py-8 max-[559px]:py-4">
        <div className="flex flex-col items-center px-8 max-[559px]:px-4 text-center">
          <div className="relative">
            <div className="pointer-events-none absolute -inset-8 bg-[radial-gradient(closest-side,#ff8a3d2e,transparent)]" />
            <Mark size={30} className="relative" />
          </div>
          <h1 className="mt-4 font-display text-[26px] font-semibold tracking-[-0.02em] text-text">What should Gemini work on?</h1>
          {plain ? (
            <p className="mt-1.5 flex flex-wrap items-center justify-center gap-x-2 gap-y-1 text-[13px] text-muted">
              <span>No project. Files this chat makes stay in a folder of its own.</span>
              <button type="button" onClick={() => void addProject()} className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-text-2 hover:bg-fill hover:text-text">
                <FolderPlus size={13} aria-hidden="true" />Add a project folder
              </button>
            </p>
          ) : (
            <p className="mt-1.5 flex items-center gap-2 text-[13px] text-muted">
              <span className="font-medium text-text-2">{name}</span>
              {branch && <span className="inline-flex items-center gap-1 font-mono text-[12px]"><GitBranch size={12} aria-hidden="true" />{branch}</span>}
            </p>
          )}
        </div>
        {/* Room above the box for its status lines (connecting, a queued message), which sit just over it. */}
        <div className="mt-10 max-[559px]:mt-5"><Composer /></div>
        <ul className="flex flex-col px-8 max-[559px]:px-4" aria-label="Suggestions">
          {suggestions.map(s => {
            const Icon = ICONS[s.key];
            return (
              <li key={s.key}>
                <button type="button" onClick={() => choose(s, suggestions)}
                  className="group -mx-1 flex h-9 w-[calc(100%+8px)] min-w-0 items-center gap-3 rounded-lg px-2.5 text-left text-sm text-text-2 transition-colors hover:bg-fill hover:text-text">
                  <Icon size={15} className="shrink-0 text-muted group-hover:text-accent" aria-hidden="true" />
                  <span className="min-w-0 truncate">{s.label}</span>
                  {s.meta && <span className="ml-auto shrink-0 pl-3 text-xs text-muted">{s.meta}</span>}
                </button>
              </li>
            );
          })}
        </ul>
        <p className="mt-4 flex flex-wrap items-center gap-x-3 gap-y-1 px-8 max-[559px]:px-4 text-xs text-muted">
          <span><kbd>@</kbd> mention a file</span>
          <span><kbd>!</kbd> run a shell command</span>
          <span><kbd>/</kbd> commands</span>
          <span><kbd>Ctrl K</kbd> find anything</span>
        </p>
        <FasterStarts />
        {firstChat && (
          <p className="mt-3 px-8 max-[559px]:px-4 text-xs text-muted">
            Ask first is on: Gemini asks before it changes a file or runs a command. Undo file edits puts a reply&apos;s edits back.
          </p>
        )}
      </div>
    </div>
  );
}
