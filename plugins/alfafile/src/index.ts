/**
 * Alfafile: free downloads through the website, premium through the official API.
 *
 * References: the API's docs (alfafile.net/api/doc, read on 2026-12-24), JD AlfafileNet
 * $Revision: 52251 $ (mirror 2026-12), pyLoad AlfafileNet. Checked live on 2026-12-24: a removed
 * file and the API's error answers. Free and premium downloads are not tested.
 *
 * API: `GET /api/v1/<method>` answers `{ response, status, details }`. JD has seen a "1" before the
 * JSON, so it is read from the first brace.
 * - `user/login?login=&password=` gives a token and the account's state; it is kept, and a call
 *   that answers 401 logs in again.
 * - `file/download?file_id=&token=` gives the direct URL.
 *
 * Website (free): `/download/start_timer/<id>` answers JSON with the countdown and the next page,
 * which has a captcha and then the link. One connection, no resume.
 */
import type { AccountInfo, Ctx, HttpResponse } from '@haul/plugin-sdk';
import {
  AccountError,
  CAPTCHA_FIELD,
  definePlugin,
  findCaptcha,
  HosterLimitError,
  match,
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

const SITE = 'https://alfafile.net';
const API = `${SITE}/api/v1`;
const FILE = /^https?:\/\/(?:www\.)?alfafile\.net\/file\/([a-z0-9]+)/i;
const FOLDER = /^https?:\/\/(?:www\.)?alfafile\.net\/folder\/([a-z0-9]+)/i;
/** A longer countdown is the wait between downloads, not one to sit out in a call. */
const MAX_COUNTDOWN = 180;

interface User {
  is_premium?: boolean | number;
  premium_end_time?: number | string | null;
  traffic?: { left?: number | string };
}

interface Answer<T> {
  response: T | null;
  status: number;
  details?: string | null;
}

const both = (text: string) => ({ de: `Alfafile: ${text}`, en: `Alfafile: ${text}` });
const notFound = () => new OfflineError({ de: 'Alfafile: Datei nicht gefunden', en: 'Alfafile: file not found' });
const noLink = () => new TemporaryError({ de: 'Alfafile: kein Download-Link erhalten', en: 'Alfafile: no download link received' }, 5 * 60);

function fileId(link: string): string {
  const id = FILE.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', { de: 'kein Alfafile-Datei-Link', en: 'not an Alfafile file link' });
  return id;
}

async function call<T>(ctx: Ctx, method: string, params: Record<string, string>): Promise<Answer<T>> {
  const res = await ctx.http.get(`${API}/${method}?${query(params)}`);
  try {
    return JSON.parse(res.body.slice(res.body.indexOf('{'))) as Answer<T>;
  } catch {
    throw new TemporaryError(both(`HTTP ${res.status}`), 5 * 60);
  }
}

/** The wait a text names ("Try again in 12 minutes"), in seconds. */
const minutesIn = (text: string) => Number(/Try again in (\d+) minutes?/i.exec(text)?.[1] ?? 0) * 60;

function failed({ status, details }: Answer<unknown>): never {
  const text = details ?? `API error ${status}`;
  if (status === 404) throw notFound();
  if (status === 401) throw new AccountError({ de: `Alfafile: Anmeldung fehlgeschlagen (${text})`, en: `Alfafile: login failed (${text})` });
  throw new TemporaryError(both(text), minutesIn(text) || (/temporarily unavailable/i.test(text) ? 30 : 5) * 60);
}

async function login(ctx: Ctx): Promise<{ token: string; user?: User }> {
  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError({ de: 'Alfafile: E-Mail und Passwort fehlen', en: 'Alfafile: e-mail and password missing' });
  const answer = await call<{ token?: string; user?: User }>(ctx, 'user/login', { login: account.user.trim(), password: account.secret });
  const token = answer.response?.token;
  if (answer.status !== 200 || !token) return failed(answer);
  memo.set(ctx, SITE, 'token', token);
  return { token, user: answer.response?.user };
}

/** A call with the account's token; a new login when the kept one has ended. */
async function authorized<T>(ctx: Ctx, method: string, params: Record<string, string> = {}): Promise<T> {
  const kept = memo.get(ctx, SITE, 'token');
  const first = kept ? await call<T>(ctx, method, { ...params, token: kept }) : null;
  const answer = first && first.status !== 401 ? first : await call<T>(ctx, method, { ...params, token: (await login(ctx)).token });
  if (answer.status !== 200 || !answer.response) return failed(answer);
  return answer.response;
}

const userInfo = async (ctx: Ctx) => (await authorized<{ user?: User }>(ctx, 'user/info')).user;
const isPremium = (user?: User) => Boolean(Number(user?.is_premium ?? 0));

async function filePage(ctx: Ctx, id: string): Promise<HttpResponse | null> {
  ctx.cookies.set(SITE, 'lang=en; Path=/');
  const page = await ctx.http.get(`${SITE}/file/${id}`);
  if (page.status === 404) return null;
  if (!page.ok()) throw new TemporaryError(both(`HTTP ${page.status}`), 5 * 60);
  return page;
}

const metadata = (html: string) => ({
  name: match(html, /id="st_file_name" title="([^"]*)"/i),
  size: parseSize(match(html, /<span class="size">([^<]*)<\/span>/i)),
});

