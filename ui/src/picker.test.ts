import { expect, it } from 'vitest';
import { listPlace } from './Picker';

it('the command list opens where it is not cut off, and never past the room there', () => {
  expect(listPlace(600, 80)).toEqual({ down: false, max: 288 });
  // A new chat: the box sits in the middle, under its heading.
  expect(listPlace(290, 480)).toEqual({ down: true, max: 288 });
  expect(listPlace(140, 270)).toEqual({ down: true, max: 214 });
  // Little room on both sides: the larger one, and the list scrolls.
  expect(listPlace(300, 90)).toEqual({ down: false, max: 244 });
});
