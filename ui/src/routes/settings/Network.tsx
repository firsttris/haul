import { useMutation } from '@tanstack/react-query';
import { type FormEvent, useEffect, useRef } from 'react';
import { post, type Settings } from '../../api';
import { ProxySettings } from '../../components/ProxySettings';
import { Select } from '../../components/Select';
import * as m from '../../paraglide/messages';
import { useSettingsForm } from './form';
import { SaveBar, SettingCheck } from './SaveBar';

/** Cloudflare solver: its address (saved with the settings form's values), and whether it answers. */
function CloudflareSolver({
  s,
  env,
  onChange,
  onSave,
  saving,
}: {
  s: Settings;
  env: string | null;
  onChange: (v: string) => void;
  onSave: () => void;
  saving: boolean;
}) {
  const address = s.cloudflareSolver.trim() || env || '';
  const test = useMutation({
    mutationFn: (a: string) => post<{ ok: boolean; message: string }>('/settings/cloudflare-test', { address: a }),
  });
  const { mutate } = test;
  // The saved or environment address: show at once whether it answers, on mount and when the
  // environment's address changes, not on every change of the field (hence the ref).
  const field = useRef(s.cloudflareSolver);
  field.current = s.cloudflareSolver;
  useEffect(() => {
    const initial = field.current.trim() || env || '';
    if (initial) mutate(initial);
  }, [env, mutate]);
  function submit(e: FormEvent) {
    e.preventDefault();
    onSave();
    if (address) mutate(address);
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="cf-title">
      <h2 id="cf-title">{m.cloudflare_title()}</h2>
      <div className="card-sub">{m.cloudflare_intro()}</div>
      <div className="field">
        <label htmlFor="cf-solver">{m.cloudflare_label()}</label>
        <input
          id="cf-solver"
          className="input mono"
          type="url"
          inputMode="url"
          spellCheck={false}
          autoCapitalize="off"
          value={s.cloudflareSolver}
          placeholder={env ?? 'http://byparr:8191'}
          onChange={(e) => onChange(e.target.value)}
        />
        <span className="help">{env && !s.cloudflareSolver.trim() ? m.cloudflare_env({ address: env }) : m.cloudflare_help()}</span>
      </div>
      <div className="toolbar">
        <span className="subtitle" style={{ fontSize: 13 }} role="status">
          {!address
            ? m.cloudflare_none()
            : test.isPending
              ? m.cloudflare_testing()
              : test.data
                ? test.data.ok
                  ? test.data.message
                    ? m.cloudflare_ok({ message: test.data.message })
                    : m.cloudflare_okPlain()
                  : m.cloudflare_failed({ message: test.data.message })
                : ''}
        </span>
        <div className="spacer" />
        <button type="button" className="btn small" disabled={!address || test.isPending} onClick={() => mutate(address)}>
          {m.cloudflare_test()}
        </button>
        <button type="submit" className="btn primary small" disabled={saving}>
          {m.common_save()}
        </button>
      </div>
    </form>
  );
}

function IPChangeSettings() {
  const form = useSettingsForm();
  if (!form.s) return null;
  function submit(e: FormEvent) {
    e.preventDefault();
    form.save();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="ipc-title">
      <h2 id="ipc-title">{m.settings_ipChangeTitle()}</h2>
      <div className="card-sub">{m.settings_restartOnIpChangeHelp()}</div>
      <div className="checks">
        <SettingCheck form={form} name="restartOnIpChange" label={m.settings_restartOnIpChange()} />
      </div>
      <div className="field" style={{ maxWidth: 320 }}>
        <label id="ip-change-family-label" htmlFor="ip-change-family">
          {m.settings_ipFamily()}
        </label>
        <Select
          id="ip-change-family"
          aria-labelledby="ip-change-family-label"
          disabled={!form.s.restartOnIpChange}
          value={form.s.ipChangeFamily}
          onChange={(v) => form.set({ ipChangeFamily: v as Settings['ipChangeFamily'] })}
          options={[
            { value: 'ipv4', label: m.settings_ipFamilyIpv4() },
            { value: 'ipv6', label: m.settings_ipFamilyIpv6() },
            { value: 'both', label: m.settings_ipFamilyBoth() },
          ]}
        />
      </div>
      <SaveBar form={form} />
    </form>
  );
}

export function NetworkSection() {
  const proxy = useSettingsForm();
  const cf = useSettingsForm();
  if (!proxy.s || !cf.s) return null;
  return (
    <>
      <ProxySettings s={proxy.s} onChange={proxy.set} onSave={proxy.save} saving={proxy.saving} />
      <CloudflareSolver s={cf.s} env={cf.s.cloudflareSolverEnv} onChange={(v) => cf.set({ cloudflareSolver: v })} onSave={cf.save} saving={cf.saving} />
      <IPChangeSettings />
    </>
  );
}