function checkFree(html: string): void {
  if (/This file can be downloaded by premium users only|You can download files up to/i.test(html)) {
    throw new PluginError('fatal', {
      de: 'Alfafile: Datei nur mit Premium-Account ladbar',
      en: 'Alfafile: file can only be downloaded with a premium account',
    });
  }
  const wait = minutesIn(html);
  if (wait) throw new HosterLimitError({ de: 'Alfafile: Wartezeit bis zum nächsten Download', en: 'Alfafile: waiting for the next download' }, wait);
  if (/You can't download not more than \d+ file/i.test(html)) {
    throw new HosterLimitError({ de: 'Alfafile: nur ein Free-Download gleichzeitig', en: 'Alfafile: only one free download at a time' }, 20 * 60, {
      parallel: true,
    });
  }
  if (/You have reached your daily downloads limit/i.test(html)) {
    throw new HosterLimitError({ de: 'Alfafile: Tageslimit erreicht', en: 'Alfafile: daily limit reached' }, 3 * 60 * 60);
  }
}

async function countdown(ctx: Ctx, id: string): Promise<string> {
  const headers = { 'X-Requested-With': 'XMLHttpRequest', Accept: 'application/json, text/javascript, */*; q=0.01' };
  const res = await ctx.http.get(`${SITE}/download/start_timer/${id}`, { headers });
  const start = (() => {
    try {
      return res.json<{ html?: string; redirect_url?: string; timer?: number | string }>();
    } catch {
      throw new TemporaryError(both(`HTTP ${res.status}`), 5 * 60);
    }
  })();
  checkFree(start.html ?? '');
  if (!start.redirect_url) throw noLink();
  const wait = Number(start.timer ?? 0);
  if (wait > MAX_COUNTDOWN)
    throw new HosterLimitError({ de: 'Alfafile: Wartezeit bis zum nächsten Download', en: 'Alfafile: waiting for the next download' }, wait);
  await ctx.wait(wait + 1);
  return resolveUrl(`${SITE}/`, start.redirect_url);
}

