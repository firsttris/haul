import { describe, expect, it } from 'vitest';
import type { Download, Package } from '../api';
import type { LiveProgress } from '../live';
import * as m from '../paraglide/messages';
import { describeExtraction, describePackage, packageTotal, speaker } from './package-total';
import { describe as describeFile, type Waiting } from './status';

const file = (id: number, status: Download['status'], size: number | null, bytesDone = 0) => ({ id, status, size, bytesDone }) as Download;
const live = (...items: [number, Partial<LiveProgress>][]) => new Map(items.map(([id, p]) => [id, { bytesDone: 0, size: null, speed: 0, ...p }]));
const total = (status: Package['status'], downloads: Download[], items = live()) => packageTotal({ status, downloads }, items);

describe('the total of a package', () => {
  it('adds up size, progress and speed of its files, with the live bytes', () => {
    const files = [file(1, 'downloading', 1000, 100), file(2, 'downloading', 1000), file(3, 'finished', 500), file(4, 'queued', 1500)];
    const items = live([1, { bytesDone: 400, speed: 30 }], [2, { bytesDone: 100, speed: 20 }]);
    expect(total('downloading', files, items)).toEqual({ size: 4000, pct: 25, speed: 50 });
  });

  it('leaves the speed of a file that has just stopped out', () => {
    expect(total('paused', [file(1, 'paused', 1000, 500)], live([1, { bytesDone: 500, speed: 30 }])).speed).toBe(0);
  });

  it('does not let a file of unknown size fill the bar', () => {
    const files = [file(1, 'queued', 1000), file(2, 'downloading', null)];
    expect(total('downloading', files, live([2, { bytesDone: 5000, speed: 10 }]))).toEqual({ size: 1000, pct: 0, speed: 10 });
  });

  it('is not full while files of unknown size are still to load', () => {
    const files = [file(1, 'finished', 500, 500), file(2, 'downloading', null, 200), file(3, 'queued', null)];
    expect(total('downloading', files)).toMatchObject({ size: 500, pct: 33 });
    expect(total('queued', [file(1, 'finished', null, 700), file(2, 'queued', null)]).pct).toBe(50);
  });

  it('has no size while none is known, and is full once the package is finished', () => {
    expect(total('queued', [file(1, 'queued', null)])).toEqual({ size: null, pct: 0, speed: 0 });
    expect(total('finished', [file(1, 'finished', null, 700)])).toEqual({ size: null, pct: 100, speed: 0 });
  });
});

describe('the state of a package', () => {
  it('has the colour of its files in the same state', () => {
    const tones = (['downloading', 'extracting', 'queued', 'paused', 'finished', 'failed'] as const).map(
      (status) => describePackage({ status, extractWaiting: false }).tone,
    );
    expect(tones).toEqual(['run', 'run', 'wait', 'wait', 'ok', 'err']);
  });

  it('is waiting while the extraction has not had its turn', () => {
    expect(describePackage({ status: 'extracting', extractWaiting: true })).toEqual({ label: m.status_extractWaiting(), tone: 'wait' });
    // An archive that waits while other files still load.
    expect(describePackage({ status: 'downloading', extractWaiting: true }).label).toBe(m.status_downloading());
  });
});

describe('the extraction of a package', () => {
  const of = (extract: Package['extract'], extractWaiting: boolean, percent?: number) => describeExtraction({ extract, extractWaiting }, percent);

  it('waits, whatever percent it has got to and also before it counts as running', () => {
    expect(of('running', true, 40)).toEqual({ text: m.pkg_extractWaiting(), busy: true, failed: false });
    expect(of('pending', true)).toEqual({ text: m.pkg_extractWaiting(), busy: true, failed: false });
  });

  it('is no longer the failed one once an archive waits to be extracted again', () => {
    expect(of('failed', false)).toEqual({ text: m.pkg_extractFailed(), busy: false, failed: true });
    expect(of('failed', true)).toMatchObject({ busy: true, failed: false });
    expect(of('failed', false, 10)).toEqual({ text: m.pkg_extractingPct({ pct: 10 }), busy: true, failed: false });
  });

  it('runs, is done or is none', () => {
    expect(of('running', false).text).toBe(m.pkg_extracting());
    expect(of('done', false)).toEqual({ text: m.pkg_extracted(), busy: false, failed: false });
    expect(of(null, false)).toEqual({ text: null, busy: false, failed: false });
  });
});

describe('the file whose state the package shows', () => {
  const NOW = 1_000_000;
  const at = (d: Download, retryAt: number | null, error: string | null = null) => ({ ...d, retryAt, error, url: `https://h.example/${d.id}` });
  const label = (status: Package['status'], downloads: Download[], waiting = new Map<string, Waiting>()) => {
    const d = speaker({ status, downloads }, waiting, NOW);
    return d ? describeFile(d, waiting, undefined, NOW).label : describePackage({ status, extractWaiting: false }).label;
  };
  const resolving = (id: number) => at(file(id, 'resolving', 1000), null);

  it('is the one that waits for the user, as long as nothing loads', () => {
    const asks = new Map<string, Waiting>([
      ['https://h.example/2', 'solver'],
      ['https://h.example/3', 'image'],
    ]);
    const files = [resolving(1), resolving(2), resolving(3)];
    expect(label('downloading', files, asks)).toBe(m.status_captcha());
    expect(label('downloading', files)).toBe(m.status_resolving());
    expect(label('downloading', [...files, file(4, 'downloading', 1000)], asks)).toBe(m.status_downloading());
  });

  it('is the folder link that waits for the user', () => {
    const folder = at(file(1, 'crawling', null), null);
    const asks = new Map<string, Waiting>([['https://h.example/1', 'password']]);
    expect(label('crawling', [folder])).toBe(m.status_crawling());
    expect(label('crawling', [folder], asks)).toBe(m.status_password());
    expect(label('downloading', [folder, resolving(2)], asks)).toBe(m.status_password());
  });

  it('is the one tried next, when all that is left waits for another try', () => {
    const files = [at(file(1, 'queued', 1000), NOW + 600_000), at(file(2, 'queued', 1000), NOW + 60_000), file(3, 'finished', 1000)];
    expect(label('queued', files)).toBe(m.status_retryIn({ time: '1:00' }));
    expect(label('queued', [...files, at(file(4, 'queued', 1000), null)])).toBe(m.status_waiting());
  });

  it('is the one without room on the disk', () => {
    const error = `\u0002${JSON.stringify(['server_download_noRoom', { path: '/downloads', needed: '7.2 GB', free: '1.0 GB' }])}\u0003`;
    expect(label('queued', [at(file(1, 'queued', 1000), NOW + 60_000), at(file(2, 'queued', 1000), NOW + 90_000, error)])).toBe(m.status_noRoom());
  });

  it('is the one waiting for an active hoster transfer when all queued files are waiting', () => {
    const held = { ...at(file(1, 'queued', 1000), null), waitingOn: { downloadId: 9, hoster: 'RapidGator' } };
    expect(label('queued', [held])).toBe(m.status_waitingForHoster({ hoster: 'RapidGator' }));
    expect(label('queued', [held, at(file(2, 'queued', 1000), NOW + 60_000)])).toBe(m.status_retryIn({ time: '1:00' }));
    expect(label('queued', [held, at(file(2, 'queued', 1000), null)])).toBe(m.status_waiting());
  });
});
