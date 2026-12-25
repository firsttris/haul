import { defaultRangeExtractor, type Range } from '@tanstack/react-virtual';

/** Up to so many rows on a page every one is drawn: the browser's own search finds them all. */
export const DRAW_ALL = 100;

/** Rows drawn above and below the window, so that the keyboard finds the next one. */
export const OVERSCAN = 10;

/** Whether every row is drawn. `crowded`: all lists on the page are long together, which is as slow
 *  as one long list; then only those are whole that would be drawn whole anyway. */
export const drawnWhole = (count: number, crowded = false) => count <= (crowded ? OVERSCAN : DRAW_ALL);

/** The rows to draw: of a long list those in sight and a few around them. */
export function drawnRows(range: Range, crowded = false): number[] {
  return drawnWhole(range.count, crowded) ? Array.from({ length: range.count }, (_, i) => i) : defaultRangeExtractor(range);
}
