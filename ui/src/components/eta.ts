import type { Download, Package } from '../api';
import type { LiveProgress } from '../live';
import { isActive } from './status';

const ENDED = ['finished', 'failed', 'collected'];

/** Seconds until `downloads` are loaded at `speed`; null while nothing loads or a size is unknown. */
function secondsLeft(downloads: Download[], live: Map<number, LiveProgress>, speed: number): number | null {
  if (speed <= 0) return null;
  const left = downloads.map((d) => {
    const size = live.get(d.id)?.size ?? d.size;
    return size === null ? Number.NaN : Math.max(0, size - (live.get(d.id)?.bytesDone ?? d.bytesDone));
  });
  const seconds = left.reduce((n, x) => n + x, 0) / speed;
  return Number.isNaN(seconds) ? null : seconds;
}

/** A package's time left, live, by the same rule as `eta` of the API: without failed and offline files. */
export function packageEta(downloads: Download[], live: Map<number, LiveProgress>): number | null {
  if (!downloads.some(isActive)) return null;
  const speed = downloads.reduce((n, d) => n + (live.get(d.id)?.speed ?? 0), 0);
  return secondsLeft(
    downloads.filter((d) => !ENDED.includes(d.status)),
    live,
    speed,
  );
}

const waits = (d: Download) => isActive(d) || d.status === 'queued' || d.status === 'crawling';

/** The time left for everything that loads or waits for its turn; paused files do not end by themselves.
 *  Never less than a package or a file on its own needs: the speed of one that ends does not pass on to them.
 *  Undefined when there is nothing to wait for, null when the time is not known. */
export function queueEta(packages: Pick<Package, 'downloads'>[], live: Map<number, LiveProgress>, totalSpeed: number): number | null | undefined {
  const open = packages.map((p) => p.downloads.filter(waits));
  const all = open.flat();
  if (all.length === 0) return undefined;
  const together = secondsLeft(all, live, totalSpeed);
  if (together === null) return null;
  const alone = [...open, ...all.map((d) => [d])].map((downloads) => packageEta(downloads, live) ?? 0);
  return alone.reduce((a, b) => Math.max(a, b), together);
}
