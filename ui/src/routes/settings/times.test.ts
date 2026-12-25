import { expect, it } from 'vitest';
import { minutes, time } from './times';

it('turns minutes after midnight into a time and back', () => {
  for (const [n, text] of [
    [0, '00:00'],
    [495, '08:15'],
    [1439, '23:59'],
  ] as const) {
    expect(time(n)).toBe(text);
    expect(minutes(text)).toBe(n);
  }
});

it('takes no time from an emptied field', () => {
  expect(minutes('')).toBeNull();
});
