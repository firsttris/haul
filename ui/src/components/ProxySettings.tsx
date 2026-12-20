import { useMutation, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { api, type ProxyProfile, post, type Settings } from '../api';
import * as m from '../paraglide/messages';
import { IconTrash } from './icons';
import { useProxies } from './ProxyPicker';

type Draft = { name: string; url: string; username: string; password: string };
const EMPTY: Draft = { name: '', url: '', username: '', password: '' };

/** Settings → Proxies: named HTTP proxies (for instance one per VPN container) and the profile
 * new packages use by default. A package picks its profile when it is added. */
// biome-ignore lint/complexity/noExcessiveLinesPerFunction: longer before the check, split in a pull request of its own
export function ProxySettings({
  s,
  onChange,
  onSave,
  saving,
}: {
  s: Settings;
  onChange: (patch: Partial<Settings>) => void;
  onSave: () => void;
  saving: boolean;
}) {
  const qc = useQueryClient();
  const { data: proxies } = useProxies();
  // `null`: adding a new profile; a number: editing that one.
  const [editing, setEditing] = useState<number | null>(null);
  const [draft, setDraft] = useState<Draft>(EMPTY);
  const done = () => {
    setEditing(null);
    setDraft(EMPTY);
    qc.invalidateQueries({ queryKey: ['proxies'] });
    qc.invalidateQueries({ queryKey: ['settings'] });
  };
  const save = useMutation({
    mutationFn: () => {
      // On an edit an empty password field keeps the stored one.
      const body = { name: draft.name, url: draft.url, username: draft.username, password: draft.password || (editing === null ? '' : undefined) };
      return editing === null ? post('/proxies', body) : api(`/proxies/${editing}`, { method: 'PATCH', body });
    },
    onSuccess: done,
  });
  const remove = useMutation({ mutationFn: (id: number) => api(`/proxies/${id}`, { method: 'DELETE' }), onSuccess: done });
  const [adding, setAdding] = useState(false);

  function edit(p: ProxyProfile) {
    setEditing(p.id);
    setAdding(true);
    setDraft({ name: p.name, url: p.url, username: p.username ?? '', password: '' });
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate();
  }
  const set = (k: keyof Draft, v: string) => setDraft({ ...draft, [k]: v });
  const error = save.error ?? remove.error;

  return (
    <section className="card" id="proxies" aria-labelledby="proxy-title">
      <h2 id="proxy-title">{m.proxy_title()}</h2>
      <div className="card-sub">{m.proxy_intro()}</div>
      {proxies && proxies.length > 0 && (
        <div className="list">
          {proxies.map((p) => (
            <div className="list-row" key={p.id}>
              <div className="grow">
                <span className="title">{p.name}</span>
                <div className="subtitle mono" style={{ fontSize: 13 }}>
                  {p.url}
                  {p.username && ` · ${p.username}`}
                </div>
              </div>
              <button type="button" className="btn small" onClick={() => edit(p)}>
                {m.proxy_editButton()}
              </button>
              <button
                type="button"
                className="icon-btn"
                aria-label={m.proxy_remove({ name: p.name })}
                title={m.proxy_remove({ name: p.name })}
                onClick={() => confirm(m.proxy_confirmRemove({ name: p.name })) && remove.mutate(p.id)}
              >
                <IconTrash size={16} />
              </button>
            </div>
          ))}
        </div>
      )}
      {adding ? (
        <form onSubmit={submit} aria-label={editing === null ? m.proxy_add() : m.proxy_edit()}>
          <div className="grid-2">
            <div className="field">
              <label htmlFor="proxy-name">{m.proxy_name()}</label>
              <input
                id="proxy-name"
                className="input"
                required
                placeholder={m.proxy_namePlaceholder()}
                value={draft.name}
                onChange={(e) => set('name', e.target.value)}
              />
            </div>
            <div className="field">
              <label htmlFor="proxy-url">{m.proxy_url()}</label>
              <input
                id="proxy-url"
                className="input mono"
                required
                placeholder={m.proxy_urlPlaceholder()}
                spellCheck={false}
                autoCapitalize="off"
                value={draft.url}
                onChange={(e) => set('url', e.target.value)}
              />
            </div>
          </div>
          <div className="grid-2">
            <div className="field">
              <label htmlFor="proxy-user">{m.proxy_username()}</label>
              <input id="proxy-user" className="input" autoComplete="off" value={draft.username} onChange={(e) => set('username', e.target.value)} />
            </div>
            <div className="field">
              <label htmlFor="proxy-pass">{m.proxy_password()}</label>
              <input
                id="proxy-pass"
                className="input"
                type="password"
                autoComplete="new-password"
                placeholder={editing !== null ? m.proxy_passwordKeep() : ''}
                value={draft.password}
                onChange={(e) => set('password', e.target.value)}
              />
            </div>
          </div>
          <div className="toolbar">
            <div className="spacer" />
            <button
              type="button"
              className="btn small"
              onClick={() => {
                setAdding(false);
                setEditing(null);
                setDraft(EMPTY);
              }}
            >
              {m.common_cancel()}
            </button>
            <button type="submit" className="btn primary small" disabled={save.isPending}>
              {m.common_save()}
            </button>
          </div>
        </form>
      ) : (
        <div className="toolbar">
          <button type="button" className="btn small" onClick={() => setAdding(true)}>
            {m.proxy_add()}
          </button>
        </div>
      )}
      {error && (
        <div className="notice" role="alert">
          {error.message}
        </div>
      )}
      {proxies && proxies.length > 0 && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            onSave();
          }}
        >
          <div className="field">
            <label htmlFor="proxy-default">{m.proxy_default()}</label>
            <select
              id="proxy-default"
              className="select"
              value={s.defaultProxy ?? 0}
              onChange={(e) => onChange({ defaultProxy: Number(e.target.value) || null })}
            >
              <option value={0}>{m.proxy_direct()}</option>
              {proxies.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <span className="help">{m.proxy_defaultHelp()}</span>
          </div>
          <div className="toolbar">
            <div className="spacer" />
            <button type="submit" className="btn primary small" disabled={saving}>
              {m.common_save()}
            </button>
          </div>
        </form>
      )}
      <span className="help">{m.proxy_limits()}</span>
    </section>
  );
}
