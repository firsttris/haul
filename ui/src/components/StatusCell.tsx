import { useEffect, useState } from 'react';
import type { Download } from '../api';
import { localize } from '../i18n';
import type { LiveProgress } from '../live';
import * as m from '../paraglide/messages';
import { describe, ticksEverySecond, toneColor, type Waiting } from './status';

/** Draws again every second while `on`. */
function useSeconds(on: boolean) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (!on) return;
    const timer = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, [on]);
}

/** A download's state in the table. The time to the next try counts down by itself: while nothing
 *  loads, no progress event draws the list again. */
export function StatusCell({ d, waiting, live }: { d: Download; waiting: Map<string, Waiting>; live?: LiveProgress }) {
  useSeconds(ticksEverySecond(d));
  const s = describe(d, waiting, live);
  return (
    <div className="status" style={{ color: toneColor[s.tone].color }} title={d.freeReason ? s.label : (localize(d.error) ?? s.label)}>
      <span className="dot" style={{ background: toneColor[s.tone].color }} />
      {/* The reason of a failed one has a line of its own below */}
      <span>{d.status === 'failed' ? m.status_error() : s.label}</span>
    </div>
  );
}