const LINK = [/href="(https:\/\/[^"<>]+)" class="big_button"><span>\s*Download/i, /"(https?:\/\/[a-z0-9-]+\.alfafile\.[a-z]+\/(?:dl|download)\/[^"<>]+)"/i];

async function freeLink(ctx: Ctx, id: string): Promise<string> {
  const page = await ctx.http.get(await countdown(ctx, id));
  const direct = match(page.body, ...LINK);
  if (direct) return direct;
  checkFree(page.body);
  const captcha = findCaptcha(page.body);
  const form = parseForms(page.body).find(({ html }) => /value="send"/i.test(html) || !!findCaptcha(html));
  if (!form) throw noLink();
  const answer = captcha && { [CAPTCHA_FIELD[captcha.kind]]: await ctx.captcha.solve({ ...captcha, pageUrl: page.url }) };
  const res = await ctx.http.post(resolveUrl(page.url, form.action || page.url), { ...form.fields, ...answer });
  const link = match(res.body, ...LINK);
  if (link) return link;
  checkFree(res.body);
  if (findCaptcha(res.body)) throw new TemporaryError({ de: 'Alfafile: Captcha falsch', en: 'Alfafile: wrong captcha' });
  throw noLink();
}

export default definePlugin({
  id: 'alfafile',
  name: 'Alfafile',
  version: 3,
  domains: ['alfafile.net'],
  matches: [FILE, FOLDER],
  accountRequired: false,
  // JD getMaxSimultanFreeDownloadNum: 1.
  serial: true,
  maxFreeDownloads: 1,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: { de: 'E-Mail und Passwort des Alfafile-Accounts.', en: 'E-mail and password of the Alfafile account.' },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    const user = await userInfo(ctx);
    const until = Number(user?.premium_end_time ?? 0) * 1000;
    const left = Number(user?.traffic?.left ?? Number.NaN);
    return {
      valid: true,
      premium: isPremium(user),
      validUntil: until > 0 ? until : undefined,
      trafficLeft: Number.isFinite(left) ? left : undefined,
    };
  },

  async check(link, ctx) {
    const page = await filePage(ctx, fileId(link));
    return page ? { online: true, ...metadata(page.body) } : { online: false };
  },

  async crawl(link, ctx) {
    const folder = FOLDER.exec(link)?.[1];
    if (!folder) return { files: [{ url: link }] };
    ctx.cookies.set(SITE, 'lang=en; Path=/');
    const page = await ctx.http.get(`${SITE}/folder/${folder}`);
    const gone = () => new OfflineError({ de: 'Alfafile: Ordner leer oder gelöscht', en: 'Alfafile: folder empty or deleted' });
    if (page.status === 404) throw gone();
    if (!page.ok()) throw new TemporaryError(both(`HTTP ${page.status}`), 5 * 60);
    const ids = new Set([...page.body.matchAll(/"(?:https?:\/\/(?:www\.)?alfafile\.net)?\/file\/([a-z0-9]+)/gi)].map((m) => m[1]));
    if (!ids.size) throw gone();
    return {
      packageName: match(page.body, /class="ico_folder"[^>]*>\s*<\/span>([^<]+)<em/i),
      files: [...ids].map((id) => ({ url: `${SITE}/file/${id}` })),
    };
  },

  async resolve(link, ctx) {
    const id = fileId(link);
    // An account without premium downloads like a guest (JD handlePremium), unless free downloads
    // are switched off.
    const acc = ctx.account.get();
    if (acc && isPremium(await userInfo(ctx))) {
      const { file } = await authorized<{ file?: { name?: string; size?: number | string; hash?: string } }>(ctx, 'file/info', { file_id: id });
      const { download_url: url } = await authorized<{ download_url?: string }>(ctx, 'file/download', { file_id: id });
      if (!url) throw noLink();
      // JD ACCOUNT_PREMIUM_MAXCHUNKS.
      return { url, name: file?.name, size: Number(file?.size) || undefined, hash: md5Hash(file?.hash), maxConnections: 5 };
    }
    if (acc && !ctx.freeFallback) {
      throw new AccountError({
        de: 'Alfafile: Account ist nicht Premium und kostenlose Downloads sind ausgeschaltet',
        en: 'Alfafile: the account is not premium and free downloads are switched off',
      });
    }
    const page = await filePage(ctx, id);
    if (!page) throw notFound();
    return { url: await freeLink(ctx, id), ...metadata(page.body), maxConnections: 1, ranges: false, free: true };
  },
});
