// Subagent lifecycle, chat commands, background wakes, and copy-back actions.
import { bridge, type AgentInfo, type Wakes } from '../tauri';
import { err, get, panelShown, set, showNotice, type Live } from './state';

// ---------- subagents ----------
// started 0: the panel opened mid-run and does not know when the subagent began, so no clock is shown.
export const freshLive = (): Live => ({ blocks: [], status: '', tools: [], segments: null, started: 0, heard: 0 });
export const agentTurn = (chat: string) => get().agentChat?.id === chat;

export async function loadAgents(chat: string) {
  try {
    const agents = await bridge.invoke('agents_list', { chat });
    if (get().chat === chat) set({ agents });
  } catch { /* no subagents in this build */ }
}

export async function loadAgentChat(id: string) {
  try {
    const c = await bridge.invoke('chat_get', { id });
    if (get().agentChat?.id === id) set({ agentChat: { id, messages: c.messages, live: null } });
  } catch (e) { showNotice(err(e)); }
}

// ---------- commands ----------
let commandsRead = 0;
/** Reads the open chat's commands; only the newest read is shown. */
export async function loadCommands(chat: string) {
  const read = ++commandsRead;
  const commands = await bridge.invoke('command_list', { chat }).catch(() => null);
  if (commands && read === commandsRead && get().chat === chat) set({ commands });
}

let outputRead = 0;
export async function loadCommandOutput(chat: string, id: number) {
  const read = ++outputRead;
  try {
    const output = await bridge.invoke('command_output', { chat, id });
    if (read === outputRead && get().chat === chat && get().panelCommand?.id === id) set({ panelCommand: { id, output } });
  } catch (e) {
    // The command left the list (only the newest finished ones are kept).
    if (read === outputRead && get().panelCommand?.id === id) { set({ panelCommand: null }); showNotice(err(e)); }
  }
}

/** Shows one command and its output in the widened panel (null closes it). */
export async function openCommand(id: number | null) {
  const chat = get().chat;
  if (id == null || !chat) { set({ panelCommand: null }); return; }
  set({ panelAgent: null, agentChat: null, panelDiff: null, panelFile: null, panelCheck: null, panelCommand: { id, output: null }, panelHarness: null, ...panelShown() });
  await loadCommandOutput(chat, id);
}

export async function stopCommand(id: number) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('command_stop', { chat, id }); } catch (e) { showNotice(err(e)); }
  void loadCommands(chat);
}

export function applyWakes(w: Wakes) {
  const { [w.chat]: _, ...rest } = get().wakes;
  set({ wakes: w.pending || w.held ? { ...rest, [w.chat]: w } : rest });
}

export async function endWatch(id: number) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('command_watch_end', { chat, id }); } catch (e) { showNotice(err(e)); }
  void loadCommands(chat);
}

/** Continue on a background result that waits. */
export async function letGeminiGoOn(chat: string) {
  try { await bridge.invoke('chat_wake_go', { chat }); } catch (e) { showNotice(err(e)); }
}

/** Show one subagent in the widened panel (null closes it). Its reply streams there while it runs. */
export async function openAgent(handle: string | null) {
  const a = handle ? get().agents.find(x => x.handle === handle) : null;
  set({ panelDiff: null, panelFile: null, panelCommand: null, panelCheck: null, panelHarness: null, panelAgent: handle, agentChat: a?.chat ? { id: a.chat, messages: [], live: null } : null, ...(handle && panelShown()) });
  if (a) lookedAt(a);
  if (a?.chat) {
    await followAgent(a);
  }
}

export async function followAgent(a: AgentInfo) {
  await loadAgentChat(a.chat!);
  // Still working: show it live from now on (its finished steps are already saved in its chat).
  if (['running', 'stopping'].includes(a.status) && get().agentChat?.id === a.chat) set(s => ({ agentChat: { ...s.agentChat!, live: s.agentChat!.live ?? freshLive() } }));
}

/** Its answer has been opened, so the panel lists it under Done. */
export function lookedAt(a: AgentInfo) {
  const chat = get().chat;
  if (chat && a.status === 'done' && !a.looked) void bridge.invoke('agents_looked', { chat, handle: a.handle }).catch(() => {}); // it stays under Ready to look at
}

/** Pause the chat's subagents after the step each is in, or let them all go on. */
export async function pauseAgents(paused: boolean) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_pause', { chat, paused }); } catch (e) { showNotice(err(e)); }
}

export async function stopAgents(handle: string | null) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_cancel', { chat, handle }); } catch (e) { showNotice(err(e)); }
}

/** Writes to a subagent. False when it did not go out. */
export async function writeToAgent(handle: string, text: string): Promise<boolean> {
  const chat = get().chat;
  if (!chat || !text.trim()) return false;
  try { await bridge.invoke('agents_write', { chat, handle, text }); return true; } catch (e) { showNotice(err(e)); return false; }
}
export async function unwriteToAgent(handle: string, id: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_unwrite', { chat, handle, id }); } catch (e) { showNotice(err(e)); }
}

/** Lets an interrupted or failed subagent go on. Only a click does this. */
export async function goOnAgent(handle: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_go_on', { chat, handle }); } catch (e) { showNotice(err(e)); }
}

/** What a subagent changed in its own copy comes into the project, where the user can undo it. */
export async function bringCopyBack(handle: string) {
  const chat = get().chat;
  if (!chat) return;
  try {
    if (await bridge.invoke('agents_bring_back', { chat, handle })) showNotice('Its changes clash with the project, so the subagent goes on and settles that first.');
  } catch (e) { showNotice(err(e)); }
}
/** The same for the open chat, which worked in a copy because another chat worked in the folder. */
export async function chatCopyBack(chat: string) {
  try {
    if (await bridge.invoke('chat_copy_back', { chat })) showNotice('Its changes clash with the project, so Gemini goes on and settles that first.');
  } catch (e) { showNotice(err(e)); }
}
export async function dropChatCopy(chat: string) {
  try { await bridge.invoke('chat_copy_drop', { chat }); } catch (e) { showNotice(err(e)); }
}
/** Deletes the copy with the changes in it. */
export async function dropCopy(handle: string) {
  const chat = get().chat;
  if (!chat) return;
  try { await bridge.invoke('agents_drop_copy', { chat, handle }); } catch (e) { showNotice(err(e)); }
}

export async function openProjectFolder(id: string, chat?: string) {
  try { await bridge.invoke('project_open', { id, ...(chat ? { chat } : {}) }); } catch (e) { showNotice(err(e)); }
}
