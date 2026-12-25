// Writing to a chat whose own reply has ended while its subagents go on: whether a message goes out now
// beside them, or what it waits for. The core decides (`send_or_queue`, chat.rs) and tells who works now
// (`agents` in queue_list); these are the words.
import { PERMS } from './logic';
import type { Perm, QueueSnapshot } from './tauri';

type Queue = Pick<QueueSnapshot, 'items' | 'paused' | 'held_until' | 'agents' | 'holds'> | null;

/** What a message written in `chat` for `perm` does while subagents are all that runs: it goes out 'now', or
 *  waits for them: they work in another 'mode', or for an 'other' chat. Null when they do not decide it (none
 *  works, a reply runs, or the queue is in front of it anyway). */
export function besideAgents(queue: Queue, chat: string | null, perm: Perm): 'now' | 'mode' | 'other' | null {
  if (!queue?.agents || queue.items.length || queue.held_until) return null;
  // Where several chats may work at once, another chat's subagents hold nothing up.
  if (queue.holds && queue.agents.chat !== chat) return null;
  return queue.agents.chat !== chat ? 'other' : queue.agents.permission === perm ? 'now' : 'mode';
}

/** Whether a message to the open chat waits for a reply of another chat, where one runs. Without several at once
 *  every reply does that; with them only one in another mode (the core has the last word, and says what it waits for). */
export function waitsForReply(s: { queue: Queue; chat: string | null; running: string | null; turnPerm: Perm | null; others: Record<string, { turnPerm: Perm | null }> }, perm: Perm): boolean {
  if (s.running == null || s.running === s.chat) return false;
  return !s.queue?.holds || [s, ...Object.values(s.others)].some(t => t.turnPerm != null && t.turnPerm !== perm);
}

/** What the line about the working subagents says about the next message (after the count), if anything. */
export function besideText(queue: Queue, chat: string | null, perm: Perm): string | null {
  const does = besideAgents(queue, chat, perm);
  if (does === 'now') return 'You can go on writing.';
  if (does !== 'mode') return null;
  return `They work in ${PERMS[queue!.agents!.permission].label}, so a message in ${PERMS[perm].label} waits for them.`;
}

/** Why the first waiting message has not gone although no reply runs: it waits for subagents. Null when it
 *  waits for something the queue says already (paused, a usage limit) or a reply runs. */
export function waitText(queue: Queue, chat: string | null): string | null {
  const head = queue?.items[0], agents = queue?.agents, own = chat ? queue?.holds?.[chat] : null;
  // Several chats may work at once, so the core says what this one waits for.
  if (queue?.holds) return own && !queue.paused && !queue.held_until ? own.replace(/\.$/, '') : null;
  if (!head || !agents || queue.paused || queue.held_until) return null;
  if (head.chat !== chat && queue.items.some(q => q.chat === chat)) return 'Goes out after another chat’s message, which waits for the subagents';
  if (head.chat !== agents.chat) return 'Goes out when the subagents of another chat have finished';
  const mode = head.config.permission;
  return mode && mode !== agents.permission ? `Goes out when the subagents have finished: they work in ${PERMS[agents.permission].label}, this message is for ${PERMS[mode].label}`
    : head.alone ? 'Goes out when the subagents have finished' : null;
}
