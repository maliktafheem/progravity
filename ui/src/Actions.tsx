// Settings → Actions: the named commands Gemini may run in the open project. Gemini runs
// one by name only, exactly as defined here. "Allow and remember" on its approval grants that exact
// action until the action, or a project file it reads, changes.
import { useEffect, useId, useRef, useState, type FormEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { Check, ChevronDown, Plus, TriangleAlert } from 'lucide-react';
import type { ActionDefinition, LanguageServer, ProjectAction } from './tauri';
import { bridge } from './tauri';
import { changedSince, commandLine, duration } from './logic';
import { actionRenamed, keep, kept, setAutoCheck, setTypeErrors, showNotice, useApp } from './store';
import { Choice, MenuPopup } from './Composer';
import { Group, Line, Row } from './settingsUi';
import { Button, cx, FIELD, Toggle, useKept } from './ui';

const err = (e: unknown) => String(e);
const NAME = /^[a-z0-9][a-z0-9_-]{0,47}$/;
const INPUT = cx(FIELD, 'w-full font-mono text-[12.5px] placeholder:font-sans placeholder:text-sm');

const STATE: Record<ProjectAction['grant_state'], { text: string; tone: string }> = {
  granted: { text: 'Runs without asking', tone: 'text-text-2' },
  ungranted: { text: 'Asks each time', tone: 'text-muted' },
  changed: { text: 'Changed, so it asks again', tone: 'text-text' },
  unavailable: { text: 'Cannot run', tone: 'text-bad' },
};

/** What was typed into an action's form (`name`), or the new action's, stays until saved or cancelled. */
const formKey = (project: string, name = '') => `settings:action:${project}:${name}`;

/** Add or edit one action. The core resolves the program and checks every field; its error shows here. */
function ActionForm({ project, initial, remembered, onDone }: { project: string; initial?: ActionDefinition; remembered?: boolean; onDone: (saved: string | null) => void }) {
  const id = useId();
  const [typed, setTyped] = useKept(formKey(project, initial?.name), {
    name: initial?.name ?? '', program: initial?.program ?? '', args: initial?.args.join('\n') ?? '', folder: initial?.folder ?? '.',
    limit: initial?.timeout_ms ? String(initial.timeout_ms / 1000) : '',
  });
  const { name, program, args, folder, limit } = typed;
  const put = (change: Partial<typeof typed>) => { setTyped({ ...typed, ...change }); setError(''); };
  const done = (saved: string | null) => { keep(formKey(project, initial?.name)); onDone(saved); };
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const secs = limit.trim() ? Number(limit) : null;
  const badLimit = secs != null && !(secs >= 0.1 && secs <= 86_400); // the core takes 100 ms to 24 h
  const badName = !!name && !NAME.test(name);
  const valid = NAME.test(name) && !!program.trim() && !badLimit;
  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!valid || saving) return;
    // One argument per line, exactly as typed; blank lines are not arguments.
    const definition: ActionDefinition = {
      name, program: program.trim(), args: args.split('\n').map(a => a.replace(/\r$/, '')).filter(a => a !== ''),
      folder: folder.trim() || '.', timeout_ms: secs == null ? null : Math.round(secs * 1000),
    };
    setSaving(true);
    try {
      await (initial ? bridge.invoke('action_edit', { project, name: initial.name, definition }) : bridge.invoke('action_add', { project, definition }));
      if (initial) actionRenamed(project, initial.name, name);
      done(name);
    } catch (e) { setError(err(e)); setSaving(false); }
  };
  // Each field is described by its hint or its error (`<id>-hint`).
  const field = (key: string, label: string, hint?: string) => ({ label: <label htmlFor={`${id}-${key}`} className="text-sm text-text-2">{label}</label>, id: `${id}-${key}`, hint: hint && <p id={`${id}-${key}-hint`} className="text-xs text-muted">{hint}</p> });
  const hint = (key: string) => `${id}-${key}-hint`;
  const f = {
    name: field('name', 'Name', 'Gemini asks for the action by this name.'),
    program: field('program', 'Program', 'A program on PATH, such as cargo or node, or ./tools/name.exe in the project. Shells and .cmd or .bat files cannot be used.'),
    args: field('args', 'Arguments, one per line', 'For a package.json script, use the program npm with the two arguments run and the script name.'),
    folder: field('folder', 'Folder in the project'),
    limit: field('limit', 'Stop after (seconds)'),
  };
  return (
    <form onSubmit={e => void save(e)} onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); done(null); } }}
      className="flex flex-col gap-4 px-4 py-4" aria-label={initial ? `Edit ${initial.name}` : 'New action'}>
      <div className="grid grid-cols-2 gap-x-4 gap-y-3 max-[719px]:grid-cols-1">
        <div className="flex flex-col gap-1.5">{f.name.label}
          <input id={f.name.id} autoFocus value={name} onChange={e => put({ name: e.target.value.toLowerCase() })} maxLength={48} placeholder="test" spellCheck={false}
            aria-invalid={badName} aria-describedby={hint('name')} className={INPUT} />
          {badName ? <p id={hint('name')} className="text-sm text-bad">Use lowercase letters, digits, hyphens and underscores. Start with a letter or digit.</p> : f.name.hint}
        </div>
        <div className="flex flex-col gap-1.5">{f.program.label}
          <input id={f.program.id} value={program} onChange={e => put({ program: e.target.value })} placeholder="cargo" spellCheck={false} aria-describedby={hint('program')} className={INPUT} />
          {f.program.hint}
        </div>
      </div>
      <div className="flex flex-col gap-1.5">{f.args.label}
        <textarea id={f.args.id} value={args} onChange={e => put({ args: e.target.value })} rows={3} spellCheck={false} placeholder={'test\n--workspace'} aria-describedby={hint('args')}
          className={cx(INPUT, 'h-auto resize-y py-1.5 leading-[1.55]')} />
        {f.args.hint}
      </div>
      <div className="grid grid-cols-2 gap-x-4 gap-y-3 max-[719px]:grid-cols-1">
        <div className="flex flex-col gap-1.5">{f.folder.label}
          <input id={f.folder.id} value={folder} onChange={e => put({ folder: e.target.value })} placeholder="." spellCheck={false} className={INPUT} />
        </div>
        <div className="flex flex-col gap-1.5">{f.limit.label}
          <input id={f.limit.id} value={limit} onChange={e => put({ limit: e.target.value })} inputMode="numeric" placeholder="No limit"
            aria-invalid={badLimit} aria-describedby={badLimit ? hint('limit') : undefined} className={INPUT} />
          {badLimit && <p id={hint('limit')} className="text-sm text-bad">Enter 0.1 to 86400 seconds, or leave it empty.</p>}
        </div>
      </div>
      {error && <p role="alert" className="flex items-start gap-1.5 text-sm text-bad"><TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" />{error}</p>}
      <div className="flex items-center gap-2">
        {/* Not disabled while saving: a disabled button drops focus, and Esc would then leave Settings. */}
        <Button type="submit" variant="primary" className="btn-sm" disabled={!valid}>{saving ? 'Saving' : initial ? 'Save changes' : 'Add action'}</Button>
        <Button variant="ghost" className="btn-sm" onClick={() => done(null)}>Cancel</Button>
        {remembered && <span className="text-sm text-muted">After a change, its next run asks again.</span>}
      </div>
    </form>
  );
}

