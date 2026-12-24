import type { Package } from '../api';
import * as m from '../paraglide/messages';

type Labels = Pick<Package, 'source' | 'category'>;

/** Haul's own sources, and none: links a person added. Any other source is the program that sent them. */
const BY_HAND = ['', 'manual', 'cnl', 'extension', 'clipboard'];

/** Everything; else a source (all added by hand count as `manual`), alone or with a category. */
export const ANY_ORIGIN = '';

const originOf = (p: Labels) => (BY_HAND.includes(p.source) ? 'manual' : p.source);
const withCategory = (origin: string, category: string) => `${origin}\n${category}`;

export function hasOrigin(p: Labels, origin: string): boolean {
  if (origin === ANY_ORIGIN) return true;
  const own = originOf(p);
  return origin === own || (p.category !== null && origin === withCategory(own, p.category));
}

/** `quasarr` reads `Quasarr`: programs send their name in lower case. */
const programName = (source: string) => source.charAt(0).toUpperCase() + source.slice(1);

export function sourceName(source: string): string {
  if (source === 'cnl') return "Click'n'Load";
  if (source === 'extension') return m.collector_extension();
  if (source === 'clipboard') return m.collector_clipboard();
  return originOf({ source, category: null }) === 'manual' ? m.collector_manual() : programName(source);
}

/** The program and category of a package, for its row; nothing for one added by hand without. */
export function originLabel(p: Labels): string | null {
  const program = originOf(p) === 'manual' ? null : programName(p.source);
  return [program, p.category].filter(Boolean).join(' · ') || null;
}

function optionLabel(origin: string): string {
  const [source, category] = origin.split('\n');
  const name = source === 'manual' ? m.downloads_originManual() : programName(source);
  return category === undefined ? name : `${name} · ${category}`;
}

/** What the filter offers: nothing while every package was added by hand and has no category.
 *  `current` stays on offer after its last package is gone, so the list does not change unasked. */
export function originOptions(packages: Labels[], current: string): { value: string; label: string }[] {
  const origins = new Set(current === ANY_ORIGIN ? [] : [current]);
  for (const p of packages) {
    origins.add(originOf(p));
    if (p.category !== null) origins.add(withCategory(originOf(p), p.category));
  }
  if ([...origins].every((o) => o === 'manual') && current === ANY_ORIGIN) return [];
  const own = (o: string) => (o === 'manual' || o.startsWith('manual\n') ? 0 : 1);
  const sorted = [...origins].sort((a, b) => own(a) - own(b) || a.localeCompare(b));
  return [{ value: ANY_ORIGIN, label: m.downloads_originAny() }, ...sorted.map((value) => ({ value, label: optionLabel(value) }))];
}
