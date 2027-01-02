/**
 * rapidgator.net (also rg.to, rapidgator.asia): free downloads with a captcha, premium through
 * the API.
 *
 * References: pyLoad's RapidgatorNet downloader (0.60) and account plugin (0.25). Checked on the
 * real site 2026-11-30: an unknown file id redirects to `/article/premium`. The v2 API as in
 * RapidGator's documentation (https://rapidgator.net/article/api/index) and JD RapidGatorNet; a
 * premium download through it is not tested yet.
 *
 * - Links are `https://rapidgator.net/file/<id>[/<name>.html]`; every domain is rewritten to
 *   that (pyLoad URL_REPLACEMENTS).
 * - Premium: `POST /api/v2/user/login` with `login`, `password` gives a `token` (kept with
 *   `memo`, renewed when the API answers 401). `/user/info?token=` gives `user.is_premium`,
 *   `premium_end_time` (Unix seconds) and `traffic.left` (bytes), `/file/info?token=&file_id=` the
 *   name, size and MD5, `/file/download?token=&file_id=` the `download_url`. 404 for the file info
 *   means offline. 423 means the account cannot download now, and for accounts without premium the
 *   download is refused or a 404 although the file exists (JD handle404API): the file is then
 *   downloaded as a guest.
 * - Free (pyLoad handle_free): the file page sets `fid` and `secs`.
 *   `GET /download/AjaxStartTimer?fid=` (with `X-Requested-With`) gives a `sid`; after `secs`
 *   seconds `GET /download/AjaxGetDownloadLink?sid=` answers `state: done`. `GET /download/captcha`
 *   then shows a Turnstile (formerly reCaptcha) the user solves in the browser; its form is posted
 *   back with the token in the widget's field and in `DownloadCaptchaForm[verifyCode]`. The answer
 *   carries the link as `return 'https://…rapidgator.net/…';`.
 * - The free link takes no Range request (JD RapidGatorNet $Revision: 53890 $, isResumeable): the
 *   server answers HTTP 400 with `X-Error: Unexpected range request`, so free downloads cannot
 *   resume and start over.
 * - Free limits (pyLoad check_errors): daily (until midnight) and hourly download limits, one
 *   file at a time, a delay between downloads, files up to a size or for premium only.
 */

import type { AccountInfo, Ctx, HttpResponse, Resolved } from '@haul/plugin-sdk';
import {
  AccountError,
  bilingual,
  CAPTCHA_FIELD,
  checkAnswered,
  definePlugin,
  findCaptcha,
  HosterLimitError,
  md5Hash,
  memo,
  OfflineError,
  PluginError,
  parseForms,
  parseSize,
  query,
  resolveUrl,
  TemporaryError,
} from '@haul/plugin-sdk';

const SITE = 'https://rapidgator.net';
const API = `${SITE}/api/v2`;
/** pyLoad __pattern__. */
const FILE = /^https?:\/\/(?:www\.)?(?:rapidgator\.(?:net|asia)|rg\.to)\/file\/(\w+)/i;
const UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36';
/** JD renews a session after 45 minutes: an old one can get a 404 for the download of a file that exists. */
const SESSION_SECONDS = 45 * 60;
/** Longest countdown the plugin waits out itself; beyond that the hoster waits (pyLoad max_wait). */
const MAX_WAIT = 10 * 60;

/** `https://rapidgator.net/file/<id>`, or null for other links. */
export function fileUrl(link: string): string | null {
  const id = FILE.exec(link)?.[1];
  return id ? `${SITE}/file/${id}` : null;
}

function mustFileUrl(link: string): string {
  const url = fileUrl(link);
  if (!url) throw new PluginError('fatal', { de: `kein RapidGator-Datei-Link: ${link}`, en: `not a RapidGator file link: ${link}` });
  return url;
}

// ---- API (premium) ---------------------------------------------------------------------------

interface ApiAnswer {
  status: number;
  details: string;
  data: Record<string, unknown>;
}

async function api(ctx: Ctx, method: string, params: Record<string, string>, post = false): Promise<ApiAnswer> {
  const url = `${API}/${method}`;
  const headers = { 'User-Agent': UA, Accept: 'application/json' };
  const res = post ? await ctx.http.post(url, params, { headers }) : await ctx.http.get(`${url}?${query(params)}`, { headers });
  let json: { status?: number; details?: string | null; response?: Record<string, unknown> | null };
  try {
    json = res.json();
  } catch {
    throw new TemporaryError({ de: `RapidGator: API antwortet nicht (HTTP ${res.status})`, en: `RapidGator: API not answering (HTTP ${res.status})` }, 5 * 60);
  }
  return { status: json.status ?? res.status, details: json.details ?? '', data: json.response ?? {} };
}

