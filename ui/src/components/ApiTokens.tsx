import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { type ApiToken, api, post } from '../api';
import { dateTime } from '../format';
import * as m from '../paraglide/messages';
import { type Created, shownAfterRemoval } from './api-tokens';
import { IconTrash } from './icons';

function TokenRow({ token, onRemove }: { token: ApiToken; onRemove: () => void }) {
  return (
    <div className="list-row">
      <div className="grow">
        <span className="title">{token.name}</span>
        <div className="subtitle" style={{ fontSize: 13 }}>
          {token.lastUsedAt === null ? m.token_neverUsed() : m.token_lastUsed({ date: dateTime(token.lastUsedAt) })}
        </div>
      </div>
      <button
        type="button"
        className="icon-btn"
        aria-label={m.token_remove({ name: token.name })}
        title={m.token_remove({ name: token.name })}
        onClick={() => confirm(m.token_confirmRemove({ name: token.name })) && onRemove()}
      >
        <IconTrash size={16} />
      </button>
    </div>
  );
}

/** Settings → Integration: a token per program that uses the API, so that a new or removed one
 * leaves the others, and the browser extension's, alone. */
export function ApiTokens() {
  const qc = useQueryClient();
  // Below `settings`: refetched with them when another window changes the tokens (live.ts).
  const { data: tokens } = useQuery({ queryKey: ['settings', 'tokens'], queryFn: () => api<ApiToken[]>('/tokens') });
  const [name, setName] = useState('');
  const [created, setCreated] = useState<Created | null>(null);
  const refresh = () => qc.invalidateQueries({ queryKey: ['settings', 'tokens'] });
  const create = useMutation({
    mutationFn: (name: string) => post<{ id: number; token: string }>('/tokens', { name }),
    onSuccess: ({ id, token }, name) => {
      setCreated({ id, name, token });
      setName('');
      refresh();
    },
  });
  const remove = useMutation({
    mutationFn: (id: number) => api(`/tokens/${id}`, { method: 'DELETE' }),
    onSuccess: (_, id) => {
      setCreated((c) => shownAfterRemoval(c, id));
      // Its error may be the name that just became free.
      create.reset();
      refresh();
    },
  });
  const error = create.error ?? remove.error;

  function submit(e: FormEvent) {
    e.preventDefault();
    remove.reset();
    create.mutate(name.trim());
  }

  return (
    <section className="card" aria-labelledby="tokens-title">
      <h2 id="tokens-title">{m.token_title()}</h2>
      <div className="card-sub">{m.token_intro()}</div>
      {created && (
        <>
          <div className="notice info" role="status">
            {m.token_once({ name: created.name })}
          </div>
          <div className="token">{created.token}</div>
        </>
      )}
      {tokens && tokens.length > 0 && (
        <div className="list">
          {tokens.map((t) => (
            <TokenRow key={t.id} token={t} onRemove={() => remove.mutate(t.id)} />
          ))}
        </div>
      )}
      <form onSubmit={submit}>
        <div className="field">
          <label htmlFor="token-name">{m.token_name()}</label>
          <input id="token-name" className="input" required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
        </div>
        <div className="toolbar" style={{ marginTop: 12 }}>
          <button type="submit" className="btn small" disabled={create.isPending || !name.trim()}>
            {m.settings_createToken()}
          </button>
        </div>
      </form>
      {error && (
        <div className="notice" role="alert">
          {error.message}
        </div>
      )}
    </section>
  );
}
