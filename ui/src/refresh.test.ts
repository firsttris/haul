import { QueryClient, QueryObserver } from '@tanstack/react-query';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { refreshAll, refresher } from './refresh';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

/** A list on the page whose answer takes `ms` and tells what the server had when it was asked. */
function slowList(ms: number) {
  const qc = new QueryClient();
  const server = { version: 0, asked: 0, answers: true };
  const list = new QueryObserver(qc, {
    queryKey: ['packages'],
    queryFn: async () => {
      server.asked += 1;
      const { version } = server;
      await new Promise((done) => server.answers && setTimeout(done, ms));
      return version;
    },
  });
  const shown = new Set<number>();
  const leave = list.subscribe((r) => r.data !== undefined && shown.add(r.data));
  return { qc, server, shown, leave, refresh: refresher(qc) };
}

it('shows a list whose answer takes longer than the time to the next change', async () => {
  const { server, shown, refresh, leave } = slowList(1000);
  await vi.advanceTimersByTimeAsync(1000);
  for (const version of Array.from({ length: 40 }, (_, i) => i + 1)) {
    server.version = version;
    refresh('downloads');
    await vi.advanceTimersByTimeAsync(250);
  }
  await vi.advanceTimersByTimeAsync(2000);
  // Once a second instead of never, and the last change too.
  expect(shown.size).toBeGreaterThanOrEqual(10);
  expect([...shown].at(-1)).toBe(40);
  expect(server.asked).toBeLessThanOrEqual(13);
  leave();
});

it('asks again for a change that comes while the page itself is loading the list', async () => {
  const { server, shown, refresh, leave } = slowList(1000);
  await vi.advanceTimersByTimeAsync(500);
  server.version = 1;
  refresh('downloads');
  await vi.advanceTimersByTimeAsync(2000);
  expect([...shown]).toEqual([0, 1]);
  expect(server.asked).toBe(2);
  leave();
});

it('does not ask for a list no page shows', async () => {
  const { server, refresh, leave } = slowList(1000);
  leave();
  refresh('downloads');
  await vi.advanceTimersByTimeAsync(5000);
  expect(server.asked).toBe(1);
});

it('does not wait for an answer from before the connection broke', async () => {
  const { qc, server, shown, refresh, leave } = slowList(1000);
  await vi.advanceTimersByTimeAsync(1000);
  server.answers = false;
  refresh('downloads');
  await vi.advanceTimersByTimeAsync(5000);
  server.answers = true;
  server.version = 1;
  refreshAll(qc);
  await vi.advanceTimersByTimeAsync(1000);
  expect([...shown]).toEqual([0, 1]);
  // The next change is not held up by the lost one either.
  server.version = 2;
  refresh('downloads');
  await vi.advanceTimersByTimeAsync(2000);
  expect([...shown].at(-1)).toBe(2);
  leave();
});
