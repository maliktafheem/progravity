// Lifecycle hooks (hooks.rs) & external local stdio MCP servers (mcp_client.rs) in Settings -> Instructions.
import { useEffect, useState } from 'react';
import type { ConfigReview, HooksConfigView, HookView, ProjectConfigName } from './tauri';
import { loadHooksStatus, loadMcpServers, refreshMcpServer, trustProjectConfig, useApp } from './store';
import { showUnseen } from './logic';
import { Group } from './Settings';
import { Button, StatusMark } from './ui';

const WHEN = { PreToolUse: 'Before a step', PostToolUse: 'After a step', Stop: 'When a reply ends' } as const;

function HookGroupRows({ label, hooks }: { label: string; hooks: HooksConfigView }) {
  const events: { key: keyof typeof WHEN; items: HookView[] }[] = [
    { key: 'PreToolUse', items: hooks.PreToolUse },
    { key: 'PostToolUse', items: hooks.PostToolUse },
    { key: 'Stop', items: hooks.Stop },
  ];
  const total = events.reduce((n, e) => n + e.items.length, 0);
  if (!total) return null;
  return (
    <div className="px-4 py-3 text-sm">
      <p className="mb-1.5 font-medium">{label}</p>
      <ul className="flex flex-col gap-1.5">
        {events.flatMap(({ key, items }) => items.map((h, i) => (
          <li key={`${key}-${i}`} className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
            <span className="text-text-2">{WHEN[key]}</span>
            {h.matcher && <code className="font-mono text-[12.5px] text-text-2 [overflow-wrap:anywhere]">{h.matcher}</code>}
            <code className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{h.command_label}</code>
            <span className="ml-auto text-xs text-muted tabular-nums">at most {Math.round(h.timeout_ms / 1000)} s</span>
          </li>
        )))}
      </ul>
    </div>
  );
}

const waiting = (review?: ConfigReview) => review?.state === 'new' || review?.state === 'changed';

/** A project's own hooks.json / mcp.json runs commands, and a cloned repository can ship one, so
 *  it stays off until the owner approves this exact text; any later change pauses it again. */
function ProjectTrust({ project, name, review }: { project: string | null; name: ProjectConfigName; review?: ConfigReview }) {
  const [busy, setBusy] = useState(false);
  if (!project || !review) return null;
  const what = name === 'hooks.json' ? 'hooks' : 'MCP servers';
  const act = async (sha256: string | null) => {
    setBusy(true);
    await trustProjectConfig(project, name, sha256);
    setBusy(false);
  };
  if (review.state === 'approved') {
    return (
      <div className="flex items-start gap-2.5 px-4 py-3 text-sm text-text-2">
        <StatusMark status="ok" className="mt-px" />
        <p className="min-w-0 flex-1">You approved <code className="font-mono text-[12.5px]">.agents/{name}</code> of this project. When it changes, its {what} stop until you approve it again.</p>
        <Button variant="ghost" className="btn-sm -my-1" disabled={busy} onClick={() => void act(null)}>Withdraw approval</Button>
      </div>
    );
  }
  if ((review.state !== 'new' && review.state !== 'changed') || !review.sha256) return null;
  const changed = review.state === 'changed';
  return (
    <div className="ask flex flex-col gap-3 border-0 px-4 py-3.5 text-sm" role="group" aria-label={`Review project ${what}`}>
      <div className="flex items-start gap-2.5">
        <StatusMark status="you" className="mt-px" />
        <div className="min-w-0 flex-1">
          <p className="font-semibold">{changed ? `This project's ${what} changed since you approved them` : `This project brings its own ${what}`}</p>
          <p className="mt-0.5 text-text-2">
            <code className="font-mono text-[12.5px]">.agents/{name}</code> can run programs on this computer. Nothing in it runs until you approve exactly this text. Approve it only if you wrote it or trust where it came from.
          </p>
        </div>
      </div>
      <pre className="max-h-60 overflow-auto rounded-lg border border-line bg-code px-3 py-2.5 font-mono text-[12.5px] leading-[1.55]" tabIndex={0} aria-label={`Contents of .agents/${name}`}>{showUnseen(review.text ?? '')}</pre>
      <div className="flex justify-end">
        <Button variant="you" disabled={busy} onClick={() => void act(review.sha256!)}>
          {changed ? 'Approve the changed file' : 'Approve this file'}
        </Button>
      </div>
    </div>
  );
}

