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
    expect(queueEta([{ downloads: files }], live([1, { bytesDone: 500, speed: 50 }]), 50)).toBe(50);
    expect(queueEta([{ downloads: files }], live(), 0)).toBeNull();
    expect(queueEta([{ downloads: [file(3, 'paused', 5000)] }], live(), 0)).toBeUndefined();
  });

  it('of the queue is not shorter than that of its slowest file', () => {
    const slow = { downloads: [file(1, 'downloading', 1000)] };
    const fast = { downloads: [file(2, 'downloading', 1000)] };
    const speeds = live([1, { speed: 10 }], [2, { speed: 90 }]);
    // Together 2000 bytes at 100 per second, but the first file alone takes 100 seconds.
    expect(queueEta([slow, fast], speeds, 100)).toBe(100);
    expect(queueEta([{ downloads: [...slow.downloads, ...fast.downloads] }], speeds, 100)).toBe(100);
  });

  it('of a package stands without a file that was offline at the start, as in the API', () => {
    const files = [file(1, 'downloading', 1000), file(2, 'collected', null)];
    expect(packageEta(files, live([1, { bytesDone: 400, speed: 100 }]))).toBe(6);
  });

  it('of the queue is unknown while a folder link is still being expanded', () => {
    const files = [file(1, 'downloading', 1000), file(2, 'crawling', null)];
    expect(queueEta([{ downloads: files }], live([1, { speed: 100 }]), 100)).toBeNull();
  });

  it('of the queue counts the slots the next package gets when the one before it ends', () => {
    // Four at a time, 10 per second each: 3 files end after 50 s, then the 41 of the next package
    // have all four slots; the last of them ends after 1100 s.
    const ending = { downloads: [1, 2, 3].map((id) => file(id, 'downloading', 1000)) };
    const next = { downloads: Array.from({ length: 41 }, (_, i) => file(10 + i, i === 0 ? 'downloading' : 'queued', 1000)) };
    const half = { bytesDone: 500, speed: 10 };
    const eta = queueEta([ending, next], live([1, half], [2, half], [3, half], [10, { speed: 10 }]), 40);
    expect(eta).toBeGreaterThan(1000);
    expect(eta).toBeLessThan(1200);
  });
});
