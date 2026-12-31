// Settings -> Storage (flow feature 15): the bin (Bin.tsx), export and import (Portable.tsx), how much room each
// part of the data folder takes, and clean-up that only removes what nothing can use. Chats in the list, the
// Google sign-in and worktrees are never removed from here.
import { useEffect, useState } from 'react';
import { FolderOpen, RefreshCw } from 'lucide-react';
import { fileSize, findChat, storageRows } from './logic';
import { cleanStorage, clearUndoHistory, loadStorage, openDataFolder, useApp } from './store';
import { DeletedChats } from './Bin';
import { ExportImport } from './Portable';
import { Group, Row } from './settingsUi';
import { Button, IconButton } from './ui';

export function StorageSettings() {
  const report = useApp(s => s.storage), projects = useApp(s => s.projects);
  const titleOf = (id: string) => findChat(useApp.getState(), id)?.title;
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
        title="Space on this computer"
        note={<>{report ? `${fileSize(report.total)}${report.partial ? ' or more' : ''}` : 'All of it'} in <span className="font-mono text-[12.5px]">%USERPROFILE%\.progravity</span>. Your project folders are not counted. Uninstalling with “Delete the application data” ticked removes this folder and leaves your projects alone.</>}
        action={<span className="flex items-center gap-1">
          <IconButton label="Measure again" disabled={busy} onClick={() => void run(loadStorage)}><RefreshCw size={14} aria-hidden="true" /></IconButton>
          <Button className="btn-sm" onClick={() => void openDataFolder()}><FolderOpen size={13} aria-hidden="true" />Open the folder</Button>
        </span>}
      >
        {!report && <p className="px-4 py-3.5 text-sm text-muted">Measuring</p>}
        {report && storageRows(report).map(p => (
          <div key={p.id} data-storage-part={p.id} className="flex items-baseline gap-6 px-4 py-2.5 text-sm">
            <div className="min-w-0 flex-1"><p>{p.label}</p><p className="text-muted">{p.text}</p></div>
            <span className="shrink-0 tabular-nums text-text-2">{fileSize(p.bytes)}</span>
          </div>
        ))}
      </Group>
      {!!report?.folders?.length && (
        <Group title="Copies and worktrees" note="Folders that chats work in beside your project. Remove one from its chat.">
          {report.folders.map(f => (
            <div key={f.path} data-managed-folder className="flex items-baseline gap-6 px-4 py-2.5 text-sm">
              <div className="min-w-0 flex-1">
                <p className="truncate">{f.kind === 'copies' ? 'Copy' : 'Worktree'} of {projects.find(p => p.id === f.project)?.name ?? 'a removed project'}{f.chat ? (titleOf(f.chat) ? `, for “${titleOf(f.chat)}”` : '') : ', from a deleted chat'}</p>
                <p className="break-all font-mono text-[12.5px] text-muted">{f.path}</p>
              </div>
              <span className="shrink-0 text-muted">{f.changed == null ? '' : f.changed ? 'has changes' : 'no changes'}</span>
              <span className="shrink-0 tabular-nums text-text-2">{fileSize(f.bytes)}</span>
            </div>
          ))}
        </Group>
      )}
      <Group title="Free up space">
        <Row label="Remove leftovers"
          text={`What chats and projects that are gone for good left behind. Nothing you can still open is removed.${report && report.leftovers > 0 ? ` Results of removed projects take ${fileSize(report.leftovers)}.` : ''}`}>
          <Button disabled={busy} onClick={() => void run(cleanStorage)}>Remove leftovers</Button>
        </Row>
        <Row label="Clear undo history"
          text={confirmUndo ? 'You can then no longer undo what earlier replies changed. Files an undo removed stay until their 30 days are up.' : `Undo stops working for every earlier reply.${undo ? ` It takes ${fileSize(undo)} now.` : ''}`}>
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
