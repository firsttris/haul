import { defaultRangeExtractor, type Range } from '@tanstack/react-virtual';

/** Up to here every row is drawn: the browser's own search finds them all. */
export const DRAW_ALL = 100;

/** The rows to draw: of a long list those in sight and a few around them. */
export function drawnRows(range: Range): number[] {
  return range.count > DRAW_ALL ? defaultRangeExtractor(range) : Array.from({ length: range.count }, (_, i) => i);
}
