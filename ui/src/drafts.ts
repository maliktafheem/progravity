// Each chat keeps its own unsent text, saved as it is typed, so switching chats or restarting loses nothing.
// A new chat's draft belongs to its project until the chat exists.

export type Drafts = Record<string, { text: string; at: number }>;

/** At most this many drafts are kept; the oldest go first. */
export const MAX_DRAFTS = 50;

export const draftKey = (chat: string | null, project: string | null) => chat ?? `new:${project ?? ''}`;

/** `drafts` with `text` saved under `key` (removed when blank). */
export function putDraft(drafts: Drafts, key: string, text: string, now = Date.now()): Drafts {
  const next = { ...drafts };
  if (text.trim()) next[key] = { text, at: now };
  else delete next[key];
  const keys = Object.keys(next);
  if (keys.length > MAX_DRAFTS) {
    keys.sort((a, b) => next[a].at - next[b].at).slice(0, keys.length - MAX_DRAFTS).forEach(k => delete next[k]);
  }
  return next;
}
