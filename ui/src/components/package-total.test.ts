import { describe, expect, it } from 'vitest';
import type { Download, Package } from '../api';
import type { LiveProgress } from '../live';
import { describePackage, packageTotal } from './package-total';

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

  it('has no size while none is known, and is full once the package is finished', () => {
    expect(total('queued', [file(1, 'queued', null)])).toEqual({ size: null, pct: 0, speed: 0 });
    expect(total('finished', [file(1, 'finished', null, 700)])).toEqual({ size: null, pct: 100, speed: 0 });
  });
});

describe('the state of a package', () => {
  it('has the colour of its files in the same state', () => {
    const tones = (['downloading', 'extracting', 'queued', 'paused', 'finished', 'failed'] as const).map((s) => describePackage(s).tone);
    expect(tones).toEqual(['run', 'run', 'wait', 'wait', 'ok', 'err']);
  });
});
