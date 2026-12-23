// Settings -> Schedules: in-app recurring project tasks (schedules.rs — no background daemon).
import { useEffect, useState, type FormEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Menu } from '@base-ui/react/menu';
import { ChevronDown, ChevronRight, Clock, FlaskConical, Pencil, Play, Plus, Trash2 } from 'lucide-react';
import type { Perm, Schedule, ScheduleCadence, ScheduleInput, ScheduleKind } from './tauri';
import { PERM_ICON, PERM_TONE, PERMS } from './logic';
import { closeSettings, deleteSchedule, keep, kept, loadSchedules, runScheduleNow, saveSchedule, selectChat, selectProject, toggleSchedule, useApp } from './store';
import { Choice, MenuPopup } from './Composer';
import { Group } from './Settings';
import { Button, cx, IconButton, Segmented, Tip, Toggle } from './ui';

const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const SCHEDULE_PERMS: Perm[] = ['plan', 'ask', 'accept_edits', 'auto'];

function pad2(n: number) { return String(n).padStart(2, '0'); }

function describeCadence(c: ScheduleCadence): string {
  if (c.type === 'interval') {
    if (c.minutes % 60 === 0) {
      const h = c.minutes / 60;
      return h === 1 ? 'Every hour' : `Every ${h} hours`;
    }
    return `Every ${c.minutes} min`;
  }
  const time = `${pad2(c.hour)}:${pad2(c.minute)}`;
  if (c.type === 'daily') return `Daily at ${time}`;
  return `Weekly on ${DAYS[c.weekday] ?? 'Sun'} at ${time}`;
}