/** The session id of the account: the kept one, else a new login (pyLoad signin). */
async function session(ctx: Ctx, renew = false): Promise<string> {
  const kept = renew ? undefined : memo.get(ctx, SITE, 'api-v2-token');
  if (kept) return kept;
  const account = ctx.account.get()!;
  // POST, so the password is never part of a URL (logs, debug pages).
  const login = await api(ctx, 'user/login', { login: account.user.trim(), password: account.secret }, true);
  const sid = login.data.token;
  if (login.status !== 200 || !sid) {
    const why = login.details ? ` (${login.details})` : '';
    throw new PluginError('account', { de: `RapidGator: Anmeldung fehlgeschlagen${why}`, en: `RapidGator: login failed${why}` });
  }
  memo.set(ctx, SITE, 'api-v2-token', String(sid), SESSION_SECONDS);
  return String(sid);
}

/** JD handleErrors_api: these mean a new login, whatever the status. */
const SESSION_ERROR = /session (?:not|doesn't) exist|session not found|download session is not for you/i;

/** An API call with the account's session; one new login when the session has expired. */
async function apiWithSession(ctx: Ctx, method: string, params: Record<string, string>): Promise<ApiAnswer> {
  const answer = await api(ctx, method, { token: await session(ctx), ...params });
  if (answer.status !== 401 && !SESSION_ERROR.test(answer.details)) return answer;
  return api(ctx, method, { token: await session(ctx, true), ...params });
}

function apiFailure(answer: ApiAnswer): never {
  if (answer.status === 404) throw new OfflineError({ de: 'RapidGator: Datei nicht gefunden', en: 'RapidGator: file not found' });
  if (answer.status === 401) throw new PluginError('account', { de: 'RapidGator: Sitzung abgelehnt', en: 'RapidGator: session rejected' });
  const why = answer.details ? ` (${answer.details})` : '';
  throw new TemporaryError({ de: `RapidGator: API-Fehler ${answer.status}${why}`, en: `RapidGator: API error ${answer.status}${why}` }, 60);
}

function fileInfo(response: Record<string, unknown>) {
  const data = (response.file ?? {}) as Record<string, unknown>;
  return {
    name: typeof data.name === 'string' ? data.name : undefined,
    size: Number(data.size) || undefined,
    hash: md5Hash(data.hash),
  };
}

// ---- website (free) --------------------------------------------------------------------------

async function page(ctx: Ctx, url: string, referer?: string): Promise<HttpResponse> {
  // pyLoad: COOKIES lang=en, so the texts below are English.
  ctx.cookies.set(SITE, 'lang=en; Path=/');
  return ctx.http.get(url, { headers: { 'User-Agent': UA, ...(referer ? { Referer: referer } : {}) } });
}

function isOffline(res: HttpResponse): boolean {
  return res.status === 404 || /\/article\/premium/.test(res.url) || />\s*(?:404 File not found|Error 404|File not found)/i.test(res.body);
}

function secondsToMidnight(): number {
  const now = new Date();
  return Math.ceil((Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate() + 1) - now.getTime()) / 1000);
}

/** pyLoad check_errors and PREMIUM_ONLY_PATTERN. */
export function checkErrors(res: HttpResponse): void {
  checkTexts(res);
  checkAnswered(res, 'RapidGator');
}

