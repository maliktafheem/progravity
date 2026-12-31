// Settings → Instructions: the files the app sends Gemini with each new chat (global AGENTS.md, the
// project's own files), the memory Gemini keeps with `remember`, and saved slash commands. Everything
// is a plain file the user can also edit elsewhere; the app saves exactly what is typed here.
import { lazy, Suspense, useEffect, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Check, ExternalLink, Pencil, Plus, Trash2, TriangleAlert } from 'lucide-react';
import type { AgentFilesStatus, FileScope, PromptInfo, TextFile } from './tauri';
import { bridge, FILE_CHANGED } from './tauri';
import { fileSize, plainPath, styleName } from './logic';
import { keep, kept, loadPrompts, loadStyles, refresh, showNotice, useApp } from './store';
import { Group, Line, Row } from './settingsUi';
import { HooksSection, McpServersSection } from './Integrations';
import { Button, cx, FIELD, IconButton, IfDeveloper, Segmented, Tip, Toggle, useKept } from './ui';

const HarnessLibrarySection = lazy(() => import('./HarnessViews').then(m => ({ default: m.HarnessLibrarySection })));

const err = (e: unknown) => String(e);

/** A text file edited in place: read once, saved on request, never overwritten while unchanged. Unsaved
 *  text is kept under `id` and comes back with the page. A file that cannot be read is not opened: an
 *  empty box there would invite a save over what the file holds. A save names the version it was typed
 *  over: when the file changed meanwhile (Gemini remembered something, another editor saved), nothing is
 *  written, the text stays, and the user picks the newer file or saves over it. */
function FileEditor({ id, load, save, placeholder, rows = 10, extra, label }: {
  id: string;
  label?: string;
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
        {label && <div className="text-sm font-medium">{label}</div>}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p role="alert" className="flex min-w-0 flex-1 items-start gap-1.5 text-sm text-bad"><TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" /><span>This file could not be read. {failed}</span></p>
          <Button className="btn-sm" onClick={() => setReads(n => n + 1)}>Try again</Button>
        </div>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5">
      {label && <div className="text-sm font-medium">{label}</div>}
      <textarea aria-label={label ?? 'Your instructions'} value={text} onChange={e => edit(e.target.value)} rows={rows} spellCheck={false} disabled={saved === null}
        placeholder={saved === null ? 'Reading' : placeholder}
        onKeyDown={e => { if (e.key === 's' && e.ctrlKey && dirty) { e.preventDefault(); void doSave(); } }}
        className="w-full resize-y rounded-lg border border-line-2 bg-surface px-3 py-2 font-mono text-[12.5px] leading-[1.55] outline-none placeholder:font-sans placeholder:text-sm placeholder:text-muted focus:border-accent" />
      {newer && dirty && (
        <p role="alert" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
          This file changed after you began editing it here, so your text is not saved yet. Saving replaces it with your text.
          <Button variant="ghost" className="btn-sm" onClick={reset}>Load the newer version</Button>
        </p>
      )}
      <div className="flex items-center gap-2">
        <Button variant="primary" className="btn-sm" disabled={!dirty || state === 'saving'} onClick={() => void doSave()}>{state === 'saving' ? 'Saving' : 'Save'}</Button>
        {dirty && <Button variant="ghost" className="btn-sm" onClick={reset}>Discard changes</Button>}
        {state === 'saved' && !dirty && <span className="flex items-center gap-1 text-sm text-text-2"><Check size={13} className="text-ok" />Saved</span>}
        {extra}
        {path && <Tip label={path}><span className="ml-auto min-w-0 truncate font-mono text-xs text-muted">{path}</span></Tip>}
      </div>
    </div>
  );
}

function Included({ status }: { status: AgentFilesStatus | null }) {
  if (!status) return <Line>Reading</Line>;
  const { files, counts, errors } = status;
  const n = (k: number, one: string, many: string) => `${k} ${k === 1 ? one : many}`;
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5 text-sm">
      {files.length ? (
        <ul className="flex flex-col gap-1">
          {files.map(f => (
            <li key={`${f.scope}:${f.path}`} className={cx('flex items-center gap-2', !f.included && 'text-muted')}>
              {f.included ? <Check size={14} className="shrink-0 text-ok" aria-hidden="true" /> : <span className="size-3.5 shrink-0" />}
              <Tip label={f.path}><span className="min-w-0 truncate font-mono text-[12.5px]">{f.path}</span></Tip>
              <span className="shrink-0 text-xs text-muted">{f.scope === 'global' ? 'every project' : 'this project'}</span>
              <span className="ml-auto shrink-0 text-xs text-muted tabular-nums">{!f.included ? 'not sent' : f.partly ? `${fileSize(f.bytes)}, only the newest notes go along` : fileSize(f.bytes)}</span>
            </li>
          ))}
        </ul>
      ) : <p className="text-muted">No instruction files yet. New chats start without any.</p>}
      <p className="text-muted">
        And when a task calls for them: {[n(counts.skills, 'skill', 'skills'), n(counts.commands, 'command', 'commands'), n(counts.agents, 'subagent definition', 'subagent definitions'), n(counts.rules, 'path rule', 'path rules')].join(', ')}
      </p>
      {errors.map(e => (
        <p key={`${e.scope}:${e.name}`} className="flex items-start gap-2 text-bad"><TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" /><span><span className="font-mono text-[12.5px]">{e.name}</span> is left out: {e.reason}</span></p>
      ))}
    </div>
  );
}

