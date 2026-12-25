import { QueryClient, QueryObserver } from '@tanstack/react-query';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { listsOf, refreshAll, refresher } from './refresh';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

/** A list on the page whose answer takes `ms` and tells what the server had when it was asked. */
function slowList(ms: number) {
  const qc = new QueryClient();
  const server = { version: 0, asked: 0, answers: true };
  const list = new QueryObserver(qc, {
    queryKey: ['packages', 'queue'],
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
    refresh(listsOf('downloads'));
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
  refresh(listsOf('downloads'));
  await vi.advanceTimersByTimeAsync(2000);
  expect([...shown]).toEqual([0, 1]);
  expect(server.asked).toBe(2);
  leave();
});

it('does not ask for a list no page shows', async () => {
  const { server, refresh, leave } = slowList(1000);
  leave();
  refresh(listsOf('downloads'));
  await vi.advanceTimersByTimeAsync(5000);
  expect(server.asked).toBe(1);
});

it('does not wait for an answer from before the connection broke', async () => {
  const { qc, server, shown, refresh, leave } = slowList(1000);
  await vi.advanceTimersByTimeAsync(1000);
  server.answers = false;
  refresh(listsOf('downloads'));
  await vi.advanceTimersByTimeAsync(5000);
  server.answers = true;
  server.version = 1;
  refreshAll(qc);
  await vi.advanceTimersByTimeAsync(1000);
  expect([...shown]).toEqual([0, 1]);
  // The next change is not held up by the lost one either.
  server.version = 2;
  refresh(listsOf('downloads'));
  await vi.advanceTimersByTimeAsync(2000);
  expect([...shown].at(-1)).toBe(2);
  leave();
});

/** A query of the page; `ms`: how long the server takes for the answer it has when it is asked. */
function page(qc: QueryClient, queryKey: string[], server: { version: number; ms: number }) {
  const list = new QueryObserver(qc, {
    queryKey,
    staleTime: 5000,
    queryFn: async () => {
      const { version, ms } = server;
      await new Promise((done) => setTimeout(done, ms));
      return version;
    },
  });
  return { shown: () => list.getCurrentResult().data, open: () => list.subscribe(() => {}) };
}

it('does not wait for the slow folder that was left', async () => {
  const qc = new QueryClient();
  const refresh = refresher(qc);
  const slow = { version: 0, ms: 10 };
  const leave = page(qc, ['files', 'slow'], slow).open();
  await vi.advanceTimersByTimeAsync(100);
  slow.ms = 30_000;
  refresh(listsOf('files'));
  await vi.advanceTimersByTimeAsync(100);
  leave();
  const quick = { version: 0, ms: 10 };
  const folder = page(qc, ['files', 'quick'], quick);
  const close = folder.open();
  await vi.advanceTimersByTimeAsync(100);
  quick.version = 1;
  refresh(listsOf('files'));
  await vi.advanceTimersByTimeAsync(100);
  expect(folder.shown()).toBe(1);
  close();
});

it('loads a list whose first answer was lost with the connection', async () => {
  const qc = new QueryClient();
  const server = { version: 0, ms: 1e9 };
  const list = page(qc, ['packages', 'queue'], server);
  const leave = list.open();
  await vi.advanceTimersByTimeAsync(100);
  server.ms = 10;
  refreshAll(qc);
  await vi.advanceTimersByTimeAsync(100);
  expect(list.shown()).toBe(0);
  leave();
});

it('shows a change on coming back that was told while the page left was still loading', async () => {
  const qc = new QueryClient();
  const server = { version: 0, ms: 1000 };
  const list = page(qc, ['packages', 'queue'], server);
  const leave = list.open();
  await vi.advanceTimersByTimeAsync(100);
  leave();
  server.version = 1;
  refresher(qc)(listsOf('downloads'));
  await vi.advanceTimersByTimeAsync(2000);
  const leaveAgain = list.open();
  await vi.advanceTimersByTimeAsync(2000);
  expect(list.shown()).toBe(1);
  leaveAgain();
});

it('leaves the list alone that did not change', async () => {
  const { server, refresh, leave } = slowList(100);
  await vi.advanceTimersByTimeAsync(100);
  refresh(listsOf('downloads', 'collector'));
  await vi.advanceTimersByTimeAsync(500);
  expect(server.asked).toBe(1);
  refresh(listsOf('downloads', 'queue'));
  await vi.advanceTimersByTimeAsync(500);
  expect(server.asked).toBe(2);
  leave();
});

it('fetches both lists when the server does not say which, and the counts always', () => {
  expect(listsOf('downloads')).toEqual(['packages/queue', 'packages/collector', 'stats']);
  expect(listsOf('downloads', 'queue')).toEqual(['packages/queue', 'stats']);
  expect(listsOf('something new')).toEqual([]);
});
