// Settings -> Permissions: persistent Global and Project Allow/Deny rules (permissions.rs), and the programs
// Auto remembers for the project (shell/programs.rs).
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ShieldAlert, ShieldCheck, Trash2 } from 'lucide-react';
import type { FileScope, PermissionRule, RuleEffect, RuleKind } from './tauri';
import { addPermissionRule, forgetProgram, loadPermissionRules, removePermissionRule, useApp } from './store';
import { showUnseen } from './logic';
import { Group } from './Settings';
import { Button, cx, IconButton, Segmented } from './ui';

const KIND_LABELS: Record<RuleKind, string> = {
  command: 'Command',
  web_fetch: 'Web host',
  tool: 'Tool',
  mcp: 'MCP',
};

const PLACEHOLDERS: Record<RuleKind, string> = {
  command: 'For example: cargo test or git push',
  web_fetch: 'For example: docs.rs or *.github.com',
  tool: 'exec_command, edit_file, write_file, web_fetch, run_action, screenshot, mcp_call',
  mcp: 'For example: github or github/list_issues',
};

function RuleList({ scope, project, rules, empty }: {
  scope: FileScope;
  project?: string;
  rules: PermissionRule[];
  empty: string;
}) {
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState('');

  if (!rules.length) {
    return <p className="px-4 py-3.5 text-xs text-muted">{empty}</p>;
  }

  const onRemove = async (id: string) => {
    setBusyId(id);
    setError('');
    const err = await removePermissionRule(scope, id, project);
    setBusyId(null);
    if (err) setError(err);
  };

  return (
    <>
      {rules.map(rule => (
        <div key={rule.id} className="flex items-center gap-3 px-4 py-2.5">
          <span className={cx(
            'inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium',
            rule.effect === 'deny' ? 'bg-bad/15 text-bad' : 'bg-ok/15 text-ok',
          )}>
            {rule.effect === 'deny' ? <ShieldAlert size={11} aria-hidden="true" /> : <ShieldCheck size={11} aria-hidden="true" />}
            {rule.effect === 'deny' ? 'Deny' : 'Allow'}
          </span>
          <span className="shrink-0 rounded border border-line bg-fill px-1.5 py-0.5 text-[11px] text-text-2">
            {KIND_LABELS[rule.kind]}
          </span>
          <code className="min-w-0 flex-1 truncate font-mono text-xs text-text">{rule.pattern}</code>
          <IconButton
            label={`Remove ${rule.effect} rule ${rule.pattern}`}
            disabled={busyId === rule.id}
            onClick={() => void onRemove(rule.id)}
          >
            <Trash2 size={13} />
          </IconButton>
        </div>
      ))}
      {error && <p role="alert" className="px-4 py-2 text-xs text-bad">{error}</p>}
    </>
  );
}

const NO_PROGRAMS: string[] = [];

/** What Auto asked about once in this project and the user allowed. */
function KnownPrograms({ project, programs }: { project: string; programs: string[] }) {
  const [error, setError] = useState('');
  const list = useRef<HTMLDivElement>(null);
  const forget = async (program: string, at: number) => {
    setError('');
    const err = await forgetProgram(project, program);
    if (err) { setError(err); return; }
    // The row goes with its button: focus moves to the next one, or to the line that says none is left.
    requestAnimationFrame(() => {
      const left = list.current?.querySelectorAll<HTMLElement>('button, [tabindex]');
      left?.[Math.min(at, left.length - 1)]?.focus();
    });
  };
  return (
    <div ref={list} className="divide-y divide-line">
      {[...programs].sort((a, b) => a.localeCompare(b)).map((program, i) => (
        <div key={program} className="flex items-center gap-3 px-4 py-2">
          <code className="min-w-0 flex-1 font-mono text-xs break-all text-text">{showUnseen(program)}</code>
          <IconButton label={`Forget ${showUnseen(program)}`} onClick={() => void forget(program, i)}><Trash2 size={13} /></IconButton>
        </div>
      ))}
      {!programs.length && <p tabIndex={-1} className="px-4 py-3.5 text-xs text-muted outline-none">None yet.</p>}
      {error && <p role="alert" className="px-4 py-2 text-xs text-bad">{error}</p>}
    </div>
  );
}

