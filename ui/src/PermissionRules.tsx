// Settings -> Permissions: persistent Global and Project Allow/Deny rules (permissions.rs), and the programs
// Auto remembers for the project (shell/programs.rs).
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { Trash2 } from 'lucide-react';
import type { FileScope, PermissionRule, RuleEffect, RuleKind } from './tauri';
import { addPermissionRule, forgetProgram, loadPermissionRules, removePermissionRule, useApp } from './store';
import { showUnseen } from './logic';
import { Group, Line } from './settingsUi';
import { Button, cx, FIELD, IconButton, Segmented } from './ui';

const KINDS: Record<RuleKind, { label: string; hint: string }> = {
  command: { label: 'Command', hint: 'For example cargo test, or git push' },
  web_fetch: { label: 'Website', hint: 'For example docs.rs, or *.github.com' },
  tool: { label: 'Tool', hint: 'exec_command, edit_file, edit_many_files, write_file, delete_file, move_file, web_fetch, run_action, screenshot or mcp_call' },
  mcp: { label: 'MCP server', hint: 'For example github, or github/list_issues' },
};

/** One saved rule, in words: what it allows or denies, and where. */
function RuleRow({ rule, scope, where, project }: { rule: PermissionRule; scope: FileScope; where: string; project?: string }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const deny = rule.effect === 'deny';
  const remove = async () => {
    setBusy(true);
    const err = await removePermissionRule(scope, rule.id, project);
    setBusy(false);
    setError(err ?? '');
  };
  return (
    <div className="px-4 py-2 text-sm">
      <div className="flex items-center gap-3">
        <span className={cx('w-20 shrink-0 font-medium', deny ? 'text-bad' : 'text-text')}>{deny ? 'Never' : 'Always'}</span>
        <span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
          <span className="shrink-0 text-muted">{KINDS[rule.kind].label}</span>
          <code className="min-w-0 font-mono text-[12.5px] break-all">{rule.pattern}</code>
        </span>
        <span className="max-w-32 shrink-0 truncate text-xs text-muted">{where}</span>
        <IconButton label={`Remove ${rule.effect} rule ${rule.pattern}`} disabled={busy} onClick={() => void remove()}><Trash2 size={14} /></IconButton>
      </div>
      {error && <p role="alert" className="pb-1 text-bad">{error}</p>}
    </div>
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
          <code className="min-w-0 flex-1 font-mono text-[12.5px] break-all">{showUnseen(program)}</code>
          <IconButton label={`Forget ${showUnseen(program)}`} onClick={() => void forget(program, i)}><Trash2 size={14} /></IconButton>
        </div>
      ))}
      {!programs.length && <Line tabIndex={-1}>None yet.</Line>}
      {error && <Line bad>{error}</Line>}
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

  const mine = project ? rules?.project ?? [] : [], all = rules?.global ?? [];
  const field = (label: string, control: ReactNode) => <div className="flex flex-col items-start gap-1.5"><span className="text-sm text-text-2">{label}</span>{control}</div>;
  return (
    <>
      <Group title="Rules" note="“Always allow” on a question from Gemini saves a rule here. “Never” wins over everything, Full access included.">
        {mine.map(r => <RuleRow key={r.id} rule={r} scope="project" where={project!.name} project={project!.id} />)}
        {all.map(r => <RuleRow key={r.id} rule={r} scope="global" where="Every project" project={project?.id} />)}
        {!mine.length && !all.length && <Line>No rules yet. The mode of each chat decides what Gemini asks about.</Line>}
      </Group>

      <Group title="Add a rule" note="With “Always”, Gemini does it without asking. Plan mode still blocks it, and screenshots and commands joined together still ask.">
        <form onSubmit={e => void submit(e)} className="flex flex-col gap-4 px-4 py-4">
          <div className="flex flex-wrap gap-x-6 gap-y-3.5">
            {field('Gemini may do it', <Segmented<RuleEffect> label="Gemini may do it" value={effect} onChange={setEffect} items={[{ value: 'allow', label: 'Always' }, { value: 'deny', label: 'Never' }]} />)}
            {field('What it is', <Segmented<RuleKind> label="What it is" value={kind} onChange={setKind} items={(Object.keys(KINDS) as RuleKind[]).map(k => ({ value: k, label: KINDS[k].label }))} />)}
            {project && field('Where', <Segmented<FileScope> label="Where" value={scope} onChange={setScope} items={[{ value: 'project', label: project.name }, { value: 'global', label: 'Every project' }]} />)}
          </div>
          <div className="flex items-center gap-2">
            <input type="text" autoComplete="off" spellCheck={false} value={pattern} onChange={e => { setPattern(e.target.value); setError(''); }} maxLength={160}
              placeholder={KINDS[kind].hint} aria-label={KINDS[kind].label} className={cx(FIELD, 'min-w-0 flex-1 font-mono text-[12.5px] placeholder:font-sans placeholder:text-sm')} />
            <Button type="submit" variant="primary" disabled={busy || !pattern.trim()}>{busy ? 'Adding' : 'Add the rule'}</Button>
          </div>
          {error && <p role="alert" className="text-sm text-bad">{error}</p>}
        </form>
      </Group>

      {project && (
        <Group title={`Programs Auto knows in ${project.name}`} note="In Auto, Gemini asks once before it runs a program that is new to the project, and remembers your answer. Everyday developer tools never ask.">
          <KnownPrograms project={project.id} programs={rules?.programs ?? NO_PROGRAMS} />
        </Group>
      )}
    </>
  );
}
