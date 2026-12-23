// Why the queue waits for the user, and the way on from there: shown above the message box, in the panel, and where
// a background result waits behind it.
import { Play } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import { forYou } from './logic';
import { jumpToChat, resumeQueue, useApp } from './store';

/** `own`: the open chat's own reason. A message that may have reached Gemini or not comes first: Resume cannot settle
 *  that, so the way on is its chat. */
export function usePause(own?: string | null): { why: string; label: string; go: (() => void) | null } | null {
  const { paused, unclear, chat } = useApp(useShallow(s => ({ paused: s.queue?.paused ?? null, unclear: s.queue?.unclear ?? null, chat: s.chat })));
  if (unclear) {
    return unclear.chat === chat
      ? { why: 'It is not clear whether your last message here reached Gemini. Decide that in the chat first.', label: '', go: null }
      : { why: `It is not clear whether a message in "${unclear.title || 'Untitled chat'}" reached Gemini.`, label: 'Show chat', go: () => void jumpToChat({ id: unclear.chat, project: unclear.project }) };
  }
  const reason = own ?? paused;
  return reason ? { why: forYou(reason), label: 'Resume', go: () => void resumeQueue() } : null;
}

export function PauseAction({ pause }: { pause: NonNullable<ReturnType<typeof usePause>> }) {
  if (!pause.go) return null;
  return (
    <button type="button" onClick={pause.go} className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-xs font-medium text-text hover:bg-fill">
      {pause.label === 'Resume' && <Play size={12} aria-hidden="true" />}{pause.label}
    </button>
  );
}