function checkTexts(res: HttpResponse): void {
  const html = res.body;
  if (isOffline(res)) throw new OfflineError({ de: 'RapidGator: Datei nicht gefunden', en: 'RapidGator: file not found' });
  if (/You can download files up to|This file can be downloaded by premium only\s*</i.test(html)) {
    throw new PluginError('fatal', { de: 'RapidGator: nur mit Premium-Account ladbar', en: 'RapidGator: downloadable with a premium account only' });
  }
  const limit = /You have reached your (daily|hourly) downloads limit/i.exec(html)?.[1]?.toLowerCase();
  if (limit === 'daily') {
    throw new HosterLimitError({ de: 'RapidGator: tägliches Download-Limit erreicht', en: 'RapidGator: daily download limit reached' }, secondsToMidnight());
  }
  if (limit === 'hourly') {
    throw new HosterLimitError({ de: 'RapidGator: stündliches Download-Limit erreicht', en: 'RapidGator: hourly download limit reached' }, 60 * 60);
  }
  if (/You can`t download more than 1 file at a time in free mode/i.test(html)) {
    throw new HosterLimitError({ de: 'RapidGator: ohne Premium nur eine Datei gleichzeitig', en: 'RapidGator: one file at a time without premium' }, 15 * 60, {
      parallel: true,
    });
  }
  const delay = /(?:Delay between downloads must be not less than|Try again in)\s*(\d+)\s*(min|sec|hour)/i.exec(html);
  if (delay) {
    const unit = delay[2].toLowerCase();
    const seconds = Number(delay[1]) * (unit === 'hour' ? 3600 : unit === 'min' ? 60 : 1);
    throw new HosterLimitError({ de: 'RapidGator: Wartezeit zwischen Downloads', en: 'RapidGator: delay between downloads' }, seconds);
  }
}

function pageInfo(html: string) {
  // pyLoad NAME_PATTERN and SIZE_PATTERN
  const name = /<title>\s*Download file\s+(.+?)\s*<\/title>/i.exec(html)?.[1];
  const size = /File size:\s*<strong>\s*([\d.,]+\s*\w+)\s*<\/strong>/i.exec(html)?.[1];
  return { name, size: size ? parseSize(size) : undefined };
}

/** pyLoad LINK_FREE_PATTERN. */
const freeLink = (html: string) => /return '(https?:\/\/\w+\.rapidgator\.net\/[^']*)';/.exec(html)?.[1];

async function ajax<T>(ctx: Ctx, url: string, referer: string): Promise<T> {
  const res = await ctx.http.get(url, {
    headers: { 'User-Agent': UA, Accept: 'application/json, text/javascript, */*; q=0.01', 'X-Requested-With': 'XMLHttpRequest', Referer: referer },
  });
  try {
    return res.json<T>();
  } catch {
    checkErrors(res);
    throw new TemporaryError({ de: 'RapidGator: unerwartete Antwort beim Countdown', en: 'RapidGator: unexpected answer during the countdown' }, 60);
  }
}

async function resolveFree(url: string, ctx: Ctx): Promise<Resolved> {
  const file = await page(ctx, url);
  checkErrors(file);
  const { name, size } = pageInfo(file.body);
  const jsVar = (key: string) => new RegExp(`var\\s+${key}\\s*=\\s*'?([^';]*)'?;`).exec(file.body)?.[1];
  const fid = jsVar('fid');
  if (!fid) throw new PluginError('fatal', { de: 'RapidGator: Datei-ID nicht auf der Seite', en: 'RapidGator: file id missing on the page' });

  const timer = await ajax<{ sid?: string; secs?: number }>(ctx, resolveUrl(SITE, `${jsVar('startTimerUrl') || '/download/AjaxStartTimer'}?fid=${fid}`), url);
  if (!timer.sid) throw new TemporaryError({ de: 'RapidGator: Countdown nicht gestartet', en: 'RapidGator: countdown did not start' }, 5 * 60);
  const secs = Number(timer.secs ?? jsVar('secs') ?? 0);
  if (secs > MAX_WAIT) throw new HosterLimitError({ de: 'RapidGator: lange Wartezeit', en: 'RapidGator: long wait' }, secs);
  if (secs > 0) await ctx.wait(secs);

  const ready = await ajax<{ state?: string }>(ctx, resolveUrl(SITE, `${jsVar('getDownloadUrl') || '/download/AjaxGetDownloadLink'}?sid=${timer.sid}`), url);
  if (ready.state !== 'done') throw new TemporaryError({ de: 'RapidGator: Countdown nicht abgeschlossen', en: 'RapidGator: countdown not finished' }, 60);

  const captchaUrl = resolveUrl(SITE, jsVar('captchaUrl') || '/download/captcha');
  let res = await page(ctx, captchaUrl, url);
  let link = freeLink(res.body);
  if (!link) {
    checkErrors(res);
    const widget = findCaptcha(res.body);
    if (!widget) throw new PluginError('fatal', { de: 'RapidGator: unbekanntes Captcha', en: 'RapidGator: unknown captcha' });
    // The user solves it in the browser on rapidgator.net (Tampermonkey script, docs/captchas.md).
    const token = await ctx.captcha.solve({ kind: widget.kind, siteKey: widget.siteKey, pageUrl: captchaUrl });
    const form = parseForms(res.body).find((f) => Object.keys(f.fields).some((k) => k.startsWith('DownloadCaptchaForm')) || /captcha/i.test(f.action ?? ''));
    res = await ctx.http.post(
      resolveUrl(captchaUrl, form?.action || captchaUrl),
      { ...(form?.fields ?? {}), [CAPTCHA_FIELD[widget.kind]]: token, 'DownloadCaptchaForm[verifyCode]': token },
      { headers: { 'User-Agent': UA, Referer: captchaUrl } },
    );
    if (/The verification code is incorrect/i.test(res.body)) {
      throw new TemporaryError({ de: 'RapidGator: Captcha nicht angenommen', en: 'RapidGator: captcha not accepted' });
    }
    link = freeLink(res.body);
    if (!link) {
      checkTexts(res);
      // Without a wait, so that it counts as an attempt: each one costs somebody a captcha.
      if (res.status >= 400) {
        throw new TemporaryError({
          de: `RapidGator: Serverfehler ${res.status} nach dem Captcha`,
          en: `RapidGator: server error ${res.status} after the captcha`,
        });
      }
      throw new PluginError('fatal', { de: 'RapidGator: kein Download-Link nach dem Captcha', en: 'RapidGator: no download link after the captcha' });
    }
  }
  // One connection without premium (pyLoad, JD getMaxChunks). The free link refuses Range
  // requests: HTTP 400 with `X-Error: Unexpected range request` (JD isResumeable), and the
  // next try is then taken for a second download at once (issue #93).
  return { url: link, headers: { 'User-Agent': UA, Referer: captchaUrl }, name, size, maxConnections: 1, ranges: false, free: true };
}

