import { useMutation } from '@tanstack/react-query';
import { post } from '../api';
import { bytes, speed } from '../format';
import { useLive } from '../live';
import * as m from '../paraglide/messages';
import { IconGauge } from './icons';
import { useSettings, useStats } from './Layout';

/** The total speed with the limit that holds now, and the switch to the slow one. */
export function SpeedTotal() {
  const { totalSpeed } = useLive();
  const stats = useStats().data;
  const settings = useSettings().data;
  const change = useMutation({ mutationFn: (slow: boolean) => post('/speed', { slow }) });
  const slow = stats?.slow ?? false;
  const label = settings ? m.downloads_slow({ value: `${bytes(settings.slowLimitKib * 1024)}/s` }) : '';
  return (
    <>
      <div className="speed-total">
        <div className="value">
          {speed(totalSpeed).replace('/s', '')} <small>/s</small>
        </div>
        <div className="hint">
          {m.downloads_total()} · {stats?.speedLimitKib ? m.downloads_limit({ value: `${bytes(stats.speedLimitKib * 1024)}/s` }) : m.downloads_noLimit()}
        </div>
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
