import { expect, it } from 'vitest';
import { clockIn } from './format';

const DAY = 24 * 3600;
const monday = new Date(2026, 11, 7, 12, 0).getTime();

it('gives the time alone today, with the weekday this week and with the date after that', () => {
  expect(clockIn(3600, monday)).toMatch(/^0?1:00\sPM$|^13:00$/);
  expect(clockIn(DAY, monday)).toMatch(/^(Tue|Di)/);
  // The same weekday a week later must not read like tomorrow, nor in seven days like today.
  expect(clockIn(8 * DAY, monday)).toMatch(/15/);
  expect(clockIn(7 * DAY, monday)).toMatch(/14/);
});
