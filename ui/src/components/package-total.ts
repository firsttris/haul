import type { Download, Package } from '../api';
import { percent } from '../format';
import type { LiveProgress } from '../live';
import * as m from '../paraglide/messages';
import { isActive, type Tone } from './status';

/** A download's bytes and speed, live where the stream has them. */
export function progressOf(d: Download, live: Map<number, LiveProgress>) {
  const l = live.get(d.id);
  const done = l?.bytesDone ?? d.bytesDone;
  const size = l?.size ?? d.size;
  return { done, size, speed: l?.speed ?? 0 };
}

/** What a package's files come to together: size, percent and speed. A file of unknown size counts
 *  only for the speed; `size` is null while none is known. */
export function packageTotal(pkg: Pick<Package, 'status' | 'downloads'>, live: Map<number, LiveProgress>) {
  const files = pkg.downloads.map((d) => ({ d, ...progressOf(d, live) }));
  const known = files.filter((f) => f.size !== null);
  const size = known.reduce((n, f) => n + (f.size ?? 0), 0);
  const done = known.reduce((n, f) => n + (f.d.status === 'finished' ? (f.size ?? 0) : f.done), 0);
  return {
    size: known.length > 0 ? size : null,
    pct: pkg.status === 'finished' ? 100 : percent(done, size),
    speed: files.reduce((n, f) => n + (isActive(f.d) ? f.speed : 0), 0),
  };
}

/** The package's state in the status column, as the server sees the package as a whole. */
export function describePackage(status: Package['status']): { label: string; tone: Tone } {
  switch (status) {
    case 'downloading':
      return { label: m.status_downloading(), tone: 'run' };
    case 'crawling':
      return { label: m.status_crawling(), tone: 'run' };
    case 'extracting':
      return { label: m.status_extracting(), tone: 'run' };
    case 'finished':
      return { label: m.status_finished(), tone: 'ok' };
    case 'failed':
      return { label: m.status_error(), tone: 'err' };
    case 'paused':
      return { label: m.status_paused(), tone: 'wait' };
    case 'queued':
    case 'collected':
      return { label: m.status_waiting(), tone: 'wait' };
  }
}
