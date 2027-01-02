import type { Download, Package } from '../api';
import { percent } from '../format';
import type { LiveProgress } from '../live';
import * as m from '../paraglide/messages';
import { countsDown, diskFull, isActive, type Tone, type Waiting } from './status';

/** A download's bytes and speed, live where the stream has them. */
export function progressOf(d: Download, live: Map<number, LiveProgress>) {
  const l = live.get(d.id);
  const done = l?.bytesDone ?? d.bytesDone;
  const size = l?.size ?? d.size;
  return { done, size, speed: l?.speed ?? 0 };
}

/** What a package's files come to together: size, percent and speed. `size` is null while none is
 *  known. In the percent a file of unknown size is as large as the others on average, and empty until
 *  it is finished: the bar is not full while it still loads. */
export function packageTotal(pkg: Pick<Package, 'status' | 'downloads'>, live: Map<number, LiveProgress>) {
  const files = pkg.downloads.map((d) => ({ d, ...progressOf(d, live) }));
  const known = files.filter((f) => f.size !== null);
  const size = known.reduce((n, f) => n + (f.size ?? 0), 0);
  const average = size / known.length || 1;
  const loaded = (f: (typeof files)[number]) => {
    if (f.d.status === 'finished') return f.size ?? average;
    return f.size === null ? 0 : f.done;
  };
  const done = files.reduce((n, f) => n + loaded(f), 0);
  return {
    size: known.length > 0 ? size : null,
    pct: pkg.status === 'finished' ? 100 : percent(done, size + (files.length - known.length) * average),
    speed: files.reduce((n, f) => n + (isActive(f.d) ? f.speed : 0), 0),
  };
}

/** The file whose state says more than the package's: while nothing loads, the one that connects or
 *  waits for a captcha or password; when all queued ones wait, for room on the disk or for the next try, the one
 *  without room or the one tried first. */
export function speaker(pkg: Pick<Package, 'status' | 'downloads'>, waiting: Map<string, Waiting>, now = Date.now()): Download | undefined {
  const having = (status: Download['status']) => pkg.downloads.filter((d) => d.status === status);
  if ((pkg.status === 'downloading' || pkg.status === 'crawling') && having('downloading').length === 0) {
    const resolving = having('resolving');
    const asks = [...resolving, ...having('crawling')].filter((d) => waiting.has(d.url));
    return asks.find((d) => waiting.get(d.url) !== 'solver') ?? asks[0] ?? resolving[0];
  }
  if (pkg.status !== 'queued') return undefined;
  const queued = having('queued');
  const noRoom = (d: Download) => diskFull([d]) !== null;
  if (!queued.every((d) => noRoom(d) || countsDown(d, now) || !!d.waitingOn)) return undefined;
  return (
    queued.find(noRoom) ?? queued.filter((d) => countsDown(d, now)).sort((a, b) => (a.retryAt ?? 0) - (b.retryAt ?? 0))[0] ?? queued.find((d) => !!d.waitingOn)
  );
}

/** The package's state in the status column, as the server sees the package as a whole. */
export function describePackage({ status, extractWaiting }: Pick<Package, 'status' | 'extractWaiting'>): { label: string; tone: Tone } {
  switch (status) {
    case 'downloading':
      return { label: m.status_downloading(), tone: 'run' };
    case 'crawling':
      return { label: m.status_crawling(), tone: 'run' };
    case 'extracting':
      return extractWaiting ? { label: m.status_extractWaiting(), tone: 'wait' } : { label: m.status_extracting(), tone: 'run' };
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

/** The package's extraction, for the line below its name; `percent` while it runs. An archive can be
 *  extracted while the rest still loads, or again after a failure: `extract` is not `running` then. */
export function describeExtraction({ extract, extractWaiting }: Pick<Package, 'extract' | 'extractWaiting'>, percent: number | undefined) {
  const busy = extractWaiting || extract === 'running' || percent !== undefined;
  const text = () => {
    if (extractWaiting) return m.pkg_extractWaiting();
    if (percent !== undefined) return m.pkg_extractingPct({ pct: percent });
    if (busy) return m.pkg_extracting();
    if (extract === 'done') return m.pkg_extracted();
    return extract === 'failed' ? m.pkg_extractFailed() : null;
  };
  return { text: text(), busy, failed: extract === 'failed' && !busy };
}
