import type { ReactNode } from 'react';

/** A cell drawn by its column's function. Not with the table's `flexRender`: it takes the function
 *  for a component, and a column made anew for another component, so every progress event would
 *  replace the cell and lose the focus and a click just under way. So `draw` must not use hooks. */
export function drawCell<Context>(draw: string | ((context: Context) => ReactNode) | undefined, context: Context): ReactNode {
  return typeof draw === 'function' ? draw(context) : draw;
}
