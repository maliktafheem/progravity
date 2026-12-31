// Settings, storage, app updates, Google accounts, relay setup, and quit/restart actions.
import { bridge, type Accounts, type CoreSettings, type Theme, type UpdateStatus } from '../tauri';
import { fileSize } from '../logic';
import { err, get, prefs, set, showNotice, type NewChatMode } from './state';

// ---------- settings ----------
export function setTheme(theme: Theme) { prefs.set('progravity.theme', theme); set({ theme }); }
export function setEnterSends(on: boolean) { prefs.set('progravity.enterSends', on); set({ enterSends: on }); }
export function setNewChatMode(m: NewChatMode) { prefs.set('progravity.newChatMode', m); set({ newChatMode: m }); }
export async function loadCoreSettings() {
  set({ coreError: '' });
  try {
    const core = await bridge.invoke('settings_get');
    set(s => ({ core, coreError: '', firstRun: s.firstRun || (s.core == null && (!core.settings.privacyAccepted || core.settings.connectionChosen === false)) }));
  } catch (e) {
    set({ coreError: err(e) || 'Could not load Progravity settings.' });
  }
}
let settingsSave: Promise<unknown> = Promise.resolve();
/** Saves a change to the settings, one save after the other: each holds every change made so far, so two
 *  quick switches both count. A switch moves at once and goes back when it could not be saved; with
 *  `late` the change shows only once it is saved. The error, if any. */
async function writeSettings(patch: Partial<CoreSettings>, late = false): Promise<string | null> {
  const before = get().core?.settings;
  if (!before) return null;
  const put = (change: Partial<CoreSettings>) => set(s => ({ core: s.core && { ...s.core, settings: { ...s.core.settings, ...change } } }));
  if (!late) put(patch);
  const save = settingsSave.then(() => bridge.invoke('settings_set', { settings: { ...get().core!.settings, ...patch } }));
  settingsSave = save.catch(() => {});
  try {
    await save;
    if (late) put(patch);
    return null;
  } catch (e) {
    // Not what was changed again meanwhile.
    const now = get().core?.settings;
    const back = (Object.keys(patch) as (keyof CoreSettings)[]).filter(k => !late && now?.[k] === patch[k]);
    put(Object.fromEntries(back.map(k => [k, before[k]])));
    return err(e);
  }
}
export async function setHardwareAcceleration(on: boolean) { set({ restartNote: await writeSettings({ hardwareAcceleration: on }) ?? '' }); }
export async function setSubagents(n: number) { set({ subagentNote: await writeSettings({ subagents: n }) ?? '' }); }
export async function saveCore(patch: Partial<CoreSettings>) {
  const failed = await writeSettings(patch);
  if (failed) showNotice(failed);
}
export const setAutoSwitchAccount = (on: boolean) => saveCore({ autoSwitchAccount: on });
export type NotificationChoices = NonNullable<CoreSettings['notifications']>;
export const NOTIFY_DEFAULT: NotificationChoices = { replies: 'background', approvals: true, questions: true };
export const setNotifications = (change: Partial<NotificationChoices>) =>
  saveCore({ notifications: { ...(get().core?.settings.notifications ?? NOTIFY_DEFAULT), ...change } });
export const setKeepAwake = (on: boolean) => saveCore({ keepAwake: on });
export const setAwakeAfter = (minutes: number | null) => saveCore({ awakeAfter: minutes });
export const setCompactAt = (n: number | null) => saveCore({ compactAt: n });
export const setCompactSnapshot = (on: boolean) => saveCore({ compactSnapshot: on });
export const setNotebooks = (on: boolean) => saveCore({ notebooks: on });
export const setWakeChats = (on: boolean) => saveCore({ wakeChats: on });
export const setGoOnAfterLimit = (on: boolean) => saveCore({ goOnAfterLimit: on });
export const setAwayAnswers = (on: boolean) => saveCore({ awayAnswers: on });
export const setOwnCopies = (on: boolean) => saveCore({ ownCopies: on });
export const setLookInChats = (on: boolean) => saveCore({ lookInChats: on });
export const setSuggestNotes = (on: boolean) => saveCore({ suggestNotes: on });
export const setUpdateCheck = (on: boolean) => saveCore({ updateCheck: on });
export const setCloseToTray = (on: boolean) => saveCore({ closeToTray: on });
export const acceptPrivacy = () => writeSettings({ privacyAccepted: true }, true);
/** First run, step 2 done: a stable address set up, or the quick tunnel chosen for now (Skip). */
export const markConnectionChosen = () => writeSettings({ connectionChosen: true }, true);
export async function openDataFolder() {
  try { await bridge.invoke('data_folder_open', {}); } catch (e) { showNotice(err(e)); }
}