// ---- plugin ----------------------------------------------------------------------------------

export default definePlugin({
  id: 'rapidgator',
  name: 'RapidGator',
  version: 7,
  domains: ['rapidgator.net', 'rg.to', 'rapidgator.asia'],
  matches: [FILE],
  accountRequired: false,
  // Without premium one file at a time (pyLoad IP_BLOCKED_ERROR_PATTERN, JD controlMaxFreeDownloads).
  serial: true,
  maxFreeDownloads: 1,
  // JD RapidGatorNet: FREE_RECONNECTWAIT_GENERAL_MILLIS * 10 (10 hours) before a second slot may try.
  freeParallelAfterSecs: 10 * 3600,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des RapidGator-Accounts. Mit Premium lädt Haul über die API, ohne Countdown und Captcha.',
      en: 'E-mail and password of the RapidGator account. With premium, Haul downloads through the API, without countdown or captcha.',
    },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    let info: ApiAnswer;
    try {
      info = await apiWithSession(ctx, 'user/info', {});
    } catch (e) {
      if (e instanceof PluginError && e.haulKind === 'account') return { valid: false, message: e.message };
      throw e;
    }
    if (info.status !== 200) return { valid: false, message: `RapidGator: ${info.details || info.status}` };
    const user = info.data.user as { is_premium?: boolean; premium_end_time?: number; traffic?: { left?: number | string | null } } | undefined;
    if (!user) throw new TemporaryError({ de: 'RapidGator: Account-Daten nicht abrufbar', en: 'RapidGator: account details unavailable' }, 60);
    const expires = Number(user.premium_end_time) * 1000 || undefined;
    const premium = user.is_premium === true;
    const traffic = user.traffic?.left == null ? undefined : Number(user.traffic.left);
    return {
      valid: true,
      premium,
      validUntil: expires,
      trafficLeft: premium && Number.isFinite(traffic) ? traffic : undefined,
      message: premium ? 'Premium' : bilingual('Kostenlos', 'Free'),
    };
  },

  async check(link, ctx) {
    const url = mustFileUrl(link);
    if (ctx.account.get()) {
      const fileId = url.slice(`${SITE}/file/`.length);
      const info = await apiWithSession(ctx, 'file/info', { file_id: fileId });
      if (info.status === 404) return { online: false };
      if (info.status === 200) return { online: true, ...fileInfo(info.data) };
    }
    const res = await page(ctx, url);
    if (isOffline(res)) return { online: false };
    checkAnswered(res, 'RapidGator');
    return { online: true, ...pageInfo(res.body) };
  },

  async resolve(link, ctx): Promise<Resolved> {
    const url = mustFileUrl(link);
    if (ctx.account.get()) {
      const fileId = url.slice(`${SITE}/file/`.length);
      const info = await apiWithSession(ctx, 'file/info', { file_id: fileId });
      if (info.status !== 200 && info.status !== 423) apiFailure(info);
      const dl = info.status === 200 ? await apiWithSession(ctx, 'file/download', { file_id: fileId }) : info;
      if (dl.status === 200 && typeof dl.data.download_url === 'string') {
        return { url: dl.data.download_url, headers: { 'User-Agent': UA }, ...fileInfo(info.data) };
      }
      // This account cannot download it (now). Otherwise it downloads as a guest.
      if (dl.status !== 423 && dl.status !== 404 && !/premium|You can download files up to/i.test(dl.details)) apiFailure(dl);
      if (!ctx.freeFallback) {
        const why = dl.details ? ` (${dl.details})` : '';
        const limit = /(daily|hourly)/i.exec(dl.details)?.[1]?.toLowerCase();
        if (dl.status === 423 || limit) {
          const wait = limit === 'daily' ? secondsToMidnight() : 60 * 60;
          throw new TemporaryError(
            { de: `RapidGator: Account kann gerade nicht laden${why}`, en: `RapidGator: the account cannot download right now${why}` },
            wait,
          );
        }
        throw new AccountError({
          de: `RapidGator: Account ist nicht Premium${why}`,
          en: `RapidGator: the account is not premium${why}`,
        });
      }
    }
    return resolveFree(url, ctx);
  },
});
