/**
 * Real-Debrid (real-debrid.com), a multihoster: one account downloads from many hosters.
 *
 * References: the REST API 1.0 (https://api.real-debrid.com/) as pyLoad's RealdebridCom
 * downloader (0.81) and account (0.62) plugins use it.
 *
 * - The account is the private API token from https://real-debrid.com/apitoken, sent as
 *   `Authorization: Bearer <token>` (pyLoad gets a token through OAuth; the private one works the
 *   same way and does not expire).
 * - `GET /user`: `premium`, the premium time left in seconds.
 * - `GET /hosts/status`: per hoster domain `{ supported: 1 | 0, status }`; pyLoad takes those with
 *   `supported === 1`.
 * - `POST /unrestrict/link` with `link` and `password`: `download`, `filename`, `filesize`, and
 *   `chunks` where the API names a connection limit (pyLoad allows 3).
 * - Errors are `{ error, error_code }`, also with HTTP 4xx. pyLoad knows 24 (file unavailable) and
 *   8 (bad token); the others follow the API's list of error codes. Unknown codes wait with the
 *   API's own text, so Haul leaves the hoster to its plugin or another multihoster meanwhile.
 */

import type { AccountInfo, Ctx, Resolved } from '@haul/plugin-sdk';
import { AccountError, definePlugin, hosterLink, OfflineError, TemporaryError } from '@haul/plugin-sdk';

export const API = 'https://api.real-debrid.com/rest/1.0';
const HOUR = 3600;
/** pyLoad's chunk_limit. */
const CONNECTIONS = 3;

interface ApiError {
  error?: string;
  error_code?: number;
}

interface Unrestricted {
  download?: string;
  filename?: string;
  filesize?: number;
  chunks?: number;
}

type Known = { de: string; en: string; wait?: number; account?: boolean; offline?: boolean };

/** The API's error codes Haul handles on their own, in two languages, with a wait. */
const ERRORS: Record<number, Known> = {
  5: { de: 'zu viele Anfragen', en: 'too many requests', wait: 60 },
  8: { de: 'API-Token ungültig oder abgelaufen', en: 'API token invalid or expired', account: true },
  9: { de: 'keine Berechtigung', en: 'permission denied', account: true },
  14: { de: 'Account gesperrt', en: 'account locked', account: true },
  15: { de: 'Account nicht aktiviert', en: 'account not activated', account: true },
  16: { de: 'Hoster wird nicht unterstützt', en: 'hoster not supported', wait: 12 * HOUR },
  17: { de: 'Hoster in Wartung', en: 'hoster in maintenance', wait: HOUR },
  18: { de: 'Limit für diesen Hoster erreicht', en: 'limit for this hoster reached', wait: HOUR },
  19: { de: 'Hoster vorübergehend nicht verfügbar', en: 'hoster unavailable for now', wait: 15 * 60 },
  20: { de: 'Hoster nicht für Free-Accounts', en: 'hoster not available for free accounts', wait: 12 * HOUR },
  21: { de: 'zu viele aktive Downloads', en: 'too many active downloads', wait: 5 * 60 },
  22: { de: 'IP-Adresse nicht erlaubt (Server oder VPN?)', en: 'IP address not allowed (server or VPN?)', wait: 12 * HOUR },
  23: { de: 'Traffic aufgebraucht', en: 'traffic exhausted', wait: HOUR },
  24: { de: 'Datei nicht verfügbar', en: 'file unavailable', offline: true },
  25: { de: 'Dienst nicht verfügbar', en: 'service unavailable', wait: 15 * 60 },
  34: { de: 'zu viele Anfragen', en: 'too many requests', wait: 60 },
  35: { de: 'Datei wegen Rechteverletzung gesperrt', en: 'file blocked as infringing', offline: true },
  36: { de: 'Fair-Use-Limit erreicht', en: 'fair usage limit reached', wait: HOUR },
};