type FileDraft = { scope: FileScope; name: string; description: string; text: string };
/** Commands and answer styles: Markdown files of the same shape, in the project or for every one. */
const KINDS = {
  command: {
    draft: 'settings:command', title: 'Commands', one: 'command', list: 'prompts_list', save: 'prompts_save', remove: 'prompts_delete', reserved: 'compact', reservedText: '/compact is reserved.',
    note: 'Type / and a name at the start of a message, and Gemini gets the text saved here.',
    text: 'The message it sends. $ARGUMENTS stands for what you type after the command.',
  },
  style: {
    draft: 'settings:style', title: 'Answer styles', one: 'style', list: 'styles_list', save: 'styles_save', remove: 'styles_delete', reserved: 'normal', reservedText: 'Normal means no style.',
    note: 'How Gemini answers in a chat. Pick one under + in the message box, or type /style. It never changes what Gemini may do.',
    text: 'How Gemini should answer. For example: Draw a small diagram first, then explain it in three sentences.',
  },
} as const;
type Kind = keyof typeof KINDS;

function NewFile({ kind, project, onDone }: { kind: Kind; project: string | null; onDone: () => void }) {
  const k = KINDS[kind];
  const [draft, setDraft] = useKept<FileDraft>(k.draft, { scope: project ? 'project' : 'global', name: '', description: '', text: '' });
  const { name, description, text } = draft;
  const scope = project ? draft.scope : 'global';
  const close = () => { keep(k.draft); onDone(); };
  const valid = /^[a-z0-9-]{1,32}$/.test(name) && name !== k.reserved && !!text.trim();
  const save = async () => {
    try {
      await bridge.invoke(k.save, { scope, ...(scope === 'project' && project ? { project } : {}), name, text, ...(description.trim() ? { description: description.trim() } : {}) });
      close();
    } catch (e) { showNotice(err(e)); }
  };
  const label = k.one[0].toUpperCase() + k.one.slice(1);
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5">
      <div className="flex flex-wrap gap-2">
        <input value={name} onChange={e => setDraft({ ...draft, name: e.target.value.toLowerCase() })} placeholder="name" aria-label={`${label} name`} maxLength={32} className={cx(FIELD, 'w-40 font-mono')} />
        <input value={description} onChange={e => setDraft({ ...draft, description: e.target.value })} placeholder="What it does (optional)" aria-label="Description" maxLength={200} className={cx(FIELD, 'min-w-0 flex-[1_1_200px]')} />
        {project && (
          <Segmented<FileScope> value={scope} onChange={scope => setDraft({ ...draft, scope })} label="Where it is saved"
            items={[{ value: 'project', label: 'This project' }, { value: 'global', label: 'Every project' }]} />
        )}
      </div>
      <textarea value={text} onChange={e => setDraft({ ...draft, text: e.target.value })} rows={5} spellCheck={false} maxLength={16384} aria-label={`${label} text`}
        placeholder={k.text}
        className="w-full resize-y rounded-lg border border-line-2 bg-surface px-3 py-2 font-mono text-[12.5px] leading-[1.55] outline-none placeholder:font-sans placeholder:text-sm placeholder:text-muted focus:border-accent" />
      <div className="flex items-center gap-2">
        <Button variant="primary" className="btn-sm" disabled={!valid} onClick={() => void save()}>Save {k.one}</Button>
        <Button variant="ghost" className="btn-sm" onClick={close}>Cancel</Button>
        {name && !/^[a-z0-9-]{1,32}$/.test(name) && <span className="text-sm text-bad">Use lowercase letters, digits and hyphens.</span>}
        {name === k.reserved && <span className="text-sm text-bad">{k.reservedText}</span>}
      </div>
    </div>
  );
}

