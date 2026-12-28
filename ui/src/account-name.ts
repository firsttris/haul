import type { Account } from './api';
import * as m from './paraglide/messages';

/** How an account is called in lists and questions: hoster and user. */
export function accountName(a: Account): string {
  return `${a.pluginName ?? a.pluginId} · ${a.user || m.accounts_sessionCookie()}`;
}
