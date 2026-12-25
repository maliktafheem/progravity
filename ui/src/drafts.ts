// Each chat keeps its own unsent text, saved as it is typed, so switching chats or restarting loses nothing.
// A new chat's draft belongs to its project until the chat exists.

import type { Pastes } from './pastes';

export type Drafts = Record<string, { text: string; at: number; pastes?: Pastes }>;

/** At most this many drafts (and as many other unfinished inputs) are kept; the oldest go first. */
export const MAX_DRAFTS = 50;

export const draftKey = (chat: string | null, project: string | null) => chat ?? `new:${project ?? ''}`;

/** `drafts` with `text` saved under `key` (removed when blank). */
export function putDraft(drafts: Drafts, key: string, text: string, now = Date.now(), pastes?: Pastes): Drafts {
  const next = { ...drafts };
  if (text.trim()) next[key] = { text, at: now, ...(pastes && Object.keys(pastes).length ? { pastes } : {}) };
  else delete next[key];
  return newest(next);
}

/** Other unfinished input, by what it belongs to: a card's answer, a commit message, an edited file. */
export type Kept = Record<string, { value: unknown; at: number }>;

/** `kept` with `value` saved under `key` (removed when undefined, null or an empty text). */
export function putKept(kept: Kept, key: string, value: unknown, now = Date.now()): Kept {
  const next = { ...kept };
  if (value != null && value !== '') next[key] = { value, at: now };
  else delete next[key];
  return newest(next);
}

function newest<T extends { at: number }>(all: Record<string, T>): Record<string, T> {
  const keys = Object.keys(all);
  if (keys.length > MAX_DRAFTS) {
    keys.sort((a, b) => all[a].at - all[b].at).slice(0, keys.length - MAX_DRAFTS).forEach(k => delete all[k]);
  }
  return all;
}
