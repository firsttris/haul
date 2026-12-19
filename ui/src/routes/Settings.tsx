import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { api, post, type Settings } from '../api';
import { CaptchaSolverSettings } from '../components/CaptchaSolver';
import { DesktopSettings } from '../components/DesktopSettings';
import { IconLogout } from '../components/icons';
import { PageHeader, useSettings } from '../components/Layout';
import { ProxySettings } from '../components/ProxySettings';
import { ScriptSettings } from '../components/ScriptSettings';
import { VideoSettings } from '../components/VideoSettings';
import { bytes } from '../format';
import { LANGS, type Lang, setLang, useLang } from '../i18n';
import * as m from '../paraglide/messages';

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
      <input id={id} className="input mono" type="number" min={min} max={max} value={value} onChange={(e) => onChange(Number(e.target.value))} />
      {help && <span className="help">{help}</span>}
    </div>
  );
}

type CnlCheck = { ok: boolean; text: string } | null;

/** Checks from *this* browser whether something answers on 127.0.0.1:9666, like a web page would. */
async function checkCnl(): Promise<CnlCheck> {
  // The extension answers Click'n'Load inside the page and sets `jdownloader` like jdcheck.js.
  if ((window as { jdownloader?: unknown }).jdownloader === true) return { ok: true, text: m.settings_cnlExtension() };
  try {
    const res = await fetch('http://127.0.0.1:9666/jdcheck.js', { cache: 'no-store' });
    const body = await res.text();
    if (!body.includes('jdownloader=true')) {
      return { ok: false, text: m.settings_cnlOther({ status: res.status }) };
    }
    const version = /version='([^']*)'/.exec(body)?.[1];
    return {
      ok: true,
      text: version === 'haul-cnl' ? m.settings_cnlForwarder() : m.settings_cnlLocal(),
    };
  } catch {
    return { ok: false, text: m.settings_cnlUnreachable() };
  }
}

function ApiToken({ isSet }: { isSet: boolean }) {
  const [check, setCheck] = useState<CnlCheck>(null);
  const [token, setToken] = useState<string | null>(null);
  const qc = useQueryClient();
  const rotate = useMutation({
    mutationFn: () => post<{ token: string }>('/settings/api-token'),
    onSuccess: (r) => {
      setToken(r.token);
      qc.invalidateQueries({ queryKey: ['settings'] });
    },
  });
  const server = location.origin;
  return (
    <section className="card" aria-labelledby="cnl-title">
      <h2 id="cnl-title">{m.settings_cnlTitle()}</h2>
      <div className="card-sub">
        {m.settings_cnlIntroA()} <span className="mono">127.0.0.1:9666</span> {m.settings_cnlIntroB()} <span className="mono">haul-cnl</span>{' '}
        {m.settings_cnlIntroC()}
      </div>
      {token ? (
        <>
          <div className="notice info">{m.settings_tokenOnce()}</div>
          <div className="token">{token}</div>
          <pre className="code">{`haul-cnl --server ${server} --token ${token}`}</pre>
        </>
      ) : (
        <div className="subtitle" style={{ fontSize: 13 }}>
          {isSet ? m.settings_tokenSet() : m.settings_tokenNone()}
        </div>
      )}
      <pre className="code">{`${m.settings_sshComment()}\nssh -N -L 9666:localhost:9666 ${location.hostname}`}</pre>
      {check && (
        <div className={check.ok ? 'notice info' : 'notice'} role="status">
          {check.text}
        </div>
      )}
      <div className="toolbar">
        <button type="button" className="btn small" onClick={async () => setCheck(await checkCnl())}>
          {m.settings_cnlTest()}
        </button>
        <button
          type="button"
          className="btn small"
          onClick={() => (!isSet || confirm(m.settings_confirmNewToken())) && rotate.mutate()}
          disabled={rotate.isPending}
        >
          {isSet ? m.settings_newToken() : m.settings_createToken()}
        </button>
      </div>
    </section>
  );
}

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

/** Set by Haul's browser extension on Haul's own pages (extension/src/captcha-page.ts). */
const EXTENSION_MARK = 'data-haul-extension';

/** Whether Haul's browser extension runs in this browser; it marks the page shortly after load. */
function useExtension(): boolean {
  const [found, setFound] = useState(() => document.documentElement.hasAttribute(EXTENSION_MARK));
  useEffect(() => {
    if (found) return;
    const observer = new MutationObserver(() => setFound(document.documentElement.hasAttribute(EXTENSION_MARK)));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: [EXTENSION_MARK] });
    return () => observer.disconnect();
  }, [found]);
  return found;
}