export function PermissionRulesSettings() {
  const { projectId, projects, rules } = useApp(useShallow(s => ({
    projectId: s.project,
    projects: s.projects,
    rules: s.permissionRules,
  })));
  const project = projects.find(p => p.id === projectId) ?? null;

  const [scope, setScope] = useState<FileScope>(project ? 'project' : 'global');
  const [effect, setEffect] = useState<RuleEffect>('allow');
  const [kind, setKind] = useState<RuleKind>('command');
  const [pattern, setPattern] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    void loadPermissionRules(projectId ?? undefined);
  }, [projectId]);

  useEffect(() => {
    if (!project && scope === 'project') setScope('global');
  }, [project, scope]);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = pattern.trim();
    if (!trimmed) return;
    setBusy(true);
    setError('');
    const err = await addPermissionRule(scope, effect, kind, trimmed, projectId ?? undefined);
    setBusy(false);
    if (err) { setError(err); return; }
    setPattern('');
  };

  return (
    <>
      {project && (
        <Group title={`Rules for ${project.name}`} note="Clicking Always allow on an approval card saves a rule here.">
          <RuleList
            scope="project"
            project={project.id}
            rules={rules?.project ?? []}
            empty="No project rules yet."
          />
        </Group>
      )}

      {project && (
        <Group title={`Programs Auto knows in ${project.name}`} note="Auto asks once before a program that is new to a project, and remembers your Allow. Forget one, and Auto asks about it again. Everyday developer tools never ask.">
          <KnownPrograms project={project.id} programs={rules?.programs ?? NO_PROGRAMS} />
        </Group>
      )}

      <Group title="Global rules" note="Applies across every project.">
        <RuleList
          scope="global"
          project={project?.id}
          rules={rules?.global ?? []}
          empty="No global rules yet."
        />
      </Group>

      <Group
        title="Add a rule"
        note="A Deny rule always wins, even in Full access and for screenshots. An Allow rule skips the approval for the calls it matches; Plan still blocks, and screenshots, shell wrappers and chained commands still ask."
      >
        <form onSubmit={e => void submit(e)} className="flex flex-col gap-3.5 px-4 py-4">
          <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
            <div className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted">Scope</span>
              <Segmented<FileScope>
                label="Rule scope"
                value={scope}
                onChange={setScope}
                items={[
                  ...(project ? [{ value: 'project' as FileScope, label: project.name }] : []),
                  { value: 'global' as FileScope, label: 'Global' },
                ]}
              />
            </div>
            <div className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted">Action</span>
              <Segmented<RuleEffect>
                label="Rule effect"
                value={effect}
                onChange={setEffect}
                items={[
                  { value: 'allow', label: 'Allow', icon: <ShieldCheck size={13} className="text-ok" /> },
                  { value: 'deny', label: 'Deny', icon: <ShieldAlert size={13} className="text-bad" /> },
                ]}
              />
            </div>
            <div className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted">Match</span>
              <Segmented<RuleKind>
                label="Rule kind"
                value={kind}
                onChange={setKind}
                items={[
                  { value: 'command', label: 'Command' },
                  { value: 'web_fetch', label: 'Web host' },
                  { value: 'tool', label: 'Tool' },
                  { value: 'mcp', label: 'MCP' },
                ]}
              />
            </div>
          </div>
          <div className="flex items-center gap-2">
            <input
              type="text"
              autoComplete="off"
              spellCheck={false}
              value={pattern}
              onChange={e => { setPattern(e.target.value); setError(''); }}
              maxLength={160}
              placeholder={PLACEHOLDERS[kind]}
              aria-label="Permission rule pattern"
              className="h-9 min-w-0 flex-1 rounded-lg border border-line-2/80 bg-panel px-3 font-mono text-xs text-text outline-none transition-[border-color,box-shadow] focus:border-accent/60 focus:ring-2 focus:ring-accent/15"
            />
            <Button type="submit" variant="primary" className="h-9 px-3.5" disabled={busy || !pattern.trim()}>
              {busy ? 'Adding…' : 'Add rule'}
            </Button>
          </div>
          {error && <p role="alert" className="text-xs text-bad">{error}</p>}
        </form>
      </Group>
    </>
  );
}
