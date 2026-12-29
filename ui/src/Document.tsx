// A project file in the panel as what it is: a picture, a PDF's pages, a table, formatted text, or a file
// that only its own program shows (files/show.rs). Read only.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ExternalLink, FolderOpen } from 'lucide-react';
import type { FileShown, SheetShown } from './tauri';
import { fileName, columnName } from './logic';
import { openOutside, readPicture } from './store';
import { Button, cx, onTabKeys } from './ui';
import { DocumentIcon } from './Looks';
import { Blocks } from './Thread';

/** A picture's address while it shows: undefined while it loads, null when it cannot be read. */
function usePicture(path: string, page?: number, when = true) {
  const [url, setUrl] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    if (!when) { setUrl(undefined); return; }
    let live = true, made = '';
    readPicture(path, page).then(blob => { if (live) setUrl(made = URL.createObjectURL(blob)); }).catch(() => { if (live) setUrl(null); });
    return () => { live = false; if (made) URL.revokeObjectURL(made); };
  }, [path, page, when]);
  return url;
}

function Picture({ path }: { path: string }) {
  const url = usePicture(path);
  if (url === null) return <Note>Progravity could not read this picture.</Note>;
  if (!url) return <p className="px-4 py-3 text-sm text-muted">Reading</p>;
  return <div className="p-4"><img src={url} alt={fileName(path)} className="mx-auto block max-w-full rounded-md border border-line bg-white" /></div>;
}

/** One page of a PDF, read when it comes near the part on screen and released once scrolled far away. */
function Page({ path, page, of }: { path: string; page: number; of: number }) {
  const box = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(page < 2);
  useEffect(() => {
    const el = box.current;
    if (!el || typeof IntersectionObserver === 'undefined') return;
    const seen = new IntersectionObserver(all => { setNear(all.some(e => e.isIntersecting)); }, { rootMargin: '1200px' });
    seen.observe(el);
    return () => seen.disconnect();
  }, []);
  const url = usePicture(path, page, near);
  const label = `Page ${page + 1} of ${of}`;
  return (
    <div ref={box} className="flex flex-col gap-1">
      {url ? <img src={url} alt={label} className="block w-full rounded-md border border-line bg-white" />
        : <div className="flex aspect-[1/1.414] w-full items-center justify-center rounded-md border border-line bg-raised text-xs text-muted">{url === null ? 'This page could not be read.' : ''}</div>}
      <p className="text-center text-xs text-muted tabular-nums">{label}</p>
    </div>
  );
}

const FEW = 200;
const IS_NUMBER = /^[-−]?[^\dA-Za-z=]{0,3}\d[\d.,\s]*[^\dA-Za-z]{0,3}$/;

function Table({ sheet }: { sheet: SheetShown }) {
  const [shown, setShown] = useState(FEW);
  const rows = sheet.rows.slice(0, shown);
  const columns = sheet.rows.reduce((max, r) => Math.max(max, r.length), 1);
  const cell = 'border-r border-b border-line px-2 py-1 align-top';
  const edge = 'bg-raised text-center text-xs font-normal text-muted select-none';
  if (!sheet.rows.length) return <Note>This sheet is empty.</Note>;
  return (
    <>
      <table className="w-max min-w-full border-separate border-spacing-0 text-sm">
        <thead>
          <tr>
            <th className={cx(cell, edge, 'sticky top-0 left-0 z-20')}><span className="sr-only">Row</span></th>
            {Array.from({ length: columns }, (_, i) => <th key={i} scope="col" className={cx(cell, edge, 'sticky top-0 z-10')}>{columnName(i)}</th>)}
          </tr>
        </thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={i}>
              <th scope="row" className={cx(cell, edge, 'sticky left-0 z-10 tabular-nums')}>{i + 1}</th>
              {Array.from({ length: columns }, (_, j) => (
                <td key={j} className={cx(cell, 'max-w-[320px] break-words whitespace-pre-wrap text-text', IS_NUMBER.test(r[j] ?? '') && 'text-right tabular-nums')}>{r[j] ?? ''}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {shown < sheet.rows.length && <div className="sticky left-0 px-3 py-2"><Button className="h-7" onClick={() => setShown(n => n + FEW)}>Show {Math.min(FEW, sheet.rows.length - shown)} more rows</Button></div>}
    </>
  );
}

function sheetNote(s: SheetShown): string {
  return [
    s.more && 'Only the first rows and columns are shown.',
    s.formulas && 'Cells that start with = are worked out when Excel opens the file.',
    s.drawings && 'This sheet also has charts or pictures, which show in its own program.',
  ].filter(Boolean).join(' ');
}

function Tables({ sheets }: { sheets: SheetShown[] }) {
  const [at, setAt] = useState(0);
  const sheet = sheets[at] ?? sheets[0];
  const note = sheetNote(sheet);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div tabIndex={0} role="region" aria-label={sheet.name || 'Table'} className="min-h-0 flex-1 overflow-auto"><Table key={at} sheet={sheet} /></div>
      {note && <p className="border-t border-line px-3 py-1.5 text-xs text-muted">{note}</p>}
      {sheets.length > 1 && (
        <div role="tablist" aria-label="Sheets" onKeyDown={e => onTabKeys(e, at, sheets.length, setAt)} className="flex shrink-0 gap-1 overflow-x-auto border-t border-line px-2 py-1.5">
          {sheets.map((s, i) => (
            <button key={i} type="button" role="tab" aria-selected={i === at} tabIndex={i === at ? 0 : -1} onClick={() => setAt(i)}
              className={cx('h-7 shrink-0 rounded-md px-2.5 text-xs whitespace-nowrap', i === at ? 'bg-fill font-medium text-text' : 'text-muted hover:bg-fill hover:text-text')}>{s.name}</button>
          ))}
        </div>
      )}
    </div>
  );
}

function Note({ children }: { children: ReactNode }) {
  return <p className="px-4 py-3 text-sm text-muted">{children}</p>;
}

/** The two ways out of the app, for a file that Progravity has no view of. */
function Outside({ path, f }: { path: string; f: FileShown }) {
  return (
    <div className="flex flex-col items-center gap-3 px-6 py-14 text-center">
      <DocumentIcon path={path} size={28} className="text-muted" />
      <p className="max-w-[300px] text-sm text-muted">{f.note}</p>
      <div className="flex flex-wrap justify-center gap-2">
        {f.opens && <Button variant="primary" onClick={() => void openOutside(path)}><ExternalLink size={13} />Open in its own program</Button>}
        <Button onClick={() => void openOutside(path, true)}><FolderOpen size={13} />Show in its folder</Button>
      </div>
    </div>
  );
}

/** What the file is, or null when it is shown as plain text. */
export function documentView(path: string, f: FileShown): ReactNode {
  switch (f.kind) {
    case 'image': return <Picture key={path} path={path} />;
    case 'pdf': return (
      <div className="flex flex-col gap-4 p-4">
        {Array.from({ length: f.pages ?? 0 }, (_, i) => <Page key={`${path}:${i}`} path={path} page={i} of={f.pages!} />)}
        {f.note && <p className="text-xs text-muted">{f.note}</p>}
      </div>
    );
    case 'table': return <Tables key={path} sheets={f.sheets ?? []} />;
    case 'rich': return (
      <div className="px-5 py-4">
        <Blocks blocks={f.blocks ?? []} />
        {(f.note || f.truncated) && <p className="mt-4 text-xs text-muted">{f.note ?? 'Only the first 256 KB is shown.'}</p>}
      </div>
    );
    case 'other': return <Outside path={path} f={f} />;
    default: return null;
  }
}
