// Settings, Connection, Other apps: T3 Code, Zed, JetBrains IDEs and others use Progravity as their agent
// (connected.rs, `progravity-cli acp`). After this page all that Gemini asks is asked in that app.
import { useEffect, useState } from 'react';
import { Check, ChevronRight, Copy } from 'lucide-react';
import { loadLocalBridge, setLocalBridge, useApp, type BridgeChange } from './store';
import { APPS, connectSteps, type AppId } from './logic';
import { Group, Line, Row } from './settingsUi';
import { Segmented, Toggle } from './ui';

/** Something to paste in the other app. The first copy also lets the app connect, and says so. */
function CopyBox({ name, text, on, turnOn }: { name: string; text: string; on: boolean; turnOn: () => Promise<boolean> }) {
  const [copied, setCopied] = useState(false);
  const label = on ? 'Copy' : 'Turn on and copy';
  const [failed, setFailed] = useState(false);
  const copy = async () => {
    if (!on && !await turnOn()) return;
    try {
      await navigator.clipboard.writeText(text);
      setFailed(false);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch { setCopied(false); setFailed(true); }
  };
  return (
    <div className="mt-1.5 overflow-hidden rounded-[10px] border border-line bg-code">
      <div className="flex h-9 items-center justify-between gap-3 border-b border-line pr-1.5 pl-3.5 text-text-2">
        <span className="min-w-0 truncate">{name}</span>
        <button type="button" aria-label={`${label}: ${name}`} onClick={() => void copy()} className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2 hover:bg-fill hover:text-text">
          {copied ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}<span role="status">{copied ? 'Copied' : label}</span>
        </button>
      </div>
      {failed && <Line bad>Could not copy. Select and copy the text below.</Line>}
      <pre className="overflow-x-auto px-3.5 py-2.5 font-mono text-[12.5px] leading-5 whitespace-pre-wrap text-text [overflow-wrap:anywhere]">{text}</pre>
    </div>
  );
}

export function OtherApps() {
  const status = useApp(s => s.bridgeStatus);
  const [app, setApp] = useState<AppId>('t3');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { void loadLocalBridge(); }, []);
  const change = async (next: BridgeChange) => {
    if (busy) return false;
    setBusy(true);
    setError('');
    const err = await setLocalBridge(next);
    setBusy(false);
    if (err) setError(err);
    return !err;
  };
  const clients = status?.connected_clients ?? 0;
  const program = status?.program;
  return (
    <Group title="Other apps on this computer"
      note="Use Progravity as the agent in T3 Code, Zed, JetBrains IDEs and other apps. With T3 Code in Full access, Gemini changes files and runs commands without asking you. Only connect apps you trust. Only programs under your Windows account can connect, and your Google sign-in never leaves Progravity.">
      <Row label="Let other apps connect" text={status?.running ? `On. ${clients === 1 ? '1 program is' : `${clients} programs are`} connected. When an app needs Progravity, it starts in the tray by itself.` : status?.enabled ? 'Enabled, but the connection is unavailable. Turn it off and on to retry.' : 'Off. Copying a command below turns it on.'}>
        <Toggle label="Let other apps connect" checked={status?.enabled ?? false} onChange={enabled => void change({ enabled })} />
      </Row>
      {program ? <div className="px-4 py-3.5 text-sm">
        <Segmented label="App to set up" value={app} onChange={setApp} items={APPS} />
        <ol className="mt-3 flex list-decimal flex-col gap-2.5 pl-5 text-text-2">
          {connectSteps(app, program).map(step => (
            <li key={step.text}>{step.text}{step.copy && <CopyBox {...step.copy} on={status?.running ?? false} turnOn={() => change({ enabled: true })} />}</li>
          ))}
        </ol>
      </div> : status && <Line bad>Could not find progravity-cli.exe beside Progravity. Check the installation before connecting another app.</Line>}
      {status?.enabled && <>
        <Row label="Approve commands in Progravity" text={status.ask_here
          ? 'On. Commands and tools wait for you here, whatever the other app is set to. File changes stay there.'
          : 'Off. The app you work in decides what you approve, as for its other agents. What you deny under Permissions, and what Progravity always blocks, stays blocked.'}>
          <Toggle label="Approve commands in Progravity" checked={status.ask_here} onChange={askHere => void change({ enabled: true, askHere })} />
        </Row>
        <Row label="Offer Full access in other apps" text="For apps without such a setting of their own. Off, their list of modes goes up to Auto.">
          <Toggle label="Offer Full access in other apps" checked={status.allow_full_access} onChange={allowFullAccess => void change({ enabled: true, allowFullAccess })} />
        </Row>
        <details className="group px-4 py-3 text-sm text-muted">
          <summary className="flex w-fit list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
            <ChevronRight size={14} aria-hidden="true" className="text-muted transition-transform group-open:rotate-90" />Command line, terminal view and MCP
          </summary>
          <p className="mt-2">These work in projects you added here. The pipe is <span className="font-mono text-[12.5px] [overflow-wrap:anywhere]">{status.pipe_name}</span>.</p>
          <ul className="mt-1.5 flex flex-col gap-0.5 font-mono text-[12.5px] text-text-2 [overflow-wrap:anywhere]">
            <li>progravity-cli exec --project &lt;id&gt; --json &quot;…&quot;</li><li>progravity-cli tui</li><li>progravity-cli mcp</li>
          </ul>
        </details>
      </>}
      {error && <Line bad>{error}</Line>}
    </Group>
  );
}
