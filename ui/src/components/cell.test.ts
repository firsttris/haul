import { createElement, type ReactElement } from 'react';
import { expect, it } from 'vitest';
import { drawCell } from './cell';

it('keeps the element of a cell whose column is made anew, and with it the focus and clicks', () => {
  // As the downloads page does with every progress event.
  const column = () => (at: { percent: number }) => createElement('span', null, at.percent);
  const [before, after] = [1, 2].map((percent) => drawCell(column(), { percent }) as ReactElement);
  expect(after.type).toBe(before.type);
});
