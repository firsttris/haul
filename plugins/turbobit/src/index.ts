/**
 * Turbobit, premium ("Turbo") only, through the JSON API of its website (app.turbobit.net).
 *
 * Reference: JD TurbobitCore $Revision: 54385 $ ("website V2") and TurboBitNet
 * $Revision: 52753 $; pyLoad TurbobitNet (account 0.16, downloader 0.58) uses the same API. Not
 * tested with a real account yet.
 *
 * - Errors are `{ error_name?, message?, data? }`, also with HTTP 400 and 422, so the body is read
 *   whatever the status.
 * - `POST /api/auth/login`: `email`, `password` (at most 24 characters), `captchaResponse`,
 *   `captchaIndex`; the session is a cookie and the
 *   answer empty (`null`). With `needCaptcha` or `invalid_captcha`,
 *   `GET /api/captcha` names the captcha (`driver`, `publicKey`, `index`), which the user solves in
 *   the browser. They can turn it off in the account's settings.
 * - `GET /api/user/info`: `premium.status` (`active`, `banned` when the traffic of the day is used
 *   up, else free) and `premium.expiredAt`. Without a session it redirects to `?login=true`.
 * - `GET /api/premium/info`: `dayTrafficLeft` in GB, as text.
 * - `POST /api/download/info` with `fileId`: `file.name`, `file.size` and, with Turbo, the mirrors in
 *   `downloadUrls`. Each redirects to the file (`md5=` in its URL) or to `/error/download/ip`. A
 *   Referer must not be sent to them.
 */
import type { AccountInfo, Ctx, TokenCaptchaKind } from '@haul/plugin-sdk';
import { AccountError, definePlugin, OfflineError, PluginError, resolveUrl, TemporaryError } from '@haul/plugin-sdk';

const SITE = 'https://turbobit.net';
const API = 'https://app.turbobit.net/api';
const DOMAINS = ['turbobit.net', 'turbo.to', 'turb.to', 'turb.cc', 'trbt.cc', 'turbobit.cc', 'turbobit.pw'];
const HOST = DOMAINS.map((domain) => domain.replaceAll('.', '\\.')).join('|');
const FILE = new RegExp(
  `^https?://(?:(?:www|new|app|cdn|m)\\.)?(?:${HOST})/(?:download/free/([a-z0-9]+)(?:[/?#]|$)|([a-z0-9]+)(?:/[^/?#]+)?\\.html(?:[?#]|$))`,
  'i',
);
/** Where a mirror that does not work leads. */
const ERROR_PAGE = /^https?:\/\/[^/]+\/error\//i;
const IP_LIMIT = /^https?:\/\/[^/]+\/error\/download\/ip/i;
/** The site takes no longer password (JD getAccountPasswordForLogin). */
const PASSWORD_LENGTH = 24;
const CAPTCHA_TRIES = 3;
const GB = 1e9;

interface Failure {
  error_name?: string;
  message?: string;
  data?: unknown;
}

interface User {
  premium?: { status?: string; expiredAt?: string };
}

interface Download {
  file?: { name?: string; size?: number };
  downloadUrls?: string[] | null;
  premium?: boolean;
}

interface CaptchaInfo {
  driver?: string;
  publicKey?: string;
  index?: number;
}

const both = (text: string) => ({ de: `Turbobit: ${text}`, en: `Turbobit: ${text}` });
const limitReached = () => new TemporaryError({ de: 'Turbobit: Premium-Downloadlimit erreicht', en: 'Turbobit: premium download limit reached' }, 30 * 60);

/** The JSON answer (`null` and `[]`, as after a login, are an empty one), or null for a page (the redirect of a call without a session). */
async function call<T>(ctx: Ctx, path: string, json?: unknown): Promise<(T & Failure) | null> {
  const headers = { Accept: 'application/json, text/plain, */*' };
  const res = json === undefined ? await ctx.http.get(API + path, { headers }) : await ctx.http.post(API + path, null, { headers, json });
  if (res.status === 429 || res.status >= 500) {
    throw new TemporaryError({ de: `Turbobit: nicht erreichbar (HTTP ${res.status})`, en: `Turbobit: not available (HTTP ${res.status})` }, 5 * 60);
  }
  try {
    return res.json<(T & Failure) | null>() ?? ({} as T & Failure);
  } catch {
    return null;
  }
}

