import { useMutation, useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { api, type PluginList, post } from '../api';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';
import { IconRefresh } from './icons';
import { searchPlugins } from './plugin-search';

type Plugin = PluginList['plugins'][number];

function PluginDetails({ p }: { p: Plugin }) {
  return (
    <div className="grow">
      <span className="title">
        {p.name} <span className="pill">v{p.version}</span>
      </span>
      {p.multihoster ? (
        <span className="sub">{m.accounts_multihoster()}</span>
      ) : (
        p.domains && p.domains.length > 0 && <span className="sub wrap-any">{m.accounts_supports({ domains: p.domains.join(', ') })}</span>
      )}
      <span className="sub mono wrap-any">{p.file}</span>
      {p.replaces && (
        <span className="sub" style={{ color: p.replaces.newer ? 'var(--err)' : undefined }}>
          {p.replaces.newer ? m.accounts_replacesNewer({ builtin: p.replaces.version, own: p.version }) : m.accounts_replaces({ builtin: p.replaces.version })}
        </span>
      )}
      {p.matches.length > 0 && (
        <details className="patterns">
          <summary>{m.accounts_patterns({ n: p.matches.length })}</summary>
          <ul>
            {p.matches.map((re) => (
              <li key={re.source} className="mono wrap-any">{`/${re.source}/${re.flags}`}</li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

function PluginRow({ p }: { p: Plugin }) {
  const account = p.hasCheckAccount ? `${m.accounts_noAccountNeeded()} · ${m.accounts_accountPossible()}` : m.accounts_noAccountNeeded();
  return (
    <div className="list-row plugin-row">
      <PluginDetails p={p} />
      <div className="plugin-meta">
        <span className="pill">{p.builtin ? m.accounts_builtin() : m.accounts_custom()}</span>
        <span className="subtitle" style={{ fontSize: 13 }}>
          {p.accountRequired ? m.accounts_premiumRequired() : account}
        </span>
      </div>
    </div>
  );
}

/** The plugins, folded until one searches or opens them; what needs attention is always shown:
 *  plugins that do not load, and own ones older than the built-in. */
export function PluginSection() {
  const { data } = useQuery({ queryKey: ['plugins'], queryFn: () => api<PluginList>('/plugins') });
  const reload = useMutation({ mutationFn: () => post<PluginList>('/plugins/reload') });
  const [text, setText] = useState('');
  const [open, setOpen] = useState(false);
  const plugins = data?.plugins ?? [];
  const folded = !open && !text.trim();
  const found = folded ? plugins.filter((p) => p.replaces?.newer) : searchPlugins(plugins, text);
  return (
    <section className="card" aria-labelledby="plugins-title">
      <div className="toolbar">
        <h2 id="plugins-title">{m.accounts_plugins()}</h2>
        <div className="spacer" />
        <input
          type="search"
          className="input search"
          aria-label={m.accounts_pluginSearch()}
          placeholder={m.accounts_pluginSearchPlaceholder()}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <button type="button" className="btn small" onClick={() => reload.mutate()} disabled={reload.isPending}>
          <IconRefresh size={16} />
          {m.accounts_reload()}
        </button>
      </div>
      {data?.errors.map((e) => (
        <div className="notice" key={e.file}>
          <span className="mono">{e.file}</span>: {localize(e.error)}
        </div>
      ))}
      {plugins.length > 0 && !text.trim() && (
        <button type="button" className="btn small" style={{ alignSelf: 'flex-start' }} aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? m.accounts_pluginHide() : m.accounts_pluginShow({ n: plugins.length })}
        </button>
      )}
      {found.length > 0 && (
        <div className="list">
          {found.map((p) => (
            <PluginRow key={p.id} p={p} />
          ))}
        </div>
      )}
      {data && plugins.length === 0 && <div className="subtitle">{m.accounts_noPlugins()}</div>}
      {plugins.length > 0 && !folded && found.length === 0 && <div className="subtitle">{m.accounts_pluginNone()}</div>}
    </section>
  );
}
