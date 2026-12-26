/**
 * The Linksammler's unchecked files per package, kept in this browser so a reload does not
 * check everything again. Everything else about the Linksammler lives on the server; this is
 * only a view setting, so browser storage is enough (and it may be missing: private windows,
 * blocked storage).
 */
export type Unchecked = Map<number, Set<number>>;

const KEY = 'haul.collector.unchecked';

export function parseUnchecked(raw: string | null): Unchecked {
  const out: Unchecked = new Map();
  if (!raw) return out;
  try {
    const data = JSON.parse(raw) as Record<string, unknown>;
    for (const [pkg, ids] of Object.entries(data)) {
      const id = Number(pkg);
      if (!Number.isInteger(id) || !Array.isArray(ids)) continue;
      const set = new Set(ids.filter((n): n is number => Number.isInteger(n)));
      if (set.size) out.set(id, set);
    }
  } catch {
    /* broken value: start over */
  }
  return out;
}

export function serializeUnchecked(m: Unchecked): string | null {
  const data: Record<string, number[]> = {};
  for (const [pkg, ids] of m) if (ids.size) data[pkg] = [...ids];
  return Object.keys(data).length ? JSON.stringify(data) : null;
}

export function loadUnchecked(): Unchecked {
  try {
    return parseUnchecked(localStorage.getItem(KEY));
  } catch {
    return new Map();
  }
}

export function saveUnchecked(m: Unchecked) {
  try {
    const value = serializeUnchecked(m);
    if (value) localStorage.setItem(KEY, value);
    else localStorage.removeItem(KEY);
  } catch {
    /* storage blocked: the checkboxes last for this page */
  }
}

/** Drops packages and files that are gone (started, discarded, deleted); the same map if nothing changed. */
export function pruneUnchecked(m: Unchecked, packages: { id: number; downloads: { id: number }[] }[]): Unchecked {
  const next: Unchecked = new Map();
  let changed = false;
  for (const [pkg, ids] of m) {
    const p = packages.find((x) => x.id === pkg);
    const present = new Set(p?.downloads.map((d) => d.id) ?? []);
    const kept = new Set([...ids].filter((id) => present.has(id)));
    if (kept.size !== ids.size) changed = true;
    if (kept.size) next.set(pkg, kept);
  }
  return changed ? next : m;
}

/** Starts what is checked in every package, one after the other. A package with nothing checked is
 *  left out; one that fails does not keep the rest back, its error is thrown at the end. */
export async function startChecked<P extends { id: number; downloads: { id: number }[] }>(
  packages: P[],
  unchecked: Unchecked,
  start: (pkg: P, unchecked: Set<number>) => Promise<unknown>,
  onStarted: (id: number) => void,
) {
  const errors: unknown[] = [];
  for (const p of packages) {
    const off = unchecked.get(p.id) ?? new Set<number>();
    if (p.downloads.every((d) => off.has(d.id))) continue;
    try {
      await start(p, off);
      onStarted(p.id);
    } catch (e) {
      errors.push(e);
    }
  }
  if (errors.length) throw errors[0];
}

/** Removes the checked files of a package, one after the other. Stops at the first that fails:
 *  it and the ones after it stay in the list, still checked. */
export async function removeChecked(downloads: { id: number }[], unchecked: Set<number>, remove: (id: number) => Promise<unknown>) {
  for (const { id } of downloads) if (!unchecked.has(id)) await remove(id);
}
