import { defaultRangeExtractor, type Range } from '@tanstack/react-virtual';

/** Up to so many rows on a page every one is drawn: the browser's own search finds them all. */
export const DRAW_ALL = 100;

/** The rows to draw: of a long list those in sight and a few around them. `onPage`: the rows of all
 *  lists on the page, where it has more than one; many short lists are as slow as a long one. */
export function drawnRows(range: Range, onPage = range.count): number[] {
  return onPage > DRAW_ALL ? defaultRangeExtractor(range) : Array.from({ length: range.count }, (_, i) => i);
}