const unexpected = () => new TemporaryError({ de: 'Turbobit: unerwartete Antwort', en: 'Turbobit: unexpected answer' }, 5 * 60);

/** The reason of an error in words: the site's own text, else the error's name. */
function reason(answer: Failure): string {
  const texts = answer.data && typeof answer.data === 'object' ? Object.values(answer.data).flat() : [];
  return texts.find((text): text is string => typeof text === 'string') ?? answer.message ?? answer.error_name ?? '';
}

const failed = (answer: Failure) => !!(answer.error_name || answer.message);

const wantsCaptcha = (answer: Failure) =>
  answer.error_name === 'invalid_captcha' || (answer.data as { needCaptcha?: boolean } | undefined)?.needCaptcha === true;

/** The user solves the login's captcha in the browser. */
async function solveCaptcha(ctx: Ctx) {
  const info = await call<CaptchaInfo>(ctx, '/captcha');
  const kind = /^(recaptcha|hcaptcha|turnstile)/i.exec(info?.driver ?? '')?.[1].toLowerCase() as TokenCaptchaKind | undefined;
  if (!kind || !info?.publicKey) {
    throw new AccountError({
      de: 'Turbobit: unbekanntes Captcha bei der Anmeldung. Schalte es auf turbobit.net in den Account-Einstellungen ab.',
      en: 'Turbobit: unknown captcha at the login. Turn it off on turbobit.net in the account settings.',
    });
  }
  const captchaResponse = await ctx.captcha.solve({ kind, siteKey: info.publicKey, pageUrl: `${SITE}/login` });
  return { captchaResponse, captchaIndex: info.index ?? 0 };
}

async function login(ctx: Ctx): Promise<void> {
  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError({ de: 'Turbobit: E-Mail und Passwort fehlen', en: 'Turbobit: e-mail and password missing' });
  const attempt = async (tries: number, captcha: { captchaResponse: string; captchaIndex: number }): Promise<void> => {
    const answer = await call(ctx, '/auth/login', {
      email: account.user.trim(),
      password: account.secret.slice(0, PASSWORD_LENGTH),
      captcha: true,
      ...captcha,
    });
    if (!answer) throw unexpected();
    if (!failed(answer)) return;
    if (wantsCaptcha(answer) && tries < CAPTCHA_TRIES) return attempt(tries + 1, await solveCaptcha(ctx));
    throw new AccountError({ de: `Turbobit: Anmeldung fehlgeschlagen (${reason(answer)})`, en: `Turbobit: login failed (${reason(answer)})` });
  };
  await attempt(0, { captchaResponse: '', captchaIndex: 0 });
}

/** The account's premium state; logs in when the kept session is gone. */
async function user(ctx: Ctx): Promise<{ premium: boolean; validUntil?: number }> {
  // The old site has no API; English for the texts of errors (JD prepBrowserWebsiteV2).
  ctx.cookies.set(API, 'site_version=2; Domain=turbobit.net; Path=/');
  ctx.cookies.set(API, 'user_lang=en; Domain=turbobit.net; Path=/');
  const kept = await call<User>(ctx, '/user/info');
  if (!kept?.premium) await login(ctx);
  const info = kept?.premium ? kept : await call<User>(ctx, '/user/info');
  if (!info?.premium) throw unexpected();
  if (info.premium.status === 'banned') throw limitReached();
  const until = Date.parse(`${info.premium.expiredAt ?? ''}`.replace(' ', 'T').concat('Z'));
  return { premium: info.premium.status === 'active', validUntil: Number.isFinite(until) ? until : undefined };
}

