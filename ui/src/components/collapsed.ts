/** The Linksammler's collapsed packages, kept in this browser like the unchecked files (`unchecked.ts`). */
const KEY = 'haul.collector.collapsed';

export function parseCollapsed(raw: string | null): Set<number> {
  try {
    const ids: unknown = JSON.parse(raw ?? '[]');
    return new Set(Array.isArray(ids) ? ids.filter((n): n is number => Number.isInteger(n)) : []);
  } catch {
    return new Set();
  }
}

export function loadCollapsed(): Set<number> {
  try {
    return parseCollapsed(localStorage.getItem(KEY));
  } catch {
    return new Set();
  }
}

export function saveCollapsed(ids: Set<number>) {
  try {
    if (ids.size) localStorage.setItem(KEY, JSON.stringify([...ids]));
    else localStorage.removeItem(KEY);
  } catch {
    /* storage blocked: it lasts for this page */
  }
}

export function toggled(ids: Set<number>, id: number): Set<number> {
  return ids.has(id) ? new Set([...ids].filter((x) => x !== id)) : new Set([...ids, id]);
}

/** Drops packages that are gone; the same set if nothing changed. */
export function pruneCollapsed(ids: Set<number>, packages: { id: number }[]): Set<number> {
  const kept = packages.map((p) => p.id).filter((id) => ids.has(id));
  return kept.length === ids.size ? ids : new Set(kept);
}

/** The rows the downloads table shows open: every package that was not closed. Kept as the closed
 *  ones, because the table's own list of open rows knows only those in the filter at that moment. */
export function expandedRows(packages: { id: number }[], collapsed: Set<number>): Record<string, true> {
  return Object.fromEntries(packages.filter((p) => !collapsed.has(p.id)).map((p) => [`p${p.id}`, true]));
}