function Captchas() {
  const [permission, setPermission] = useState(() => ('Notification' in window ? Notification.permission : 'denied'));
  const extension = useExtension();
  return (
    <section className="card" id="captchas" aria-labelledby="captcha-title">
      <h2 id="captcha-title">{m.captcha_title()}</h2>
      <div className="card-sub">{m.captcha_intro()}</div>
      {extension ? (
        <div className="notice info" role="status">
          {m.captcha_extensionFound()}
        </div>
      ) : (
        <>
          <ol className="steps">
            <li>
              {m.captcha_extensionStep()}{' '}
              <a href="https://firsttris.github.io/haul/browser-extension.html" target="_blank" rel="noreferrer">
                {m.captcha_extensionDocs()}
              </a>
            </li>
          </ol>
          <span className="subtitle">{m.captcha_alternative()}</span>
          <ol className="steps">
            <li>{m.captcha_step1()}</li>
            <li>
              {m.captcha_step2()}{' '}
              <a href="/api/captcha/haul-captcha.user.js" target="_blank" rel="noreferrer">
                {m.captcha_install()}
              </a>
            </li>
          </ol>
        </>
      )}
      <span className="subtitle">{m.captcha_step3()}</span>
      <div className="toolbar">
        <span className="subtitle" style={{ fontSize: 13 }}>
          {m.captcha_notifications()}:{' '}
          {permission === 'granted' ? m.captcha_notificationsOn() : permission === 'denied' ? m.captcha_notificationsBlocked() : ''}
        </span>
        {permission === 'default' && (
          <button type="button" className="btn small" onClick={async () => setPermission(await Notification.requestPermission())}>
            {m.captcha_notificationsEnable()}
          </button>
        )}
      </div>
    </section>
  );
}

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

/** The archive password list; saved on its own, so the settings form never overwrites a
 *  password extraction just added (see db::ARCHIVE_PASSWORDS). */
function ArchivePasswords() {
  const qc = useQueryClient();
  const { data } = useQuery({
    queryKey: ['settings', 'archive-passwords'],
    queryFn: () => api<{ passwords: string[] }>('/settings/archive-passwords'),
  });
  const [text, setText] = useState<string | null>(null);
  const saved = data?.passwords.join('\n') ?? '';
  const save = useMutation({
    mutationFn: (passwords: string[]) => api<{ passwords: string[] }>('/settings/archive-passwords', { method: 'PUT', body: { passwords } }),
    onSuccess: (r) => {
      qc.setQueryData(['settings', 'archive-passwords'], r);
      setText(null);
    },
  });
  // Untouched, the field follows the server (a password found while extracting shows up).
  const value = text ?? saved;
  const count = value.split('\n').filter((l) => l.trim()).length;
  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate(value.split('\n'));
  }
  return (
    <form className="card" id="archive-passwords" onSubmit={submit} aria-labelledby="apw-title">
      <h2 id="apw-title">{m.settings_archivePasswords()}</h2>
      <div className="card-sub">{m.settings_archivePasswordsIntro()}</div>
      <div className="field">
        <label htmlFor="apw">{m.settings_archivePasswordsLabel()}</label>
        <textarea
          id="apw"
          className="textarea mono"
          style={{ minHeight: 96 }}
          autoComplete="off"
          spellCheck={false}
          value={value}
          onChange={(e) => setText(e.target.value)}
        />
      </div>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
      <div className="toolbar">
        <span className="subtitle" style={{ fontSize: 13 }}>
          {m.settings_archivePasswordsCount({ n: count })}
        </span>
        <div className="spacer" />
        {save.isSuccess && text === null && (
          <span className="subtitle" style={{ fontSize: 13 }}>
            {m.settings_saved()}
          </span>
        )}
        <button type="submit" className="btn primary small" disabled={save.isPending || text === null}>
          {m.common_save()}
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
        <select id="lang" className="select" aria-labelledby="lang-title" value={lang} onChange={(e) => setLang(e.target.value as Lang)}>
          {LANGS.map((l) => (
            <option key={l.id} value={l.id}>
              {l.label}
            </option>
          ))}
        </select>
        <span className="help">{m.settings_languageHelp()}</span>
      </div>
    </section>
  );
}