// ---------- Settings -> Storage (storage.rs) ----------
export async function loadStorage() {
  try { set({ storage: await bridge.invoke('storage_report', {}) }); } catch (e) { showNotice(err(e)); }
}
/** Remove leftovers: what nothing can use any more. Says how much it freed. */
export async function cleanStorage() {
  try {
    const freed = await bridge.invoke('storage_clean', {});
    showNotice(freed > 0 ? `Freed ${fileSize(freed)}.` : 'There was nothing left over to remove.', true);
  } catch (e) { showNotice(err(e)); }
  await loadStorage();
}
/** Clear undo history: earlier file edits can no longer be undone. Waits for running replies (the core says so). */
export async function clearUndoHistory() {
  try {
    const n = await bridge.invoke('checkpoints_clear', {});
    showNotice(n ? `Cleared the undo history of ${n} ${n === 1 ? 'reply' : 'replies'}.` : 'The undo history was already empty.', true);
  } catch (e) { showNotice(err(e)); }
  await loadStorage();
}

// ---------- App updates (update.rs) ----------
const UPDATE_FAILED: Record<string, string> = {
  check_timeout: 'GitHub took too long to respond. Wait a moment and try again. You can keep using Progravity.',
  download_timeout: 'The installer download timed out. Try again when the connection is stable.',
  offline: 'Could not reach the update server. Check the connection and try again.',
  signature: 'The update failed its signature check, so it was not installed.',
  busy: 'Wait until Gemini, commands and queued messages have finished, then update.',
  installer: 'Windows could not start the installer. Try again.',
  save: 'Progravity could not save your chats, so it did not update. Try again.',
  restart: 'Progravity could not prepare the restart. Try again.',
  no_update: 'Check for updates again first.',
  not_found: 'GitHub did not return the release information. Try again later.',
};
export const updateFailure = (reason: string) => UPDATE_FAILED[reason] ?? 'Something went wrong. Try again later.';
export function applyUpdate(update: UpdateStatus) {
  set({ update });
  if (update.state !== 'available') return;
  // Kept until that version runs, so its notes can be shown after the restart.
  prefs.set('progravity.pendingNotes', { version: update.version, notes: update.notes ?? '' });
  // Said once for each version. The button in the title bar stays. A problem on screen is not covered.
  if (prefs.get('progravity.toldUpdate', '') === update.version || (get().notice && !get().noticeOk)) return;
  prefs.set('progravity.toldUpdate', update.version);
  showNotice(`Progravity ${update.version} is out. Press Update at the top to install it.`, true);
}
/** After an update: show its notes once, and keep them in About until the next one. */
export async function noteUpdated() {
  const version = await bridge.version().catch(() => '');
  const pending = prefs.get<{ version: string; notes: string } | null>('progravity.pendingNotes', null);
  if (!version) return;
  if (pending?.version !== version) {
    // Another version runs now (installed by hand): the kept notes are not its own.
    if (get().whatsNew && get().whatsNew?.version !== version) { prefs.set('progravity.whatsNew', null); set({ whatsNew: null }); }
    return;
  }
  prefs.set('progravity.pendingNotes', null);
  prefs.set('progravity.whatsNew', pending);
  set({ whatsNew: pending });
  showNotice(`Progravity updated to ${version}.${pending.notes ? " What's new is in Settings, About." : ''}`, true);
}
export async function checkUpdate() {
  set({ updateNote: '' });
  try { applyUpdate(await bridge.invoke('update_check')); } catch (e) {
    // "busy": a check or download already runs, and its status arrives as an event.
    if (String(e) !== 'busy') set({ updateNote: updateFailure(String(e)) });
  }
}
export async function installUpdate() {
  set({ updateNote: '' });
  try { await bridge.invoke('update_install'); } catch (e) { set({ updateNote: updateFailure(String(e)) }); }
}
export const stopSnapshot = (turn: number) => void bridge.invoke('chat_stop', { turn }).catch(e => showNotice(err(e)));

