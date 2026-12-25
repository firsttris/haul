/** `GET /api/stats`: the figures of the start page and the menu. */
export interface Stats {
  active: number;
  slots: number;
  connectionsPerFile: number;
  queued: number;
  /** The unfinished links in the queue and all in the link grabber. */
  queueLinks: number;
  collectorLinks: number;
  queuedBytes: number;
  finishedToday: number;
  finishedTodayBytes: number;
  /** The last 14 days of the viewer, oldest first, today last */
  finishedDays: { day: number; files: number; bytes: number }[];
  /** The limit that holds now (0: none), and whether it is the slow one. */
  speedLimitKib: number;
  slow: boolean;
  storage: { label: string; path: string; total: number; free: number }[];
  premium: { pluginId: string; trafficLeft: number | null; validUntil: number | null }[];
}
