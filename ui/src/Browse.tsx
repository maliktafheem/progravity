// The app's own folder and file picker, so it looks and works like the rest, in place of the
// Windows file dialog: Add project picks a folder, + in the composer picks files, Export and Import pick theirs. The core lists
// names only (browse_places, browse_list); nothing is read until the choice goes to project_add or
// attach_pick, which check it as before.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { create } from 'zustand';
import { Dialog } from '@base-ui/react/dialog';
import { ArrowUp, Download, File, FileImage, FileText, Folder, FolderGit2, FolderPlus, HardDrive, House, Image, Monitor, X } from 'lucide-react';
import { bridge, type BrowseEntry, type Listing, type Place } from './tauri';
import { age, fileSize } from './logic';
import { prefs } from './store';
import { Button, cx } from './ui';

type Mode = 'folder' | 'context' | 'files' | 'moved' | 'export' | 'import';
// closeNaming: set while the New folder field is open, so Escape closes the field, not the picker.
const useBrowse = create<{ mode: Mode | null; done: ((paths: string[]) => void) | null; closeNaming: (() => void) | null }>(() => ({ mode: null, done: null, closeNaming: null }));

function open(mode: Mode): Promise<string[]> {
  useBrowse.getState().done?.([]);
  return new Promise(resolve => useBrowse.setState({ mode, done: resolve }));
}
/** A folder the user chose, or null when cancelled. */
export const chooseFolder = async () => (await open('folder'))[0] ?? null;
/** A related read-only context folder the user chose, or null when cancelled. */
export const chooseContextFolder = async () => (await open('context'))[0] ?? null;
/** Files the user chose (none when cancelled). */
export const chooseFiles = () => open('files');
/** The folder of a project out of an export, the folder for a new export, and an export to read (Portable.tsx). */
export const chooseMoved = async () => (await open('moved'))[0] ?? null;
export const chooseExportFolder = async () => (await open('export'))[0] ?? null;
export const chooseExport = async () => (await open('import'))[0] ?? null;

const TEXT = {
  moved: { title: "Choose the project's folder", act: 'Use folder', last: 'progravity.browse.folder' },
  export: { title: 'Choose a folder for the export', act: 'Export here', last: 'progravity.browse.export' },
  import: { title: 'Choose an export', act: 'Open', last: 'progravity.browse.export' },
  folder: { title: 'Choose a project folder', act: 'Add project', last: 'progravity.browse.folder' },
  context: { title: 'Attach a read-only context folder', act: 'Attach read-only', last: 'progravity.browse.context' },
  files: { title: 'Attach files', act: 'Attach', last: 'progravity.browse.files' },
};
const PLACE_ICON = { home: House, desktop: Monitor, documents: FileText, downloads: Download, pictures: Image, project: FolderGit2, drive: HardDrive };
const join = (dir: string, name: string) => (dir.endsWith('\\') ? dir + name : `${dir}\\${name}`);
const isImage = (n: string) => /\.(png|jpe?g|gif|webp|bmp|heic)$/i.test(n);

const finish = (paths: string[]) => { useBrowse.getState().done?.(paths); useBrowse.setState({ mode: null, done: null }); };
/** Closes the picker as Cancel does. */
export const cancelBrowse = () => finish([]);