/** One action. `focus` (a counter, 0 for none) puts focus on its Edit button: after Save, Forget
 *  approval or Add, the button that was pressed is gone. `onChange` reloads the list. */
function ActionRow({ project, item, focus, onChange }: { project: string; item: ProjectAction; focus: number; onChange: (focus: string | null) => void }) {
  const [editing, setEditing] = useState(() => kept(formKey(project, item.definition.name)) !== undefined);
  const [confirming, setConfirming] = useState(false);
  const busy = useRef(false);
  const editBtn = useRef<HTMLButtonElement>(null);
  const deleteBtn = useRef<HTMLButtonElement>(null);
  useEffect(() => { if (focus) editBtn.current?.focus(); }, [focus]);
  const d = item.definition;
  const s = STATE[item.grant_state];
  const remembered = item.grant_state === 'granted' || item.grant_state === 'changed';
  // Cancel (or Esc) goes back to the button that opened the form or the question.
  const back = (to: typeof editBtn) => requestAnimationFrame(() => to.current?.focus());
  if (editing) return <ActionForm project={project} initial={d} remembered={remembered} onDone={saved => { setEditing(false); if (saved) onChange(saved); else back(editBtn); }} />;
  const call = async (command: 'action_revoke' | 'action_delete') => {
    if (busy.current) return;
    busy.current = true;
    try { await bridge.invoke(command, { project, name: d.name }); if (command === 'action_delete') actionRenamed(project, d.name, null); onChange(command === 'action_revoke' ? d.name : null); } catch (e) { showNotice(err(e)); }
    busy.current = false;
  };
  const cancelDelete = () => { setConfirming(false); back(deleteBtn); };
  return (
    <div className="flex flex-col gap-1 px-4 py-3">
      <div className="flex min-h-7 flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-mono text-sm font-medium break-all">{d.name}</span>
        <span className={cx('flex items-center gap-1.5 text-sm whitespace-nowrap', s.tone)}>
          {item.grant_state === 'granted' ? <Check size={13} className="shrink-0 text-ok" aria-hidden="true" /> : item.grant_state !== 'ungranted' && <TriangleAlert size={13} className="shrink-0" aria-hidden="true" />}{s.text}
        </span>
        {confirming ? (
          // Keyed: a fresh group, so Delete takes focus (autoFocus) instead of React reusing the row's buttons.
          <span key="confirm" role="group" aria-label={`Delete ${d.name}?`} className="ml-auto flex items-center gap-1"
            onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); cancelDelete(); } }}>
            <span className="mr-1 text-sm">Delete this action?</span>
            <Button className="btn-sm text-bad" autoFocus onClick={() => void call('action_delete')}>Delete</Button>
            <Button variant="ghost" className="btn-sm" onClick={cancelDelete}>Cancel</Button>
          </span>
        ) : (
          <span key="buttons" className="ml-auto flex items-center gap-1">
            {remembered && <Button variant="ghost" className="btn-sm" aria-label={`Forget approval for ${d.name}`} onClick={() => void call('action_revoke')}>Forget approval</Button>}
            <Button ref={editBtn} variant="ghost" className="btn-sm" aria-label={`Edit ${d.name}`} onClick={() => setEditing(true)}>Edit</Button>
            <Button ref={deleteBtn} variant="ghost" className="btn-sm" aria-label={`Delete ${d.name}`} onClick={() => setConfirming(true)}>Delete</Button>
          </span>
        )}
      </div>
      <p className="font-mono text-[12.5px] break-all text-text-2">{commandLine(d.program, d.args)}</p>
      <p className="flex flex-wrap gap-x-3 text-sm text-muted">
        <span>in {d.folder === '.' ? 'the project folder' : <span className="font-mono">{d.folder}</span>}</span>
        {d.timeout_ms ? <span>stops after {duration(d.timeout_ms)}</span> : null}
        {item.grant_state !== 'unavailable' && <span className="min-w-0 font-mono text-[12.5px] break-all">{item.program_path}</span>}
      </p>
      {item.changes.length > 0 && (
        <p className={cx('text-sm [overflow-wrap:anywhere]', s.tone)}>{item.grant_state === 'unavailable' ? item.changes.join(' ') : changedSince(item.changes)}</p>
      )}
    </div>
  );
}

