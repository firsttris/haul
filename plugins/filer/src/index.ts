/**
 * Filer.net, premium only, through the official API (https://filer.net/api/).
 *
 * Reference: JD FilerNet (GitHub mirror, read 2026-12-22). Premium downloads are not tested with
 * a real account yet.
 *
 * - E-mail and password go along as HTTP Basic authentication; there is no session.
 * - Every answer is `{ code, status, data }`. `code` is a number or a string (`505` and `"505"`),
 *   and one code has several meanings that only `status` tells apart: 403 is a suspended account,
 *   a missing password or a download that is not possible right now.
 * - `GET /status/<id>.json` (no account): `file_name`, `file_size`, `md5`; 505 is offline.
 * - `POST /multi_status.json` with `{ hashes }` (JD checkLinks, up to 100): `data` by id, with `file_hash`
 *   in each entry; a file that is gone is missing.
 * - `GET /profile.json`: `premium`, `until` (Unix seconds), `traffic_left` (bytes, may be negative).
 * - `GET /dl/<id>.json`: a redirect to the file, or an error. The file's server refuses the
 *   Authorization header, so it is not handed on. One connection per file (JD getMaxChunks).
 */
import type { CheckResult, Ctx } from '@haul/plugin-sdk';
import { AccountError, definePlugin, OfflineError, PluginError, TemporaryError, WRONG_PASSWORD, withPassword } from '@haul/plugin-sdk';