export function SettingsPage() {
  const { data } = useSettings();
  const [s, setS] = useState<Settings | null>(null);
  useEffect(() => {
    if (data && !s) setS(data);
  }, [data, s]);
  const save = useMutation({ mutationFn: (body: Settings) => api<Settings>('/settings', { method: 'PUT', body }), onSuccess: setS });

  if (!data || !s) return <PageHeader title={m.settings_title()} />;
  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => setS({ ...s, [k]: v });
  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate(s!);
  }

  return (
    <>
      <PageHeader title={m.settings_title()} subtitle={`Haul ${data.version}`} />
      <div className="content">
        <form className="card" onSubmit={submit} aria-labelledby="dl-title">
          <h2 id="dl-title">{m.settings_downloads()}</h2>
          <div className="grid-4">
            <NumberField id="par" label={m.settings_parallel()} value={s.maxParallel} min={1} max={20} onChange={(v) => set('maxParallel', v)} />
            <NumberField
              id="conn"
              label={m.settings_connections()}
              value={s.connectionsPerFile}
              min={1}
              max={16}
              onChange={(v) => set('connectionsPerFile', v)}
            />
            <NumberField
              id="limit"
              label={m.settings_limit()}
              help={s.speedLimitKib > 0 ? `${m.settings_limitHelp()} · ${s.speedLimitKib} KiB/s = ${bytes(s.speedLimitKib * 1024)}/s` : m.settings_limitHelp()}
              value={s.speedLimitKib}
              min={0}
              onChange={(v) => set('speedLimitKib', v)}
            />
            <NumberField id="retries" label={m.settings_retries()} value={s.maxRetries} min={0} max={50} onChange={(v) => set('maxRetries', v)} />
          </div>
          <div className="checks">
            <label className="checkbox">
              <input type="checkbox" checked={s.autoExtract} onChange={(e) => set('autoExtract', e.target.checked)} />
              {m.settings_autoExtract()}
            </label>
            <label className="checkbox">
              <input type="checkbox" checked={s.deleteArchives} onChange={(e) => set('deleteArchives', e.target.checked)} />
              {m.settings_deleteArchives()}
            </label>
            <label className="checkbox">
              <input type="checkbox" checked={s.removeArchiveDownloads} onChange={(e) => set('removeArchiveDownloads', e.target.checked)} />
              {m.settings_removeArchiveDownloads()}
            </label>
            <label className="checkbox">
              <input type="checkbox" checked={s.askArchivePassword} onChange={(e) => set('askArchivePassword', e.target.checked)} />
              {m.settings_askArchivePassword()}
            </label>
            <label className="checkbox">
              <input type="checkbox" checked={s.verifyChecksums} onChange={(e) => set('verifyChecksums', e.target.checked)} />
              {m.settings_verifyChecksums()}
            </label>
          </div>
          {save.error && (
            <div className="notice" role="alert">
              {save.error.message}
            </div>
          )}
          <div className="toolbar">
            <div className="spacer" />
            <span className="subtitle" style={{ fontSize: 13 }} role="status">
              {save.isSuccess && m.settings_saved()}
            </span>
            <button type="submit" className="btn primary small" disabled={save.isPending}>
              {m.common_save()}
            </button>
          </div>
        </form>

        <section className="card" aria-labelledby="paths-title">
          <h2 id="paths-title">{m.settings_folders()}</h2>
          <div className="list">
            {[
              [m.settings_tmpDir(), data.tmpDir],
              [m.settings_doneDir(), data.doneDir],
              [m.settings_pluginDir(), data.pluginDir],
              [m.settings_extractors(), data.extractors.length ? data.extractors.join(', ') : m.settings_noExtractor()],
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

        <ArchivePasswords />
        <VideoSettings s={s} onChange={(patch) => setS({ ...s, ...patch })} onSave={() => save.mutate(s)} saving={save.isPending} />
        <ProxySettings s={s} onChange={(patch) => setS({ ...s, ...patch })} onSave={() => save.mutate(s)} saving={save.isPending} />
        <ScriptSettings s={s} onChange={(patch) => setS({ ...s, ...patch })} onSave={() => save.mutate(s)} saving={save.isPending} />
        <Language />
        <Captchas />
        <CaptchaSolverSettings />
        <CloudflareSolver
          s={s}
          env={data.cloudflareSolverEnv}
          onChange={(v) => set('cloudflareSolver', v)}
          onSave={() => save.mutate(s)}
          saving={save.isPending}
        />
        <ApiToken isSet={data.apiTokenSet} />
        {data.autostart === null ? <Password /> : <DesktopSettings autostart={data.autostart} clipboard={data.clipboard} />}
      </div>
    </>
  );
}