/** Which action runs by itself after a reply that changed files. Picking one allows it as it is now. */
function AutoCheck({ project, items, onChange }: { project: string; items: ProjectAction[]; onChange: () => void }) {
  const picked = useApp(s => s.projects.find(p => p.id === project)?.auto_check) ?? '';
  const pick = async (name: string) => { await setAutoCheck(project, name || null, items.find(i => i.definition.name === name)?.fingerprint); onChange(); };
  return (
    <Row label="Check after edits" text={<>Runs by itself after each reply that changed files. When it fails, Gemini gets the output and goes on to fix it, up to three times. {items.length > 0 ? 'Picking an action allows it to run without asking.' : 'Add an action first, such as the project’s tests.'}</>}>
      <Menu.Root>
        <Menu.Trigger disabled={!items.length} aria-label={`Check after edits: ${picked || 'none'}`} className="btn btn-secondary font-normal">{picked ? <span className="font-mono text-[12.5px]">{picked}</span> : 'None'}<ChevronDown size={13} className="text-muted" aria-hidden="true" /></Menu.Trigger>
        <MenuPopup label="Check after edits" side="bottom" align="end">
          <Menu.RadioGroup value={picked} onValueChange={v => void pick(v)}>
            <Choice value="" label="None" />
            {items.map(i => <Choice key={i.definition.name} value={i.definition.name} label={i.definition.name} hint={commandLine(i.definition.program, i.definition.args)} disabled={i.grant_state === 'unavailable'} />)}
          </Menu.RadioGroup>
        </MenuPopup>
      </Menu.Root>
    </Row>
  );
}