const API = 'https://filer.net/api';
const FILE = /^https?:\/\/(?:www\.)?filer\.net\/(?:app\.php\/)?(?:get|dl)\/([a-z0-9]{16,})(?:[/?#]|$)/i;
const ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

interface FileData {
  file_hash?: string;
  file_name?: string;
  file_size?: number;
  md5?: string;
  download_url?: string;
}

interface Answer<T> {
  code: number;
  status: string;
  data?: T;
  location: string | null;
}

/** Base64 of `user:secret` in UTF-8; QuickJS has no `btoa`. */
function credentials(user: string, secret: string): string {
  const encoded = encodeURIComponent(`${user}:${secret}`);
  const bytes = Array.from(encoded.matchAll(/%([a-f0-9]{2})|[^%]/gi), (m) => (m[1] ? Number.parseInt(m[1], 16) : m[0].charCodeAt(0)));
  return Array.from({ length: Math.ceil(bytes.length / 3) }, (_, group) => {
    const [a, b, c] = bytes.slice(group * 3, group * 3 + 3);
    const value = (a << 16) | ((b ?? 0) << 8) | (c ?? 0);
    return (
      ALPHABET[value >>> 18] +
      ALPHABET[(value >>> 12) & 63] +
      (b === undefined ? '=' : ALPHABET[(value >>> 6) & 63]) +
      (c === undefined ? '=' : ALPHABET[value & 63])
    );
  }).join('');
}

/** Errors that mean the same for every request; the callers handle the others. */
function checkErrors({ code, status }: Answer<unknown>): void {
  if (code === 429) throw new TemporaryError({ de: 'Filer.net: zu viele Anfragen oder Downloads', en: 'Filer.net: too many requests or downloads' }, 60);
  if (code === 504) throw new TemporaryError({ de: 'Filer.net: Traffic aufgebraucht', en: 'Filer.net: no traffic left' }, 5 * 60);
  if (/premium required/i.test(status)) throw new AccountError({ de: 'Filer.net: Premium-Account nötig', en: 'Filer.net: premium account required' });
  if (code === 503 || /download not allowed/i.test(status)) {
    throw new TemporaryError({ de: 'Filer.net: Download gerade nicht möglich', en: 'Filer.net: download not possible right now' }, 15 * 60);
  }
  // Maybe only the IP is blocked (JD access_denied: the account rests for an hour).
  if (/access denied/i.test(status)) throw new TemporaryError({ de: 'Filer.net: Zugriff verweigert', en: 'Filer.net: access denied' }, 60 * 60);
  if ((code === 401 || code === 403) && !needsPassword({ code, status })) {
    const why = status ? ` (${status})` : '';
    throw new AccountError({ de: `Filer.net: Account abgelehnt${why}`, en: `Filer.net: account rejected${why}` });
  }
}

const needsPassword = ({ code, status }: Pick<Answer<unknown>, 'code' | 'status'>) => code === 201 || /password required/i.test(status);

function authorization(ctx: Ctx): Record<string, string> {
  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError({ de: 'Filer.net: E-Mail und Passwort fehlen', en: 'Filer.net: e-mail and password missing' });
  return { Authorization: `Basic ${credentials(account.user, account.secret)}` };
}

async function request<T>(ctx: Ctx, path: string, headers: Record<string, string> = {}, json?: unknown): Promise<Answer<T>> {
  const method = json === undefined ? 'GET' : 'POST';
  const response = await ctx.http.request({
    method,
    url: API + path,
    headers: { Accept: 'application/json', ...headers },
    followRedirects: false,
    json,
  });
  const parse = (): { code?: number | string; status?: string; data?: T } => {
    try {
      return response.json() ?? {};
    } catch {
      return {}; // redirects and server errors can come without JSON
    }
  };
  const { code, status, data } = parse();
  const answer = {
    code: Number(code ?? response.status),
    status: String(status ?? '').replaceAll('_', ' '), // both forms occur (JD ApiError.matches)
    data,
    location: response.status >= 300 && response.status < 400 ? response.header('location') : null,
  };
  checkErrors(answer);
  return answer;
}

function fileId(link: string): string {
  const id = FILE.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', { de: 'kein Filer.net-Datei-Link', en: 'not a Filer.net file link' });
  return id;
}

function metadata(data?: FileData) {
  return {
    name: data?.file_name,
    size: data?.file_size,
    hash: data?.md5 && /^[a-f0-9]{32}$/i.test(data.md5) ? { type: 'md5' as const, value: data.md5.toLowerCase() } : undefined,
  };
}

const noStatus = () => new TemporaryError({ de: 'Filer.net: Dateistatus nicht abrufbar', en: 'Filer.net: file status unavailable' }, 60);

async function status(ctx: Ctx, id: string): Promise<CheckResult> {
  const { code, data } = await request<FileData>(ctx, `/status/${id}.json`);
  if (code === 505) return { online: false };
  if (code !== 200 || !data) throw noStatus();
  return { online: true, ...metadata(data) };
}

export default definePlugin({
  id: 'filer',
  name: 'Filer.net',
  version: 3,
  domains: ['filer.net'],
  matches: [FILE],
  accountRequired: true,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des Filer.net-Accounts. Zum Herunterladen ist Premium nötig.',
      en: 'E-mail and password of the Filer.net account. Downloads need premium.',
    },
  },

  async checkAccount(ctx) {
    const { code, data } = await request<{ premium?: boolean; until?: number | false; traffic_left?: number }>(ctx, '/profile.json', authorization(ctx));
    if (code !== 200 || !data) throw new TemporaryError({ de: 'Filer.net: Account-Daten nicht abrufbar', en: 'Filer.net: account details unavailable' }, 60);
    return {
      valid: true,
      premium: data.premium === true,
      validUntil: typeof data.until === 'number' ? data.until * 1000 : undefined,
      trafficLeft: typeof data.traffic_left === 'number' ? Math.max(0, data.traffic_left) : undefined,
    };
  },

  async check(link, ctx) {
    return status(ctx, fileId(link));
  },

  async checkMany(links, ctx) {
    const ids = links.map(fileId);
    const hashes = [...new Set(ids)];
    // JD: the API refuses a list with one entry.
    if (hashes.length === 1) return Array(links.length).fill(await status(ctx, hashes[0]));
    const { code, data } = await request<Record<string, FileData>>(ctx, '/multi_status.json', {}, { hashes });
    if (code !== 200 || !data) throw noStatus();
    return ids.map((id) => (data[id]?.file_hash === id ? { online: true, ...metadata(data[id]) } : { online: false }));
  },

  async resolve(link, ctx) {
    const path = `/dl/${fileId(link)}.json`;
    const headers = authorization(ctx);
    const first = await request<FileData>(ctx, path, headers);
    const answer = needsPassword(first)
      ? await withPassword(ctx, 'Filer.net', async (password) => {
          const next = await request<FileData>(ctx, `${path}?password=${encodeURIComponent(password)}`, headers);
          return needsPassword(next) ? WRONG_PASSWORD : next;
        })
      : first;
    if (answer.code === 505) throw new OfflineError({ de: 'Filer.net: Datei nicht gefunden', en: 'Filer.net: file not found' });
    const url = answer.data?.download_url ?? answer.location;
    if (!url || !/^https?:\/\//i.test(url))
      throw new TemporaryError({ de: 'Filer.net: kein Download-Link erhalten', en: 'Filer.net: no download link received' }, 60);
    return { url, ...metadata(answer.data), maxConnections: 1 };
  },
});
