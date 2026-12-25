import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useSyncExternalStore } from 'react';

export interface LiveProgress {
  bytesDone: number;
  size: number | null;
  speed: number;
  /** After the last byte: waiting for its turn to verify the checksum, or verifying. */
  phase?: 'hashWait' | 'hashing';
}

type Snapshot = {
  items: Map<number, LiveProgress>;
  totalSpeed: number;
  connected: boolean;
  /** Extraction progress in percent per package id. */
  extract: Map<number, number>;
  /** Extraction progress in percent per folder (relative to the done folder). */
  extractPaths: Map<string, number>;
  /** Desktop mode: links just taken from the clipboard, for a short note; `at` in ms. */
  clipboard: { n: number; at: number } | null;
};

/** How long the clipboard note stays; copies within that time add up. */
export const CLIPBOARD_NOTE_MS = 6000;

let snapshot: Snapshot = {
  items: new Map(),
  totalSpeed: 0,
  connected: false,
  extract: new Map(),
  extractPaths: new Map(),
  clipboard: null,
};
const listeners = new Set<() => void>();

function publish(next: Partial<Snapshot>) {
  snapshot = { ...snapshot, ...next };
  for (const l of listeners) l();
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

/** Live byte counters and total speed from the SSE stream. */
export function useLive(): Snapshot {
  return useSyncExternalStore(subscribe, () => snapshot);
}

const topicKeys: Record<string, string[][]> = {
  downloads: [['packages'], ['stats']],
  accounts: [['accounts'], ['stats']],
  plugins: [['plugins']],
  settings: [['settings'], ['stats'], ['captcha-solver'], ['notifications']],
  files: [['files']],
  captchas: [['captchas']],
  scripts: [['scripts']],
};

/** Opens the SSE connection once and turns events into query invalidations. */
export function useLiveEvents(enabled: boolean) {
  const qc = useQueryClient();
  useEffect(() => {
    if (!enabled) return;
    let es: EventSource | null = null;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const pending = new Set<string>();
    let flush: ReturnType<typeof setTimeout> | undefined;

    const invalidate = (topic: string) => {
      pending.add(topic);
      if (flush) return;
      // Coalesce bursts (e.g. many downloads changing at once) into one refetch.
      flush = setTimeout(() => {
        flush = undefined;
        for (const t of pending) for (const key of topicKeys[t] ?? []) qc.invalidateQueries({ queryKey: key });
        pending.clear();
      }, 250);
    };

    const connect = () => {
      es = new EventSource('/api/events');
      es.onopen = () => {
        publish({ connected: true });
        invalidate('downloads');
      };
      es.onerror = () => {
        // No news without the stream: the last speeds (and ETAs from them) would stand still
        // as if they were current. The bytes done so far stay. An extraction may end unnoticed.
        const items = new Map([...snapshot.items].map(([id, p]) => [id, { ...p, speed: 0 }]));
        publish({ connected: false, items, totalSpeed: 0, extract: new Map() });
        es?.close();
        retry = setTimeout(connect, 3000);
      };
      es.onmessage = (msg) => {
        const e = JSON.parse(msg.data);
        if (e.type === 'progress') {
          const items = new Map<number, LiveProgress>();
          for (const i of e.items) items.set(i.id, { bytesDone: i.bytesDone, size: i.size, speed: i.speed, phase: i.phase });
          const finished = [...snapshot.items.keys()].some((id) => !items.has(id));
          const extract = new Map<number, number>();
          const extractPaths = new Map<string, number>();
          for (const x of e.extract ?? []) {
            if (x.packageId != null) extract.set(x.packageId, x.percent);
            extractPaths.set(x.path, x.percent);
          }
          // An extraction just ended: the folder contents changed.
          const ended = [...snapshot.extractPaths.keys()].some((p) => !extractPaths.has(p));
          publish({ items, totalSpeed: e.totalSpeed, extract, extractPaths });
          if (ended) invalidate('files');
          if (finished) invalidate('downloads');
        } else if (e.type === 'changed') {
          invalidate(e.topic);
        } else if (e.type === 'clipboard') {
          const now = Date.now();
          const prev = snapshot.clipboard && now - snapshot.clipboard.at < CLIPBOARD_NOTE_MS ? snapshot.clipboard.n : 0;
          publish({ clipboard: { n: prev + e.links, at: now } });
        }
      };
    };
    connect();
    return () => {
      clearTimeout(retry);
      clearTimeout(flush);
      es?.close();
      publish({ connected: false });
    };
  }, [enabled, qc]);
}
