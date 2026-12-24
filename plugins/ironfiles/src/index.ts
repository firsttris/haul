/**
 * IronFiles, premium only, through the site's JSON API.
 *
 * References: JD IronfilesNet $Revision: 47664 $ (mirror 2026-12), pyLoad IronfilesNet. Checked
 * live on 2026-12-24: fileInfo for an unknown file and accountStatus without a login. Login and
 * downloads are not tested.
 *
 * - `GET /api/fileInfo/file/<id>[/key/<key>]`: `{ result, filename, size, message }`, the size in KB.
 * - `POST /api/auth` with `login` and `password`: `{ result }` and the session cookie.
 * - `GET /api/accountStatus`: `{ premium, expires }`, or `{ error, message: "Please login" }`.
 * - The file is at `/download/file/id/<id>[/key/<key>]` with the session: one connection.
 */
import type { AccountInfo, Ctx } from '@haul/plugin-sdk';
import { AccountError, definePlugin, OfflineError, PluginError, resolveUrl, TemporaryError } from '@haul/plugin-sdk';

const SITE = 'https://ironfiles.net';
const API = `${SITE}/api`;
const FILE = /^https?:\/\/(?:www\.)?ironfiles\.net\/(?:file\/download|download\/file)\/id\/(\d+(?:\/key\/[\w-]+)?)/i;

interface FileInfo {
  result?: boolean | string;
  filename?: string;
  size?: number | string;
}

interface Status {
  premium?: boolean;
  expires?: string | null;
  error?: boolean;
}

const notFound = () => new OfflineError({ de: 'IronFiles: Datei nicht gefunden', en: 'IronFiles: file not found' });

function fileId(link: string): string {
  const id = FILE.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', { de: 'kein IronFiles-Datei-Link', en: 'not an IronFiles file link' });
  return id;
}

async function call<T>(ctx: Ctx, path: string, form?: Record<string, string>): Promise<T> {
  const res = form ? await ctx.http.post(`${API}/${path}`, form) : await ctx.http.get(`${API}/${path}`);
  try {
    return res.json<T>();
  } catch {
    throw new TemporaryError({ de: `IronFiles: unerwartete Antwort (HTTP ${res.status})`, en: `IronFiles: unexpected answer (HTTP ${res.status})` }, 5 * 60);
  }
}

/** Name and size, or null when the file is gone or private. */
async function info(ctx: Ctx, id: string) {
  const file = await call<FileInfo>(ctx, `fileInfo/file/${id}`);
  if (String(file.result) !== 'true') return null;
  return { name: file.filename?.trim(), size: Number(file.size) * 1024 || undefined };
}

/** The account's state; logs in when the kept session is gone. */
async function status(ctx: Ctx): Promise<Status> {
  const kept = await call<Status>(ctx, 'accountStatus');
  if (!kept.error) return kept;
  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError({ de: 'IronFiles: Benutzer und Passwort fehlen', en: 'IronFiles: user and password missing' });
  const login = await call<{ result?: boolean | string; message?: string }>(ctx, 'auth', { login: account.user.trim(), password: account.secret });
  if (String(login.result) !== 'true') {
    const reason = login.message ? ` (${login.message})` : '';
    throw new AccountError({ de: `IronFiles: Anmeldung fehlgeschlagen${reason}`, en: `IronFiles: login failed${reason}` });
  }
  const state = await call<Status>(ctx, 'accountStatus');
  if (state.error) {
    throw new TemporaryError({ de: 'IronFiles: Anmeldung ohne Sitzung', en: 'IronFiles: login without a session' }, 5 * 60);
  }
  return state;
}

export default definePlugin({
  id: 'ironfiles',
  name: 'IronFiles',
  version: 1,
  domains: ['ironfiles.net'],
  matches: [FILE],
  accountRequired: true,
  account: {
    userLabel: { de: 'Benutzer', en: 'User' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'Benutzer und Passwort des IronFiles-Accounts. Zum Herunterladen ist Premium nötig.',
      en: 'User and password of the IronFiles account. Downloads need premium.',
    },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    const state = await status(ctx);
    const until = Date.parse(state.expires ?? '');
    return { valid: true, premium: state.premium === true, validUntil: Number.isFinite(until) ? until : undefined };
  },

  async check(link, ctx) {
    const file = await info(ctx, fileId(link));
    return file ? { online: true, ...file } : { online: false };
  },

  async resolve(link, ctx) {
    const id = fileId(link);
    const file = await info(ctx, id);
    if (!file) throw notFound();
    if ((await status(ctx)).premium !== true) throw new AccountError({ de: 'IronFiles: Premium nötig', en: 'IronFiles: premium required' });
    const start = `${SITE}/download/file/id/${id}`;
    const res = await ctx.http.get(start, { followRedirects: false });
    const location = res.status >= 300 && res.status < 400 ? res.header('location') : null;
    if (!res.file && !location) {
      throw new TemporaryError(
        { de: `IronFiles: kein Download erhalten (HTTP ${res.status})`, en: `IronFiles: no download received (HTTP ${res.status})` },
        60 * 60,
      );
    }
    // The API's size is rounded to KB, so only the name goes along.
    return { url: location ? resolveUrl(start, location) : start, name: file.name, maxConnections: 1 };
  },
});
