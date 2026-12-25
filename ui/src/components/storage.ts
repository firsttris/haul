import type { Stats } from '../stats';

type Disk = Stats['storage'][number];

/** The disk the finished files are on; the server lists one that holds both folders once, as `both`. */
export function doneDisk(storage: Disk[]): Disk | undefined {
  return storage.find((s) => s.label === 'fertig' || s.label === 'both');
}
