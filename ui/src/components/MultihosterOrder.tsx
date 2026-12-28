import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { accountName } from '../account-name';
import { type Account, api } from '../api';
import { pickMsg } from '../i18n';
import { msgGroup } from '../msg-groups';
import * as m from '../paraglide/messages';
import { IconChevron, IconChevronUp } from './icons';

/** The order in which multihoster accounts are asked; nothing to order with fewer than two. */
export function MultihosterOrder({ accounts }: { accounts: Account[] }) {
  const queries = useQueryClient();
  const [moved, setMoved] = useState('');
  const save = useMutation({
    mutationFn: (ids: number[]) => api('/accounts/order', { method: 'PUT', body: { ids } }),
    // Pending until the list is new: a second move must not start from the old order.
    onSuccess: () => queries.invalidateQueries({ queryKey: ['accounts'] }),
  });
  const ordered = accounts.filter((a) => a.multihosterRank !== null).sort((a, b) => (a.multihosterRank ?? 0) - (b.multihosterRank ?? 0));
  if (ordered.length < 2) return null;
  // The buttons stay focusable (`aria-disabled`): a disabled one would drop the keyboard focus.
  const swap = (from: number, to: number) => {
    if (save.isPending || to < 0 || to >= ordered.length) return;
    setMoved(m.accounts_orderMoved({ name: accountName(ordered[from]), place: to + 1, count: ordered.length }));
    const ids = ordered.map((a) => a.id);
    [ids[from], ids[to]] = [ids[to], ids[from]];
    save.mutate(ids);
  };
  return (
    <section className="card" aria-labelledby="order-title">
      <h2 id="order-title">{m.accounts_order()}</h2>
      <div className="card-sub">{m.accounts_orderHelp()}</div>
      <ol className="list">
        {ordered.map((a, i) => (
          <li className="list-row order-row" key={a.id}>
            <span className="grow title">
              {i + 1}. {accountName(a)}
            </span>
            {!a.enabled && <span className="pill">{m.accounts_orderOff()}</span>}
            {a.enabled && a.status === 'invalid' && <span className="pill">{pickMsg(msgGroup.accounts_status, a.status)}</span>}
            <button
              type="button"
              className="icon-btn"
              aria-label={m.accounts_orderUpAria({ name: accountName(a) })}
              title={m.accounts_orderUpAria({ name: accountName(a) })}
              aria-disabled={i === 0 || save.isPending}
              onClick={() => swap(i, i - 1)}
            >
              <IconChevronUp size={16} />
            </button>
            <button
              type="button"
              className="icon-btn"
              aria-label={m.accounts_orderDownAria({ name: accountName(a) })}
              title={m.accounts_orderDownAria({ name: accountName(a) })}
              aria-disabled={i === ordered.length - 1 || save.isPending}
              onClick={() => swap(i, i + 1)}
            >
              <IconChevron size={16} open />
            </button>
          </li>
        ))}
      </ol>
      <div className="sr-only" aria-live="polite">
        {moved}
      </div>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
    </section>
  );
}
