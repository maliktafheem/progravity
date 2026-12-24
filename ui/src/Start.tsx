// What stands before the workspace: the first run (privacy, connection, Gemini), every later start, and a
// start that failed. All use the same place for their words, beside the planet of the logo.
import { useId, type ReactNode, type Ref } from 'react';
import { Bar, Brand } from './Chrome';
import { cx, StatusMark } from './ui';

/** The first run's steps, and where each one's moon stands on the orbit (px in the drawing). */
const STEPS = [
  { label: 'Privacy', at: { left: 390, top: 322 }, word: 'above' },
  { label: 'Connection', at: { left: 475, top: 372 }, word: 'beside' },
  { label: 'Gemini', at: { left: 419, top: 480 }, word: 'beside' },
] as const;

/** Where the first run is: the privacy notice, the stable address (or Skip), then Gemini's sign-in and setup.
 *  The workspace opens after the last. Beside the planet the steps are its moons; where that does not fit, a line. */
function SetupSteps({ at, waits }: { at: 0 | 1 | 2; waits: boolean }) {
  return (
    <ol aria-label="First-time setup" className="flex flex-wrap gap-x-5 gap-y-1.5 text-sm min-[1080px]:contents">
      {STEPS.map(({ label, at: moon, word }, i) => (
        <li key={label} aria-current={i === at ? 'step' : undefined} style={moon}
          className={cx('flex items-center gap-2 min-[1080px]:absolute min-[1080px]:gap-3', word === 'above' && 'min-[1080px]:flex-col-reverse min-[1080px]:-translate-x-1/2 min-[1080px]:-translate-y-[29px] min-[1080px]:gap-2',
            i === at ? 'font-semibold text-text' : i < at ? 'text-text-2' : 'text-muted')}>
          <span aria-hidden="true" className="flex rounded-full bg-frame min-[1080px]:p-[3px]"><StatusMark status={i < at ? 'ok' : i > at ? 'todo' : waits ? 'you' : 'work'} className="min-[1080px]:size-[18px]" /></span>
          <span>{label}{i < at && <span className="sr-only"> (done)</span>}</span>
        </li>
      ))}
    </ol>
  );
}

/** The logo's planet and orbit, drawn once at this size, with its one moon where no steps stand on the orbit.
 *  Nothing in it moves. */
function Planet({ moon }: { moon: boolean }) {
  const id = useId();
  const tilt = 'rotate(-24 180 505)';
  return (
    <svg width="600" height="760" viewBox="0 0 600 760" aria-hidden="true" className="planet absolute inset-0">
      <defs>
        <radialGradient id={`${id}p`} cx=".72" cy=".2" r=".95">
          <stop offset="0" className="planet-lit" /><stop offset=".3" className="planet-day" /><stop offset=".64" className="planet-dusk" /><stop offset="1" className="planet-night" />
        </radialGradient>
        <mask id={`${id}m`} maskUnits="userSpaceOnUse" x="-400" y="-100" width="1200" height="1000">
          <rect x="-400" y="-100" width="1200" height="1000" fill="#fff" /><circle cx="180" cy="505" r="190" fill="#000" />
        </mask>
        <clipPath id={`${id}c`}><rect x="-400" y="505" width="1200" height="400" /></clipPath>
      </defs>
      <ellipse cx="180" cy="505" rx="330" ry="122" transform={tilt} mask={`url(#${id}m)`} />
      <circle cx="180" cy="505" r="180" fill={`url(#${id}p)`} stroke="none" />
      <ellipse cx="180" cy="505" rx="330" ry="122" transform={tilt} clipPath={`url(#${id}c)`} />
      {moon && <circle cx="481" cy="372" r="14" stroke="none" className="planet-moon" />}
    </svg>
  );
}

/** `step`: which part of the first run this is. `waits`: it waits for the person, not for the app. */
export function Start({ step, waits = true, children, pageRef, ...p }: {
  step?: 0 | 1 | 2 | false; waits?: boolean; children: ReactNode; pageRef?: Ref<HTMLElement>; 'aria-labelledby'?: string; 'aria-busy'?: boolean;
}) {
  const steps = step !== undefined && step !== false && <SetupSteps at={step} waits={waits} />;
  return (
    <div className="flex h-full bg-panel max-[1079px]:flex-col">
      <div className="relative w-[600px] shrink-0 overflow-hidden bg-frame max-[1079px]:w-full max-[1079px]:bg-panel min-[1080px]:border-r min-[1080px]:border-line">
        <Bar className="pl-4 max-[1079px]:pr-[146px]"><Brand /></Bar>
        <div className="max-[1079px]:px-6 max-[1079px]:pt-2 min-[1080px]:absolute min-[1080px]:top-1/2 min-[1080px]:left-0 min-[1080px]:h-[760px] min-[1080px]:w-[600px] min-[1080px]:-translate-y-1/2">
          <div className="hidden min-[1080px]:block"><Planet moon={!steps} /></div>
          {steps}
        </div>
      </div>
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <Bar last className="max-[1079px]:hidden" />
        <main {...p} ref={pageRef} className="flex min-h-0 flex-1 overflow-y-auto px-6 pb-11 min-[1080px]:px-16">
          <div className="m-auto w-full max-w-[560px] py-4">{children}</div>
        </main>
      </div>
    </div>
  );
}

/** The heading and the sentence under it, the same on every one of these screens. */
export function StartTitle({ id, children, text }: { id?: string; children: ReactNode; text?: ReactNode }) {
  return (
    <>
      <h1 id={id} className="font-display text-xl font-semibold tracking-tight text-balance">{children}</h1>
      {text && <p className="mt-2 max-w-[62ch] text-base leading-relaxed text-text-2">{text}</p>}
    </>
  );
}
