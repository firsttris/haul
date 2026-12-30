export type MoveTo = 'first' | 'up' | 'down';
/** The moves that change something. */
export type Moves = Record<MoveTo, boolean>;

/** What the selected packages can do in the queue. `whole`: the list shows all of it; in a part of it
 *  one place up or down would mean a neighbour nobody sees. */
export function movesOf(queue: { id: number }[], selected: Set<number>, whole: boolean): Moves {
  const picked = queue.map((p) => selected.has(p.id));
  // Someone not selected stands before (or behind) one who is.
  const up = picked.lastIndexOf(true) > picked.indexOf(false) && picked.includes(false);
  const down = picked.includes(true) && picked.indexOf(true) < picked.lastIndexOf(false);
  return { first: up, up: whole && up, down: whole && down };
}

/** Removes the packages one after the other. If one fails, the rest stays. */
export async function removePackages(packages: { id: number }[], remove: (id: number) => Promise<unknown>) {
  for (const { id } of packages) await remove(id);
}
