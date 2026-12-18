import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useEffect, useState } from 'react';
import { api, type CaptchaSolver, post, type SolverKind, type SolverPreset } from '../api';
import { dateTime } from '../format';
import * as m from '../paraglide/messages';

const KEY = ['captcha-solver'];

const presetName = (id: string) =>
  ({
    '2captcha': m.solver_2captcha(),
    capsolver: m.solver_capsolver(),
    anticaptcha: m.solver_anticaptcha(),
    ohmycaptcha: m.solver_ohmycaptcha(),
    custom: m.solver_custom(),
  })[id] ?? id;

const kindName = (k: SolverKind) =>
  ({ turnstile: m.solver_kindTurnstile(), recaptcha: m.solver_kindRecaptcha(), hcaptcha: m.solver_kindHcaptcha(), image: m.solver_kindImage() })[k];

type Form = { provider: string; address: string; kinds: SolverKind[]; key: string };

/** Where the solver stands: working, paused and why, or not set up. */
function SolverState({ data }: { data: CaptchaSolver }) {
  const qc = useQueryClient();
  const resume = useMutation({ mutationFn: () => post<CaptchaSolver>('/settings/captcha-solver/resume'), onSuccess: (v) => qc.setQueryData(KEY, v) });
  const balance = useMutation({ mutationFn: () => post<{ ok: boolean; balance?: number | null; message?: string }>('/settings/captcha-solver/balance') });
  const { state } = data;
  const preset = data.presets.find((p) => p.id === state.provider);
  const text =
    state.status === 'off'
      ? m.solver_off()
      : state.status === 'paused'
        ? m.solver_paused({ reason: state.reason ?? '', until: state.pausedUntil ? dateTime(state.pausedUntil) : '' })
        : m.solver_ready({ name: presetName(state.provider ?? ''), solved: state.solved, failed: state.failed });
  return (
    <div className="toolbar">
      <span className="subtitle" style={{ fontSize: 13 }} role="status">
        {text}
        {state.status !== 'off' && state.lastError && <> · {m.solver_lastError({ error: state.lastError })}</>}
        {balance.data && (
          <>
            {' · '}
            {balance.data.ok
              ? m.solver_balance({ balance: String(balance.data.balance ?? '') })
              : m.solver_balanceFailed({ message: balance.data.message ?? '' })}
          </>
        )}
      </span>
      <div className="spacer" />
      {state.status === 'paused' && (
        <button type="button" className="btn small" onClick={() => resume.mutate()} disabled={resume.isPending}>
          {m.solver_resume()}
        </button>
      )}
      {state.status !== 'off' && preset?.balance && (
        <button type="button" className="btn small" onClick={() => balance.mutate()} disabled={balance.isPending}>
          {m.solver_checkBalance()}
        </button>
      )}
    </div>
  );
}

function KindChoice({ preset, kinds, onChange }: { preset: SolverPreset; kinds: SolverKind[]; onChange: (k: SolverKind[]) => void }) {
  return (
    <fieldset className="checks" style={{ border: 0, padding: 0, margin: 0 }}>
      <legend className="subtitle">{m.solver_kinds()}</legend>
      {preset.kinds.map((k) => (
        <label className="checkbox" key={k}>
          <input type="checkbox" checked={kinds.includes(k)} onChange={(e) => onChange(e.target.checked ? [...kinds, k] : kinds.filter((x) => x !== k))} />
          {kindName(k)}
        </label>
      ))}
    </fieldset>
  );
}

/** Settings → Captchas: a service that solves captchas before a person is asked (issue #97). */
export function CaptchaSolverSettings() {
  const qc = useQueryClient();
  const { data } = useQuery({ queryKey: KEY, queryFn: () => api<CaptchaSolver>('/settings/captcha-solver') });
  const [form, setForm] = useState<Form | null>(null);
  useEffect(() => {
    if (data && !form) setForm({ provider: data.provider, address: data.address, kinds: data.kinds, key: '' });
  }, [data, form]);
  const save = useMutation({
    mutationFn: (body: Omit<Form, 'key'> & { key?: string }) => api<CaptchaSolver>('/settings/captcha-solver', { method: 'PUT', body }),
    onSuccess: (v) => {
      qc.setQueryData(KEY, v);
      setForm((f) => f && { ...f, key: '' });
    },
  });
  if (!data || !form) return null;
  const preset = data.presets.find((p) => p.id === form.provider);
  const env = !form.provider ? data.env : null;
  function choose(provider: string) {
    const next = data?.presets.find((p) => p.id === provider);
    // A new service starts with every kind it solves.
    setForm((f) => f && { ...f, provider, kinds: next && provider !== data?.provider ? [...next.kinds] : (data?.kinds ?? []) });
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    if (!form) return;
    save.mutate({ provider: form.provider, address: form.address, kinds: form.kinds, key: form.key.trim() ? form.key : undefined });
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="solver-title">
      <h2 id="solver-title">{m.solver_title()}</h2>
      <div className="card-sub">{m.solver_intro()}</div>
      <div className="grid-2">
        <div className="field">
          <label htmlFor="solver-provider">{m.solver_provider()}</label>
          <select id="solver-provider" className="input" value={form.provider} onChange={(e) => choose(e.target.value)}>
            <option value="">{data.env ? m.solver_fromEnv({ name: presetName(data.env.provider) }) : m.solver_none()}</option>
            {data.presets.map((p) => (
              <option key={p.id} value={p.id}>
                {presetName(p.id)}
              </option>
            ))}
          </select>
          {preset?.id === 'ohmycaptcha' && <span className="help">{m.solver_ohmycaptchaHelp()}</span>}
          {env && <span className="help">{m.solver_envHelp()}</span>}
        </div>
        {preset && (
          <div className="field">
            <label htmlFor="solver-address">{m.solver_address()}</label>
            <input
              id="solver-address"
              className="input mono"
              type="url"
              inputMode="url"
              spellCheck={false}
              autoCapitalize="off"
              value={form.address}
              placeholder={preset.base ?? 'http://ohmycaptcha:8000'}
              required={!preset.base}
              onChange={(e) => setForm({ ...form, address: e.target.value })}
            />
            <span className="help">{preset.base ? m.solver_addressDefault() : m.solver_addressNeeded()}</span>
          </div>
        )}
        {preset && (
          <div className="field">
            <label htmlFor="solver-key">{m.solver_key()}</label>
            <input
              id="solver-key"
              className="input mono"
              type="password"
              autoComplete="off"
              value={form.key}
              placeholder={data.keySet && form.provider === data.provider ? m.solver_keySaved() : ''}
              onChange={(e) => setForm({ ...form, key: e.target.value })}
            />
            <span className="help">{m.solver_keyHelp()}</span>
          </div>
        )}
      </div>
      {preset && <KindChoice preset={preset} kinds={form.kinds} onChange={(kinds) => setForm({ ...form, kinds })} />}
      {preset && <span className="subtitle">{m.solver_costHelp()}</span>}
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
      <SolverState data={data} />
      <div className="toolbar">
        <div className="spacer" />
        <button type="submit" className="btn primary small" disabled={save.isPending}>
          {m.common_save()}
        </button>
      </div>
    </form>
  );
}
