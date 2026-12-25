import { expect, it, vi } from 'vitest';

vi.mock('react', async (original) => ({
  ...(await original<typeof import('react')>()),
  useEffect: (run: () => void) => run(),
  useSyncExternalStore: (_: unknown, get: () => unknown) => get(),
}));
vi.mock('@tanstack/react-query', () => ({ useQueryClient: () => ({ invalidateQueries: () => {} }) }));

const { useLive, useLiveEvents } = await import('./live');

it('forgets a running extraction when the stream breaks, its end may never be told', () => {
  vi.useFakeTimers();
  class Stream {
    onmessage?: (e: { data: string }) => void;
    onerror?: () => void;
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
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
