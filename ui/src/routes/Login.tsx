import { useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { post } from '../api';
import { Logo } from '../components/icons';
import { LanguageSwitch } from '../components/Layout';
import * as m from '../paraglide/messages';

/** Desktop mode without the window's session (another browser, an old window): no login to type. */
function DesktopOnly() {
  return (
    <div className="login">
      <div className="card">
        <div className="brand" style={{ padding: 0 }}>
          <Logo />
          {/* i18n-ignore: the name of the app */}
          <div className="brand-name">Haul</div>
          <LanguageSwitch />
        </div>
        <p>{m.login_desktop()}</p>
      </div>
    </div>
  );
}

export function Login({ setup, desktop }: { setup: boolean; desktop: boolean }) {
  const qc = useQueryClient();
  const [user, setUser] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (desktop) return <DesktopOnly />;

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await post(setup ? '/auth/setup' : '/auth/login', { user, password });
      await qc.invalidateQueries();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="login">
      <form onSubmit={submit}>
        <div className="brand" style={{ padding: 0 }}>
          <Logo />
          <div className="brand-name">Haul</div>
          <LanguageSwitch />
        </div>
        <h1 className="subtitle">{setup ? m.login_setup() : m.login_title()}</h1>
        <div className="field">
          <label htmlFor="user">{m.login_userName()}</label>
          <input
            id="user"
            name="username"
            className="input"
            autoComplete="username"
            autoCapitalize="off"
            spellCheck={false}
            value={user}
            onChange={(e) => setUser(e.target.value)}
            required
          />
        </div>
        <div className="field">
          <label htmlFor="password">{m.common_password()}</label>
          <input
            id="password"
            className="input"
            type="password"
            autoComplete={setup ? 'new-password' : 'current-password'}
            minLength={setup ? 8 : undefined}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            required
          />
          {setup && <span className="help">{m.login_minLength()}</span>}
        </div>
        {error && (
          <div className="notice" role="alert">
            {error}
          </div>
        )}
        <button className="btn primary" type="submit" disabled={busy}>
          {setup ? m.login_createUser() : m.login_submit()}
        </button>
      </form>
    </div>
  );
}
