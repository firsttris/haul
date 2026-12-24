import { useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { post } from '../api';
import { Logo } from '../components/icons';
import { Switches } from '../components/Layout';
import * as m from '../paraglide/messages';

/** The card of the login page, as in namarr: name, language and theme, then the content. */
function Card({ children, onSubmit }: { children: ReactNode; onSubmit?: (e: FormEvent) => void }) {
  const head = (
    <>
      <div className="login-head">
        <Logo />
        {/* i18n-ignore: the name of the app */}
        <div className="brand-name">Haul</div>
      </div>
      <Switches />
    </>
  );
  return (
    <main className="login">
      {onSubmit ? (
        <form className="login-card" onSubmit={onSubmit}>
          {head}
          {children}
        </form>
      ) : (
        <div className="login-card">
          {head}
          {children}
        </div>
      )}
    </main>
  );
}

/** Where the log is, by the ways to install Haul (docs/installation.md, docs/nas.md). */
const LOG_MENUS = [
  { system: 'Synology', menu: () => m.login_setupCodeSynology() },
  { system: 'Unraid', menu: () => 'Docker › haul › Logs' },
  { system: 'TrueNAS', menu: () => 'Apps › haul › Workloads › View Logs' },
  { system: 'Portainer', menu: () => 'Containers › haul › Logs' },
];
const LOG_COMMANDS = [
  { system: 'Docker', command: 'docker logs haul' },
  { system: 'Podman', command: 'podman logs haul' },
  { system: 'Linux', command: 'sudo journalctl -u haul' },
];

function LogPlaces() {
  return (
    <dl className="log-places">
      {LOG_MENUS.map(({ system, menu }) => (
        <div key={system}>
          <dt>{system}</dt>
          <dd>{menu()}</dd>
        </div>
      ))}
      {LOG_COMMANDS.map(({ system, command }) => (
        <div key={system}>
          <dt>{system}</dt>
          <dd>
            <code>{command}</code>
          </dd>
        </div>
      ))}
    </dl>
  );
}

function SetupCode({ code, onChange }: { code: string; onChange: (code: string) => void }) {
  return (
    <div className="field">
      <label htmlFor="setup-code">{m.login_setupCode()}</label>
      <input
        id="setup-code"
        name="setup-code"
        className="input mono"
        placeholder="XXXX-XXXX-XXXX"
        autoComplete="off"
        autoCapitalize="characters"
        spellCheck={false}
        aria-describedby="setup-code-help"
        value={code}
        onChange={(e) => onChange(e.target.value)}
        required
      />
      <div className="help" id="setup-code-help">
        {m.login_setupCodeWhere()}
        <LogPlaces />
      </div>
    </div>
  );
}

export function Login({ setup, desktop }: { setup: boolean; desktop: boolean }) {
  const qc = useQueryClient();
  const [user, setUser] = useState('');
  const [password, setPassword] = useState('');
  const [code, setCode] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Desktop mode without the window's session (another browser, an old window): no login to type
  if (desktop)
    return (
      <Card>
        <p>{m.login_desktop()}</p>
      </Card>
    );

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await (setup ? post('/auth/setup', { user, password, code }) : post('/auth/login', { user, password }));
      await qc.invalidateQueries();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card onSubmit={submit}>
      <div className="login-title">
        <h1>{setup ? m.login_setup() : m.login_title()}</h1>
        {setup && <p>{m.login_setupHint()}</p>}
      </div>
      {setup && <SetupCode code={code} onChange={setCode} />}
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
          name="password"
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
    </Card>
  );
}
