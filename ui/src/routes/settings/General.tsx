import { useMutation, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { post, type SettingsView } from '../../api';
import { DesktopSettings } from '../../components/DesktopSettings';
import { IconLogout } from '../../components/icons';
import { Select } from '../../components/Select';
import { LANGS, type Lang, setLang, useLang } from '../../i18n';
import * as m from '../../paraglide/messages';

function Password() {
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const change = useMutation({
    mutationFn: () => post('/auth/password', { current, new: next }),
    onSuccess: () => {
      setCurrent('');
      setNext('');
    },
  });
  const qc = useQueryClient();
  const logout = useMutation({ mutationFn: () => post('/auth/logout'), onSuccess: () => qc.invalidateQueries() });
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
        <div className="spacer" />
        <button type="button" className="btn small" onClick={() => logout.mutate()} disabled={logout.isPending}>
          <IconLogout size={16} />
          {m.settings_logout()}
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
  return (
    <section className="card" aria-labelledby="about-title">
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
    </section>
  );
}

export function GeneralSection({ data }: { data: SettingsView }) {
  return (
    <>
      <Language />
      {data.autostart === null ? <Password /> : <DesktopSettings autostart={data.autostart} clipboard={data.clipboard} />}
      <About data={data} />
    </>
  );
}