export function BrowseDialog() {
  const mode = useBrowse(s => s.mode);
  return (
    <Dialog.Root open={mode !== null} onOpenChange={(o, details) => {
      const closeNaming = useBrowse.getState().closeNaming;
      if (!o && details.reason === 'escape-key' && closeNaming) { details.cancel(); closeNaming(); return; }
      if (!o) finish([]);
    }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/35" />
        <Dialog.Popup initialFocus={() => document.querySelector<HTMLElement>('[data-browse-list]')} className="pop fixed top-1/2 left-1/2 z-50 flex h-[min(560px,calc(100vh-64px))] w-[min(780px,calc(100vw-48px))] max-[559px]:h-[calc(100vh-16px)] max-[559px]:w-[calc(100vw-16px)] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden">
          {mode && <Browser mode={mode} onDone={finish} />}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Browser({ mode, onDone }: { mode: Mode; onDone: (paths: string[]) => void }) {
  const t = TEXT[mode], isFolder = mode !== 'files' && mode !== 'import', several = mode === 'files';
  const [places, setPlaces] = useState<Place[]>([]);
  const [path, setPath] = useState<string>(() => prefs.get(t.last, ''));
  const [typed, setTyped] = useState(path);
  const [list, setList] = useState<Listing | null>(null);
  const [error, setError] = useState('');
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [cursor, setCursor] = useState(0);
  const anchor = useRef(0);
  const rows = useRef<HTMLDivElement>(null);
  const pathBox = useRef<HTMLInputElement>(null);
  const nameBox = useRef<HTMLInputElement>(null);
  // New folder (Add project and Export): the name being typed, or null when the field is closed.
  const [naming, setNaming] = useState<string | null>(null);
  const [nameError, setNameError] = useState('');
  const [making, setMaking] = useState(false);

  useEffect(() => {
    bridge.invoke('browse_places').then(p => {
      // Your folders first, then projects, then drives, whatever order the core lists them in.
      const order = ['home', 'desktop', 'documents', 'downloads', 'pictures', 'project', 'drive'];
      setPlaces([...(p ?? [])].sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind)));
      if (!path && p?.length) setPath((p.find(x => x.kind === 'documents') ?? p[0]).path);
    }).catch(() => {});
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!path) return;
    let live = true;
    bridge.invoke('browse_list', { path, files: !isFolder }).then(l => {
      if (!live) return;
      setList(l); setTyped(l.path); setError(''); setChosen(new Set()); setCursor(0);
      // A long path shows its end, the folder you are in.
      requestAnimationFrame(() => { const box = pathBox.current; if (box) box.scrollLeft = box.scrollWidth; });
      prefs.set(t.last, l.path);
    }).catch(e => { if (live) { setError(String(e instanceof Error ? e.message : e)); setTyped(path); } });
    return () => { live = false; };
  }, [path, mode, t.last]);
  useEffect(() => { setNaming(null); setNameError(''); }, [path]);

  // Makes the folder, lists the parent again and selects the new one, so Add project adds it.
  const makeFolder = async () => {
    if (!list || naming === null || making) return;
    setMaking(true);
    try {
      const made = await bridge.invoke('browse_create_dir', { parent: list.path, name: naming });
      const name = made.split('\\').filter(Boolean).pop() ?? naming.trim();
      const fresh = await bridge.invoke('browse_list', { path: list.path, files: false });
      setList(fresh); setNaming(null); setNameError('');
      const i = fresh.entries.findIndex(e => e.name === name);
      setChosen(new Set(i >= 0 ? [name] : [])); setCursor(Math.max(0, i));
      requestAnimationFrame(() => rows.current?.focus());
    } catch (e) {
      setNameError(String(e instanceof Error ? e.message : e));
      nameBox.current?.focus();
    } finally {
      setMaking(false);
    }
  };
  const closeNaming = () => { setNaming(null); setNameError(''); requestAnimationFrame(() => rows.current?.focus()); };
  const namingOpen = naming !== null;
  useEffect(() => {
    useBrowse.setState({ closeNaming: namingOpen ? closeNaming : null });
    return () => useBrowse.setState({ closeNaming: null });
  }, [namingOpen]); // eslint-disable-line react-hooks/exhaustive-deps

  const entries = list?.entries ?? [];
  const picked = useMemo(() => entries.filter(e => chosen.has(e.name)), [entries, chosen]);
  const go = (p: string) => { setError(''); setPath(p); };
  const enter = (e: BrowseEntry) => { if (list) { if (e.dir) go(join(list.path, e.name)); else onDone([join(list.path, e.name)]); } };

  const select = (i: number, how: { ctrl?: boolean; shift?: boolean } = {}) => {
    setCursor(i);
    const e = entries[i];
    if (!e) return;
    if (isFolder) { setChosen(new Set(e.dir ? [e.name] : [])); return; }
    if (e.dir) { setChosen(new Set()); anchor.current = i; return; }
    if (several && how.shift) {
      const [a, b] = [Math.min(anchor.current, i), Math.max(anchor.current, i)];
      setChosen(new Set(entries.slice(a, b + 1).filter(x => !x.dir).map(x => x.name)));
      return;
    }
    anchor.current = i;
    setChosen(cur => {
      const next = new Set(several && how.ctrl ? cur : []);
      if (how.ctrl && cur.has(e.name)) next.delete(e.name); else next.add(e.name);
      return next;
    });
  };

  useEffect(() => { rows.current?.querySelector(`[data-i="${cursor}"]`)?.scrollIntoView({ block: 'nearest' }); }, [cursor]);

  const onKey = (ev: KeyboardEvent) => {
    const n = entries.length;
    const move = (i: number) => { ev.preventDefault(); if (n) select(Math.max(0, Math.min(n - 1, i)), { shift: ev.shiftKey }); };
    if (ev.key === 'ArrowDown') move(cursor + 1);
    else if (ev.key === 'ArrowUp') move(cursor - 1);
    else if (ev.key === 'Home') move(0);
    else if (ev.key === 'End') move(n - 1);
    else if (ev.key === 'Enter' && entries[cursor]) { ev.preventDefault(); enter(entries[cursor]); }
    else if (ev.key === ' ' && !isFolder && entries[cursor]) { ev.preventDefault(); select(cursor, { ctrl: true }); }
    else if (ev.key === 'Backspace' && list?.parent) { ev.preventDefault(); go(list.parent); }
  };

  // A folder: the selected one, else the folder being shown. Files: the selected ones.
  const folderLabel = list ? (picked[0]?.name ?? list.path.split('\\').filter(Boolean).pop() ?? list.path) : '';
  const result = isFolder
    ? (list ? [picked[0] ? join(list.path, picked[0].name) : list.path] : [])
    : (list ? picked.map(e => join(list.path, e.name)) : []);
  const what = mode === 'folder'
    ? (list ? `Adds “${folderLabel}” as a project` : '')
    : mode === 'context'
      ? (list ? `Attaches “${folderLabel}” as read-only reference context` : '')
    : mode === 'moved' ? (list ? `The project works in “${folderLabel}”` : '')
    : mode === 'export' ? (list ? `Writes the export into “${folderLabel}”` : '')
    : mode === 'import' ? picked[0]?.name ?? 'Select a file Progravity exported'
      : picked.length ? `${picked.length} ${picked.length === 1 ? 'file' : 'files'} selected, ${fileSize(picked.reduce((s, e) => s + (e.size ?? 0), 0))}` : 'Select files; Ctrl or Shift selects several';
  const now = Date.now();

  return (
    <>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-line px-4 pt-3.5 pb-3 max-[559px]:px-3">
        <Dialog.Title className="shrink-0 font-display text-[15px] font-semibold tracking-tight">{t.title}</Dialog.Title>
        <form className="flex min-w-0 flex-1 basis-48 items-center gap-1.5 max-[559px]:order-last max-[559px]:basis-full" onSubmit={e => { e.preventDefault(); if (typed.trim()) go(typed.trim()); }}>
          <button type="button" aria-label="Up one folder" disabled={!list?.parent} onClick={() => list?.parent && go(list.parent)}
            className="flex size-8 shrink-0 items-center justify-center rounded-lg text-text-2 hover:bg-fill hover:text-text disabled:opacity-35"><ArrowUp size={15} /></button>
          <input ref={pathBox} value={typed} onChange={e => setTyped(e.target.value)} aria-label="Folder path" spellCheck={false}
            className="h-8 min-w-0 flex-1 rounded-lg border border-line-2 bg-panel px-2.5 font-mono text-[12.5px] outline-none focus:border-accent" />
        </form>
        {(mode === 'folder' || mode === 'export') && (
          <Button onClick={() => { setNaming(''); setNameError(''); }} disabled={!list || !!error || naming !== null} className="shrink-0 px-2.5">
            <FolderPlus size={15} />New folder
          </Button>
        )}
        <Dialog.Close aria-label="Close" className="ml-auto flex size-8 shrink-0 items-center justify-center rounded-lg text-muted hover:bg-fill hover:text-text"><X size={16} /></Dialog.Close>
      </div>

      {/* Below 560 px (400 % zoom) the places go above the list, in a short strip of their own. */}
      <div className="flex min-h-0 flex-1 max-[559px]:flex-col">
        <nav aria-label="Places" className="quiet-scroll flex w-[200px] shrink-0 flex-col gap-px overflow-y-auto border-r border-line bg-frame/50 p-2 max-[559px]:max-h-24 max-[559px]:w-auto max-[559px]:border-r-0 max-[559px]:border-b">
          {places.map((p, i) => {
            const Icon = PLACE_ICON[p.kind] ?? Folder;
            const here = !!list && list.path.toLowerCase() === p.path.replace(/\\$/, p.kind === 'drive' ? '\\' : '').toLowerCase();
            const first = i > 0 && places[i - 1].kind !== p.kind && (p.kind === 'project' || p.kind === 'drive');
            return (
              <button key={p.path} type="button" onClick={() => go(p.path)} aria-current={here ? 'true' : undefined}
                className={cx('flex h-8 items-center gap-2.5 rounded-lg px-2 text-left text-sm transition-colors', first && 'mt-2',
                  here ? 'bg-nav text-text' : 'text-text-2 hover:bg-fill hover:text-text')}>
                <Icon size={15} className="shrink-0" /><span className="truncate">{p.name}</span>
              </button>
            );
          })}
        </nav>

        <div className="flex min-w-0 flex-1 flex-col">
          <div className="grid grid-cols-[1fr_88px_80px] gap-3 border-b border-line px-4 py-1.5 text-xs text-muted max-[559px]:grid-cols-[1fr_64px]" aria-hidden="true">
            <span>Name</span><span className="text-right max-[559px]:hidden">Changed</span><span className="text-right">Size</span>
          </div>
          {naming !== null && (
            <form className="border-b border-line px-3 py-2" onSubmit={e => { e.preventDefault(); void makeFolder(); }}>
              <div className="flex items-center gap-2">
                <FolderPlus size={15} className="ml-1 shrink-0 text-accent" aria-hidden="true" />
                <input ref={nameBox} autoFocus value={naming} spellCheck={false} placeholder="Name of the new folder" aria-label="Name of the new folder"
                  aria-invalid={!!nameError || undefined} aria-describedby={nameError ? 'browse-name-error' : undefined}
                  onChange={e => { setNaming(e.target.value); setNameError(''); }}
                  className={cx('h-8 min-w-0 flex-1 rounded-lg border bg-panel px-2.5 text-sm outline-none', nameError ? 'border-bad' : 'border-line-2 focus:border-accent')} />
                <Button type="button" onClick={closeNaming}>Cancel</Button>
                <Button type="submit" variant="primary" disabled={!naming.trim() || making}>Create</Button>
              </div>
              {nameError && <p id="browse-name-error" role="alert" className="mt-1.5 ml-7 text-xs text-bad">{nameError}</p>}
            </form>
          )}
          <div ref={rows} role="listbox" tabIndex={0} data-browse-list aria-label={list?.path ?? 'Folder'} aria-multiselectable={several || undefined}
            aria-activedescendant={entries.length ? `browse-${cursor}` : undefined} onKeyDown={onKey}
            className="group quiet-scroll min-h-0 flex-1 overflow-y-auto py-1 outline-none">
            {error ? <p className="px-4 py-6 text-sm text-bad">{error}</p>
              : !list ? <p className="px-4 py-6 text-sm text-muted">Opening</p>
              : !entries.length ? <p className="px-4 py-6 text-sm text-muted">{!isFolder ? 'This folder is empty.' : mode === 'export' ? 'No folders here. Use this one, or go up.' : 'No folders here. Add this one, or go up.'}</p>
              : entries.map((e, i) => {
                const Icon = e.dir ? Folder : isImage(e.name) ? FileImage : File;
                const on = chosen.has(e.name);
                return (
                  <div key={e.name} id={`browse-${i}`} data-i={i} role="option" aria-selected={on}
                    onClick={ev => select(i, { ctrl: ev.ctrlKey, shift: ev.shiftKey })} onDoubleClick={() => enter(e)}
                    className={cx('mx-1.5 grid cursor-default grid-cols-[1fr_88px_80px] items-center gap-3 rounded-md px-2.5 py-[5px] text-sm max-[559px]:grid-cols-[1fr_64px]',
                      on ? 'bg-accent/14 text-text' : 'hover:bg-fill', i === cursor && 'group-focus-visible:ring-1 group-focus-visible:ring-accent group-focus-visible:ring-inset')}>
                    <span className="flex min-w-0 items-center gap-2.5">
                      <Icon size={15} className={cx('shrink-0', e.dir ? 'text-accent' : 'text-muted')} />
                      <span className="truncate">{e.name}</span>
                    </span>
                    {/* On the selected row muted text drops below 4.5:1 in dark mode, so it uses text-2. */}
                    <span className={cx('text-right text-xs tabular-nums max-[559px]:hidden', on ? 'text-text-2' : 'text-muted')}>{e.modified ? age(e.modified, now) : ''}</span>
                    <span className={cx('text-right text-xs tabular-nums', on ? 'text-text-2' : 'text-muted')}>{e.dir || e.size === null ? '' : fileSize(e.size)}</span>
                  </div>
                );
              })}
            {list?.truncated && <p className="px-4 py-2 text-xs text-muted">Only the first 5,000 items are shown. Type a path to go further.</p>}
          </div>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-3 border-t border-line px-4 py-3 max-[559px]:px-3">
        <span className="min-w-0 flex-1 basis-40 truncate text-sm text-text-2">{what}</span>
        <Dialog.Close render={<Button />}>Cancel</Dialog.Close>
        <Button variant="primary" disabled={!result.length || !!error} onClick={() => onDone(result)}>
          {several && picked.length > 1 ? `${t.act} ${picked.length} files` : t.act}
        </Button>
      </div>
    </>
  );
}
