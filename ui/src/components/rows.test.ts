import { describe, expect, it } from 'vitest';
import { DRAW_ALL, drawnRows, OVERSCAN } from './rows';

describe('drawnRows', () => {
  const range = (count: number) => drawnRows({ startIndex: 20, endIndex: 30, overscan: 10, count });

  it('draws a short list whole', () => {
    expect(range(DRAW_ALL)).toHaveLength(DRAW_ALL);
    expect(drawnRows({ startIndex: 0, endIndex: 0, overscan: 10, count: 0 })).toEqual([]);
  });

  it('draws of a long list what is in sight and ten rows around it', () => {
    const rows = range(DRAW_ALL + 1);
    expect([rows[0], rows.at(-1), rows.length]).toEqual([10, 40, 31]);
  });

  it('counts the other lists on the page too: fifty short ones are as slow as a long one', () => {
    const start = { startIndex: 0, endIndex: 0, overscan: OVERSCAN };
    expect(drawnRows({ ...start, count: 50 }, true)).toHaveLength(11);
    // Not worth following the window for
    expect(drawnRows({ ...start, count: OVERSCAN }, true)).toHaveLength(OVERSCAN);
  });
});
