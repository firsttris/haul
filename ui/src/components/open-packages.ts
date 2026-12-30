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

type PackageFiles = { pkg: { id: number; downloads: unknown[] }; children: unknown[] };

/** Open without the user's doing: with the setting, and a package of which the filter or the search
 *  shows only some files, as those are what was asked for. */
const opensItself = ({ pkg, children }: PackageFiles, expand: boolean) => expand || children.length < pkg.downloads.length;

/** The table's open rows. `chosen` is what the user opened or closed. */
export function openRows(rows: PackageFiles[], chosen: Map<number, boolean>, expand: boolean): Record<string, true> {
  const open = rows.filter((row) => chosen.get(row.pkg.id) ?? opensItself(row, expand));
  return Object.fromEntries(open.map(({ pkg }) => [`p${pkg.id}`, true]));
}

/** `chosen` with the package opened or closed. Back in the state it has by itself, it is no choice any
 *  more: opened and closed again, a package still shows what a later search finds in it. */
export function toggledRow(row: PackageFiles, chosen: Map<number, boolean>, expand: boolean): Map<number, boolean> {
  const byItself = opensItself(row, expand);
  const others = [...chosen].filter(([id]) => id !== row.pkg.id);
  const open = !(chosen.get(row.pkg.id) ?? byItself);
  return new Map(open === byItself ? others : [...others, [row.pkg.id, open]]);
}
