// Lifecycle hooks (hooks.rs) & external local stdio MCP servers (mcp_client.rs) in Settings -> Instructions.
import { useEffect, useState } from 'react';
import { RefreshCw, Server, ShieldAlert, ShieldCheck, Webhook } from 'lucide-react';
import type { ConfigReview, HooksConfigView, HookView, ProjectConfigName } from './tauri';
import { loadHooksStatus, loadMcpServers, refreshMcpServer, trustProjectConfig, useApp } from './store';
import { showUnseen } from './logic';
import { Group } from './Settings';
import { Button, cx } from './ui';

function HookGroupRows({ label, hooks }: { label: string; hooks: HooksConfigView }) {
  const events: { key: keyof HooksConfigView; items: HookView[] }[] = [
    { key: 'PreToolUse', items: hooks.PreToolUse },
    { key: 'PostToolUse', items: hooks.PostToolUse },
    { key: 'Stop', items: hooks.Stop },
  ];
  const total = events.reduce((n, e) => n + e.items.length, 0);
  if (!total) return null;
  return (
    <div className="px-4 py-3">
      <p className="mb-1.5 text-xs font-medium text-text-2">{label}</p>
      <ul className="flex flex-col gap-1.5">
        {events.flatMap(({ key, items }) => items.map((h, i) => (
          <li key={`${key}-${i}`} className="flex flex-wrap items-center gap-2 text-xs">
            <span className="rounded border border-line bg-fill px-1.5 py-0.5 font-mono text-[11px] text-text">{key}</span>
            {h.matcher && <code className="rounded bg-raised px-1.5 py-0.5 font-mono text-[11px] text-text-2">{h.matcher}</code>}
            <span className="text-text-2">{h.command_label}</span>
            <span className="ml-auto text-muted tabular-nums">{Math.round(h.timeout_ms / 1000)} s cap</span>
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
      <div className="flex items-center gap-2.5 px-4 py-2.5 text-xs text-text-2">
        <ShieldCheck size={14} className="shrink-0 text-ok" aria-hidden="true" />
        <p className="min-w-0 flex-1">You approved this project's <code className="font-mono">.agents/{name}</code>. A change to it pauses its {what} until you approve again.</p>
        <Button variant="ghost" className="h-7 px-2 text-xs" disabled={busy} onClick={() => void act(null)}>Withdraw approval</Button>
      </div>
    );
  }
  if ((review.state !== 'new' && review.state !== 'changed') || !review.sha256) return null;
  const changed = review.state === 'changed';
  return (
    <div className="flex flex-col gap-3 bg-auto/[0.06] px-4 py-3.5" role="group" aria-label={`Review project ${what}`}>
      <div className="flex items-start gap-2.5">
        <span className="mt-px flex size-6 shrink-0 items-center justify-center rounded-full bg-auto/15 text-auto" aria-hidden="true">
          <ShieldAlert size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium text-text">
            {changed ? `This project's ${what} changed since you approved them` : `This project has ${what} waiting for your approval`}
          </p>
          <p className="mt-0.5 text-xs leading-relaxed text-text-2">
            <code className="font-mono">.agents/{name}</code> can run programs on this computer. Nothing in it runs until you approve this exact text, and any later change pauses it again. Approve it only if you wrote it or trust where it came from.
          </p>
        </div>
      </div>
      <pre className="max-h-60 overflow-auto rounded-lg border border-line bg-fill px-3 py-2.5 font-mono text-[11.5px] leading-relaxed text-text" tabIndex={0} aria-label={`Contents of .agents/${name}`}>{showUnseen(review.text ?? '')}</pre>
      <div className="flex justify-end">
        <Button variant="primary" disabled={busy} onClick={() => void act(review.sha256!)}>
          <ShieldCheck size={13} aria-hidden="true" />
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
      title="Lifecycle hooks"
      note="Configure PreToolUse, PostToolUse, and Stop scripts in global hooks.json or project .agents/hooks.json. Exit code 2 blocks PreToolUse even in Full access and sends PostToolUse diagnostics back to Gemini. Project hooks run only while project agent files are on, and only after you approve the file's exact text here."
    >
      <div className="flex items-center gap-3 px-4 py-3">
        <Webhook size={15} className="shrink-0 text-muted" aria-hidden="true" />
        <div className="min-w-0 flex-1 text-xs">
          <p className="text-sm text-text">{total ? `${total} active ${total === 1 ? 'hook' : 'hooks'}` : 'No active hooks'}{waiting(status?.project_trust) ? '; the project file waits for your approval' : ''}</p>
          {status && (
            <p className="mt-0.5 truncate font-mono text-muted">
              Global: {status.global_path}
            </p>
          )}
          {status?.project_path && (
            <p className="truncate font-mono text-muted">
              Project: {status.project_path}{!status.project_enabled ? ' (disabled)' : ''}
            </p>
          )}
        </div>
        <Button onClick={() => void reload()} disabled={busy}>
          <RefreshCw size={12} className={cx(busy && 'animate-spin')} />
          Refresh
        </Button>
      </div>
      <ProjectTrust project={project} name="hooks.json" review={status?.project_trust} />
      {status && <HookGroupRows label="Global hooks" hooks={status.global} />}
      {status && <HookGroupRows label="Project hooks" hooks={status.project} />}
      {!!status?.errors.length && (
        <ul className="px-4 py-2.5 text-xs text-bad">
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
      title="Local MCP servers"
      note="Configure external local stdio MCP servers in global mcp.json or project .agents/mcp.json. On Windows, point command to a native executable (node, uvx, python) rather than a .cmd shim. Gemini discovers tools on demand via mcp_list_tools and requires approval for mcp_call. A project's own servers start only after you approve the file's exact text here."
    >
      <div className="flex items-center gap-3 px-4 py-3">
        <Server size={15} className="shrink-0 text-muted" aria-hidden="true" />
        <div className="min-w-0 flex-1 text-xs">
          <p className="text-sm text-text">{servers.length ? `${servers.length} configured ${servers.length === 1 ? 'server' : 'servers'}` : 'No external MCP servers configured'}{waiting(status?.project_trust) ? '; the project file waits for your approval' : ''}</p>
          {status && (
            <p className="mt-0.5 truncate font-mono text-muted">
              Global: {status.global_path}
            </p>
          )}
          {status?.project_path && (
            <p className="truncate font-mono text-muted">
              Project: {status.project_path}{!status.project_enabled ? ' (disabled)' : ''}
            </p>
          )}
        </div>
        <Button onClick={() => void reload()} disabled={busy}>
          <RefreshCw size={12} className={cx(busy && 'animate-spin')} />
          Refresh
        </Button>
      </div>
      <ProjectTrust project={project} name="mcp.json" review={status?.project_trust} />
      {servers.map(srv => (
        <div key={`${srv.source}:${srv.name}`} className="flex items-start gap-3 px-4 py-3 text-xs">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-mono text-sm font-medium text-text">{srv.name}</span>
              <span className="rounded border border-line bg-fill px-1.5 py-0.5 text-[11px] text-text-2">
                {srv.source === 'project' ? 'Project' : 'Global'}
              </span>
              <span className={cx(
                'rounded-full px-1.5 py-0.5 text-[11px] font-medium',
                !srv.enabled ? 'bg-raised text-muted' : srv.running ? 'bg-ok/15 text-ok' : 'bg-fill text-text-2',
              )}>
                {!srv.enabled ? 'Disabled' : srv.running ? 'Running' : 'Idle'}
              </span>
            </div>
            {srv.tools.length > 0 && (
              <p className="mt-1 font-mono text-muted">
                Tools ({srv.tools.length}): {srv.tools.slice(0, 8).join(', ')}{srv.tools.length > 8 ? ` +${srv.tools.length - 8} more` : ''}
              </p>
            )}
            {srv.error && <p className="mt-1 text-bad">{srv.error}</p>}
          </div>
          {srv.enabled && (
            <Button disabled={refreshing === srv.name} onClick={() => void refreshOne(srv.name)}>
              <RefreshCw size={12} className={cx(refreshing === srv.name && 'animate-spin')} />
              Test
            </Button>
          )}
        </div>
      ))}
      {!!status?.errors.length && (
        <ul className="px-4 py-2.5 text-xs text-bad">
          {status.errors.map((e, i) => <li key={i}>{e}</li>)}
        </ul>
      )}
    </Group>
  );
}
