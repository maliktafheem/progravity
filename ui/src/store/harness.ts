// Harness² run orchestration, result viewing, and attempt decisions.
import { bridge, type HarnessRun } from '../tauri';
import { PLAIN } from '../logic';
import { harnessTask } from '../harness';
import { err, get, panelShown, set, showNotice, whole } from './state';
import { saveCore } from './settings';
import { loadGit } from './git';


// Harness² runs (H4): start one from a chat's task, follow it in the panel, review its result.

/** A run the core reports: replace it in the list (newest first), and in an open result. */
export function applyHarnessRun(run: HarnessRun) {
  set(s => {
    if (run.project !== s.project) return {};
    const rest = s.harnessRuns.filter(r => r.id !== run.id);
    const harnessRuns = [run, ...rest].sort((a, b) => b.created_at - a.created_at);
    const panelHarness = s.panelHarness?.run === run.id && s.panelHarness.result
      ? { ...s.panelHarness, result: { ...s.panelHarness.result, run } } : s.panelHarness;
    return { harnessRuns, panelHarness };
  });
}

let harnessRead = 0;
export async function loadHarnessRuns(project = get().project) {
  if (!project || project === PLAIN) return;
  const read = ++harnessRead;
  try {
    const runs = await bridge.invoke('harness_run_list', { project });
    if (read === harnessRead && get().project === project) set({ harnessRuns: [...runs].sort((a, b) => b.created_at - a.created_at) });
  } catch (e) {
    if (read === harnessRead && get().project === project) showNotice(err(e));
  }
}

/** Opens the start confirmation with the chat's last message of yours as the task. */
export async function openHarnessStart(chatId = get().chat, project = get().project) {
  if (!project || project === PLAIN) return;
  let task = '';
  if (chatId) {
    const messages = chatId === get().chat ? get().messages : (await bridge.invoke('chat_get', { id: chatId }).catch(() => null))?.messages ?? [];
    task = harnessTask(messages);
  }
  set({ harnessDialog: { project, chat: chatId, task: task || whole(get().draft.trim()) }, palette: false });
}
export function closeHarnessStart() { set({ harnessDialog: null }); }

/** Starts a run; returns why it could not start. */
export async function startHarnessRun(task: string): Promise<string | null> {
  const d = get().harnessDialog;
  if (!d) return null;
  try {
    const run = await bridge.invoke('harness_run_start', { project: d.project, chat: d.chat, task });
    set({ harnessDialog: null });
    applyHarnessRun(run);
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function controlHarnessRun(run: string, action: 'pause' | 'resume' | 'stop') {
  try {
    applyHarnessRun(await bridge.invoke(`harness_run_${action}`, { run }));
  } catch (e) {
    showNotice(err(e));
  }
}

/** Shows a finished run's result in the widened panel (null closes it); the same run is read again in place. */
export async function openHarnessResult(run: string | null) {
  if (!run) { set({ panelHarness: null }); return; }
  if (get().panelHarness?.run !== run) {
    set({ panelHarness: { run, result: null, error: '' }, panelDiff: null, panelFile: null, panelAgent: null, panelCommand: null, panelCheck: null, ...panelShown() });
  }
  try {
    const result = await bridge.invoke('harness_run_result', { run });
    if (get().panelHarness?.run === run) set({ panelHarness: { run, result, error: '' } });
  } catch (e) {
    if (get().panelHarness?.run === run) set({ panelHarness: { run, result: null, error: err(e) } });
  }
}

/** The owner's decisions on a finished run. Each returns why it failed, or null. */
export async function decideHarnessAttempt(run: string, apply: boolean): Promise<string | null> {
  try {
    if (apply) {
      const files = await bridge.invoke('harness_apply_attempt', { run });
      showNotice(`Applied the attempt to ${files.length} ${files.length === 1 ? 'file' : 'files'}.`, true);
      void loadGit();
    } else {
      await bridge.invoke('harness_discard_attempt', { run });
    }
    await openHarnessResult(run);
    return null;
  } catch (e) {
    return err(e);
  }
}

export async function adoptHarnessFile(run: string, path: string): Promise<string | null> {
  try {
    applyHarnessRun(await bridge.invoke('harness_adopt_file', { run, path }));
    await openHarnessResult(run);
    return null;
  } catch (e) {
    return err(e);
  }
}

export const setHarnessLimits = (window: number, weekly: number) => saveCore({ harnessWindow: window, harnessWeekly: weekly });
export const setHarnessModel = (model: string, level: string) => saveCore({ harnessModel: model, harnessLevel: level });
