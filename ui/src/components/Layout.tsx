import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { type ReactNode, useEffect } from 'react';
import { type AuthState, api, type Package, post, type SettingsView } from '../api';
import { bytes } from '../format';
import { LANGS, type Lang, pickMsg, setLang, useLang } from '../i18n';
import { useLive } from '../live';
import { msgGroup } from '../msg-groups';
import * as m from '../paraglide/messages';
import type { Stats } from '../stats';
import { CaptchaBanner } from './Captchas';
import { ClipboardNote } from './ClipboardNote';
import { IconDownload, IconFolder, IconKey, IconLink, IconSliders, Logo } from './icons';
import { ThemeSwitch } from './ThemeSwitch';

export function useStats() {
  return useQuery({ queryKey: ['stats'], queryFn: () => api<Stats>(`/stats?utcOffset=${-new Date().getTimezoneOffset()}`), refetchInterval: 30_000 });
}

export function useAuth() {
  return useQuery({ queryKey: ['auth'], queryFn: () => api<AuthState>('/auth/state'), staleTime: Infinity });
}

export function useSettings() {
  return useQuery({ queryKey: ['settings'], queryFn: () => api<SettingsView>('/settings') });
}

/** Only for the page that shows the list: it can be megabytes, and is fetched again with every change. */
export function usePackages(view: 'queue' | 'collector') {
  return useQuery({
    queryKey: ['packages', view],
    queryFn: () => api<Package[]>(`/packages?view=${view}`),
    // Coming back to the page shows the last list at once, until the new one is there.
    gcTime: Number.POSITIVE_INFINITY,
  });
}

function StorageBox() {
  const { data } = useStats();
  if (!data?.storage.length) return null;
  return (
    <div className="storage" role="group" aria-label={m.nav_storageAria()}>
      <div className="storage-title">{m.nav_storage()}</div>
      {data.storage.map((s, i) => {
        const used = s.total - s.free;
        const pct = s.total ? Math.round((used / s.total) * 100) : 0;
        return (
          <div className="storage-row" key={s.label} title={s.path}>
            <div className="line">
              <span>
                {pickMsg(msgGroup.disks, s.label) ?? s.label}
                <span className="sr-only"> {s.path}</span>
              </span>
              <span>
                {bytes(used)} / {bytes(s.total)}
              </span>
            </div>
            <div className="bar">
              <div style={{ width: `${pct}%`, background: i === 0 ? 'var(--accent)' : 'var(--bar-2)' }} />
            </div>
          </div>
        );
      })}
    </div>
  );
}

/** DE | EN | ZH, next to the theme in Switches. */
function LanguageSwitch() {
  const lang = useLang();
  return (
    <div className="segments lang-switch" role="group" aria-label={m.nav_language()}>
      {LANGS.map((l) => (
        <button
          key={l.id}
          type="button"
          className={lang === l.id ? 'on' : undefined}
          aria-pressed={lang === l.id}
          title={l.label}
          lang={l.id}
          onClick={() => setLang(l.id as Lang)}
        >
          {l.id.toUpperCase()}
        </button>
      ))}
    </div>
  );
}

/** Language and theme side by side: in the sidebar and on the login page. */
export function Switches({ className = 'switches' }: { className?: string }) {
  return (
    <div className={className}>
      <LanguageSwitch />
      <ThemeSwitch />
    </div>
  );
}

const releaseUrl = (version: string) => `https://github.com/firsttris/haul/releases/tag/v${version}`;

/** Server, host, version and logout, as in namarr. No logout where Haul has no login of its own: the desktop's window signs in by itself, a reverse proxy signs in for Haul. */
function StatusCard({ connected }: { connected: boolean }) {
  const settings = useSettings();
  const auth = useAuth();
  const qc = useQueryClient();
  const logout = useMutation({ mutationFn: () => post('/auth/logout'), onSuccess: () => qc.invalidateQueries() });
  const version = settings.data?.version;
  const newVersion = settings.data?.newVersion;
  return (
    <div className="status-card">
      <div className="conn">
        <span className="dot" style={{ background: connected ? 'var(--ok)' : 'var(--err)' }} />
        <span role="status">{connected ? m.nav_connected() : m.nav_disconnected()}</span>
      </div>
      <div className="status-host">{location.host}</div>
      {version ? (
        <a className="status-version" href={releaseUrl(version)} target="_blank" rel="noreferrer" title={m.nav_releaseNotes()}>
          {m.nav_version({ version })}
        </a>
      ) : (
        <span className="status-version">{m.nav_version({ version: '…' })}</span>
      )}
      {newVersion && (
        <a className="status-version new" href={releaseUrl(newVersion)} target="_blank" rel="noreferrer">
          {m.nav_newVersion({ version: newVersion })}
        </a>
      )}
      {auth.data && !auth.data.desktop && !auth.data.proxy && (
        <button type="button" className="status-logout" onClick={() => logout.mutate()} disabled={logout.isPending}>
          {m.nav_logout()}
        </button>
      )}
    </div>
  );
}

export function Layout({ children }: { children: ReactNode }) {
  const live = useLive();
  const { queueLinks = 0, collectorLinks = 0 } = useStats().data ?? {};

  return (
    <div className="shell">
      <a className="skip-link" href="#main">
        {m.nav_skip()}
      </a>
      <aside className="sidebar">
        <div className="brand">
          <Logo />
          <div className="brand-name">Haul</div>
        </div>
        <Switches className="switches switches-top" />
        <nav className="nav" aria-label={m.nav_main()}>
          <Link to="/" activeOptions={{ exact: true }} activeProps={{ className: 'active' }}>
            <IconDownload />
            <span className="label">{m.nav_downloads()}</span>
            {queueLinks > 0 && <span className="count">{queueLinks}</span>}
          </Link>
          <Link to="/linksammler" activeProps={{ className: 'active' }}>
            <IconLink />
            <span className="label">{m.nav_collector()}</span>
            {collectorLinks > 0 && <span className="count">{collectorLinks}</span>}
          </Link>
          <Link to="/fertig" search={{ path: '' }} activeOptions={{ includeSearch: false }} activeProps={{ className: 'active' }}>
            <IconFolder />
            <span className="label">{m.nav_done()}</span>
          </Link>
          <Link to="/accounts" activeProps={{ className: 'active' }}>
            <IconKey />
            <span className="label">{m.nav_accounts()}</span>
          </Link>
          <Link to="/einstellungen" activeProps={{ className: 'active' }}>
            <IconSliders />
            <span className="label">{m.nav_settings()}</span>
          </Link>
        </nav>
        <StorageBox />
        <div className="sidebar-foot">
          <Switches />
          <StatusCard connected={live.connected} />
        </div>
      </aside>
      <main className="main" id="main" tabIndex={-1}>
        <CaptchaBanner />
        {children}
      </main>
      <ClipboardNote />
    </div>
  );
}

/** In place of figures while their list is on its way: "0 links" would be wrong. Keeps the line's height. */
export const NOT_YET = '\u00a0';

export function PageHeader({ title, subtitle, children }: { title: string; subtitle?: ReactNode; children?: ReactNode }) {
  // The tab's title names the page; CaptchaBanner keeps its "(n) " in front
  useEffect(() => {
    const count = /^\(\d+\) /.exec(document.title)?.[0] ?? '';
    document.title = count + m.title_page({ page: title });
  }, [title]);
  return (
    <header className="page-header">
      <div className="titles">
        <h1>{title}</h1>
        {subtitle && <div className="subtitle">{subtitle}</div>}
      </div>
      {children}
    </header>
  );
}
