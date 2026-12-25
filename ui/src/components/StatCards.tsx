import { Link } from '@tanstack/react-router';
import { bytes } from '../format';
import { localeOf } from '../i18n';
import * as m from '../paraglide/messages';
import type { Stats } from '../stats';
import { DayBars, Segments, Shares } from './charts';

/** The queue's downloads by state, counted from the list (live, like the page's header); absent until it is loaded */
export type QueueCounts = { active: number; queued: number; paused: number; failed: number };

const dayName = (ms: number) => new Date(ms).toLocaleDateString(localeOf(), { weekday: 'short', day: 'numeric', month: 'numeric', timeZone: 'UTC' });

function ActiveCard({ stats, counts }: { stats?: Stats; counts?: QueueCounts }) {
  const active = stats?.active ?? counts?.active ?? 0;
  const slots = stats?.slots ?? 0;
  const parts = Array.from({ length: slots }, (_, i) => ({
    name: i < active ? m.downloads_slotBusy({ n: i + 1 }) : m.downloads_slotFree({ n: i + 1 }),
    on: i < active,
  }));
  return (
    <div className="stat">
      <div className="k">{m.downloads_statActive()}</div>
      <div className="v">
        {active}{' '}
        <small>
          / {stats?.slots ?? '–'} {m.downloads_slots()}
        </small>
      </div>
      {slots > 0 && <Segments parts={parts} />}
    </div>
  );
}

function QueueCard({ stats, counts }: { stats?: Stats; counts?: QueueCounts }) {
  const { queued, paused, failed } = counts ?? { queued: 0, paused: 0, failed: 0 };
  const parts = [
    { name: m.downloads_queuePartQueued({ n: queued }), value: queued, color: 'var(--text)' },
    { name: m.downloads_queuePartPaused({ n: paused }), value: paused, color: 'var(--wait-bar)' },
    { name: m.downloads_queuePartFailed({ n: failed }), value: failed, color: 'var(--err)' },
  ];
  return (
    <div className="stat">
      <div className="k">{m.downloads_statQueue()}</div>
      <div className="v">
        {stats?.queued ?? counts?.queued ?? '–'} {!!stats?.queuedBytes && <small>· {bytes(stats.queuedBytes)}</small>}
      </div>
      <Shares parts={parts} />
      <div className="stat-note">
        {counts
          ? parts
              .filter((p, i) => i === 0 || p.value > 0)
              .map((p) => p.name)
              .join(' · ')
          : '\u00a0'}
      </div>
    </div>
  );
}

function TodayCard({ stats }: { stats?: Stats }) {
  const days = stats?.finishedDays ?? [];
  const files = days.reduce((s, d) => s + d.files, 0);
  return (
    <div className="stat">
      <div className="k">{m.downloads_statToday()}</div>
      <div className="v">
        {stats?.finishedToday ?? 0} <small>· {bytes(stats?.finishedTodayBytes ?? 0)}</small>
      </div>
      {days.length > 0 && (
        <>
          <DayBars
            days={days.map((d) => ({
              key: d.day,
              name: m.downloads_dayFinished({ day: dayName(d.day), files: d.files, size: bytes(d.bytes) }),
              value: d.files,
            }))}
          />
          <div className="stat-note">{m.downloads_lastDays({ days: days.length, files })}</div>
        </>
      )}
    </div>
  );
}

function PremiumCard({ stats }: { stats?: Stats }) {
  const premium = stats?.premium[0];
  return (
    <div className="stat">
      <div className="k">{premium ? `${premium.pluginId} ${m.downloads_premium()}` : m.downloads_premium()}</div>
      <div className="v">
        {premium ? (
          premium.trafficLeft !== null ? (
            <>
              {bytes(premium.trafficLeft).split(' ')[0]} <small>{m.downloads_left({ unit: bytes(premium.trafficLeft).split(' ')[1] })}</small>
            </>
          ) : (
            <small>{m.downloads_trafficUnknown()}</small>
          )
        ) : (
          <small>
            <Link to="/accounts">{m.downloads_addAccount()}</Link>
          </small>
        )}
      </div>
    </div>
  );
}

/** The four figures at the top of the downloads page, each with a small chart where one adds something */
export function StatCards({ stats, counts }: { stats?: Stats; counts?: QueueCounts }) {
  return (
    <div className="grid-4 stats">
      <ActiveCard stats={stats} counts={counts} />
      <QueueCard stats={stats} counts={counts} />
      <TodayCard stats={stats} />
      <PremiumCard stats={stats} />
    </div>
  );
}