/** The project's language servers look at each file Gemini edits, and it hears of the errors the edit brought. */
function TypeErrors({ project }: { project: string }) {
  const on = useApp(s => !!s.projects.find(p => p.id === project)?.type_errors);
  const [servers, setServers] = useState<LanguageServer[] | null>(null);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    let stale = false;
    bridge.invoke('type_errors_state', { project }).then(r => { if (!stale) setServers(r); }, () => { if (!stale) setServers([]); });
    return () => { stale = true; };
  }, [project, on, version]);
  const set = async (to: boolean) => { if (await setTypeErrors(project, to)) setVersion(v => v + 1); };
  const none = servers?.length === 0;
  return (
    <Group title="Type errors" note="A language server reads the whole project, as an editor does. The ones for Rust and Python can also run parts of it.">
      <Row label="Type errors after edits" text={none ? 'Works in projects with TypeScript, Python, Rust, Go or C++.' : 'After each edit, Gemini hears which type errors the edit brought and fixes them in the same reply.'}>
        <Toggle label="Type errors after edits" checked={on} disabled={!on && !servers?.some(s => s.state !== 'missing')} onChange={v => void set(v)} />
      </Row>
      {servers?.map(s => (
        <div key={s.name} className="flex min-h-10 items-center gap-3 px-4 py-2 text-sm">
          <span className="w-24 shrink-0">{s.name}</span>
          <span className={cx('min-w-0 flex-1 [overflow-wrap:anywhere]', s.state === 'missing' ? 'text-text-2' : 'text-muted')}>
            {s.state === 'missing' ? s.get : s.state === 'changed' ? 'This server changed since you allowed it, so it does not run' : <span className="font-mono text-[12.5px]">{s.program}</span>}
          </span>
          {on && s.state === 'changed' && <Button className="btn-sm" aria-label={`Allow the ${s.name} server`} onClick={() => void set(true)}>Allow</Button>}
        </div>
      ))}
    </Group>
  );
}

