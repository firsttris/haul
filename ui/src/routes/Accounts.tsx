import { useMutation, useQuery } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { accountName } from '../account-name';
import { type Account, api, type PluginList, post } from '../api';
import { IconRefresh, IconTrash } from '../components/icons';
import { PageHeader } from '../components/Layout';
import { MultihosterOrder } from '../components/MultihosterOrder';
import { PluginSection } from '../components/PluginSection';
import { Select } from '../components/Select';
import { bytes, date, dateTime } from '../format';
import { localize, pickMsg, pluginText, useLang } from '../i18n';
import { msgGroup } from '../msg-groups';
import * as m from '../paraglide/messages';

const statusColor: Record<Account['status'], string> = {
  unchecked: 'var(--muted-2)',
  checking: 'var(--accent)',
  valid: 'var(--ok)',
  invalid: 'var(--err)',
  error: 'var(--err)',
};

function AddAccount({ plugins }: { plugins: PluginList['plugins'] }) {
  const lang = useLang();
  const withAccounts = plugins.filter((p) => p.accountRequired || p.hasCheckAccount);
  const [pluginId, setPluginId] = useState('');
  const [user, setUser] = useState('');
  const [secret, setSecret] = useState('');
  const add = useMutation({
    mutationFn: () => post('/accounts', { pluginId: pluginId || withAccounts[0]?.id, user, secret }),
    onSuccess: () => {
      setUser('');
      setSecret('');
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    add.mutate();
  }
  if (withAccounts.length === 0) return null;
  const selected = withAccounts.find((p) => p.id === pluginId) ?? withAccounts[0];
  const form = selected.account ?? {};
  return (
    <form className="card" onSubmit={submit}>
      <h2>{m.accounts_add()}</h2>
      <div className="card-sub">
        {pluginText(form.help, lang) ?? m.accounts_defaultHelp()} {m.accounts_encrypted()}
      </div>
      <div className={`grid-add${form.secretMultiline ? ' multiline' : ''}`}>
        <div className="field">
          <label htmlFor="acc-plugin">{m.accounts_hoster()}</label>
          <Select
            id="acc-plugin"
            value={pluginId || withAccounts[0]?.id}
            onChange={setPluginId}
            options={withAccounts.map((p) => ({ value: p.id, label: p.name }))}
          />
        </div>
        <div className="field">
          <label htmlFor="acc-user">{pluginText(form.userLabel, lang) ?? m.common_user()}</label>
          <input
            id="acc-user"
            className="input"
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            value={user}
            onChange={(e) => setUser(e.target.value)}
          />
        </div>
        {!form.secretMultiline && (
          <div className="field">
            <label htmlFor="acc-secret">{pluginText(form.secretLabel, lang) ?? m.common_password()}</label>
            <input
              id="acc-secret"
              className="input"
              type="password"
              autoComplete="new-password"
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              required
            />
          </div>
        )}
        <button type="submit" className="btn primary" disabled={add.isPending}>
          {m.common_add()}
        </button>
      </div>
      {form.secretMultiline && (
        <div className="field">
          <label htmlFor="acc-secret">{pluginText(form.secretLabel, lang) ?? m.common_password()}</label>
          <textarea
            id="acc-secret"
            className="textarea mono secret-area"
            placeholder="…"
            autoComplete="off"
            spellCheck={false}
            value={secret}
            onChange={(e) => setSecret(e.target.value)}
            required
          />
        </div>
      )}
      {add.error && (
        <div className="notice" role="alert">
          {add.error.message}
        </div>
      )}
    </form>
  );
}

function EditSecret({ account, label, multiline, onDone }: { account: Account; label: string; multiline?: boolean; onDone: () => void }) {
  const [secret, setSecret] = useState('');
  const save = useMutation({
    mutationFn: () => api(`/accounts/${account.id}`, { method: 'PATCH', body: { secret } }),
    onSuccess: onDone,
  });
  return (
    <form
      className="toolbar"
      style={{ width: '100%' }}
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate();
      }}
    >
      <label htmlFor={`secret-${account.id}`} className="subtitle" style={{ fontSize: 13 }}>
        {m.accounts_newSecret({ label })}
      </label>
      {multiline ? (
        <textarea
          id={`secret-${account.id}`}
          className="textarea mono secret-area"
          placeholder="…"
          style={{ flex: '1 1 100%' }}
          autoComplete="off"
          spellCheck={false}
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
          required
        />
      ) : (
        <input
          id={`secret-${account.id}`}
          className="input"
          style={{ flex: 1, minWidth: 200 }}
          type="password"
          autoComplete="new-password"
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
          required
        />
      )}
      <button type="submit" className="btn small primary" disabled={save.isPending}>
        {m.accounts_saveAndCheck()}
      </button>
      <button type="button" className="btn small" onClick={onDone}>
        {m.common_cancel()}
      </button>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
    </form>
  );
}

