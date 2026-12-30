/** Which packages the Downloads page shows open: none, or all with the checkbox in the settings.
 *  The checkbox is only about the view, so it is kept in this browser like the language. */
const KEY = 'haul.downloads.expand';

export function loadExpand(): boolean {
  try {
    return localStorage.getItem(KEY) === '1';
  } catch {
    return false;
  }
}

export function saveExpand(on: boolean) {
  try {
    if (on) localStorage.setItem(KEY, '1');
    else localStorage.removeItem(KEY);
  } catch {
    /* storage blocked: the packages stay collapsed */
  }
}

/** `asked`: its files are what the user asked for, with a search for a file's name or the failed ones. */
type PackageRow = { pkg: { id: number }; asked: boolean };

/** The table's open rows. `chosen` is what the user opened or closed. */
export function openRows(rows: PackageRow[], chosen: Map<number, boolean>, expand: boolean): Record<string, true> {
  const open = rows.filter((row) => chosen.get(row.pkg.id) ?? (expand || row.asked));
  return Object.fromEntries(open.map(({ pkg }) => [`p${pkg.id}`, true]));
}

/** `chosen` with the package opened or closed. Back in the state it has by itself, it is no choice any
 *  more: opened and closed again, a package still shows what a later search finds in it. */
export function toggledRow(row: PackageRow, chosen: Map<number, boolean>, expand: boolean): Map<number, boolean> {
  const byItself = expand || row.asked;
  const others = [...chosen].filter(([id]) => id !== row.pkg.id);
  const open = !(chosen.get(row.pkg.id) ?? byItself);
  return new Map(open === byItself ? others : [...others, [row.pkg.id, open]]);
}