function OwnFiles({ kind, project }: { kind: Kind; project: string | null }) {
  const k = KINDS[kind];
  const files = useApp(s => (kind === 'style' ? s.styles : s.prompts));
  const load = kind === 'style' ? loadStyles : loadPrompts;
  const [adding, setAdding] = useState(() => kept(k.draft) !== undefined);
  // Another one to edit starts the form afresh.
  const [form, setForm] = useState(0);
  useEffect(() => { void load(); }, [project, load]);
  const remove = async (p: PromptInfo) => {
    if (p.scope === 'builtin') return;
    try { await bridge.invoke(k.remove, { scope: p.scope, ...(p.scope === 'project' && project ? { project } : {}), name: p.name }); void load(); } catch (e) { showNotice(err(e)); }
  };
  const edit = (p: PromptInfo) => {
    if (p.scope === 'builtin') return;
    keep(k.draft, { scope: p.scope, name: p.name, description: p.description ?? '', text: p.text ?? '' } satisfies FileDraft);
    setForm(n => n + 1);
    setAdding(true);
  };
  const shown = (p: PromptInfo) => (kind === 'command' ? `/${p.name}` : p.scope === 'builtin' ? styleName(p.name) : p.name);
  return (
    <Group title={k.title} note={k.note}>
      {(files ?? []).map(p => (
        <div key={`${p.scope}:${p.name}`} className="group flex items-center gap-3 px-4 py-2 text-sm">
          <span className={kind === 'command' ? 'font-mono text-[12.5px]' : undefined}>{shown(p)}</span>
          <span className="min-w-0 flex-1 truncate text-muted">{p.description}</span>
          <span className="shrink-0 text-xs text-muted">{p.scope === 'builtin' ? 'built in' : p.scope === 'global' ? 'every project' : 'this project'}</span>
          {kind === 'style' && p.scope !== 'builtin' && <IconButton label={`Edit ${p.name}`} onClick={() => edit(p)}><Pencil size={14} aria-hidden="true" /></IconButton>}
          {p.scope !== 'builtin' && (
            <IconButton label={`Delete ${shown(p)}`} onClick={() => void remove(p)}><Trash2 size={14} aria-hidden="true" /></IconButton>
          )}
        </div>
      ))}
      {adding ? <NewFile key={form} kind={kind} project={project} onDone={() => { setAdding(false); void load(); }} /> : (
        <button type="button" onClick={() => setAdding(true)} className="flex w-full items-center gap-2 px-4 py-2.5 text-left text-sm font-medium text-text-2 hover:bg-fill hover:text-text focus-visible:-outline-offset-2">
          <Plus size={14} aria-hidden="true" />New {k.one}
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
      <Group title="For every project" note="Sent at the start of every new chat, before the project's own files. An open chat hears of a change with your next message.">
        <FileEditor id="global" rows={12} placeholder="How Gemini should work for you: your conventions, tools you prefer, things to avoid."
          load={() => bridge.invoke('instructions_get_global', {})} save={(text, version) => bridge.invoke('instructions_set_global', { text, version }).then(saved)}
          extra={<Button variant="ghost" className="btn-sm" onClick={() => void open()}><ExternalLink size={13} aria-hidden="true" />Open in your editor</Button>} />
      </Group>
      {project && (
        <Group title={`For ${name}`} note="Gemini reads the project's AGENTS.md (or GEMINI.md, or CLAUDE.md) and its .agents folder. Your own notes for it stay out of Git.">
          <Row label="Use this project's agent files" text={enabled ? undefined : 'New chats get only what is written above, and the memory.'}>
            <Toggle checked={enabled} onChange={v => void setEnabled(v)} label="Use this project's agent files" />
          </Row>
          <FileEditor key={`local:${project}`} id={`local:${project}`} rows={6} label="Your own notes for this project" placeholder="Only you and Gemini see these."
            load={() => bridge.invoke('instructions_get_local', { project })} save={(text, version) => bridge.invoke('instructions_set_local', { project, text, version }).then(saved)} />
        </Group>
      )}
      <Group title="Sent with the next new chat" note="Read when a chat starts. Files deeper in the project are added when Gemini first works in their folder.">
        <Included status={status} />
      </Group>
      <Group title="Memory" note="Ask Gemini to remember something and it writes it here, with the date. Edit or delete these notes as you like.">
        <FileEditor key="memory:global" id="memory:global" rows={5} label="Every project" placeholder="Nothing remembered yet." load={() => bridge.invoke('memory_get', { scope: 'global' })}
          save={(text, version) => bridge.invoke('memory_set', { scope: 'global', text, version }).then(saved)} />
        {project && (
          <>
            <FileEditor key={`memory:${project}`} id={`memory:${project}`} rows={5} label="This project" placeholder="Nothing remembered yet." load={() => bridge.invoke('memory_get', { scope: 'project', project })}
              save={(text, version) => bridge.invoke('memory_set', { scope: 'project', project, text, version }).then(saved)} />
          </>
        )}
      </Group>
      <OwnFiles kind="style" project={project} />
      <OwnFiles kind="command" project={project} />
      <IfDeveloper><Suspense fallback={null}><HarnessLibrarySection project={project} /></Suspense></IfDeveloper>
      <HooksSection project={project} enabled={enabled} />
      <McpServersSection project={project} enabled={enabled} />
    </>
  );
}
