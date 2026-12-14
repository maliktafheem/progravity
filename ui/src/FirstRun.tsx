// First run, step 2: the stable address on the user's own Cloudflare account, or Skip for the quick
// tunnel. Before Gemini's sign-in, so Gemini's custom app is linked once, at the address it keeps
// (owner, 2026-12-14). Nothing reaches Gemini or a tunnel until this choice is made (api.rs).
import { useShallow } from 'zustand/react/shallow';
import { useState } from 'react';
import { Check, Minus } from 'lucide-react';
import { RelaySteps } from './Settings';
import { markConnectionChosen, useApp } from './store';
import { Button, Mark, SetupSteps } from './ui';

export function ConnectionStep() {
  const { busy, status } = useApp(useShallow(s => ({ busy: s.relayBusy, status: s.relayStatus })));
  const [error, setError] = useState('');
  const skip = async () => {
    setError('');
    const fail = await markConnectionChosen();
    if (fail) setError(fail);
  };
  return (
    <main className="flex h-full items-center justify-center overflow-y-auto bg-frame px-6 py-8" aria-labelledby="connection-step-title">
      <div className="my-auto flex w-full max-w-[600px] flex-col rounded-2xl border border-line bg-panel p-6 shadow-[var(--shadow)]">
        <SetupSteps at={1} />
        <div className="mt-5 flex items-center gap-2.5">
          <Mark size={22} />
          <h1 id="connection-step-title" className="font-display text-lg font-semibold tracking-tight">Start in a second, every time</h1>
        </div>
        <p className="mt-1.5 text-sm leading-relaxed text-text-2">
          Optional and free, about 3 minutes, once. A small relay on your own Cloudflare account gives Gemini an address for Progravity that never changes.
        </p>
        {/* What the choice means, side by side, so it reads at a glance. */}
        <div className="mt-4 grid grid-cols-2 gap-2.5 text-[13px] max-sm:grid-cols-1">
          <div className="rounded-xl border border-ok/25 bg-ok/[0.06] px-3.5 py-3">
            <p className="font-medium text-text">With a stable address</p>
            <ul className="mt-1.5 flex flex-col gap-1 text-text-2">
              {['Ready in about a second', 'Several chats and subagents at once'].map(t => (
                <li key={t} className="flex items-start gap-2"><Check size={14} className="mt-0.5 shrink-0 text-ok" aria-hidden="true" />{t}</li>
              ))}
            </ul>
          </div>
          <div className="rounded-xl border border-line px-3.5 py-3">
            <p className="font-medium text-text">Without it</p>
            <ul className="mt-1.5 flex flex-col gap-1 text-text-2">
              {['A minute or two at each start', 'One chat at a time'].map(t => (
                <li key={t} className="flex items-start gap-2"><Minus size={14} className="mt-0.5 shrink-0 text-muted" aria-hidden="true" />{t}</li>
              ))}
            </ul>
          </div>
        </div>
        <div className="mt-2 text-sm leading-relaxed text-text-2"><RelaySteps /></div>
        {busy && <p role="status" className="mt-3 flex items-center gap-2 text-xs text-text-2"><span aria-hidden="true" className="size-3 rounded-full border-2 border-run/25 border-t-run spin" />{status}</p>}
        {!busy && status && <p role="status" className="mt-3 text-xs text-text-2">{status}</p>}
        {error && <p role="alert" className="mt-2 text-xs text-bad">{error}</p>}
        <div className="mt-5 flex items-center justify-between gap-4 border-t border-line pt-4">
          <span className="text-xs leading-relaxed text-muted">You can set it up later in Settings, Connection.</span>
          <Button disabled={busy} className="h-9 shrink-0 px-4" onClick={() => void skip()}>Skip for now</Button>
        </div>
      </div>
    </main>
  );
}
