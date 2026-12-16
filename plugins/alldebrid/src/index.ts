/**
 * AllDebrid (alldebrid.com), a multihoster: one account downloads from many hosters.
 *
 * References: the API v4.1 (https://docs.alldebrid.com/) as pyLoad's AlldebridCom downloader
 * (0.69) and account (0.48) plugins use it.
 *
 * - The account is an API key from https://alldebrid.com/apikeys. Every request carries it as
 *   `apikey` and names the client as `agent`, as pyLoad does.
 * - Answers are `{ status: 'success', data }` or `{ status: 'error', error: { code, message } }`.
 * - `GET user`: `user.isPremium`, `user.premiumUntil` (Unix seconds).
 * - `GET hosts`: `hosts` by name, each with `domains`, `status` (up) and `type`; pyLoad takes those
 *   that are up or free. Stream hosters (`streams`) are left out, like pyLoad's default.
 * - `POST link/unlock` with `link` and `password`: `link`, `filename`, `filesize`, `max_chunks`
 *   (pyLoad allows 16 without it). An empty `link` means a stream with qualities to pick from,
 *   which Haul does not offer.
 * - `LINK_DOWN` is offline (pyLoad); for the other codes the API's own message is shown, and
 *   limits wait, so Haul leaves the hoster to its plugin or another multihoster meanwhile.
 */

import type { AccountInfo, Ctx, Resolved } from '@haul/plugin-sdk';
import { AccountError, definePlugin, OfflineError, TemporaryError } from '@haul/plugin-sdk';

export const API = 'https://api.alldebrid.com/v4.1';
const AGENT = 'Haul';
const HOUR = 3600;
/** pyLoad's chunk_limit. */
const CONNECTIONS = 16;

interface Answer<T> {
  status?: string;
  data?: T;
  error?: { code?: string; message?: string };
}

interface Unlocked {
  link?: string;
  filename?: string;
  filesize?: number;
  max_chunks?: number;
}

interface Host {
  domains?: string[];
  status?: boolean;
  type?: string;
}

/** How Haul handles an error code: the account, the file, or a wait for this hoster. */
const ERRORS: Record<string, { account?: boolean; offline?: boolean; wait?: number }> = {
  AUTH_MISSING_APIKEY: { account: true },
  AUTH_BAD_APIKEY: { account: true },
  AUTH_USER_BANNED: { account: true },
  AUTH_BLOCKED: { wait: 12 * HOUR },
  MUST_BE_PREMIUM: { account: true },
  FREE_TRIAL_LIMIT_REACHED: { wait: 12 * HOUR },
  NO_SERVER: { wait: 12 * HOUR },
  LINK_DOWN: { offline: true },
  LINK_HOST_NOT_SUPPORTED: { wait: 12 * HOUR },
  LINK_HOST_UNAVAILABLE: { wait: 15 * 60 },
  LINK_HOST_FULL: { wait: 15 * 60 },
  LINK_HOST_LIMIT_REACHED: { wait: HOUR },
  LINK_TOO_MANY_DOWNLOADS: { wait: 5 * 60 },
  LINK_PASS_PROTECTED: { wait: HOUR },
};

/** Throws the SDK error for an API error, with the API's message. */
export function fail(code: string | undefined, message?: string): never {
  const how = code && Object.hasOwn(ERRORS, code) ? ERRORS[code] : {};
  const text = [message, code && `(${code})`].filter(Boolean).join(' ') || 'unknown error';
  const msg = { de: `AllDebrid: ${text}`, en: `AllDebrid: ${text}` };
  if (how.account) throw new AccountError(msg);
  if (how.offline) throw new OfflineError(msg);
  throw new TemporaryError(msg, how.wait ?? 10 * 60);
}

function query(params: Record<string, string>): string {
  return Object.keys(params)
    .map((k) => `${encodeURIComponent(k)}=${encodeURIComponent(params[k])}`)
    .join('&');
}

async function api<T>(ctx: Ctx, method: 'GET' | 'POST', path: string, form?: Record<string, string>): Promise<T> {
  const account = ctx.account.get();
  if (!account?.secret) throw new AccountError({ de: 'AllDebrid: API-Key fehlt', en: 'AllDebrid: API key missing' });
  const auth = { agent: AGENT, apikey: account.secret.trim() };
  const res = await ctx.http.request({
    method,
    url: `${API}/${path}?${query(auth)}`,
    headers: { Accept: 'application/json' },
    form,
  });
  let answer: Answer<T>;
  try {
    answer = res.json() as Answer<T>;
  } catch {
    throw new TemporaryError({ de: `AllDebrid: unerwartete Antwort (HTTP ${res.status})`, en: `AllDebrid: unexpected answer (HTTP ${res.status})` }, 5 * 60);
  }
  if (answer?.status !== 'success' || answer.data === undefined) fail(answer?.error?.code, answer?.error?.message);
  return answer.data;
}

/** The domains of the hosters that are up, or free to use (pyLoad's default). */
export function supportedHosts(hosts: Record<string, Host>): string[] {
  const out: string[] = [];
  for (const name of Object.keys(hosts)) {
    const h = hosts[name];
    if (h?.status === true || h?.type === 'free') out.push(...(h.domains ?? []).filter((d) => typeof d === 'string'));
  }
  return out;
}

export default definePlugin({
  id: 'alldebrid',
  name: 'AllDebrid',
  version: 1,
  matches: [],
  domains: ['alldebrid.com'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Name (frei wählbar)', en: 'Name (any)' },
    secretLabel: { de: 'API-Key', en: 'API key' },
    help: {
      de: 'Ein API-Key von alldebrid.com/apikeys. Links der Hoster, die AllDebrid unterstützt, laden dann über AllDebrid, wenn du kein eigenes Premium-Konto für den Hoster hast.',
      en: 'An API key from alldebrid.com/apikeys. Links of the hosters AllDebrid supports then load through AllDebrid unless you have a premium account of the hoster itself.',
    },
  },

  async resolve(link: string, ctx: Ctx): Promise<Resolved> {
    const form: Record<string, string> = { link };
    const password = await ctx.password.saved();
    if (password) form.password = password;
    const r = await api<Unlocked>(ctx, 'POST', 'link/unlock', form);
    if (!r.link) {
      throw new TemporaryError(
        { de: 'AllDebrid: nur als Stream verfügbar, das kann Haul nicht laden', en: 'AllDebrid: available as a stream only, which Haul cannot load' },
        12 * HOUR,
      );
    }
    return {
      url: r.link,
      name: r.filename || undefined,
      size: r.filesize && r.filesize > 0 ? r.filesize : undefined,
      maxConnections: r.max_chunks && r.max_chunks > 0 ? r.max_chunks : CONNECTIONS,
    };
  },

  async checkAccount(ctx: Ctx): Promise<AccountInfo> {
    const { user } = await api<{ user?: { isPremium?: boolean; premiumUntil?: number } }>(ctx, 'GET', 'user');
    const premium = user?.isPremium === true;
    const until = user?.premiumUntil;
    const { hosts } = await api<{ hosts?: Record<string, Host> }>(ctx, 'GET', 'hosts');
    return {
      valid: true,
      premium,
      validUntil: premium && until && until > 0 ? until * 1000 : undefined,
      hosts: supportedHosts(hosts ?? {}),
    };
  },
});