function formatTime(ms: number | null): string {
  if (!ms) return 'Not scheduled';
  return new Date(ms).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}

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

  return (
    <>
      <Group
        title="Scheduled tasks"
        note="Schedules run only while Progravity is open. A daily or weekly run missed while it was closed is skipped, not made up later. A schedule that repeats after some time runs once when Progravity is open and ready again, however many runs it missed. Each run waits its turn in the queue like any message, in the schedule's mode and under your rules and hooks."
      >
        <div className="flex items-center justify-between gap-4 px-4 py-3">
          <div className="flex items-center gap-2.5 text-sm">
            <Clock size={15} className="text-muted" aria-hidden="true" />
            <span>{schedules ? `${schedules.length} ${schedules.length === 1 ? 'schedule' : 'schedules'}` : 'Loading schedules…'}</span>
          </div>
          <Button variant="primary" disabled={!projects.length || !!form} onClick={openNew}>
            <Plus size={13} />New schedule
          </Button>
        </div>

        {form && (
          <form onSubmit={e => void submit(e)} className="flex flex-col gap-3 bg-fill/50 px-4 py-3.5">
            <div className="flex flex-wrap items-center gap-3">
              <div className="flex flex-col gap-1">
                <span className="text-xs font-medium text-text-2">Project</span>
                <Menu.Root>
                  <Menu.Trigger className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-2 bg-panel px-2.5 text-xs text-text hover:bg-raised">
                    {projectMap.get(form.project) ?? 'Choose project'}
                    <ChevronDown size={13} className="text-muted" />
                  </Menu.Trigger>
                  <MenuPopup label="Project" side="bottom">
                    <Menu.RadioGroup value={form.project} onValueChange={v => setForm({ ...form, project: v })}>
                      {projects.map(p => (
                        <Choice key={p.id} value={p.id} label={projectMap.get(p.id) ?? p.name} />
                      ))}
                    </Menu.RadioGroup>
                  </MenuPopup>
                </Menu.Root>
              </div>
              <div className="min-w-[200px] flex-1">
                <label htmlFor="sched-name" className="block text-xs font-medium text-text-2">Name</label>
                <input
                  id="sched-name"
                  required
                  maxLength={80}
                  value={form.name}
                  onChange={e => setForm({ ...form, name: e.target.value })}
                  placeholder="For example: Morning test sweep"
                  className="mt-1 h-8 w-full rounded-lg border border-line-2 bg-panel px-2.5 text-sm text-text outline-none focus:border-accent"
                />
              </div>
            </div>

            {/* Harness² runs are the team's own tool (developer mode only). */}
            {developer && <Segmented<ScheduleKind>
              label="What the schedule starts"
              value={form.kind}
              onChange={kind => setForm({ ...form, kind })}
              items={[{ value: 'turn', label: 'A message to Gemini' }, { value: 'harness', label: 'A harness run' }]}
            />}
            {form.kind === 'harness' && (
              <p className="text-xs leading-relaxed text-muted">
                Each run tunes this project's harness with the task below, in a sandboxed copy, and waits for your review. It takes 4 to 9 Neon High turns, pauses at your Harness runs usage limits, and is skipped while another run is going.
              </p>
            )}

            <div>
              <label htmlFor="sched-prompt" className="block text-xs font-medium text-text-2">{form.kind === 'harness' ? 'Task' : 'Prompt'}</label>
              <textarea
                id="sched-prompt"
                required
                rows={3}
                maxLength={4096}
                value={form.prompt}
                onChange={e => setForm({ ...form, prompt: e.target.value })}
                placeholder="What should Gemini check or do on each run?"
                aria-describedby={promptTooLong ? 'sched-prompt-long' : undefined}
                className="mt-1 w-full resize-y rounded-lg border border-line-2 bg-panel p-2.5 text-sm text-text outline-none focus:border-accent"
              />
              {/* The app saves at most 4,096 bytes; letters outside English can take 2 to 4 bytes each. */}
              {promptTooLong && <p id="sched-prompt-long" className="mt-1 text-xs text-bad">This prompt is too long to save. Shorten it a little.</p>}
            </div>

            <div className="flex flex-wrap items-center gap-3">
              {form.kind !== 'harness' && <Segmented<Perm>
                label="Permission mode"
                value={form.permission}
                onChange={permission => setForm({ ...form, permission })}
                items={SCHEDULE_PERMS.map(p => {
                  const I = PERM_ICON[p];
                  return { value: p, label: PERMS[p].label, icon: <I size={12} className={PERM_TONE[p]} /> };
                })}
              />}
              <Segmented<ScheduleCadence['type']>
                label="Cadence"
                value={form.cadenceType}
                onChange={cadenceType => setForm({ ...form, cadenceType })}
                items={[
                  { value: 'interval', label: 'Interval' },
                  { value: 'daily', label: 'Daily' },
                  { value: 'weekly', label: 'Weekly' },
                ]}
              />
            </div>

            <div className="flex flex-wrap items-center gap-3 text-xs text-text-2">
              {form.cadenceType === 'interval' ? (
                <label className="flex items-center gap-2">
                  Every
                  <input
                    type="number"
                    min={15}
                    max={10080}
                    value={form.minutes}
                    onChange={e => setForm({ ...form, minutes: Number(e.target.value) })}
                    className="h-7 w-20 rounded-md border border-line-2 bg-panel px-2 font-mono text-text outline-none focus:border-accent"
                  />
                  minutes (15–10080)
                </label>
              ) : (
                <>
                  {form.cadenceType === 'weekly' && (
                    <Segmented<string>
                      label="Day of week"
                      value={String(form.weekday)}
                      onChange={v => setForm({ ...form, weekday: Number(v) })}
                      items={DAYS.map((d, idx) => ({ value: String(idx), label: d }))}
                    />
                  )}
                  <label className="flex items-center gap-1.5">
                    Local time
                    <input
                      type="number"
                      min={0}
                      max={23}
                      aria-label="Hour"
                      value={form.hour}
                      onChange={e => setForm({ ...form, hour: Number(e.target.value) })}
                      className="h-7 w-14 rounded-md border border-line-2 bg-panel px-2 font-mono text-text outline-none focus:border-accent"
                    />
                    :
                    <input
                      type="number"
                      min={0}
                      max={59}
                      aria-label="Minute"
                      value={form.minute}
                      onChange={e => setForm({ ...form, minute: Number(e.target.value) })}
                      className="h-7 w-14 rounded-md border border-line-2 bg-panel px-2 font-mono text-text outline-none focus:border-accent"
                    />
                  </label>
                </>
              )}
            </div>

            {error && <p role="alert" className="text-xs text-bad">{error}</p>}

            <div className="flex items-center justify-end gap-2">
              <Button variant="ghost" disabled={busy} onClick={() => { setForm(null); setError(''); }}>Cancel</Button>
              <Button type="submit" variant="primary" disabled={busy || !form.name.trim() || !form.prompt.trim() || promptTooLong}>
                {busy ? 'Saving…' : form.id ? 'Save changes' : 'Create schedule'}
              </Button>
            </div>
          </form>
        )}

        {schedules && schedules.length === 0 && !form && (
          <p className="px-4 py-3.5 text-xs text-muted">
            {projects.length ? 'No schedules yet. Create one for recurring repo health checks or reviews.' : 'Add a project first to create a schedule.'}
          </p>
        )}

        {(schedules ?? []).map(s => {
          const PermIcon = PERM_ICON[s.permission];
          return (
            <div key={s.id} className="flex flex-col gap-2 px-4 py-3">
              <div className="flex items-start gap-3">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-medium text-text">{s.name}</span>
                    <span className="rounded border border-line bg-fill px-1.5 py-0.5 text-[11px] text-text-2">
                      {projectMap.get(s.project) ?? s.project}
                    </span>
                    {s.kind === 'harness' ? (
                      <span className="inline-flex items-center gap-1 text-xs text-text-2"><FlaskConical size={11} aria-hidden="true" />Harness run</span>
                    ) : (
                      <span className={cx('inline-flex items-center gap-1 text-xs', PERM_TONE[s.permission])}>
                        <PermIcon size={11} aria-hidden="true" />{PERMS[s.permission].label}
                      </span>
                    )}
                  </div>
                  <p className="mt-1 line-clamp-2 text-xs text-text-2">{s.prompt}</p>
                  <p className="mt-1 text-xs text-muted">
                    {/* Facts as short sentences, never joined by middle dots. */}
                    {describeCadence(s.cadence)}.
                    {s.enabled && s.next_run_at ? s.next_run_at <= Date.now() ? ' Runs as soon as Gemini is ready.' : ` Next run ${formatTime(s.next_run_at)}.` : ' Paused.'}
                    {s.last_status ? ` Last run: ${s.last_status}.` : ''}
                  </p>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <Tip label={s.enabled ? 'Run this schedule now' : 'Enable this schedule before running it'}>
                    <span>
                      <Button disabled={!s.enabled || runningId === s.id} onClick={() => void onRunNow(s)}>
                        <Play size={12} />{runningId === s.id ? 'Starting…' : 'Run now'}
                      </Button>
                    </span>
                  </Tip>
                  <IconButton label={`Edit ${s.name}`} onClick={() => { setError(''); keep(FORM); showForm(fromSchedule(s)); }}>
                    <Pencil size={13} />
                  </IconButton>
                  {confirmDelete === s.id ? (
                    <div className="flex items-center gap-1">
                      <Button onClick={() => void onDelete(s.id)} className="text-bad">Delete</Button>
                      <Button variant="ghost" onClick={() => setConfirmDelete(null)}>Cancel</Button>
                    </div>
                  ) : (
                    <IconButton label={`Delete ${s.name}`} onClick={() => setConfirmDelete(s.id)}>
                      <Trash2 size={13} />
                    </IconButton>
                  )}
                  <Toggle
                    label={`Enable ${s.name}`}
                    checked={s.enabled}
                    onChange={v => void onToggle(s.id, v)}
                  />
                </div>
              </div>
              {s.history.length > 0 && (
                <details className="group text-xs text-muted">
                  <summary className="flex w-fit list-none items-center gap-1 hover:text-text [&::-webkit-details-marker]:hidden">
                    <ChevronRight size={12} className="transition-transform group-open:rotate-90" />
                    Recent runs ({s.history.length})
                  </summary>
                  <ul className="mt-1.5 flex flex-col gap-1 pl-4">
                    {[...s.history].reverse().slice(0, 6).map((r, i) => (
                      <li key={i} className="flex flex-wrap items-center gap-2">
                        <span className="tabular-nums">{formatTime(r.at)}</span>
                        <span className={cx('font-medium', r.status === 'done' ? 'text-ok' : r.status === 'skipped' || r.status === 'failed' ? 'text-bad' : 'text-text-2')}>{r.status}</span>
                        {r.chat && (
                          <button type="button" onClick={() => openRunChat(s.project, r.chat!)} className="text-accent underline underline-offset-2">
                            Open chat
                          </button>
                        )}
                        {r.error && <span className="text-bad">{r.error}</span>}
                      </li>
                    ))}
                  </ul>
                </details>
              )}
            </div>
          );
        })}
        {error && !form && <p role="alert" className="px-4 py-2 text-xs text-bad">{error}</p>}
      </Group>
    </>
  );
}
