import { describe, expect, it } from 'vitest';
import type { Download } from '../api';
import type { LiveProgress } from '../live';
import { packageEta, queueEta } from './eta';

const file = (id: number, status: Download['status'], size: number | null, bytesDone = 0) => ({ id, status, size, bytesDone }) as Download;
const live = (...items: [number, Partial<LiveProgress>][]) => new Map(items.map(([id, p]) => [id, { bytesDone: 0, size: null, speed: 0, ...p }]));

describe('the time left', () => {
  it('of a package counts its waiting files at its own speed, with the live bytes', () => {
    const files = [file(1, 'downloading', 1000), file(2, 'queued', 500), file(3, 'finished', 900, 900), file(4, 'failed', null)];
    expect(packageEta(files, live([1, { bytesDone: 400, size: 1000, speed: 100 }]))).toBe(11);
  });

  it('of a package is unknown while it waits, stands still or has a file of unknown size', () => {
    const running = live([1, { speed: 100 }]);
    expect(packageEta([file(1, 'queued', 1000)], running)).toBeNull();
    expect(packageEta([file(1, 'downloading', 1000)], live())).toBeNull();
    expect(packageEta([file(1, 'downloading', 1000), file(2, 'queued', null)], running)).toBeNull();
  });

  it('of the queue takes everything that loads or waits, but nothing paused', () => {
    const files = [file(1, 'downloading', 1000), file(2, 'queued', 2000), file(3, 'paused', 5000), file(4, 'paused', null)];
    expect(queueEta(files, live([1, { bytesDone: 500, speed: 50 }]), 50)).toBe(50);
    expect(queueEta(files, live(), 0)).toBeNull();
  });
});
