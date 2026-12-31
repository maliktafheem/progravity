// Why the queue waits for the user, and the way on from there: shown above the message box, in the panel, and where
// a background result waits behind it.
import { Play } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import { forYou } from './logic';
import { resumeQueue, useApp } from './store';
import { Button } from './ui';

/** `own`: the open chat's own reason. A message of it that may have reached Gemini or not comes first: Continue cannot
 *  settle that, the card in the chat does. */
export function usePause(own?: string | null): { why: string; go: (() => void) | null } | null {
  const { paused, unclear, chat } = useApp(useShallow(s => ({ paused: s.queue?.paused ?? null, unclear: own !== undefined && !!s.chat && !!s.queue?.unclear?.includes(s.chat), chat: s.chat })));
  if (unclear) return { why: 'It is not clear whether your last message here reached Gemini. Decide that in the chat first.', go: null };
  const reason = own ?? paused;
  return reason ? { why: forYou(reason), go: () => void resumeQueue(own && !paused ? (chat ?? undefined) : undefined) } : null;
}

export function PauseAction({ pause }: { pause: NonNullable<ReturnType<typeof usePause>> }) {
  if (!pause.go) return null;
  return (
    <Button className="btn-sm" onClick={pause.go}>
      <Play size={12} aria-hidden="true" />Continue
    </Button>
  );
}
