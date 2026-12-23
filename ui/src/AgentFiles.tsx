// Settings → Instructions: the files the app sends Gemini with each new chat (global AGENTS.md, the
// project's own files), the memory Gemini keeps with `remember`, and saved slash commands. Everything
// is a plain file the user can also edit elsewhere; the app saves exactly what is typed here.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Check, ExternalLink, Plus, Trash2, TriangleAlert } from 'lucide-react';
import type { AgentFilesStatus, FileScope, PromptInfo, TextFile } from './tauri';
import { bridge, FILE_CHANGED } from './tauri';
import { fileSize, plainPath } from './logic';
import { keep, kept, loadPrompts, refresh, showNotice, useApp } from './store';
import { Group, Row } from './Settings';
import { HooksSection, McpServersSection } from './Integrations';
import { HarnessLibrarySection, IfDeveloper } from './HarnessViews';
import { Button, cx, Segmented, Tip, Toggle, useKept } from './ui';

const err = (e: unknown) => String(e);

/** A text file edited in place: read once, saved on request, never overwritten while unchanged. Unsaved
 *  text is kept under `id` and comes back with the page. A file that cannot be read is not opened: an
 *  empty box there would invite a save over what the file holds. A save names the version it was typed
 *  over: when the file changed meanwhile (Gemini remembered something, another editor saved), nothing is
 *  written, the text stays, and the user picks the newer file or saves over it. */