export function HooksSection({ project, enabled }: { project: string | null; enabled: boolean }) {
  const status = useApp(s => s.hooksStatus);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void loadHooksStatus(project ?? undefined);
  }, [project, enabled]);

  const reload = async () => {
    setBusy(true);
    await loadHooksStatus(project ?? undefined);
    setBusy(false);
  };

  const count = (cfg?: HooksConfigView) =>
    cfg ? cfg.PreToolUse.length + cfg.PostToolUse.length + cfg.Stop.length : 0;
  const total = count(status?.global) + count(status?.project);

  return (
    <Group
      title="Hooks"
      note="Your own scripts that run before a step, after a step, or when a reply ends. One that runs before a step can stop it, in Full access too."
    >
      <div className="flex items-start gap-4 px-4 py-3 text-sm">
        <div className="min-w-0 flex-1">
          <p>{total ? `${total} ${total === 1 ? 'hook' : 'hooks'}` : 'None yet.'}{waiting(status?.project_trust) ? ' The file of this project waits for your approval.' : ''}</p>
          {status && <p className="text-muted">For every project: <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{status.global_path}</span></p>}
          {status?.project_path && <p className="text-muted">For this project: <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{status.project_path}</span>{!status.project_enabled ? ', turned off with its agent files' : ''}</p>}
        </div>
        <Button className="btn-sm" onClick={() => void reload()} disabled={busy}>{busy ? 'Reading' : 'Read again'}</Button>
      </div>
      <ProjectTrust project={project} name="hooks.json" review={status?.project_trust} />
      {status && <HookGroupRows label="For every project" hooks={status.global} />}
      {status && <HookGroupRows label="For this project" hooks={status.project} />}
      {!!status?.errors.length && (
        <ul className="px-4 py-3 text-sm text-bad">
          {status.errors.map((e, i) => <li key={i}>{e}</li>)}
        </ul>
      )}
    </Group>
  );
}

export function McpServersSection({ project, enabled }: { project: string | null; enabled: boolean }) {
  const status = useApp(s => s.mcpStatus);
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState<string | null>(null);

  useEffect(() => {
    void loadMcpServers(project ?? undefined);
  }, [project, enabled]);

  const reload = async () => {
    setBusy(true);
    await loadMcpServers(project ?? undefined);
    setBusy(false);
  };

  const refreshOne = async (name: string) => {
    setRefreshing(name);
    await refreshMcpServer(name, project ?? undefined);
    setRefreshing(null);
  };

  const servers = status?.servers ?? [];

  return (
    <Group
      title="MCP servers"
      note="Programs on this computer that give Gemini more tools. Gemini looks up their tools when it needs them, and asks before it uses one. On Windows, name a real program such as node, uvx or python, not a .cmd file."
    >
      <div className="flex items-start gap-4 px-4 py-3 text-sm">
        <div className="min-w-0 flex-1">
          <p>{servers.length ? `${servers.length} ${servers.length === 1 ? 'server' : 'servers'}` : 'None yet.'}{waiting(status?.project_trust) ? ' The file of this project waits for your approval.' : ''}</p>
          {status && <p className="text-muted">For every project: <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{status.global_path}</span></p>}
          {status?.project_path && <p className="text-muted">For this project: <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{status.project_path}</span>{!status.project_enabled ? ', turned off with its agent files' : ''}</p>}
        </div>
        <Button className="btn-sm" onClick={() => void reload()} disabled={busy}>{busy ? 'Reading' : 'Read again'}</Button>
      </div>
      <ProjectTrust project={project} name="mcp.json" review={status?.project_trust} />
      {servers.map(srv => (
        <div key={`${srv.source}:${srv.name}`} className="flex items-start gap-3 px-4 py-3 text-sm">
          <StatusMark status={srv.error ? 'bad' : srv.running ? 'ok' : 'hold'} className="mt-px" />
          <div className="min-w-0 flex-1">
            <p><span className="font-medium">{srv.name}</span> <span className="text-muted">{!srv.enabled ? 'turned off' : srv.error ? 'did not start' : srv.running ? 'running' : 'starts when Gemini needs it'}, {srv.source === 'project' ? 'this project' : 'every project'}</span></p>
            {srv.tools.length > 0 && (
              <p className="text-muted">{srv.tools.length} {srv.tools.length === 1 ? 'tool' : 'tools'}: <span className="font-mono text-[12.5px]">{srv.tools.slice(0, 8).join(', ')}</span>{srv.tools.length > 8 ? ` and ${srv.tools.length - 8} more` : ''}</p>
            )}
            {srv.error && <p className="text-bad [overflow-wrap:anywhere]">{srv.error}</p>}
          </div>
          {srv.enabled && <Button className="btn-sm" disabled={refreshing === srv.name} onClick={() => void refreshOne(srv.name)}>{refreshing === srv.name ? 'Testing' : 'Test'}</Button>}
        </div>
      ))}
      {!!status?.errors.length && (
        <ul className="px-4 py-3 text-sm text-bad">
          {status.errors.map((e, i) => <li key={i}>{e}</li>)}
        </ul>
      )}
    </Group>
  );
}
