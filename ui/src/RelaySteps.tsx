// Cloudflare relay setup steps, shared between Settings -> Connection and FirstRun step 2
// so FirstRun never pulls the full Settings module into its chunk.
import { useRef, useState, type FormEvent } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { ChevronRight, Eye, EyeOff } from 'lucide-react';
import { cancelCloudflare, setupRelay, signInCloudflare, useApp } from './store';
import { Button, cx, FIELD, IconButton, Link } from './ui';

/** Cloudflare's token form, pre-filled (developers.cloudflare.com, "account-owned token template", user token format). */
const TOKEN_FORM = 'https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys='
  + encodeURIComponent(JSON.stringify([{ key: 'workers_scripts', type: 'edit' }, { key: 'account_settings', type: 'read' }]))
  + '&accountId=%2A&zoneId=all&name=Progravity';

/** Both ways to the user's Cloudflare account: a sign-in in their browser, where this version has it, and a token.
 *  In Settings, Connection and the first run's step 2. */
export function RelaySteps({ again }: { again?: boolean }) {
  const { signIn, busy, signing } = useApp(useShallow(s => ({ signIn: s.signIn, busy: s.relayBusy, signing: s.relaySigning })));
  if (!signIn) return <TokenSteps again={again} />;
  return (
    <div className="mt-3">
      <p>Your browser opens Cloudflare. Sign in there, choose your account and allow Progravity to set up its relays. It does so once and keeps no access.</p>
      <p className="mt-2">No account yet? <Link href="https://dash.cloudflare.com/sign-up" className="text-accent underline underline-offset-2">Make a free one</Link> first, and open <b className="font-medium text-text">Workers &amp; Pages</b> in its dashboard once; any name works if it asks for one.</p>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button variant="primary" disabled={busy} onClick={() => void signInCloudflare()}>Sign in with Cloudflare</Button>
        {signing && <Button variant="ghost" onClick={cancelCloudflare}>Cancel</Button>}
      </div>
      <details className="group mt-3">
        <summary className="flex w-fit list-none items-center gap-1 rounded-md text-text-2 hover:text-text [&::-webkit-details-marker]:hidden">
          <ChevronRight size={14} className="text-muted transition-transform group-open:rotate-90" />Use a token instead
        </summary>
        <p className="mt-2">With a token kept here, updates of the relay install by themselves.</p>
        <TokenSteps again={again} />
      </details>
    </div>
  );
}

/** How to get a Cloudflare token, and the field to paste it. */
function TokenSteps({ again }: { again?: boolean }) {
  const busy = useApp(s => s.relayBusy);
  const [token, setToken] = useState('');
  const [shown, setShown] = useState(false);
  const [emptyError, setEmptyError] = useState('');
  const inputRef = useRef<HTMLInputElement>(null);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const t = token.trim();
    if (!t) {
      const msg = 'Paste a Cloudflare API token first.';
      setEmptyError(msg);
      useApp.setState({ relayStatus: msg });
      inputRef.current?.focus();
      return;
    }
    setEmptyError('');
    setToken(''); // the page forgets it at once; the core keeps it encrypted
    void setupRelay(t);
  };
  return (
    <>
      <ol className="mt-3 flex flex-col gap-3">
        {[
          <>No Cloudflare account yet? <Link href="https://dash.cloudflare.com/sign-up" className="text-accent underline underline-offset-2">Make a free one</Link>. Then open <b className="font-medium text-text">Workers &amp; Pages</b> in its dashboard once; any name works if it asks for one.</>,
          <>Open <Link href={TOKEN_FORM} className="text-accent underline underline-offset-2">Cloudflare's token form</Link>. It is filled in with the only two permissions Progravity needs (Workers Scripts, Edit; Account Settings, Read). Leave <b className="font-medium text-text">TTL</b> empty so the token never expires, then choose <b className="font-medium text-text">Continue to summary</b> and <b className="font-medium text-text">Create Token</b>.</>,
          <>Paste the token here and choose <b className="font-medium text-text">{again ? 'Set up again' : 'Set up'}</b>. It stays encrypted on this computer and is used only to update Progravity's own relays.</>,
        ].map((step, i) => (
          <li key={i} className="flex gap-2.5">
            <span aria-hidden="true" className="mt-px flex size-5 shrink-0 items-center justify-center rounded-full bg-fill text-xs font-semibold text-text-2 tabular-nums">{i + 1}</span>
            <span className="min-w-0">{step}</span>
          </li>
        ))}
      </ol>
      <form onSubmit={submit} className="mt-3.5 flex gap-2">
        <label htmlFor="relay-token" className="sr-only">Cloudflare API token</label>
        <span className="relative flex min-w-0 flex-1">
          <input ref={inputRef} id="relay-token" type={shown ? 'text' : 'password'} autoComplete="off" spellCheck={false} value={token}
            onChange={e => { setToken(e.target.value); if (emptyError) setEmptyError(''); }}
            aria-invalid={!!emptyError || undefined}
            placeholder="Cloudflare API token"
            className={cx(FIELD, 'min-w-0 flex-1 pr-9 font-mono text-[12.5px] placeholder:font-sans placeholder:text-sm')} />
          {token && <IconButton label={shown ? 'Hide the token' : 'Show the token'} className="absolute top-0.5 right-0.5" onClick={() => setShown(!shown)}>{shown ? <EyeOff size={14} /> : <Eye size={14} />}</IconButton>}
        </span>
        <Button type="submit" variant="primary" disabled={busy}>{again ? 'Set up again' : 'Set up'}</Button>
      </form>
      {emptyError && <p role="alert" className="mt-2 text-xs text-bad">{emptyError}</p>}
    </>
  );
}
