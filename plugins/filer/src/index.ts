import type { Ctx } from '@haul/plugin-sdk';
import { AccountError, definePlugin, OfflineError, PluginError, TemporaryError, WRONG_PASSWORD, withPassword } from '@haul/plugin-sdk';

const API = 'https://filer.net/api';
const FILE = /^https?:\/\/(?:www\.)?filer\.net\/get\/([a-z0-9]{16,})(?:[/?#]|$)/i;

interface FileData {
  file_name?: string;
  file_size?: number;
  md5?: string;
  download_url?: string;
}

function credentials(user: string, secret: string): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  const encoded = encodeURIComponent(`${user}:${secret}`);
  const bytes = Array.from(encoded.matchAll(/%([a-f0-9]{2})|([^%])/gi), (match) => (match[1] ? Number.parseInt(match[1], 16) : match[0].charCodeAt(0)));
  let result = '';
  for (let i = 0; i < bytes.length; i += 3) {
    const value = (bytes[i] << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
    result += alphabet[value >>> 18] + alphabet[(value >>> 12) & 63];
    result += i + 1 < bytes.length ? alphabet[(value >>> 6) & 63] : '=';
    result += i + 2 < bytes.length ? alphabet[value & 63] : '=';
  }
  return result;
}

async function request<T>(ctx: Ctx, path: string, authenticated = false) {
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (authenticated) {
    const account = ctx.account.get();
    if (!account?.user || !account.secret) throw new AccountError('Filer.net requires account credentials');
    headers.Authorization = `Basic ${credentials(account.user, account.secret)}`;
  }

  const response = await ctx.http.get(API + path, { headers, followRedirects: false });
  let answer: { code?: number; data?: T } | undefined;
  try {
    answer = response.json();
  } catch {
    // HTTP errors and redirects can have an empty or non-JSON body.
  }
  const code = answer?.code ?? response.status;
  if (code === 401 || code === 403) throw new AccountError('Filer.net rejected the account or requires Premium');
  if (code === 429) throw new TemporaryError('Filer.net rate limit reached', 60);
  return { code, data: answer?.data, location: response.status === 302 ? response.header('location') : null };
}

function fileHash(link: string): string {
  const id = FILE.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', 'Invalid Filer.net file URL');
  return id;
}

function metadata(data?: FileData) {
  return {
    name: data?.file_name,
    size: data?.file_size,
    hash: data?.md5 && /^[a-f0-9]{32}$/i.test(data.md5) ? { type: 'md5' as const, value: data.md5 } : undefined,
  };
}

export default definePlugin({
  id: 'filer',
  name: 'Filer.net',
  version: 1,
  domains: ['filer.net'],
  matches: [FILE],
  accountRequired: true,
  account: {
    userLabel: { de: 'E-Mail', en: 'Email' },
    secretLabel: { de: 'Passwort', en: 'Password' },
  },
  async checkAccount(ctx) {
    const { code, data } = await request<{ premium: boolean; until: number | false; traffic_left: number }>(ctx, '/profile.json', true);
    if (code !== 200 || !data) throw new TemporaryError('Filer.net profile unavailable', 60);
    return {
      valid: true,
      premium: data.premium,
      validUntil: typeof data.until === 'number' ? data.until * 1000 : undefined,
      trafficLeft: data.traffic_left,
    };
  },
  async check(link, ctx) {
    const { code, data } = await request<FileData>(ctx, `/status/${fileHash(link)}.json`);
    if (code === 505) return { online: false };
    if (code !== 200 || !data) throw new TemporaryError('Filer.net file status unavailable', 60);
    return { online: true, ...metadata(data) };
  },
  async resolve(link, ctx) {
    const path = `/dl/${fileHash(link)}.json`;
    const download = (password?: string | null) => request<FileData>(ctx, path + (password ? `?password=${encodeURIComponent(password)}` : ''), true);
    let answer = await download();
    if (answer.code === 201) {
      answer = await withPassword(ctx, 'Filer.net', async (password) => {
        const result = await download(password);
        return result.code === 201 ? WRONG_PASSWORD : result;
      });
    }
    if (answer.code === 505) throw new OfflineError('Filer.net file not found');
    const url = answer.data?.download_url ?? answer.location;
    if ((answer.code !== 302 && answer.code !== 200) || !url || !/^https:\/\//i.test(url)) {
      throw new TemporaryError('Filer.net did not return a download URL', 60);
    }
    return { url, ...metadata(answer.data) };
  },
});
