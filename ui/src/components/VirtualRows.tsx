import { useWindowVirtualizer } from '@tanstack/react-virtual';
import { type ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { drawnRows, drawnWhole, OVERSCAN } from './rows';

/** Where the rows become taller (styles.css). */
const NARROW = '(max-width: 760px)';

type Props<T> = {
  items: T[];
  rowKey: (item: T) => string | number;
  /** The height of a usual row on a wide and on a narrow window, until it has been measured. */
  height: { wide: number; narrow: number };
  render: (item: T, index: number) => ReactNode;
  /** The page has more lists, and too many rows in all of them together. */
  crowded?: boolean;
};

/** The rows of a list that the page scrolls. Of a long one only those in sight are drawn, the
 *  rest is empty space of their height. Short and long ones alike go through here: a list that
 *  grows must keep its rows, and with them the focus. */
export function VirtualRows<T>({ items, rowKey, height, render, crowded }: Props<T>) {
  const top = useRef<HTMLDivElement>(null);
  const [offset, setOffset] = useState(0);
  // Drawn whole, a list does not need to know where it is: hundreds of short ones would be drawn again.
  const whole = drawnWhole(items.length, crowded);
  const measure = useCallback(() => {
    if (top.current && !whole) setOffset(Math.round(top.current.getBoundingClientRect().top + window.scrollY));
  }, [whole]);
  // Whatever is above the list can grow or go: looked at after every drawing, and when the page
  // changes its height without this list being drawn again.
  useLayoutEffect(measure);
  useEffect(() => {
    if (whole) return;
    const page = new ResizeObserver(measure);
    const main = top.current?.closest('main'); // the body stays as high as the window
    if (main) page.observe(main);
    return () => page.disconnect();
  }, [measure, whole]);
  const estimate = window.matchMedia(NARROW).matches ? height.narrow : height.wide;
  const keyOf = useRef(rowKey);
  keyOf.current = rowKey;
  // A new function here makes the virtualizer measure every row again: only for other rows or heights.
  // biome-ignore lint/correctness/useExhaustiveDependencies: another estimate has to be measured with
  const getItemKey = useCallback((i: number) => keyOf.current(items[i]), [items, estimate]);
  const rows = useWindowVirtualizer({
    count: items.length,
    estimateSize: () => estimate,
    getItemKey,
    overscan: OVERSCAN,
    rangeExtractor: (range) => drawnRows(range, crowded),
    scrollMargin: offset,
  });
  const drawn = rows.getVirtualItems();
  const before = drawn.length > 0 ? drawn[0].start - offset : 0;
  const after = drawn.length > 0 ? rows.getTotalSize() - (drawn[drawn.length - 1].end - offset) : rows.getTotalSize();
  return (
    <>
      <div ref={top} role="presentation" style={{ height: before }} />
      {drawn.map((row) => (
        <div className="vrow" role="presentation" key={row.key} data-index={row.index} data-first={row.index === 0 || undefined} ref={rows.measureElement}>
          {render(items[row.index], row.index)}
        </div>
      ))}
      <div role="presentation" style={{ height: after }} />
    </>
  );
}
