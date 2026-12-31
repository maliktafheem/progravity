// Settings -> Schedules: in-app recurring project tasks (schedules.rs — no background daemon).
import { useEffect, useState, type FormEvent, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { ChevronDown, ChevronRight, Pencil, Plus, Trash2 } from 'lucide-react';
import type { Perm, Schedule, ScheduleCadence, ScheduleInput, ScheduleKind } from './tauri';
import { moment, PERM_ICON, permTone, PERMS, upper } from './logic';
import { closeSettings, deleteSchedule, keep, kept, loadSchedules, runScheduleNow, saveSchedule, seeSchedules, selectChat, selectProject, toggleSchedule, useApp } from './store';
import { Choice, MenuPopup } from './Composer';
import { Group, Line } from './settingsUi';
import { Button, cx, FIELD, IconButton, Segmented, StatusMark, Toggle, type Status } from './ui';

const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const DAY = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const SCHEDULE_PERMS: Perm[] = ['plan', 'ask', 'accept_edits', 'auto'];

function pad2(n: number) { return String(n).padStart(2, '0'); }

function describeCadence(c: ScheduleCadence): string {
  if (c.type === 'interval') {
    if (c.minutes % 60 === 0) {
      const h = c.minutes / 60;
      return h === 1 ? 'Every hour' : `Every ${h} hours`;
    }
    return `Every ${c.minutes} minutes`;
  }
  const time = `${pad2(c.hour)}:${pad2(c.minute)}`;
  return `${c.type === 'daily' ? 'Every day' : `Every ${DAY[c.weekday] ?? 'Sunday'}`} at ${time}`;
}

/** How a run ended, as its mark and in a word. */
const RUN: Record<string, { mark: Status; word: string }> = {
  finished: { mark: 'ok', word: 'done' }, stopped: { mark: 'hold', word: 'stopped by you' }, failed: { mark: 'bad', word: 'failed' }, skipped: { mark: 'hold', word: 'skipped' }, started: { mark: 'work', word: 'started' }, running: { mark: 'work', word: 'running' }, queued: { mark: 'todo', word: 'waiting its turn' }, cancelled: { mark: 'hold', word: 'taken out of the queue' }, interrupted: { mark: 'bad', word: 'cut off' }, blocked: { mark: 'bad', word: 'turned off, because its mode is not allowed' },
};

const FORM = 'settings:schedule';

interface DraftForm {
  id?: string;
  project: string;
  name: string;
  prompt: string;
  kind: ScheduleKind;
  permission: Perm;
  cadenceType: ScheduleCadence['type'];
  minutes: number;
  hour: number;
  minute: number;
  weekday: number;
  enabled: boolean;
}

function fromSchedule(s: Schedule): DraftForm {
  return {
    id: s.id,
    project: s.project,
    name: s.name,
    prompt: s.prompt,
    kind: s.kind ?? 'turn',
    permission: s.permission === 'full_access' ? 'auto' : s.permission,
    cadenceType: s.cadence.type,
    minutes: s.cadence.type === 'interval' ? s.cadence.minutes : 60,
    hour: s.cadence.type === 'interval' ? 9 : s.cadence.hour,
    minute: s.cadence.type === 'interval' ? 0 : s.cadence.minute,
    weekday: s.cadence.type === 'weekly' ? s.cadence.weekday : 1,
    enabled: s.enabled,
  };
}

function emptyDraft(project: string): DraftForm {
  return {
    project,
    name: '',
    prompt: '',
    kind: 'turn',
    permission: 'plan',
    cadenceType: 'daily',
    minutes: 60,
    hour: 9,
    minute: 0,
    weekday: 1,
    enabled: true,
  };
}

export function SchedulesSettings() {
  const { projects, activeProject, schedules, developer } = useApp(useShallow(s => ({
    developer: s.developer,
    projects: s.projects,
    activeProject: s.project,
    schedules: s.schedules,
  })));
  // A schedule without a project starts its chats under Chats, each in a folder of its own.
  const projectMap = new Map(projects.map(p => [p.id, p.plain ? 'No project' : p.name]));

  // A form being filled in stays open and filled when the page is left (`openNew` and Edit alone are not kept).
  const [form, showForm] = useState<DraftForm | null>(() => kept<DraftForm>(FORM) ?? null);
  const setForm = (next: DraftForm | null) => { keep(FORM, next ?? undefined); showForm(next); };
  // The core counts bytes, not characters (4,096 at most, schedules.rs). A harness task started by hand
  // may be 32 KB, but every schedule prompt, harness ones included, keeps the 4,096 limit (2026-12-13 decision).
  const promptTooLong = !!form && new TextEncoder().encode(form.prompt).length > 4096;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [runningId, setRunningId] = useState<string | null>(null);

  useEffect(() => {
    seeSchedules();
    void loadSchedules();
  }, []);

  const openNew = () => {
    const defaultProj = activeProject ?? projects[0]?.id ?? '';
    if (!defaultProj) return;
    setError('');
    showForm(emptyDraft(defaultProj));
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!form) return;
    const cadence: ScheduleCadence = form.cadenceType === 'interval'
      ? { type: 'interval', minutes: Math.max(15, Math.min(10_080, Math.round(form.minutes) || 60)) }
      : form.cadenceType === 'daily'
        ? { type: 'daily', hour: Math.max(0, Math.min(23, form.hour)), minute: Math.max(0, Math.min(59, form.minute)) }
        : { type: 'weekly', weekday: Math.max(0, Math.min(6, form.weekday)), hour: Math.max(0, Math.min(23, form.hour)), minute: Math.max(0, Math.min(59, form.minute)) };
    const input: ScheduleInput = {
      ...(form.id ? { id: form.id } : {}),
      project: form.project,
      name: form.name.trim(),
      prompt: form.prompt.trim(),
      kind: form.kind,
      // A harness run sets its own tools (a sandboxed run); the permission field stays Plan for it.
      permission: form.kind === 'harness' ? 'plan' : form.permission,
      cadence,
      enabled: form.enabled,
    };
    setBusy(true);
    setError('');
    const err = await saveSchedule(input);
    setBusy(false);
    if (err) { setError(err); return; }
    setForm(null);
  };

  const onRunNow = async (s: Schedule) => {
    setRunningId(s.id);
    setError('');
    const err = await runScheduleNow(s.id);
    setRunningId(null);
    if (err) setError(err);
  };

  const onDelete = async (id: string) => {
    setConfirmDelete(null);
    const err = await deleteSchedule(id);
    if (err) setError(err);
  };

  const onToggle = async (id: string, on: boolean) => setError(await toggleSchedule(id, on) ?? '');

  const openRunChat = (projectId: string, chatId: string) => {
    closeSettings();
    selectProject(projectId);
    void selectChat(chatId);
  };

  const project = form && (projectMap.get(form.project) ?? 'Choose a project');
  const field = (label: string, control: ReactNode, id?: string) => (
    <div className="flex min-w-0 flex-col items-start gap-1.5">{id ? <label htmlFor={id} className="text-text-2">{label}</label> : <span className="text-text-2">{label}</span>}{control}</div>
  );
  return (
    <Group title="Your schedules" name="Schedules" note="They run only while Progravity is open. A daily or weekly run missed while it was closed is skipped. Each run waits its turn like any message, in its own mode and under your rules."
      action={!form && <Button disabled={!projects.length} onClick={openNew}><Plus size={14} aria-hidden="true" />New schedule</Button>}>
      {form && (
        <form onSubmit={e => void submit(e)} className="flex flex-col gap-4 px-4 py-4 text-sm" aria-label={form.id ? `Edit ${form.name}` : 'New schedule'}>
          <div className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-x-4 gap-y-3 max-[719px]:grid-cols-1">
            {field('Name', <input id="sched-name" required maxLength={80} value={form.name} onChange={e => setForm({ ...form, name: e.target.value })} placeholder="For example Morning test sweep" className={cx(FIELD, 'w-full')} />, 'sched-name')}
            {field('Project', (
              <Menu.Root>
                <Menu.Trigger aria-label={`Project: ${project}`} className="btn btn-secondary font-normal">{project}<ChevronDown size={13} className="text-muted" aria-hidden="true" /></Menu.Trigger>
                <MenuPopup label="Project" side="bottom">
                  <Menu.RadioGroup value={form.project} onValueChange={v => setForm({ ...form, project: v })}>
                    {projects.map(p => <Choice key={p.id} value={p.id} label={projectMap.get(p.id) ?? p.name} />)}
                  </Menu.RadioGroup>
                </MenuPopup>
              </Menu.Root>
            ))}
          </div>
          {/* Harness² runs are the team's own tool (developer mode only). */}
          {developer && <Segmented<ScheduleKind> label="What the schedule starts" value={form.kind} onChange={kind => setForm({ ...form, kind })}
            items={[{ value: 'turn', label: 'A message to Gemini' }, { value: 'harness', label: 'A harness run' }]} />}
          {form.kind === 'harness' && (
            <p className="text-muted">
              Each run tunes this project's harness with the task below, in a sandboxed copy, and waits for your review. It takes 4 to 9 replies of the model you chose for runs, pauses at the usage limits you set for them, and is skipped while another run is going.
            </p>
          )}
          {field(form.kind === 'harness' ? 'Task' : 'What Gemini should do each time', <>
            <textarea id="sched-prompt" required rows={4} maxLength={4096} value={form.prompt} onChange={e => setForm({ ...form, prompt: e.target.value })}
              placeholder="For example: run the tests, and tell me what broke since yesterday" aria-describedby={promptTooLong ? 'sched-prompt-long' : undefined} className={cx(FIELD, 'h-auto w-full resize-y py-2 text-base')} />
            {/* The app saves at most 4,096 bytes; letters outside English can take 2 to 4 bytes each. */}
            {promptTooLong && <p id="sched-prompt-long" className="text-bad">This is too long to save. Shorten it a little.</p>}
          </>, 'sched-prompt')}
          <div className="flex flex-wrap items-start gap-x-6 gap-y-3.5">
            {field('How often', <Segmented<ScheduleCadence['type']> label="How often" value={form.cadenceType} onChange={cadenceType => setForm({ ...form, cadenceType })}
              items={[{ value: 'interval', label: 'Every so often' }, { value: 'daily', label: 'Every day' }, { value: 'weekly', label: 'Every week' }]} />)}
            {form.cadenceType === 'interval' ? field('Minutes between runs, 15 to 10080', <input id="sched-minutes" type="number" min={15} max={10080} value={form.minutes}
              onChange={e => setForm({ ...form, minutes: Number(e.target.value) })} className={cx(FIELD, 'w-28 tabular-nums')} />, 'sched-minutes') : <>
              {form.cadenceType === 'weekly' && field('Day', <Segmented<string> label="Day" value={String(form.weekday)} onChange={v => setForm({ ...form, weekday: Number(v) })} items={DAYS.map((d, i) => ({ value: String(i), label: d }))} />)}
              {field('At', <input id="sched-time" type="time" required value={`${pad2(form.hour)}:${pad2(form.minute)}`}
                onChange={e => { const [hour, minute] = e.target.value.split(':').map(Number); if (e.target.value) setForm({ ...form, hour, minute }); }} className={cx(FIELD, 'tabular-nums')} />, 'sched-time')}
            </>}
          </div>
          {form.kind !== 'harness' && field('What Gemini may do', <Segmented<Perm> label="What Gemini may do" value={form.permission} onChange={permission => setForm({ ...form, permission })}
            items={SCHEDULE_PERMS.map(p => { const I = PERM_ICON[p]; return { value: p, label: PERMS[p].label, icon: <I size={14} className={permTone(p)} /> }; })} />)}
          {error && <p role="alert" className="text-bad">{error}</p>}
          <div className="flex items-center gap-2">
            <Button type="submit" variant="primary" disabled={busy || !form.name.trim() || !form.prompt.trim() || promptTooLong}>{busy ? 'Saving' : form.id ? 'Save changes' : 'Create the schedule'}</Button>
            <Button variant="ghost" disabled={busy} onClick={() => { setForm(null); setError(''); }}>Cancel</Button>
          </div>
        </form>
      )}

      {!schedules && !form && <Line>Reading</Line>}
      {schedules && schedules.length === 0 && !form && <Line>{projects.length ? 'No schedules yet. One can check the project every morning, for example.' : 'A schedule works in a project. Add one in the sidebar first.'}</Line>}

      {(schedules ?? []).map(s => (
        <div key={s.id} className="px-4 py-3.5 text-sm">
          <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
            <div className="min-w-0 flex-[1_1_260px]">
              <p className="font-medium [overflow-wrap:anywhere]">{s.name}</p>
              <p className="text-muted">
                {/* Facts as short sentences, never joined by middle dots. */}
                {describeCadence(s.cadence)}, {projectMap.get(s.project) ?? s.project}, {s.kind === 'harness' ? 'a harness run' : PERMS[s.permission].label}.
                {s.enabled && s.next_run_at ? s.next_run_at <= Date.now() ? ' Runs as soon as Gemini is ready.' : ` Next run ${moment(s.next_run_at)}.` : ' Paused.'}
              </p>
            </div>
            {confirmDelete === s.id ? (
              <span role="group" aria-label={`Delete ${s.name}?`} className="flex items-center gap-1" onKeyDown={e => { if (e.key === 'Escape') { e.preventDefault(); setConfirmDelete(null); } }}>
                <span className="mr-1">Delete this schedule?</span>
                <Button autoFocus className="btn-sm text-bad" onClick={() => void onDelete(s.id)}>Delete</Button>
                <Button variant="ghost" className="btn-sm" onClick={() => setConfirmDelete(null)}>Cancel</Button>
              </span>
            ) : (
              <span className="flex shrink-0 items-center gap-1">
                <Button className="btn-sm mr-1" disabled={!s.enabled || runningId === s.id} onClick={() => void onRunNow(s)}>{runningId === s.id ? 'Starting' : 'Run now'}</Button>
                <IconButton label={`Edit ${s.name}`} onClick={() => { setError(''); keep(FORM); showForm(fromSchedule(s)); }}><Pencil size={14} aria-hidden="true" /></IconButton>
                <IconButton label={`Delete ${s.name}`} onClick={() => setConfirmDelete(s.id)}><Trash2 size={14} aria-hidden="true" /></IconButton>
                <span className="ml-1.5 flex"><Toggle label={`Enable ${s.name}`} checked={s.enabled} onChange={v => void onToggle(s.id, v)} /></span>
              </span>
            )}
          </div>
          <p className="mt-1.5 line-clamp-2 text-text-2 [overflow-wrap:anywhere]">{s.prompt}</p>
          {s.history.length > 0 && (
            <details className="group mt-1.5">
              <summary className="flex w-fit list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
                <ChevronRight size={14} className="text-muted transition-transform group-open:rotate-90" aria-hidden="true" />
                Last {s.history.length === 1 ? 'run' : `${Math.min(s.history.length, 6)} runs,`}{s.last_status && <span className="text-muted">{s.history.length === 1 ? '' : 'the newest '}{RUN[s.last_status]?.word ?? s.last_status}</span>}
              </summary>
              <ul className="mt-1.5 flex flex-col gap-1.5 pl-[18px]">
                {[...s.history].reverse().slice(0, 6).map((r, i) => (
                  <li key={i} className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5">
                    <StatusMark status={RUN[r.status]?.mark ?? 'hold'} size={14} />
                    <span>{upper(moment(r.at))}, {RUN[r.status]?.word ?? r.status}</span>
                    {r.chat && <button type="button" onClick={() => openRunChat(s.project, r.chat!)} className="btn-text text-accent hover:underline">Open the chat</button>}
                    {r.error && <span className="basis-full pl-6 text-text-2">{r.error}</span>}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
      ))}
      {error && !form && <Line bad>{error}</Line>}
    </Group>
  );
}