/** Throws the SDK error for an API error. */
export function fail(code: number | undefined, text?: string): never {
  const known = code !== undefined && Object.hasOwn(ERRORS, code) ? ERRORS[code] : undefined;
  if (!known) {
    const t = text ? `${text}${code !== undefined ? ` (${code})` : ''}` : `unknown error ${code ?? ''}`.trim();
    throw new TemporaryError({ de: `Real-Debrid: ${t}`, en: `Real-Debrid: ${t}` }, 10 * 60);
  }
  const msg = { de: `Real-Debrid: ${known.de}`, en: `Real-Debrid: ${known.en}` };
  if (known.account) throw new AccountError(msg);
  if (known.offline) throw new OfflineError(msg);
  throw new TemporaryError(msg, known.wait);
}

async function api<T>(ctx: Ctx, method: 'GET' | 'POST', path: string, form?: Record<string, string>): Promise<T> {
  const account = ctx.account.get();
  if (!account?.secret) throw new AccountError({ de: 'Real-Debrid: API-Token fehlt', en: 'Real-Debrid: API token missing' });
  const res = await ctx.http.request({
    method,
    url: `${API}${path}`,
    headers: { Authorization: `Bearer ${account.secret.trim()}`, Accept: 'application/json' },
    form,
  });
  let answer: T & ApiError;
  try {
    answer = res.json() as T & ApiError;
  } catch {
    throw new TemporaryError(
      { de: `Real-Debrid: unerwartete Antwort (HTTP ${res.status})`, en: `Real-Debrid: unexpected answer (HTTP ${res.status})` },
      5 * 60,
    );
  }
  if (!answer || typeof answer !== 'object') fail(undefined, `HTTP ${res.status}`);
  if (answer.error !== undefined || answer.error_code !== undefined || res.status >= 400) fail(answer.error_code, answer.error);
  return answer;
}

/** The domains of `/hosts/status` that Real-Debrid supports. */
export function supportedHosts(status: Record<string, { supported?: number }>): string[] {
  return Object.keys(status).filter((host) => status[host]?.supported === 1);
}

export default definePlugin({
  id: 'real-debrid',
  name: 'Real-Debrid',
  version: 2,
  matches: [],
  domains: ['real-debrid.com'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Name (frei wählbar)', en: 'Name (any)' },
    secretLabel: { de: 'API-Token', en: 'API token' },
    help: {
      de: 'Der private API-Token von real-debrid.com/apitoken. Links der Hoster, die Real-Debrid unterstützt, laden dann über Real-Debrid, wenn du kein eigenes Premium-Konto für den Hoster hast.',
      en: 'The private API token from real-debrid.com/apitoken. Links of the hosters Real-Debrid supports then load through Real-Debrid unless you have a premium account of the hoster itself.',
    },
  },

  async resolve(link: string, ctx: Ctx): Promise<Resolved> {
    const form: Record<string, string> = { link: hosterLink(link) };
    const password = await ctx.password.saved();
    if (password) form.password = password;
    const r = await api<Unrestricted>(ctx, 'POST', '/unrestrict/link', form);
    if (!r.download) fail(undefined, 'no download link');
    return {
      url: r.download,
      name: r.filename || undefined,
      size: r.filesize && r.filesize > 0 ? r.filesize : undefined,
      maxConnections: r.chunks && r.chunks > 0 ? r.chunks : CONNECTIONS,
    };
  },

  async checkAccount(ctx: Ctx): Promise<AccountInfo> {
    const user = await api<{ premium?: number; username?: string }>(ctx, 'GET', '/user');
    const left = user.premium ?? 0;
    const status = await api<Record<string, { supported?: number }>>(ctx, 'GET', '/hosts/status');
    return {
      valid: true,
      premium: left > 0,
      validUntil: left > 0 ? Date.now() + left * 1000 : undefined,
      hosts: supportedHosts(status),
    };
  },
});