// ---------- Google accounts ----------
export async function loadAccounts() {
  const accounts = await bridge.invoke('accounts_get').catch(() => null);
  if (accounts) applyAccounts(accounts);
}
export function applyAccounts(accounts: Accounts) {
  const before = get().accounts?.activeId;
  // Another account: its own usage and model list, read again once it is connected.
  const changed = before != null && before !== accounts.activeId;
  const active = accounts.accounts.find(a => a.id === accounts.activeId);
  set({ accounts, ...(changed ? { usage: active?.usage ?? null, modes: null, modesFailed: false } : {}) });
}
async function changeAccount(busy: string, call: () => Promise<Accounts>) {
  if (get().accountBusy) return;
  set({ accountBusy: busy, accountNote: '' });
  try { applyAccounts(await call()); } catch (e) { set({ accountNote: err(e) }); } finally { set({ accountBusy: '' }); }
}
export const addAccount = () => changeAccount('add', () => bridge.invoke('account_add'));
export const switchAccount = (id: string) => changeAccount(id, () => bridge.invoke('account_switch', { id }));
export const removeAccount = (id: string) => changeAccount(id, () => bridge.invoke('account_remove', { id }));
/** The answer to "continue on another account?" at a usage limit. */
export function answerLimit(accept: boolean) {
  const offer = get().live?.offer;
  if (!offer || offer.answered) return;
  set(s => ({ live: s.live && { ...s.live, offer: { ...offer, answered: accept ? 'continue' : 'stop' } } }));
  bridge.invoke('account_limit_reply', { turn: offer.turn, accept }).catch(e => showNotice(err(e)));
}

/** Quit anyway, or keep running. The question stays while the app closes. */
export async function answerQuit(quit: boolean, leaveRunning = false) {
  if (!quit) set({ quitAsked: null });
  try { await bridge.invoke('quit_answer', { quit, leaveRunning }); } catch (e) { set({ quitAsked: null }); showNotice(err(e)); }
}
export async function restartApp() {
  set({ restartNote: '' });
  await bridge.invoke('app_restart').catch(e => set({ restartNote: err(e) }));
}

export const SETTING_UP = 'Setting up the relay on your Cloudflare account';
export const setupRelay = (token: string) => setUpRelay(SETTING_UP, () => bridge.invoke('relay_setup', { token }));
/** The same with a sign-in in the user's browser. Nothing of it is kept. */
export const signInCloudflare = () => setUpRelay('Allow Progravity on the Cloudflare page that opened in your browser.', () => {
  set({ relaySigning: true });
  return bridge.invoke('relay_sign_in', {});
});
export const cancelCloudflare = () => void bridge.invoke('relay_sign_in_cancel', {}).catch(() => {});

/** Progress and the result live here, so they survive leaving the Settings section while it runs. */
async function setUpRelay(status: string, setUp: () => Promise<void>): Promise<void> {
  if (get().relayBusy) return;
  set({ relayBusy: true, relayStatus: status });
  try {
    await setUp();
    set({ relayStatus: 'Cloudflare is ready. Progravity will connect your subagents in the background after sign-in.' });
    if (get().core?.settings.connectionChosen === false) await markConnectionChosen().then(e => { if (e) set({ relayStatus: e }); });
    else {
      // Set up later, from Settings: restart, so Gemini is linked at the new address on a clean start
      // and nothing is sent before.
      prefs.set('progravity.relinking', true);
      set({ relayStatus: 'Restarting Progravity to link Gemini at the stable address.' });
      await bridge.invoke('app_restart').catch(e => {
        prefs.set('progravity.relinking', false);
        set({ relayStatus: `${err(e)} Restart Progravity yourself to link Gemini at the stable address.` });
      });
    }
  } catch (e) {
    set({ relayStatus: err(e) });
  } finally {
    set({ relayBusy: false, relaySigning: false });
  }
}

/** This computer takes the Google account's tools back from Progravity on another one. */
export async function linkAgain() {
  try { await bridge.invoke('relay_link_again', {}); set({ relayStatus: 'Progravity links itself to Gemini again. That takes about a minute.' }); }
  catch (e) { set({ relayStatus: err(e) }); }
}

/** Drops the kept Cloudflare token; the next relay update then needs Set up again. */
export async function forgetRelayToken() {
  try { await bridge.invoke('relay_forget_token', {}); set({ relayStatus: 'Progravity no longer keeps a Cloudflare token. Delete it in Cloudflare too if you no longer need it.' }); }
  catch (e) { set({ relayStatus: err(e) }); }
}