export function AccountsPage() {
  const lang = useLang();
  const [editing, setEditing] = useState<number | null>(null);
  const accounts = useQuery({ queryKey: ['accounts'], queryFn: () => api<Account[]>('/accounts') });
  const plugins = useQuery({ queryKey: ['plugins'], queryFn: () => api<PluginList>('/plugins') });
  const act = useMutation({
    mutationFn: ({ path, method, body }: { path: string; method?: string; body?: unknown }) => api(path, { method: method ?? 'POST', body }),
  });

  return (
    <>
      <PageHeader title={m.accounts_title()} subtitle={m.accounts_subtitle()} />
      <div className="content">
        <section className="card" aria-labelledby="acc-title">
          <h2 id="acc-title">{m.accounts_list()}</h2>
          {accounts.data?.length === 0 && <div className="subtitle">{m.accounts_none()}</div>}
          <div className="list">
            {accounts.data?.map((a) => {
              const s = { label: pickMsg(msgGroup.accounts_status, a.status), color: statusColor[a.status] };
              const name = accountName(a);
              return (
                <div className="list-row" key={a.id}>
                  <div className="grow">
                    <span className="title">{name}</span>
                    <span className="sub">
                      {a.premium === true ? m.accounts_premium() : a.premium === false ? m.accounts_noPremium() : m.accounts_typeUnknown()}
                      {a.validUntil ? m.accounts_until({ date: date(a.validUntil) }) : ''}
                      {a.trafficLeft !== null ? m.accounts_trafficLeft({ amount: bytes(a.trafficLeft) }) : ''}
                      {a.checkedAt ? m.accounts_checked({ when: dateTime(a.checkedAt) }) : ''}
                    </span>
                    {a.hosts.length > 0 && (
                      <details className="patterns">
                        <summary>{m.accounts_multihosterHosts({ n: a.hosts.length })}</summary>
                        <span className="sub wrap-any">{a.hosts.join(', ')}</span>
                      </details>
                    )}
                    {a.error && (
                      <span className="sub" style={{ color: 'var(--err)' }}>
                        {localize(a.error)}
                      </span>
                    )}
                  </div>
                  <div className="status" style={{ color: s.color }}>
                    <span className="dot" style={{ background: s.color }} />
                    <span>{s.label}</span>
                  </div>
                  <label className="checkbox">
                    <input
                      type="checkbox"
                      checked={a.enabled}
                      onChange={(e) => act.mutate({ path: `/accounts/${a.id}`, method: 'PATCH', body: { enabled: e.target.checked } })}
                    />
                    {m.accounts_enabled()}
                  </label>
                  <button type="button" className="btn small" onClick={() => setEditing(editing === a.id ? null : a.id)}>
                    {m.accounts_changeLogin()}
                  </button>
                  <button
                    type="button"
                    className="icon-btn"
                    aria-label={m.accounts_checkAria({ name })}
                    title={m.accounts_check()}
                    onClick={() => act.mutate({ path: `/accounts/${a.id}/check` })}
                  >
                    <IconRefresh size={16} />
                  </button>
                  <button
                    type="button"
                    className="icon-btn"
                    aria-label={m.accounts_deleteAria({ name })}
                    title={m.accounts_deleteAria({ name })}
                    onClick={() => confirm(m.accounts_confirmDelete({ name })) && act.mutate({ path: `/accounts/${a.id}`, method: 'DELETE' })}
                  >
                    <IconTrash size={16} />
                  </button>
                  {editing === a.id && (
                    <EditSecret
                      account={a}
                      label={pluginText(plugins.data?.plugins.find((p) => p.id === a.pluginId)?.account?.secretLabel, lang) ?? m.common_password()}
                      multiline={plugins.data?.plugins.find((p) => p.id === a.pluginId)?.account?.secretMultiline}
                      onDone={() => setEditing(null)}
                    />
                  )}
                </div>
              );
            })}
          </div>
          {act.error && (
            <div className="notice" role="alert">
              {act.error.message}
            </div>
          )}
        </section>

        <MultihosterOrder accounts={accounts.data ?? []} />

        <AddAccount plugins={plugins.data?.plugins ?? []} />

        <PluginSection />
      </div>
    </>
  );
}
