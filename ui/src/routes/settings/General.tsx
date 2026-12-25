import { useMutation, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { post, type SettingsView } from '../../api';
import { Backup } from '../../components/Backup';
import { DesktopSettings } from '../../components/DesktopSettings';
import { useAuth } from '../../components/Layout';
import { Select } from '../../components/Select';
import { LANGS, type Lang, setLang, useLang } from '../../i18n';
import * as m from '../../paraglide/messages';
import { useSettingsForm } from './form';
import { SaveBar, SettingCheck } from './SaveBar';

function Password() {
  const qc = useQueryClient();
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const change = useMutation({
    mutationFn: () => post('/auth/password', { current, new: next }),
    onSuccess: () => {
      setCurrent('');
      setNext('');
      // The server ended every session with the password change: back to the login.
      void qc.invalidateQueries({ queryKey: ['auth'] });
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    change.mutate();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="pw-title">
      <h2 id="pw-title">{m.settings_loginTitle()}</h2>
      <div className="grid-2">
        <div className="field">
          <label htmlFor="pw-cur">{m.settings_currentPassword()}</label>
          <input
            id="pw-cur"
            className="input"
            type="password"
            autoComplete="current-password"
            value={current}
            onChange={(e) => setCurrent(e.target.value)}
            required
          />
        </div>
        <div className="field">
          <label htmlFor="pw-new">{m.settings_newPassword()}</label>
          <input
            id="pw-new"
            className="input"
            type="password"
            autoComplete="new-password"
            minLength={8}
            value={next}
            onChange={(e) => setNext(e.target.value)}
            required
          />
        </div>
      </div>
      {change.error && (
        <div className="notice" role="alert">
          {change.error.message}
        </div>
      )}
      {change.isSuccess && (
        <div className="notice info" role="status">
          {m.settings_passwordChanged()}
        </div>
      )}
      <div className="toolbar">
        <button type="submit" className="btn small" disabled={change.isPending}>
          {m.settings_changePassword()}
        </button>
      </div>
    </form>
  );
}

function Language() {
  const lang = useLang();
  return (
    <section className="card" aria-labelledby="lang-title">
      <h2 id="lang-title">{m.settings_language()}</h2>
      <div className="field" style={{ maxWidth: 320 }}>
        <Select
          id="lang"
          aria-labelledby="lang-title"
          aria-describedby="lang-help"
          value={lang}
          onChange={(l) => setLang(l as Lang)}
          options={LANGS.map((l) => ({ value: l.id, label: l.label }))}
        />
        <span className="help" id="lang-help">
          {m.settings_languageHelp()}
        </span>
      </div>
    </section>
  );
}

function About({ data }: { data: SettingsView }) {
  const form = useSettingsForm();
  function submit(e: FormEvent) {
    e.preventDefault();
    form.save();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="about-title">
      <h2 id="about-title">{m.settings_aboutTitle()}</h2>
      <div className="list">
        {[
          [m.settings_version(), data.version],
          [m.settings_pluginDir(), data.pluginDir],
        ].map(([k, v]) => (
          <div className="list-row" key={k}>
            <div className="grow">
              <span className="title">{k}</span>
            </div>
            <span className="mono cell-mono">{v}</span>
          </div>
        ))}
      </div>
      <SettingCheck form={form} name="checkVersion" label={m.settings_checkVersion()} />
      <SaveBar form={form} />
    </form>
  );
}

export function GeneralSection({ data }: { data: SettingsView }) {
  const proxy = useAuth().data?.proxy;
  return (
    <>
      <Language />
      {data.autostart !== null && <DesktopSettings autostart={data.autostart} clipboard={data.clipboard} />}
      {data.autostart === null && !proxy && <Password />}
      <Backup own={data.autostart === null && !proxy} />
      <About data={data} />
    </>
  );
}
