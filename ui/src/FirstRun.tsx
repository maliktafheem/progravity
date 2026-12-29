// First run, step 2: the stable address on the user's own Cloudflare account, or Skip for the quick
// tunnel. Before Gemini's sign-in, so Gemini's custom app is linked once, at the address it keeps
// from then on. Nothing reaches Gemini or a tunnel until this choice is made (api.rs).
import { useShallow } from 'zustand/react/shallow';
import { useEffect, useState } from 'react';
import { RelaySteps } from './RelaySteps';
import { markConnectionChosen, useApp } from './store';
import { Start, StartTitle } from './Start';
import { Button, StatusMark } from './ui';

export function ConnectionStep() {
  const { busy, status } = useApp(useShallow(s => ({ busy: s.relayBusy, status: s.relayStatus })));
  const [error, setError] = useState('');
  useEffect(() => { window.scrollTo?.(0, 0); }, []);
  const skip = async () => {
    setError('');
    const fail = await markConnectionChosen();
    if (fail) setError(fail);
  };
  return (
    <Start step={1} aria-labelledby="connection-step-title">
      <StartTitle id="connection-step-title" text="Gemini reaches this app through an address on the internet. A small relay on your own free Cloudflare account keeps that address the same. It is optional and takes about 3 minutes, once.">
        Start in a second, every time
      </StartTitle>
      {/* What the choice means, line by line, so it reads at a glance. */}
      <table className="mt-6 w-full border-collapse text-left text-sm">
        <thead><tr className="border-b border-line">
          <th className="w-[30%] py-2 pr-3 font-normal"><span className="sr-only">What</span></th>
          <th scope="col" className="py-2 pr-3 font-semibold">With a stable address</th>
          <th scope="col" className="py-2 font-normal text-text-2">Without it</th>
        </tr></thead>
        <tbody>
          {[['Each start', 'About a second', 'A minute or two'], ['At the same time', 'Several chats and subagents', 'One chat']].map(([what, on, off]) => (
            <tr key={what} className="border-b border-line align-top">
              <th scope="row" className="py-2 pr-3 font-normal text-muted">{what}</th><td className="py-2 pr-3">{on}</td><td className="py-2 text-text-2">{off}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="mt-6 text-sm leading-relaxed text-text-2"><RelaySteps /></div>
      {status && <p role="status" className="mt-3 flex items-start gap-2 text-sm text-text-2">{busy && <StatusMark status="work" className="mt-0.5" />}{status}</p>}
      {error && <p role="alert" className="mt-3 text-sm text-bad">{error}</p>}
      <div className="mt-6 flex flex-wrap items-center gap-x-4 gap-y-3 border-t border-line pt-5">
        <Button disabled={busy} className="h-9 px-4" onClick={() => void skip()}>Skip for now</Button>
        <span className="text-sm text-muted">You can set it up later in Settings, Connection.</span>
      </div>
    </Start>
  );
}