function FileEditor({ id, load, save, placeholder, rows = 10, extra, label }: {
  id: string;
  label?: ReactNode;
  load: () => Promise<TextFile>;
  /** Answers the version saved. */
  save: (text: string, version: string) => Promise<string>;
  placeholder: string;
  rows?: number;
  extra?: ReactNode;
}) {
  const [saved, setSaved] = useState<string | null>(null);
  const [text, setText] = useState('');
  const [path, setPath] = useState('');
  const [version, setVersion] = useState('');
  const [state, setState] = useState<'' | 'saving' | 'saved'>('');
  // The file as it is now differs from the one the kept text was typed over.
  const [newer, setNewer] = useState(false);
  const [failed, setFailed] = useState('');
  const [reads, setReads] = useState(0);
  useEffect(() => {
    let stale = false;
    load().then(r => {
      if (stale) return;
      const mine = kept<{ text: string; base: string }>(`file:${id}`);
      setSaved(r.text); setText(mine?.text ?? r.text); setPath(plainPath(r.path)); setVersion(r.version);
      setNewer(!!mine && mine.base !== r.text && mine.text !== r.text);
      setFailed('');
    }, e => { if (!stale) setFailed(err(e)); });
    return () => { stale = true; };
    // The loader changes identity on every render; the editor reads once per mount (keyed by its owner) and on Try again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reads]);
  // Typing goes on while a save is under way.
  const typed = useRef(text);
  typed.current = text;
  const dirty = saved !== null && text !== saved;
  const edit = (next: string) => { setText(next); setState(''); keep(`file:${id}`, next === saved ? undefined : { text: next, base: saved }); };
  const reset = () => { edit(saved ?? ''); setNewer(false); };
  const doSave = async () => {
    setState('saving');
    try {
      setVersion(await save(text, version));
      setSaved(text); setNewer(false); setState('saved');
      keep(`file:${id}`, typed.current === text ? undefined : { text: typed.current, base: text });
    } catch (e) {
      setState('');
      if (err(e) !== FILE_CHANGED) return showNotice(err(e));
      // Read again: the next save is over what the file holds now, and says so first.
      try {
        const now = await load();
        setSaved(now.text); setVersion(now.version); setNewer(true);
        keep(`file:${id}`, typed.current === now.text ? undefined : { text: typed.current, base: now.text });
      } catch (e) { showNotice(err(e)); }
    }
  };
  if (failed) {
    return (
      <div className="flex flex-col gap-2 px-4 py-3.5">
        {label && <div className="text-sm">{label}</div>}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p role="alert" className="flex min-w-0 flex-1 items-start gap-1.5 text-xs text-bad"><TriangleAlert size={12} className="mt-0.5 shrink-0" aria-hidden="true" /><span>This file could not be read. {failed}</span></p>
          <Button className="h-7" onClick={() => setReads(n => n + 1)}>Try again</Button>
        </div>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5">
      {label && <div className="text-sm">{label}</div>}
      <textarea value={text} onChange={e => edit(e.target.value)} rows={rows} spellCheck={false} disabled={saved === null}
        placeholder={saved === null ? 'Reading' : placeholder}
        onKeyDown={e => { if (e.key === 's' && e.ctrlKey && dirty) { e.preventDefault(); void doSave(); } }}
        className="w-full resize-y rounded-lg border border-line-2 bg-panel px-3 py-2 font-mono text-[12.5px] leading-[1.55] outline-none placeholder:font-sans placeholder:text-muted focus:border-accent" />
      {newer && dirty && (
        <p role="alert" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-auto">
          This file changed after you began editing it here, so your text is not saved yet. Saving replaces it with your text.
          <Button variant="ghost" className="h-7 text-xs" onClick={reset}>Load the newer version</Button>
        </p>
      )}
      <div className="flex items-center gap-2">
        <Button variant="primary" className="h-7" disabled={!dirty || state === 'saving'} onClick={() => void doSave()}>{state === 'saving' ? 'Saving' : 'Save'}</Button>
        {dirty && <Button variant="ghost" className="h-7" onClick={reset}>Discard changes</Button>}
        {state === 'saved' && !dirty && <span className="flex items-center gap-1 text-xs text-ok"><Check size={12} />Saved</span>}
        {extra}
        {path && <Tip label={path}><span className="ml-auto min-w-0 truncate font-mono text-[11px] text-muted">{path}</span></Tip>}
      </div>
    </div>
  );
}

function Included({ status }: { status: AgentFilesStatus | null }) {
  if (!status) return <p className="px-4 py-3.5 text-xs text-muted">Reading</p>;
  const { files, counts, errors } = status;
  const n = (k: number, one: string, many: string) => `${k} ${k === 1 ? one : many}`;
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5 text-[13px]">
      {files.length ? (
        <ul className="flex flex-col gap-1">
          {files.map(f => (
            <li key={`${f.scope}:${f.path}`} className={cx('flex items-center gap-2', !f.included && 'text-muted')}>
              {f.included ? <Check size={13} className="shrink-0 text-ok" /> : <span className="size-[13px] shrink-0" />}
              <Tip label={f.path}><span className="min-w-0 truncate font-mono text-[12px]">{f.path}</span></Tip>
              <span className="shrink-0 text-xs text-muted">{f.scope}</span>
              <span className="ml-auto shrink-0 text-xs text-muted tabular-nums">{f.included ? fileSize(f.bytes) : 'not sent'}</span>
            </li>
          ))}
        </ul>
      ) : <p className="text-xs text-muted">No instruction files yet. New chats start without any.</p>}
      <p className="text-xs text-muted">
        {[n(counts.skills, 'skill', 'skills'), n(counts.commands, 'command', 'commands'), n(counts.agents, 'subagent definition', 'subagent definitions'), n(counts.rules, 'path rule', 'path rules')].join(', ')}
      </p>
      {errors.map(e => (
        <p key={`${e.scope}:${e.name}`} className="flex items-start gap-1.5 text-xs text-bad"><TriangleAlert size={12} className="mt-0.5 shrink-0" /><span><span className="font-mono">{e.name}</span> ({e.scope}): {e.reason}</span></p>
      ))}
    </div>
  );
}

type CommandDraft = { scope: FileScope; name: string; description: string; text: string };
const COMMAND = 'settings:command';

function NewCommand({ project, onDone }: { project: string | null; onDone: () => void }) {
  const [draft, setDraft] = useKept<CommandDraft>(COMMAND, { scope: project ? 'project' : 'global', name: '', description: '', text: '' });
  const { name, description, text } = draft;
  const scope = project ? draft.scope : 'global';
  const close = () => { keep(COMMAND); onDone(); };
  const valid = /^[a-z0-9-]{1,32}$/.test(name) && name !== 'compact' && !!text.trim();
  const save = async () => {
    try {
      await bridge.invoke('prompts_save', { scope, ...(scope === 'project' && project ? { project } : {}), name, text, ...(description.trim() ? { description: description.trim() } : {}) });
      close();
    } catch (e) { showNotice(err(e)); }
  };
  const input = 'h-8 rounded-lg border border-line-2 bg-panel px-2.5 text-sm outline-none focus:border-accent';
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5">
      <div className="flex gap-2">
        <input value={name} onChange={e => setDraft({ ...draft, name: e.target.value.toLowerCase() })} placeholder="name" aria-label="Command name" maxLength={32} className={cx(input, 'w-40 font-mono')} />
        <input value={description} onChange={e => setDraft({ ...draft, description: e.target.value })} placeholder="What it does (optional)" aria-label="Description" maxLength={200} className={cx(input, 'min-w-0 flex-1')} />
        {project && (
          <Segmented<FileScope> value={scope} onChange={scope => setDraft({ ...draft, scope })} label="Where it is saved"
            items={[{ value: 'project', label: 'This project' }, { value: 'global', label: 'All projects' }]} />
        )}
      </div>
      <textarea value={text} onChange={e => setDraft({ ...draft, text: e.target.value })} rows={5} spellCheck={false} maxLength={16384} aria-label="Command text"
        placeholder="The message it sends. $ARGUMENTS stands for what you type after the command."
        className="resize-y rounded-lg border border-line-2 bg-panel px-3 py-2 font-mono text-[12.5px] leading-[1.55] outline-none placeholder:font-sans placeholder:text-muted focus:border-accent" />
      <div className="flex items-center gap-2">
        <Button variant="primary" className="h-7" disabled={!valid} onClick={() => void save()}>Save command</Button>
        <Button variant="ghost" className="h-7" onClick={close}>Cancel</Button>
        {name && !/^[a-z0-9-]{1,32}$/.test(name) && <span className="text-xs text-bad">Use lowercase letters, digits and hyphens.</span>}
        {name === 'compact' && <span className="text-xs text-bad">/compact is reserved.</span>}
      </div>
    </div>
  );
}

function Commands({ project }: { project: string | null }) {
  const prompts = useApp(s => s.prompts);
  const [adding, setAdding] = useState(() => kept(COMMAND) !== undefined);
  useEffect(() => { void loadPrompts(); }, [project]);
  const remove = async (p: PromptInfo) => {
    if (p.scope === 'builtin') return;
    try { await bridge.invoke('prompts_delete', { scope: p.scope, ...(p.scope === 'project' && project ? { project } : {}), name: p.name }); void loadPrompts(); } catch (e) { showNotice(err(e)); }
  };
  return (
    <Group title="Commands" note={<>Type <span className="font-mono">/name</span> at the start of a message to send a command's text; what follows the name replaces <span className="font-mono">$ARGUMENTS</span>. Commands are Markdown files in the app's folder (all projects) or in the project's <span className="font-mono">.agents\commands</span>.</>}>
      {(prompts ?? []).map(p => (
        <div key={`${p.scope}:${p.name}`} className="group flex items-center gap-3 px-4 py-2.5">
          <span className="font-mono text-sm">/{p.name}</span>
          <span className="min-w-0 flex-1 truncate text-xs text-muted">{p.description}</span>
          <span className="shrink-0 text-xs text-muted">{p.scope === 'builtin' ? 'built in' : p.scope === 'global' ? 'all projects' : 'this project'}</span>
          {p.scope !== 'builtin' && (
            <button type="button" aria-label={`Delete /${p.name}`} onClick={() => void remove(p)} className="rounded p-1 text-muted opacity-0 group-hover:opacity-100 hover:text-bad focus:opacity-100">
              <Trash2 size={13} />
            </button>
          )}
        </div>
      ))}
      {adding ? <NewCommand project={project} onDone={() => { setAdding(false); void loadPrompts(); }} /> : (
        <button type="button" onClick={() => setAdding(true)} className="flex w-full items-center gap-2 px-4 py-2.5 text-left text-sm text-text-2 hover:text-text">
          <Plus size={14} />New command
        </button>
      )}
    </Group>
  );
}

export function Instructions() {
  const { project, enabled, name } = useApp(useShallow(s => {
    const p = s.projects.find(x => x.id === s.project);
    return { project: p?.id ?? null, enabled: p?.instructions_enabled !== false, name: p?.name ?? '' };
  }));
  const [status, setStatus] = useState<AgentFilesStatus | null>(null);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    let stale = false;
    bridge.invoke('agent_files_status', project ? { project } : {}).then(s => { if (!stale) setStatus(s); }, e => { if (!stale) showNotice(err(e)); });
    return () => { stale = true; };
  }, [project, version]);
  const changed = () => setVersion(v => v + 1);
  const saved = (version: string) => { changed(); return version; };
  const setEnabled = async (on: boolean) => {
    if (!project) return;
    try { await bridge.invoke('agent_files_set_project_enabled', { project, enabled: on }); await refresh(); changed(); } catch (e) { showNotice(err(e)); }
  };
  const open = async () => { try { await bridge.invoke('instructions_open_global', {}); } catch (e) { showNotice(err(e)); } };
  return (
    <>
      <Group title="Global instructions" note="Sent at the start of every new chat, in every project, before the project's own files. Changes apply to chats started after saving.">
        <FileEditor id="global" rows={12} placeholder="How Gemini should work for you: your conventions, tools you prefer, things to avoid."
          load={() => bridge.invoke('instructions_get_global', {})} save={(text, version) => bridge.invoke('instructions_set_global', { text, version }).then(saved)}
          extra={<Button variant="ghost" className="h-7" onClick={() => void open()}><ExternalLink size={12} />Open in editor</Button>} />
      </Group>
      {project && (
        <Group title={`This project: ${name}`} note={<>The project's <span className="font-mono">AGENTS.md</span> (or <span className="font-mono">GEMINI.md</span>, <span className="font-mono">CLAUDE.md</span>) and its <span className="font-mono">.agents</span> folder are read from the project. <span className="font-mono">AGENTS.local.md</span> is yours alone: the app keeps it out of Git.</>}>
          <Row label="Use this project's agent files" text="Off: new chats get only the global instructions and memory.">
            <Toggle checked={enabled} onChange={v => void setEnabled(v)} label="Use this project's agent files" />
          </Row>
          <FileEditor key={`local:${project}`} id={`local:${project}`} rows={6} label={<>Your notes for this project <span className="font-mono text-xs text-muted">AGENTS.local.md</span></>} placeholder="Notes only for you and this project, not shared through Git."
            load={() => bridge.invoke('instructions_get_local', { project })} save={(text, version) => bridge.invoke('instructions_set_local', { project, text, version }).then(saved)} />
        </Group>
      )}
      <Group title="Sent with the next new chat" note="Files are read when a chat starts; nested AGENTS.md files and path rules are added when Gemini first touches their folder.">
        <Included status={status} />
      </Group>
      <Group title="Memory" note="Gemini adds dated notes here with its remember tool when you ask it to remember something. A note for all projects asks you first, except in Full access. Edit or delete them freely.">
        <FileEditor key="memory:global" id="memory:global" rows={5} label="All projects" placeholder="Nothing remembered yet." load={() => bridge.invoke('memory_get', { scope: 'global' })}
          save={(text, version) => bridge.invoke('memory_set', { scope: 'global', text, version }).then(saved)} />
        {project && (
          <>
            <FileEditor key={`memory:${project}`} id={`memory:${project}`} rows={5} label="This project" placeholder="Nothing remembered yet." load={() => bridge.invoke('memory_get', { scope: 'project', project })}
              save={(text, version) => bridge.invoke('memory_set', { scope: 'project', project, text, version }).then(saved)} />
          </>
        )}
      </Group>
      <Commands project={project} />
      <IfDeveloper><HarnessLibrarySection project={project} /></IfDeveloper>
      <HooksSection project={project} enabled={enabled} />
      <McpServersSection project={project} enabled={enabled} />
    </>
  );
}