function Actions({ project, name }: { project: string; name: string }) {
  const [items, setItems] = useState<ProjectAction[] | null>(null);
  const [listError, setListError] = useState('');
  const [suggestions, setSuggestions] = useState<ActionDefinition[]>([]);
  const [suggestError, setSuggestError] = useState('');
  const [version, setVersion] = useState(0);
  const [adding, setAdding] = useState(() => kept(formKey(project)) !== undefined);
  const [focus, setFocus] = useState({ name: '', n: 0 });
  const newBtn = useRef<HTMLButtonElement>(null);
  const addBusy = useRef(false);
  useEffect(() => {
    let stale = false;
    bridge.invoke('actions_list', { project }).then(r => { if (!stale) { setItems(r); setListError(''); } }, e => { if (!stale) { setItems([]); setListError(err(e)); } });
    bridge.invoke('actions_suggest', { project }).then(r => { if (!stale) { setSuggestions(r); setSuggestError(''); } }, e => { if (!stale) setSuggestError(err(e)); });
    return () => { stale = true; };
  }, [project, version]);
  // Reload; focus goes to the named action's Edit button, or to New action.
  const changed = (to: string | null) => {
    setVersion(v => v + 1);
    if (to) setFocus(f => ({ name: to, n: f.n + 1 }));
    else newBtn.current?.focus();
  };
  const add = async (definition: ActionDefinition) => {
    if (addBusy.current) return;
    addBusy.current = true;
    try { await bridge.invoke('action_add', { project, definition }); changed(definition.name); } catch (e) { showNotice(err(e)); }
    addBusy.current = false;
  };
  const fresh = suggestions.filter(s => !items?.some(i => i.definition.name === s.name));
  return (
    <>
      <Group title={`Actions for ${name}`} name="Actions"
        note="Gemini can run one by its name, exactly as written here, and cannot change it. It asks until you choose “Allow and remember”, and again when the action or a file it reads changes. Their results show under each reply.">
        {items == null ? <Line>Reading</Line>
          : <AutoCheck project={project} items={items} onChange={() => setVersion(v => v + 1)} />}
        {items?.map(item => <ActionRow key={item.definition.name} project={project} item={item} focus={focus.name === item.definition.name ? focus.n : 0} onChange={changed} />)}
        {listError && <p role="alert" className="flex items-start gap-1.5 px-4 py-3 text-sm text-bad"><TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" />{listError}</p>}
        {items?.length === 0 && !listError && !adding && <Line>No actions yet.{fresh.length > 0 && ' This project suggests some, below.'}</Line>}
        {adding ? <ActionForm project={project} onDone={saved => { setAdding(false); if (saved) setVersion(v => v + 1); requestAnimationFrame(() => newBtn.current?.focus()); }} /> : (
          <button ref={newBtn} type="button" onClick={() => setAdding(true)} className="flex w-full items-center gap-2 px-4 py-2.5 text-left text-sm font-medium text-text-2 hover:bg-fill hover:text-text focus-visible:-outline-offset-2">
            <Plus size={14} aria-hidden="true" />New action
          </button>
        )}
      </Group>
      <TypeErrors project={project} />
      {(fresh.length > 0 || suggestError) && (
        <Group title="Suggested from this project" note="Found in package.json, Cargo.toml and the Makefile.">
          {suggestError && <p className="flex items-start gap-1.5 px-4 py-3 text-sm text-bad"><TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" />{suggestError}</p>}
          {fresh.map(s => (
            <div key={s.name} className="flex items-center gap-3 px-4 py-2">
              <span className="w-28 shrink-0 truncate text-sm">{s.name}</span>
              <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-muted">{commandLine(s.program, s.args)}</span>
              <Button className="btn-sm" aria-label={`Add ${s.name}`} onClick={() => void add(s)}><Plus size={13} aria-hidden="true" />Add</Button>
            </div>
          ))}
        </Group>
      )}
    </>
  );
}

export function ProjectActions() {
  const { project, name } = useApp(useShallow(s => {
    const p = s.projects.find(x => x.id === s.project);
    return { project: p?.id ?? null, name: p?.name ?? '' };
  }));
  if (!project) {
    return (
      <Group title="Actions">
        <Line>Actions belong to a project. Open one in the sidebar first.</Line>
      </Group>
    );
  }
  return <Actions key={project} project={project} name={name} />;
}
