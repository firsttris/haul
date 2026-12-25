/**
 * Debrid-Link (debrid-link.com), a multihoster: one account downloads from many hosters.
 *
 * References: the API v2 (https://debrid-link.com/api_doc/v2) as pyLoad's DebridlinkFr
 * downloader (0.07) and account (0.06) plugins use it.
 *
 * - The account is the API key from https://debrid-link.com/webapp/apikey, sent as
 *   `Authorization: Bearer <key>` (pyLoad gets a token through OAuth; the key works the same way).
 * - Every answer is `{ success, value }` or `{ success: false, error, error_description? }`,
 *   also with HTTP 4xx, so the body is read whatever the status.
 * - `GET /account/infos`: `premiumLeft` in seconds (0 for free accounts).
 * - `GET /downloader/hostnames`: the hosters' domains, the list Haul matches links against.
 * - `POST /downloader/add` with `url`: `downloadUrl`, `name`, `size`, and `chunk` (connections).
 * - Errors as pyLoad describes them. Limits for one hoster (`maxLinkHost`, `disabledHost`, …) wait
 *   with a time, so Haul leaves this hoster to its own plugin or another multihoster meanwhile.
 */

import type { AccountInfo, Ctx, Resolved } from '@haul/plugin-sdk';
import { AccountError, definePlugin, hosterLink, OfflineError, TemporaryError } from '@haul/plugin-sdk';

export const API = 'https://debrid-link.com/api/v2';
const HOUR = 3600;

interface Answer<T> {
  success: boolean;
  value?: T;
  error?: string;
  error_description?: string;
}

interface Added {
  downloadUrl: string;
  name?: string;
  size?: number;
  chunk?: number;
}

/** The error codes of the API (pyLoad's error_description), in two languages, with a wait. */
const ERRORS: Record<string, { de: string; en: string; wait?: number; account?: boolean; offline?: boolean }> = {
  badToken: { de: 'API-Key ungültig oder abgelaufen', en: 'API key invalid or expired', account: true },
  hidedToken: { de: 'API-Key gesperrt', en: 'API key blocked', account: true },
  notPremium: { de: 'kein Premium-Account', en: 'no premium account', account: true },
  fileNotFound: { de: 'Datei nicht gefunden', en: 'file not found', offline: true },
  notDebrid: { de: 'Hoster gestört oder Datei offline', en: 'hoster down or file offline', wait: 10 * 60 },
  badFileUrl: { de: 'Link-Format ungültig', en: 'invalid link format', wait: HOUR },
  hostNotValid: { de: 'Hoster wird nicht unterstützt', en: 'hoster not supported', wait: 12 * HOUR },
  notFreeHost: { de: 'Hoster nicht für Free-Accounts', en: 'hoster not available for free accounts', wait: 12 * HOUR },
  disabledHost: { de: 'Hoster vorübergehend abgeschaltet', en: 'hoster disabled for now', wait: HOUR },
  noServerHost: { de: 'kein Server für diesen Hoster frei', en: 'no server free for this hoster', wait: 15 * 60 },
  noGetFilename: { de: 'Dateiname nicht lesbar', en: 'cannot read the file name', wait: 10 * 60 },
  maxLink: { de: 'Tageslimit an Links erreicht', en: 'daily link limit reached', wait: HOUR },
  maxLinkHost: { de: 'Tageslimit an Links für diesen Hoster erreicht', en: 'daily link limit for this hoster reached', wait: HOUR },
  maxData: { de: 'Tageslimit an Traffic erreicht', en: 'daily traffic limit reached', wait: HOUR },
  maxDataHost: { de: 'Tageslimit an Traffic für diesen Hoster erreicht', en: 'daily traffic limit for this hoster reached', wait: HOUR },
  floodDetected: { de: 'zu viele Anfragen', en: 'too many requests', wait: 60 },
  serverNotAllowed: {
    de: 'Downloads von Servern und VPNs sind nicht erlaubt',
    en: 'downloads from servers and VPNs are not allowed',
    wait: 12 * HOUR,
  },
};

/** Throws the SDK error for an API error code. */
export function fail(code: string | undefined, description?: string): never {
  const known = code && Object.hasOwn(ERRORS, code) ? ERRORS[code] : undefined;
  if (!known) {
    const text = description || code || 'unknown error';
    throw new TemporaryError({ de: `Debrid-Link: ${text}`, en: `Debrid-Link: ${text}` }, 10 * 60);
  }
  const msg = { de: `Debrid-Link: ${known.de}`, en: `Debrid-Link: ${known.en}` };
  if (known.account) throw new AccountError(msg);
  if (known.offline) throw new OfflineError(msg);
  throw new TemporaryError(msg, known.wait);
}

async function api<T>(ctx: Ctx, method: 'GET' | 'POST', path: string, form?: Record<string, string>): Promise<T> {
  const account = ctx.account.get();
  if (!account?.secret) throw new AccountError({ de: 'Debrid-Link: API-Key fehlt', en: 'Debrid-Link: API key missing' });
  const res = await ctx.http.request({
    method,
    url: `${API}${path}`,
    headers: { Authorization: `Bearer ${account.secret.trim()}`, Accept: 'application/json' },
    form,
  });
  let answer: Answer<T>;
  try {
    answer = res.json() as Answer<T>;
  } catch {
    throw new TemporaryError(
      { de: `Debrid-Link: unerwartete Antwort (HTTP ${res.status})`, en: `Debrid-Link: unexpected answer (HTTP ${res.status})` },
      5 * 60,
    );
  }
  if (!answer.success || answer.value === undefined) fail(answer.error, answer.error_description);
  return answer.value;
}

export default definePlugin({
  id: 'debrid-link',
  name: 'Debrid-Link',
  version: 2,
  matches: [],
  domains: ['debrid-link.com'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Name (frei wählbar)', en: 'Name (any)' },
    secretLabel: { de: 'API-Key', en: 'API key' },
    help: {
      de: 'Der API-Key von debrid-link.com/webapp/apikey. Links der Hoster, die Debrid-Link unterstützt, laden dann über Debrid-Link, wenn du kein eigenes Premium-Konto für den Hoster hast.',
      en: 'The API key from debrid-link.com/webapp/apikey. Links of the hosters Debrid-Link supports then load through Debrid-Link unless you have a premium account of the hoster itself.',
    },
  },

  async resolve(link: string, ctx: Ctx): Promise<Resolved> {
    const added = await api<Added>(ctx, 'POST', '/downloader/add', { url: hosterLink(link) });
    if (!added.downloadUrl) fail(undefined, 'no downloadUrl');
    return {
      url: added.downloadUrl,
      name: added.name || undefined,
      size: added.size && added.size > 0 ? added.size : undefined,
      maxConnections: added.chunk && added.chunk > 0 ? added.chunk : undefined,
    };
  },

  async checkAccount(ctx: Ctx): Promise<AccountInfo> {
    const info = await api<{ premiumLeft?: number; pseudo?: string }>(ctx, 'GET', '/account/infos');
    const left = info.premiumLeft ?? 0;
    const hosts = await api<string[]>(ctx, 'GET', '/downloader/hostnames');
    return {
      valid: true,
      premium: left > 0,
      validUntil: left > 0 ? Date.now() + left * 1000 : undefined,
      hosts: hosts.filter((h) => typeof h === 'string'),
    };
  },
});
