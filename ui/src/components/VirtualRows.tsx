import { useWindowVirtualizer } from '@tanstack/react-virtual';
import { type ReactNode, useLayoutEffect, useRef, useState } from 'react';
import { drawnRows } from './rows';

/** Rows drawn above and below the window, so that the keyboard finds the next one. */
const OVERSCAN = 10;

/** Where the rows become taller (styles.css). */
const NARROW = '(max-width: 760px)';

type Props<T> = {
  items: T[];
  rowKey: (item: T) => string | number;
  /** The height of a usual row on a wide and on a narrow window, until it has been measured. */
  height: { wide: number; narrow: number };
  render: (item: T, index: number) => ReactNode;
};

/** The rows of a list that the page scrolls. Of a long one only those in sight are drawn, the
 *  rest is empty space of their height. Short and long ones alike go through here: a list that
 *  grows must keep its rows, and with them the focus. */
export function VirtualRows<T>({ items, rowKey, height, render }: Props<T>) {
  const top = useRef<HTMLDivElement>(null);
  const [offset, setOffset] = useState(0);
  // Whatever is above the list can grow or go: looked at after every drawing.
  useLayoutEffect(() => {
    if (top.current) setOffset(Math.round(top.current.getBoundingClientRect().top + window.scrollY));
  });
  const rows = useWindowVirtualizer({
    count: items.length,
    estimateSize: () => (window.matchMedia(NARROW).matches ? height.narrow : height.wide),
    getItemKey: (i) => rowKey(items[i]),
    overscan: OVERSCAN,
    rangeExtractor: drawnRows,
    scrollMargin: offset,
  });
  const drawn = rows.getVirtualItems();
  const before = drawn.length > 0 ? drawn[0].start - offset : 0;
  const after = drawn.length > 0 ? rows.getTotalSize() - (drawn[drawn.length - 1].end - offset) : 0;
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
