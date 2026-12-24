import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type InputHTMLAttributes, useEffect, useState } from 'react';
import { api, type NotifySettings as Notify, type NotifyKind, post } from '../api';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';
import { getLocale } from '../paraglide/runtime';
import { Select } from './Select';

const KEY = ['notifications'];
const KINDS: NotifyKind[] = ['finished', 'failed', 'captcha'];

const kindName = (k: NotifyKind) => ({ finished: m.notify_kindFinished(), failed: m.notify_kindFailed(), captcha: m.notify_kindCaptcha() })[k];

type Form = Pick<Notify, 'service' | 'address' | 'chat' | 'kinds' | 'link'> & { key: string };

// Everything is ticked and Haul's address is this one until something else was saved.
const formOf = (d: Notify): Form => ({
  service: d.service,
  address: d.address,
  chat: d.chat,
  kinds: d.service ? d.kinds : KINDS,
  link: d.service ? d.link : location.origin,
  key: '',
});

type FieldProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'onChange'> & {
  id: string;
  label: string;
  help: string;
  onChange: (value: string) => void;
};

function Field({ id, label, help, onChange, ...input }: FieldProps) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        className="input mono"
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
        aria-describedby={`${id}-help`}
        {...input}
        onChange={(e) => onChange(e.target.value)}
      />
      <span id={`${id}-help`} className="help">
        {help}
      </span>
    </div>
  );
}

function ServiceFields({ form, keySaved, onChange }: { form: Form; keySaved: boolean; onChange: (patch: Partial<Form>) => void }) {
  const secret = { type: 'password', value: form.key, placeholder: keySaved ? m.notify_keySaved() : '', onChange: (key: string) => onChange({ key }) };
  return (
    <>
      {form.service === 'ntfy' && (
        <>
          <Field
            id="notify-address"
            label={m.notify_address()}
            help={m.notify_addressHelp()}
            type="url"
            required
            value={form.address}
            placeholder="https://ntfy.sh/…"
            onChange={(address) => onChange({ address })}
          />
          <Field id="notify-key" label={m.notify_token()} help={m.notify_tokenHelp()} {...secret} />
        </>
      )}
      {form.service === 'telegram' && (
        <>
          <Field id="notify-key" label={m.notify_botToken()} help={m.notify_botTokenHelp()} required={!keySaved} {...secret} />
          <Field id="notify-chat" label={m.notify_chat()} help={m.notify_chatHelp()} required value={form.chat} onChange={(chat) => onChange({ chat })} />
        </>
      )}
      <Field id="notify-link" label={m.notify_link()} help={m.notify_linkHelp()} type="url" value={form.link} onChange={(link) => onChange({ link })} />
    </>
  );
}

/** What the test or the last message said, and the buttons. */
function Footer({ data, changed, saving }: { data: Notify; changed: boolean; saving: boolean }) {
  const qc = useQueryClient();
  const test = useMutation({
    mutationFn: () => post<{ ok: boolean }>('/settings/notifications/test'),
    onSettled: () => qc.invalidateQueries({ queryKey: KEY }),
  });
  const error = test.error?.message ?? (data.error && m.notify_lastError({ error: localize(data.error) ?? '' }));
  return (
    <div className="toolbar">
      <span className="subtitle" style={{ fontSize: 13 }} role="status">
        {!test.isPending && (error || (test.data?.ok && m.notify_testSent()))}
      </span>
      <div className="spacer" />
      {data.service && (
        <button type="button" className="btn small" onClick={() => test.mutate()} disabled={changed || test.isPending}>
          {m.notify_test()}
        </button>
      )}
      <button type="submit" className="btn primary small" disabled={!changed || saving}>
        {m.common_save()}
      </button>
    </div>
  );
}

/** Settings → Integration: messages to the phone, through ntfy or a Telegram bot. */
export function NotifySettings() {
  const qc = useQueryClient();
  const { data } = useQuery({ queryKey: KEY, queryFn: () => api<Notify>('/settings/notifications') });
  const [form, setForm] = useState<Form | null>(null);
  useEffect(() => {
    if (data && !form) setForm(formOf(data));
  }, [data, form]);
  const save = useMutation({
    mutationFn: ({ key, ...rest }: Form) =>
      api<Notify>('/settings/notifications', { method: 'PUT', body: { ...rest, lang: getLocale(), key: key.trim() ? key : undefined } }),
    onSuccess: (v) => {
      qc.setQueryData(KEY, v);
      setForm(formOf(v));
    },
  });
  if (!data || !form) return null;
  const change = (patch: Partial<Form>) => setForm({ ...form, ...patch });
  const toggle = (k: NotifyKind, on: boolean) => change({ kinds: KINDS.filter((x) => (x === k ? on : form.kinds.includes(x))) });
  function submit(e: FormEvent) {
    e.preventDefault();
    if (form) save.mutate(form);
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="notify-title">
      <h2 id="notify-title">{m.notify_title()}</h2>
      <div className="card-sub">{m.notify_intro()}</div>
      <div className="grid-2">
        <div className="field">
          <label htmlFor="notify-service">{m.notify_service()}</label>
          <Select
            id="notify-service"
            value={form.service}
            onChange={(service) => change({ service, key: '' })}
            options={[
              { value: '', label: m.notify_off() },
              { value: 'ntfy', label: 'ntfy' },
              { value: 'telegram', label: 'Telegram' },
            ]}
          />
        </div>
        {form.service && <ServiceFields form={form} keySaved={data.keySet && form.service === data.service} onChange={change} />}
      </div>
      {form.service && (
        <fieldset className="checks" style={{ border: 0, padding: 0, margin: 0 }}>
          <legend className="subtitle">{m.notify_kinds()}</legend>
          {KINDS.map((k) => (
            <label className="checkbox" key={k}>
              <input type="checkbox" checked={form.kinds.includes(k)} onChange={(e) => toggle(k, e.target.checked)} />
              {kindName(k)}
            </label>
          ))}
        </fieldset>
      )}
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
      <Footer data={data} changed={JSON.stringify(form) !== JSON.stringify(formOf(data))} saving={save.isPending} />
    </form>
  );
}
