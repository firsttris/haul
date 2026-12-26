import type { FormEvent } from 'react';
import { bytes } from '../../format';
import * as m from '../../paraglide/messages';
import { type SettingsForm, useSettingsForm } from './form';
import { SaveBar, SettingCheck } from './SaveBar';
import { minutes, time } from './times';

const inBytes = (kib: number) => `${kib} KiB/s = ${bytes(kib * 1024)}/s`;

function NumberField({
  id,
  label,
  help,
  value,
  min,
  max,
  onChange,
}: {
  id: string;
  label: string;
  help?: string;
  value: number;
  min: number;
  max?: number;
  onChange: (v: number) => void;
}) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        className="input mono"
        type="number"
        min={min}
        max={max}
        value={value}
        aria-describedby={help && `${id}-help`}
        onChange={(e) => onChange(Number(e.target.value))}
      />
      {help && (
        <span className="help" id={`${id}-help`}>
          {help}
        </span>
      )}
    </div>
  );
}

/** The slower limit, for the switch in the header and every day at these times. */
function SlowTimes({ form }: { form: SettingsForm }) {
  const { s, set } = form;
  if (!s) return null;
  // The times are those of the clock in front of the user, a server often runs in UTC.
  const setTimes = (patch: Partial<typeof s>) => set({ ...patch, timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone });
  const setTime = (key: 'slowFrom' | 'slowTo', value: string) => {
    const at = minutes(value);
    if (at !== null) setTimes({ [key]: at });
  };
  return (
    <>
      <div className="checks">
        <label className="checkbox">
          <input type="checkbox" checked={s.slowDaily} onChange={(e) => setTimes({ slowDaily: e.target.checked })} />
          {m.settings_slowDaily()}
        </label>
      </div>
      <div className="grid-4">
        <NumberField
          id="slow-limit"
          label={m.settings_slowLimit()}
          help={inBytes(s.slowLimitKib)}
          value={s.slowLimitKib}
          min={1}
          onChange={(v) => set({ slowLimitKib: v })}
        />
        <div className="field">
          <label htmlFor="slow-from">{m.settings_slowFrom()}</label>
          <input
            id="slow-from"
            className="input mono"
            type="time"
            value={time(s.slowFrom)}
            disabled={!s.slowDaily}
            onChange={(e) => setTime('slowFrom', e.target.value)}
          />
          {s.slowDaily && <span className="help">{m.settings_slowZone({ zone: s.timeZone })}</span>}
        </div>
        <div className="field">
          <label htmlFor="slow-to">{m.settings_slowTo()}</label>
          <input
            id="slow-to"
            className="input mono"
            type="time"
            value={time(s.slowTo)}
            disabled={!s.slowDaily}
            onChange={(e) => setTime('slowTo', e.target.value)}
          />
        </div>
      </div>
    </>
  );
}

export function Limits() {
  const form = useSettingsForm();
  const { s, set } = form;
  if (!s) return null;
  function submit(e: FormEvent) {
    e.preventDefault();
    form.save();
  }
  const limitHelp = s.speedLimitKib > 0 ? `${m.settings_limitHelp()} · ${inBytes(s.speedLimitKib)}` : m.settings_limitHelp();
  return (
    <form className="card" onSubmit={submit} aria-labelledby="dl-title">
      <h2 id="dl-title">{m.settings_downloads()}</h2>
      <div className="grid-4">
        <NumberField id="par" label={m.settings_parallel()} value={s.maxParallel} min={1} max={20} onChange={(v) => set({ maxParallel: v })} />
        <NumberField
          id="conn"
          label={m.settings_connections()}
          value={s.connectionsPerFile}
          min={1}
          max={16}
          onChange={(v) => set({ connectionsPerFile: v })}
        />
        <NumberField id="limit" label={m.settings_limit()} help={limitHelp} value={s.speedLimitKib} min={0} onChange={(v) => set({ speedLimitKib: v })} />
        <NumberField id="retries" label={m.settings_retries()} value={s.maxRetries} min={0} max={50} onChange={(v) => set({ maxRetries: v })} />
        <NumberField
          id="keep"
          label={m.settings_removeFinishedDays()}
          help={m.settings_removeFinishedDaysHelp()}
          value={s.removeFinishedDays}
          min={0}
          max={3650}
          onChange={(v) => set({ removeFinishedDays: v })}
        />
      </div>
      <SlowTimes form={form} />
      <div className="checks">
        <SettingCheck form={form} name="verifyChecksums" label={m.settings_verifyChecksums()} />
        <SettingCheck form={form} name="disableFreeDownloads" label={m.settings_disableFreeDownloads()} help={m.settings_disableFreeDownloadsHelp()} />
      </div>
      <SaveBar form={form} />
    </form>
  );
}