async function trafficLeft(ctx: Ctx): Promise<number | undefined> {
  const left = (await call<{ dayTrafficLeft?: string | number | null }>(ctx, '/premium/info'))?.dayTrafficLeft;
  const gb = Number(String(left ?? '').replace(',', '.') || Number.NaN);
  return Number.isFinite(gb) ? Math.max(0, Math.round(gb * GB)) : undefined;
}

async function download(link: string, ctx: Ctx): Promise<Download> {
  const match = FILE.exec(link);
  const fileId = match?.[1] ?? match?.[2];
  if (!fileId) throw new PluginError('fatal', { de: 'kein Turbobit-Datei-Link', en: 'not a Turbobit file link' });
  const answer = await call<Download>(ctx, '/download/info', { fileId, referrer: null, site: null, shortDomain: '' });
  if (!answer) throw unexpected();
  if (answer.error_name === 'file_is_not_available_for_download') {
    throw new OfflineError({ de: 'Turbobit: Datei nicht gefunden', en: 'Turbobit: file not found' });
  }
  if (failed(answer)) throw new TemporaryError(both(reason(answer)), 10 * 60);
  return answer;
}

const metadata = ({ file }: Download) => ({ name: file?.name, size: file?.size });

function md5(url: string) {
  const value = /[?&]md5=([a-f0-9]{32})\b/i.exec(url)?.[1];
  return value ? { type: 'md5' as const, value: value.toLowerCase() } : undefined;
}

/** The file's URL behind the first mirror that works. */
async function fromMirrors(ctx: Ctx, mirrors: string[]): Promise<string> {
  // let: whether a mirror was busy, for the error when none of them works
  let busy = false;
  // The API does not encode a `%` in them, the site then answers 400 (JD handleDownload).
  for (const mirror of new Set(mirrors.map((href) => resolveUrl(SITE, href.replaceAll('%', '%25'))))) {
    const res = await ctx.http.get(mirror, { followRedirects: false });
    busy ||= res.status === 503;
    if (res.ok() && res.file) return mirror;
    const location = res.status >= 300 && res.status < 400 ? res.header('location') : null;
    const url = location && resolveUrl(mirror, location);
    if (url && IP_LIMIT.test(url)) throw limitReached();
    if (url && !ERROR_PAGE.test(url)) return url;
  }
  if (busy) throw new TemporaryError({ de: 'Turbobit: zu viele Verbindungen', en: 'Turbobit: too many connections' }, 30);
  throw new TemporaryError({ de: 'Turbobit: kein Download-Link erhalten', en: 'Turbobit: no download link received' }, 5 * 60);
}

export default definePlugin({
  id: 'turbobit',
  name: 'Turbobit',
  version: 2,
  domains: DOMAINS,
  matches: [FILE],
  accountRequired: true,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des Turbobit-Accounts. Zum Herunterladen ist Turbo-Zugang nötig. Verlangt die Anmeldung ein Captcha, löst du es im Browser oder schaltest es in den Account-Einstellungen von Turbobit ab.',
      en: 'E-mail and password of the Turbobit account. Downloads need Turbo access. If the login asks for a captcha, solve it in the browser or turn it off in the account settings of Turbobit.',
    },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    const state = await user(ctx);
    return { valid: true, ...state, trafficLeft: state.premium ? await trafficLeft(ctx) : undefined };
  },

  async check(link, ctx) {
    try {
      return { online: true, ...metadata(await download(link, ctx)) };
    } catch (error) {
      if (error instanceof OfflineError) return { online: false };
      throw error;
    }
  },

  async resolve(link, ctx) {
    if (!(await user(ctx)).premium) throw new AccountError({ de: 'Turbobit: Turbo-Zugang nötig', en: 'Turbobit: Turbo access required' });
    const file = await download(link, ctx);
    // The account is Turbo, the download is not: the limit is reached (JD handleDownload).
    if (!file.downloadUrls && file.premium === false) throw limitReached();
    const url = await fromMirrors(ctx, file.downloadUrls ?? []);
    return { url, ...metadata(file), hash: md5(url) };
  },
});
