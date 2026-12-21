/*
 * Small charts for the figures of the start page, as in Speicherstadt's apps (steuerzentrale,
 * belegt): plain boxes, no chart library. Colour only where it means something (running in
 * --accent, failed in --err); what is empty is only the frame. Every chart repeats what the text
 * beside it says, so it is hidden from screen readers; each part names itself in a tooltip.
 */

type Part = { name: string; value: number; color: string };

/** One box per place (a download slot), filled while it is taken, like a drive's activity lights */
export function Segments({ parts }: { parts: { name: string; on: boolean }[] }) {
  return (
    <div className="chart-segments" aria-hidden="true">
      {parts.map((p) => (
        <span key={p.name} title={p.name} className={p.on ? 'on' : undefined} />
      ))}
    </div>
  );
}

/** Shares of a whole as one bar, in the order given; empty shares take no room */
export function Shares({ parts }: { parts: Part[] }) {
  const total = parts.reduce((s, p) => s + p.value, 0);
  return (
    <div className="chart-shares" aria-hidden="true">
      {total === 0 ? (
        <span className="empty" />
      ) : (
        parts.filter((p) => p.value > 0).map((p) => <span key={p.name} title={p.name} style={{ flexGrow: p.value / total, background: p.color }} />)
      )}
    </div>
  );
}

/** One bar per day, as high as its value against the highest; the last one (today) stands out */
export function DayBars({ days }: { days: { key: number; name: string; value: number }[] }) {
  const max = Math.max(1, ...days.map((d) => d.value));
  return (
    <div className="chart-days" aria-hidden="true">
      {days.map((d, i) => (
        <span key={d.key} title={d.name} className={i === days.length - 1 ? 'today' : undefined}>
          <span style={{ height: d.value > 0 ? `${Math.max(12, (d.value / max) * 100)}%` : undefined }} />
        </span>
      ))}
    </div>
  );
}
