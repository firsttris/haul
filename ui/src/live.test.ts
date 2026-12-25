import { expect, it, vi } from 'vitest';

vi.mock('react', async (original) => ({
  ...(await original<typeof import('react')>()),
  useEffect: (run: () => void) => run(),
  useSyncExternalStore: (_: unknown, get: () => unknown) => get(),
}));
const queries = vi.hoisted(() => ({ asked: 0 }));
vi.mock('@tanstack/react-query', async (original) => {
  const real = await original<typeof import('@tanstack/react-query')>();
  const client = new real.QueryClient();
  new real.QueryObserver(client, { queryKey: ['files', ''], queryFn: () => ++queries.asked }).subscribe(() => {});
  return { ...real, useQueryClient: () => client };
});

const { useLive, useLiveEvents } = await import('./live');

it('forgets a running extraction when the stream breaks and asks again after it, its end may never be told', async () => {
  vi.useFakeTimers();
  class Stream {
    onmessage?: (e: { data: string }) => void;
    onerror?: () => void;
    onopen?: () => void;
    constructor() {
      streams.push(this);
    }
    close() {}
  }
  const streams: Stream[] = [];
  vi.stubGlobal('EventSource', Stream);
  useLiveEvents(true);
  const extract = [{ path: 'Film', packageId: 1, percent: 45 }];
  streams[0].onmessage?.({ data: JSON.stringify({ type: 'progress', items: [], totalSpeed: 0, extract }) });
  expect(useLive().extract.get(1)).toBe(45);
  streams[0].onerror?.();
  expect(useLive().extract.size).toBe(0);
  expect(useLive().extractPaths.size).toBe(0);
  await vi.advanceTimersByTimeAsync(3000);
  const before = queries.asked;
  streams[1].onopen?.();
  await vi.advanceTimersByTimeAsync(1000);
  expect(queries.asked).toBe(before + 1);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
