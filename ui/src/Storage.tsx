// Settings -> Storage (flow feature 15): the bin (Bin.tsx), export and import (Portable.tsx), how much room each
// part of the data folder takes, and clean-up that only removes what nothing can use. Chats in the list, the
// Google sign-in and worktrees are never removed from here.
import { useEffect, useState } from 'react';
import { FolderOpen, RefreshCw } from 'lucide-react';
import { fileSize, storageRows } from './logic';
import { cleanStorage, clearUndoHistory, loadStorage, openDataFolder, useApp } from './store';
import { DeletedChats } from './Bin';
import { ExportImport } from './Portable';
import { Group, Row } from './Settings';
import { Button } from './ui';

export function StorageSettings() {
  const report = useApp(s => s.storage);
  const [busy, setBusy] = useState(false);
  const [confirmUndo, setConfirmUndo] = useState(false);
  useEffect(() => { void loadStorage(); }, []);
  const run = async (f: () => Promise<void>) => { setBusy(true); try { await f(); } finally { setBusy(false); } };
  const undo = report?.parts.find(p => p.id === 'undo')?.bytes ?? 0;
  return (
    <>
      <DeletedChats />
      <ExportImport />
      <Group
        title={report ? `${fileSize(report.total)}${report.partial ? ' or more' : ''} in the app data folder` : 'The app data folder'}
        note={<>Everything lives in <span className="font-mono">%USERPROFILE%\.progravity</span>. Your project folders are not counted.</>}
      >
        {!report && <p className="px-4 py-3.5 text-sm text-muted">Measuring…</p>}
        {report && storageRows(report).map(p => (
          <div key={p.id} data-storage-part={p.id} className="px-4 py-3">
            <div className="flex items-baseline gap-3">
              <span className="min-w-0 flex-1 truncate text-sm font-medium text-text">{p.label}</span>
              <span className="shrink-0 text-sm tabular-nums text-text-2">{fileSize(p.bytes)}</span>
            </div>
            <div data-meter className="mt-1.5 h-1 overflow-hidden rounded-full bg-fill" aria-hidden="true">
              <div data-meter-fill className="h-full rounded-full bg-accent/60" style={{ width: `${Math.max(p.share, 1)}%` }} />
            </div>
            <p className="mt-1.5 text-xs leading-relaxed text-muted">{p.text}</p>
          </div>
        ))}
        <div className="flex flex-wrap items-center justify-end gap-2 px-4 py-2.5">
          <Button variant="ghost" className="h-7 px-2.5 text-xs" disabled={busy} onClick={() => void run(loadStorage)}><RefreshCw size={12} aria-hidden="true" />Measure again</Button>
          <Button variant="ghost" className="h-7 px-2.5 text-xs" onClick={() => void openDataFolder()}><FolderOpen size={12} aria-hidden="true" />Open folder</Button>
        </div>
      </Group>
      <Group title="Free up space">
        <Row label="Remove leftovers"
          text={<>Previews, undo history and recall notes of chats that are gone for good, files an undo removed more than 30 days ago, and check results of removed projects. Nothing you can still open is removed.{report && report.leftovers > 0 ? <> Check results of removed projects take {fileSize(report.leftovers)} now.</> : null}</>}>
          <Button disabled={busy} onClick={() => void run(cleanStorage)}>Remove leftovers</Button>
        </Row>
        <Row label="Clear undo history"
          text={confirmUndo ? 'Earlier file edits can no longer be undone. Files an undo removed stay until their 30 days are up.' : `Undo file edits stops working for every earlier reply.${undo ? ` The undo history takes ${fileSize(undo)}.` : ''}`}>
          {confirmUndo ? (
            <div className="flex gap-2">
              <Button variant="ghost" onClick={() => setConfirmUndo(false)}>Cancel</Button>
              <Button className="text-bad" autoFocus disabled={busy} onClick={() => void run(async () => { setConfirmUndo(false); await clearUndoHistory(); })}>Clear undo history</Button>
            </div>
          ) : <Button disabled={busy} onClick={() => setConfirmUndo(true)}>Clear…</Button>}
        </Row>
      </Group>
    </>
  );
}
