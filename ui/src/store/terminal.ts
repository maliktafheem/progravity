// Integrated ConPTY terminal session management.
import { bridge } from '../tauri';
import { withEarly } from '../terminal';
import { activeWorktreeChat, err, get, set, showNotice } from './state';

const terminalOpenSeq = new Map<string, number>();
export const terminalOpenQueue = new Map<string, Promise<void>>();
/** What sessions printed (and how they ended) while their opening was still under way, by session id: the
 *  shell can be quicker than the core's answer. Kept only until that answer is in. */
export const terminalEarly = new Map<number, { data: string; exit?: { code: number | null } }>();
export const early = (id: number) => { let e = terminalEarly.get(id); if (!e) terminalEarly.set(id, e = { data: '' }); return e; };

export async function openTerminal(project: string, cols: number, rows: number, restart = false, chat?: string) {
  const targetChat = chat ?? null;
  const seq = (terminalOpenSeq.get(project) ?? 0) + 1;
  terminalOpenSeq.set(project, seq);
  // Immediately drop any cached session from a different workspace so keystrokes never target the old worktree.
  const cached = get().terminals[project];
  if (cached && ((cached.chat ?? null) !== targetChat || restart)) {
    set(s => {
      const { [project]: _, ...rest } = s.terminals;
      return { terminals: rest };
    });
  }
  const prev = terminalOpenQueue.get(project);
  const execute = async () => {
    if (prev) await prev.catch(() => {});
    if (terminalOpenSeq.get(project) !== seq) return;
    try {
      const snap = await bridge.invoke('terminal_open', { project, ...(chat ? { chat } : {}), cols, rows, restart });
      if (terminalOpenSeq.get(project) !== seq) return;
      if (get().project !== project || (activeWorktreeChat() ?? null) !== targetChat) return;
      const { data, exit } = terminalEarly.get(snap.id) ?? { data: '' };
      set(s => ({ terminals: { ...s.terminals, [project]: { ...snap, chat: snap.chat ?? targetChat,
        ...(data ? { buffer: withEarly(snap.buffer, data) } : {}), ...(exit ? { running: false, exit_code: exit.code } : {}) } } }));
    } catch (e) {
      if (terminalOpenSeq.get(project) !== seq) return;
      set(s => ({
        terminals: {
          ...s.terminals,
          [project]: { id: 0, project, chat: targetChat, running: false, buffer: '', dropped_bytes: 0, exit_code: null, error: err(e) },
        },
      }));
    }
  };
  const run = execute().finally(() => {
    if (terminalOpenQueue.get(project) === run) terminalOpenQueue.delete(project);
    if (!terminalOpenQueue.size) terminalEarly.clear();
  });
  terminalOpenQueue.set(project, run);
  await run;
}
// Concurrent WebView IPC requests can arrive out of order. Keep each shell's input in key order.
const terminalWrites = new Map<number, Promise<void>>();
export function writeTerminal(project: string, id: number, data: string) {
  const send = async () => {
    try { await bridge.invoke('terminal_write', { project, id, data }); } catch (e) { showNotice(err(e)); }
  };
  const current = terminalWrites.get(id)?.then(send) ?? send();
  terminalWrites.set(id, current);
  return current.finally(() => { if (terminalWrites.get(id) === current) terminalWrites.delete(id); });
}
export async function resizeTerminal(project: string, id: number, cols: number, rows: number) {
  try { await bridge.invoke('terminal_resize', { project, id, cols, rows }); } catch { /* ignore transient resize races */ }
}
export async function clearTerminal(project: string, id: number) {
  try {
    await bridge.invoke('terminal_clear', { project, id });
    set(s => {
      const cur = s.terminals[project];
      if (!cur || cur.id !== id) return {};
      return { terminals: { ...s.terminals, [project]: { ...cur, buffer: '', dropped_bytes: 0 } } };
    });
  } catch (e) { showNotice(err(e)); }
}
/** The core's answer to "is a command running" (from the shell's job), or null when it cannot tell. */
export async function terminalBusy(project: string, id: number): Promise<boolean | null> {
  try { return await bridge.invoke('terminal_busy', { project, id }); } catch { return null; }
}
export async function closeTerminal(project: string, id: number) {
  // A failed close keeps the session shown, and a late close never removes a newer session.
  try { await bridge.invoke('terminal_close', { project, id }); } catch (e) { showNotice(err(e)); return; }
  set(s => {
    if (s.terminals[project]?.id !== id) return {};
    const { [project]: _, ...rest } = s.terminals;
    return { terminals: rest };
  });
}
