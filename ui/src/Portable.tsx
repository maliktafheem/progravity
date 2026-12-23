// Settings -> Storage: everything of the user's in one file, and a file like that added to what is here
// (portable.rs). Both say what stays out before anything is written.
import { useRef, useState, type ReactNode } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { AlertTriangle, Check, Download, FolderOpen, Upload, X } from 'lucide-react';
import { chooseExport, chooseExportFolder, chooseMoved } from './Browse';
import { fileSize } from './logic';
import { Group, Row } from './Settings';
import { exportAll, importAll } from './store';
import { bridge, type Exported, type ImportCheck, type ImportChoices, type Imported, type ImportProject } from './tauri';
import { Button, cx, IconButton } from './ui';

const many = (n: number, one: string, more = `${one}s`) => `${n} ${n === 1 ? one : more}`;
const words = (e: unknown) => String(e instanceof Error ? e.message : e);
const LINK = 'h-7 px-2.5 text-xs';

export function ExportImport() {
  return (
    <Group title="Export and import">
      <ExportRow />
      <ImportRow />
    </Group>
  );
}

/** The dialogs of both. While `busy` nothing closes it: the core finishes what it started. */
function Sheet({ open, title, busy, onClose, from, children, buttons }: {
  open: boolean; title: string; busy: boolean; onClose: () => void; from: React.RefObject<HTMLButtonElement | null>; children: ReactNode; buttons: ReactNode;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={o => { if (!o && !busy) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup finalFocus={from} aria-busy={busy} className="pop fixed top-1/2 left-1/2 z-50 flex max-h-[min(680px,calc(100vh-32px))] w-[min(560px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          <div className="flex items-center justify-between border-b border-line py-2.5 pr-2 pl-4">
            <Dialog.Title className="font-display text-[15px] font-semibold">{title}</Dialog.Title>
            <Dialog.Close render={<IconButton label="Close (Esc)" disabled={busy} />}><X size={15} aria-hidden="true" /></Dialog.Close>
          </div>
          <div className="quiet-scroll flex min-h-0 flex-col gap-3 overflow-y-auto p-4 text-sm leading-relaxed text-text-2">{children}</div>
          <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line bg-fill px-4 py-2.5">{buttons}</div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const Warn = ({ children }: { children: ReactNode }) => (
  <p className="flex gap-2 rounded-lg border border-auto/35 bg-auto/[0.07] px-3 py-2 text-text"><AlertTriangle size={15} className="mt-[3px] shrink-0 text-auto" aria-hidden="true" /><span>{children}</span></p>
);
const Failed = ({ children }: { children: ReactNode }) => <p role="alert" className="text-bad">{children}</p>;
const Notes = ({ notes }: { notes: string[] }) => notes.length > 0 && <ul className="list-disc space-y-1 pl-5">{notes.map(n => <li key={n}>{n}</li>)}</ul>;

function ExportRow() {
  /** `picking`: the folder picker is open in the dialog's place. */
  const [step, setStep] = useState<'closed' | 'about' | 'picking' | 'busy' | 'done'>('closed');
  const [done, setDone] = useState<Exported | null>(null);
  const [error, setError] = useState('');
  const from = useRef<HTMLButtonElement>(null);
  const start = async () => {
    setStep('picking'); setError('');
    const folder = await chooseExportFolder();
    if (!folder) { setStep('about'); return; }
    setStep('busy');
    try { setDone(await exportAll(folder)); setStep('done'); } catch (e) { setError(words(e)); setStep('about'); }
  };
  return (
    <Row label="Export everything" text="Your projects, chats, settings, schedules, instructions and memory notes in one file, to keep or to take to another computer.">
      <Button ref={from} onClick={() => { setError(''); setStep('about'); }}><Download size={14} aria-hidden="true" />Export…</Button>
      <Sheet open={step !== 'closed' && step !== 'picking'} title="Export everything" busy={step === 'busy'} onClose={() => setStep('closed')} from={from}
        buttons={step === 'done' ? <Button variant="primary" onClick={() => setStep('closed')}>Done</Button> : <>
          <Button variant="ghost" disabled={step === 'busy'} onClick={() => setStep('closed')}>Cancel</Button>
          <Button variant="primary" disabled={step === 'busy'} onClick={() => void start()}>{step === 'busy' ? 'Exporting…' : 'Choose folder…'}</Button>
        </>}>
        {step === 'done' && done ? <div role="status" className="flex flex-col gap-2">
          <p className="flex items-center gap-2 font-medium text-text"><Check size={15} className="shrink-0 text-ok" aria-hidden="true" />Exported {many(done.chats, 'chat')}, {fileSize(done.bytes)}</p>
          <p className="font-mono text-xs break-all select-text">{done.path}</p>
          <Notes notes={done.notes} />
        </div> : <>
          <Warn>The file is not encrypted. Anyone who has it can read your chats.</Warn>
          <div>
            <h3 className="font-medium text-text">In the file</h3>
            <p>Your projects (their names and folder paths), every chat with all its messages, settings, schedules, global instructions and memory notes.</p>
          </div>
          <div>
            <h3 className="font-medium text-text">Not in the file</h3>
            <ul className="list-disc space-y-0.5 pl-5">
              <li>Attachments and pictures, the files of your projects, and files made in chats without a project</li>
              <li>Your Google sign-in and this computer&apos;s connection</li>
              <li>Permission rules and everything you approved</li>
              <li>Skills, commands, and deleted chats</li>
            </ul>
          </div>
          {error && <Failed>{error}</Failed>}
        </>}
      </Sheet>
    </Row>
  );
}

const FOLDER: Record<ImportProject['folder'], string> = {
  here: 'You have this project here.',
  found: 'This folder is on this computer.',
  missing: 'This folder is not on this computer. Choose where it is now, or add the project without it.',
  none: 'This folder cannot be used here. Choose another one, or the chats go under Chats.',
};

function ImportRow() {
  const [step, setStep] = useState<'closed' | 'picking' | 'reading' | 'ask' | 'busy' | 'done'>('closed');
  const [path, setPath] = useState('');
  const [found, setFound] = useState<ImportCheck | null>(null);
  const [choices, setChoices] = useState<ImportChoices>({ folders: {}, settings: false, schedules: false, instructions: false });
  const [done, setDone] = useState<Imported | null>(null);
  const [error, setError] = useState('');
  const from = useRef<HTMLButtonElement>(null);

  const pick = async () => {
    setStep('picking');
    const file = await chooseExport();
    if (!file) { setStep('closed'); return; }
    setPath(file); setFound(null); setDone(null); setError('');
    setChoices({ folders: {}, settings: false, schedules: false, instructions: false });
    setStep('reading');
    try { setFound(await bridge.invoke('import_check', { path: file })); } catch (e) { setError(words(e)); }
    setStep('ask');
  };
  const place = async (id: string) => {
    setStep('picking');
    const folder = await chooseMoved();
    if (folder) setChoices(c => ({ ...c, folders: { ...c.folders, [id]: folder } }));
    setStep('ask');
  };
  const run = async () => {
    setStep('busy'); setError('');
    try { setDone(await importAll(path, choices)); setStep('done'); } catch (e) { setError(words(e)); setStep('ask'); }
  };
  const name = path.split(/[\\/]/).pop();
  const nothing = !!found && !found.new && found.projects.every(p => p.folder === 'here') && !choices.settings && !choices.schedules && !choices.instructions;
  const busy = step === 'busy' || step === 'reading';
  return (
    <Row label="Import an export" text="Adds what the file holds to what you have here. Nothing here is replaced or deleted.">
      <Button ref={from} onClick={() => void pick()}><Upload size={14} aria-hidden="true" />Import…</Button>
      <Sheet open={step !== 'closed' && step !== 'picking'} title="Import an export" busy={busy} onClose={() => setStep('closed')} from={from}
        buttons={step === 'done' ? <Button variant="primary" onClick={() => setStep('closed')}>Done</Button> : <>
          <Button variant="ghost" disabled={busy} onClick={() => setStep('closed')}>Cancel</Button>
          {found || step === 'reading'
            ? <Button variant="primary" disabled={busy || nothing} onClick={() => void run()}>{step === 'busy' ? 'Importing…' : 'Import'}</Button>
            : <Button variant="primary" onClick={() => void pick()}>Choose another file…</Button>}
        </>}>
        <p className="font-mono text-xs break-all text-muted">{name}</p>
        {step === 'reading' && <p role="status">Reading and checking the file…</p>}
        {step === 'done' && done && <div role="status" className="flex flex-col gap-2">
          <p className="flex items-center gap-2 font-medium text-text"><Check size={15} className="shrink-0 text-ok" aria-hidden="true" />
            Added {[many(done.chats, 'chat'), done.projects && many(done.projects, 'project'), done.schedules && `${many(done.schedules, 'schedule')}, paused`].filter(Boolean).join(', ')}</p>
          <p>{done.same > 0 && `${many(done.same, 'chat')} ${done.same === 1 ? 'was' : 'were'} here already. `}{done.chats > 0 && 'An imported chat goes on in a new Gemini conversation that starts with a summary.'}</p>
          <Notes notes={done.notes} />
        </div>}
        {found && step !== 'done' && <>
          <div>
            <p className="font-medium text-text">{found.new ? `${many(found.new, 'chat')} to add` : 'No new chats in this file'}{found.same > 0 && `, ${found.same} already here`}</p>
            <p className="text-xs text-muted">Exported {found.at ? `on ${new Date(found.at).toLocaleDateString(undefined, { day: 'numeric', month: 'long', year: 'numeric' })}` : ''}{found.app && ` with Progravity ${found.app}`}</p>
          </div>
          {found.projects.length > 0 && <ul aria-label="Projects in the file" className="divide-y divide-line rounded-lg border border-line">
            {found.projects.map(p => {
              const chosen = choices.folders[p.id];
              return (
                <li key={p.id} data-import-project={p.id} className="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2">
                  <div className="min-w-0 flex-[1_1_240px]">
                    <p className="[overflow-wrap:anywhere] text-text">{p.name}<span className="text-muted">, {many(p.chats, 'new chat')}</span></p>
                    <p className="font-mono text-xs break-all">{chosen ?? p.path}</p>
                    <p className={cx('text-xs', !chosen && (p.folder === 'missing' || p.folder === 'none') ? 'text-auto' : 'text-muted')}>{chosen ? 'The project works in this folder.' : FOLDER[p.folder]}</p>
                  </div>
                  {p.folder !== 'here' && <Button className={LINK} disabled={busy} onClick={() => void place(p.id)}><FolderOpen size={12} aria-hidden="true" />Choose folder…<span className="sr-only"> for {p.name}</span></Button>}
                </li>
              );
            })}
          </ul>}
          {(found.settings || found.schedules > 0 || found.instructions || found.memory) && <fieldset className="flex flex-col gap-2" disabled={busy}>
            <legend className="mb-1 font-medium text-text">Import these too</legend>
            {found.settings && <Tick on={choices.settings} set={settings => setChoices(c => ({ ...c, settings }))} label="Settings" text="Theme, text size, notifications and the like, in place of yours." />}
            {found.schedules > 0 && <Tick on={choices.schedules} set={schedules => setChoices(c => ({ ...c, schedules }))} label={many(found.schedules, 'schedule')} text="They come in paused." />}
            {(found.instructions || found.memory) && <Tick on={choices.instructions} set={instructions => setChoices(c => ({ ...c, instructions }))}
              label={[found.instructions && 'Global instructions', found.memory && (found.instructions ? 'memory notes' : 'Memory notes')].filter(Boolean).join(' and ')} text="Gemini reads them in every chat, so take them only from a file you made yourself." />}
          </fieldset>}
          <p className="text-xs text-muted">Permission rules, approvals and approved hooks are never imported, so Gemini asks again.</p>
        </>}
        {error && step !== 'done' && <Failed>{error}</Failed>}
      </Sheet>
    </Row>
  );
}

function Tick({ on, set, label, text }: { on: boolean; set: (on: boolean) => void; label: string; text: string }) {
  return (
    <label className="flex cursor-pointer items-start gap-2.5">
      <input type="checkbox" checked={on} onChange={e => set(e.target.checked)} className="mt-[5px] size-3.5 shrink-0 accent-[var(--accent)]" />
      <span><span className="text-text">{label}</span><span className="block text-xs text-muted">{text}</span></span>
    </label>
  );
}
