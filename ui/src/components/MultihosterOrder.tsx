import { useMutation } from '@tanstack/react-query';
import { accountName } from '../account-name';
import { type Account, api } from '../api';
import * as m from '../paraglide/messages';
import { IconChevron, IconChevronUp } from './icons';

/** The order in which multihoster accounts are asked; nothing to order with fewer than two. */
export function MultihosterOrder({ accounts }: { accounts: Account[] }) {
  const save = useMutation({
    mutationFn: (ids: number[]) => api('/accounts/order', { method: 'PUT', body: { ids } }),
  });
  const ordered = accounts.filter((a) => a.multihosterRank !== null).sort((a, b) => (a.multihosterRank ?? 0) - (b.multihosterRank ?? 0));
  if (ordered.length < 2) return null;
  const swap = (from: number, to: number) => {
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
            <button
              type="button"
              className="icon-btn"
              aria-label={m.accounts_orderUpAria({ name: accountName(a) })}
              title={m.pkg_moveUp()}
              disabled={i === 0 || save.isPending}
              onClick={() => swap(i, i - 1)}
            >
              <IconChevronUp size={16} />
            </button>
            <button
              type="button"
              className="icon-btn"
              aria-label={m.accounts_orderDownAria({ name: accountName(a) })}
              title={m.pkg_moveDown()}
              disabled={i === ordered.length - 1 || save.isPending}
              onClick={() => swap(i, i + 1)}
            >
              <IconChevron size={16} open />
            </button>
          </li>
        ))}
      </ol>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
    </section>
  );
}
