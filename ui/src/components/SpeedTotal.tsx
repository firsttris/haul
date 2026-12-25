import { useMutation, useQueryClient } from '@tanstack/react-query';
import { post } from '../api';
import { bytes, clockIn, duration, speed } from '../format';
import { useLive } from '../live';
import * as m from '../paraglide/messages';
import { IconGauge } from './icons';
import { useSettings, useStats } from './Layout';

/** Lives with the page, which shows its error. */
export function useSpeedSwitch() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (slow: boolean) => post('/speed', { slow }),
    // Pending until the new state is there: the next click must not send the old one again.
    onSuccess: () => qc.invalidateQueries({ queryKey: ['stats'] }),
  });
}

/** The total speed with the limit that holds now and the time left for the queue, and the switch to the slow one. */
export function SpeedTotal({ change, eta }: { change: ReturnType<typeof useSpeedSwitch>; eta: number | null | undefined }) {
  const { totalSpeed } = useLive();
  const stats = useStats().data;
  const settings = useSettings().data;
  const slow = stats?.slow ?? false;
  const limit = settings && Math.min(settings.slowLimitKib, settings.speedLimitKib || settings.slowLimitKib);
  const label = limit ? m.downloads_slow({ value: `${bytes(limit * 1024)}/s` }) : '';
  return (
    <>
      <div className="speed-total">
        <div className="value">
          {speed(totalSpeed).replace('/s', '')} <small>/s</small>
        </div>
        <div className="hint">
          {m.downloads_total()} · {stats?.speedLimitKib ? m.downloads_limit({ value: `${bytes(stats.speedLimitKib * 1024)}/s` }) : m.downloads_noLimit()}
        </div>
        {eta !== undefined && (
          <div className="hint">{eta === null ? m.downloads_etaUnknown() : m.downloads_eta({ time: duration(eta), clock: clockIn(eta) })}</div>
        )}
      </div>
      <button
        type="button"
        className="btn slow-switch"
        aria-pressed={slow}
        aria-label={label}
        title={label}
        disabled={!stats || !settings || change.isPending}
        onClick={() => change.mutate(!slow)}
      >
        <IconGauge size={16} />
      </button>
    </>
  );
}
