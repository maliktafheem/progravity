// A test fails when React or the app wrote an error to the console that the test did not expect.
import { afterEach, beforeEach, expect, vi } from 'vitest';

let said: string[] = [];
beforeEach(() => {
  said = [];
  vi.spyOn(console, 'error').mockImplementation((...words) => {
    const line = words.map(w => (w instanceof Error ? w.message : String(w))).join(' ').slice(0, 600);
    // What jsdom cannot draw, and an update outside act(), say something about the test and not about the app.
    if (!/Not implemented:|not wrapped in act\(/.test(line)) said.push(line);
  });
});
afterEach(() => { expect(said, 'errors on the console').toEqual([]); });
/** The errors so far were expected; they are given back. */
export const expectedErrors = () => said.splice(0);
