/**
 * NitroFlare: free downloads through the website, premium through the official API.
 *
 * References: the API v2 (docs at nitroflare.com/member?s=general-api, behind a login), JD
 * NitroFlareCom $Revision: 54385 $ (mirror 2026-12) and pyLoad's NitroflareCom. Checked live on
 * 2026-12-24: getFileInfo for an unknown id. Free and premium downloads are not tested.
 *
 * API: `GET /api/v2/<method>` answers `{ type: 'success', result }` or `{ type: 'error', code, message }`.
 * - `getFileInfo?files=`: name, size, MD5, `premiumOnly`; an unknown id gives an empty list.
 * - `getKeyInfo?user=&premiumKey=`: status, traffic left, expiry. The key is the account's password.
 * - `getDownloadLink?file=&user=&premiumKey=`: the direct URL.
 * - Code 12 asks for a reCaptcha: its token goes to `solveCaptcha?user=`, then the call is repeated.
 *
 * Website (free): the file page is posted with `goToFreePage`, `ajax/freeDownload.php` starts the
 * timer and, after the countdown and a captcha, gives the link. One connection, no resume.
 */
import type { AccountInfo, CheckResult, CrawledFile, Ctx } from '@haul/plugin-sdk';
import {
  AccountError,
  CAPTCHA_FIELD,
  definePlugin,
  findCaptcha,
  HosterLimitError,
  match,
  md5Hash,
  OfflineError,
  PluginError,
  parseSize,
  query,
  resolveUrl,
  TemporaryError,
} from '@haul/plugin-sdk';
import { parseDate } from '@haul/plugin-sdk/xfs';

const SITE = 'https://nitroflare.com';
const API = `${SITE}/api/v2`;
const FREE = `${SITE}/ajax/freeDownload.php`;
const HOST = '^https?://(?:www\\.)?(?:nitroflare\\.(?:com|net)|nitro\\.download)';
const FILE = new RegExp(`${HOST}/(?:view|watch)/([A-Z0-9]+)`, 'i');
const FOLDER = new RegExp(`${HOST}/folder/(\\d+)/([A-Za-z0-9=]+)`, 'i');
/** The API's reCaptcha (JD). */
const API_CAPTCHA = '6Lenx_USAAAAAF5L1pmTWvWcH73dipAEzNnmNLgy';
const CAPTCHA_TRIES = 3;
const PER_PAGE = 100;
const MAX_PAGES = 100;
const XHR = { 'X-Requested-With': 'XMLHttpRequest' };

interface Answer<T> {
  type?: string;
  code?: number;
  message?: string;
  result?: T;
}

interface FileInfo {
  status: string;
  name?: string;
  size?: string | number;
  md5?: string;
  premiumOnly?: boolean;
  url?: string;
}

const both = (text: string) => ({ de: `NitroFlare: ${text}`, en: `NitroFlare: ${text}` });
const PREMIUM_ONLY = { de: 'NitroFlare: Datei nur mit Premium-Account ladbar', en: 'NitroFlare: file can only be downloaded with a premium account' };
const notFound = () => new OfflineError({ de: 'NitroFlare: Datei nicht gefunden', en: 'NitroFlare: file not found' });
const folderGone = () => new OfflineError({ de: 'NitroFlare: Ordner leer oder gelöscht', en: 'NitroFlare: folder empty or deleted' });
const seconds = (minutes: number) => minutes * 60;

function fileId(link: string): string {
  const id = FILE.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', { de: 'kein NitroFlare-Datei-Link', en: 'not a NitroFlare file link' });
  return id.toUpperCase();
}

function apiFailed({ code, message }: Answer<unknown>): never {
  switch (code) {
    case 1:
      throw new AccountError({ de: `NitroFlare: kein Premium-Zugriff (${message})`, en: `NitroFlare: no premium access (${message})` });
    case 4:
      throw notFound();
    case 6:
      throw new TemporaryError({ de: 'NitroFlare: Captcha falsch', en: 'NitroFlare: wrong captcha' });
    case 8:
      throw new AccountError({ de: 'NitroFlare: E-Mail oder Passwort falsch', en: 'NitroFlare: wrong e-mail or password' });
    default:
      throw new TemporaryError(both(message ?? `API error ${code}`), seconds(5));
  }
}

/** The API's captcha (JD: code 12), solved by the user for the account. */
async function solveApiCaptcha(ctx: Ctx, user: string): Promise<void> {
  const url = `${API}/solveCaptcha?${query({ user })}`;
  const response = await ctx.captcha.solve({ kind: 'recaptcha', siteKey: API_CAPTCHA, pageUrl: url });
  const res = await ctx.http.post(url, { response });
  if (!/passed/i.test(res.body)) throw new TemporaryError({ de: 'NitroFlare: Captcha falsch', en: 'NitroFlare: wrong captcha' });
  await ctx.http.get(`${url}&solved=1`);
}

async function api<T>(ctx: Ctx, method: string, params: Record<string, string>, tries = 0): Promise<T> {
  const res = await ctx.http.get(`${API}/${method}?${query(params)}`);
  const answer = parse<T>(res.body);
  if (!answer) throw new TemporaryError(both(`HTTP ${res.status}`), seconds(5));
  if (answer.type === 'success' && answer.result) return answer.result;
  if (answer.code === 12 && params.user && tries < CAPTCHA_TRIES) {
    await solveApiCaptcha(ctx, params.user);
    return api(ctx, method, params, tries + 1);
  }
  return apiFailed(answer);
}

function parse<T>(body: string): Answer<T> | null {
  try {
    return JSON.parse(body) as Answer<T>;
  } catch {
    return null;
  }
}

/** The entries of the files that are online, by id. */
async function infos(ctx: Ctx, ids: string[]): Promise<Map<string, FileInfo>> {
  const { files } = await api<{ files: Record<string, FileInfo> | [] }>(ctx, 'getFileInfo', { files: ids.join(',') });
  return new Map(Object.entries(files as Record<string, FileInfo>).filter(([, file]) => file.status === 'online'));
}

const info = async (ctx: Ctx, id: string) => (await infos(ctx, [id])).get(id);

function metadata(file: FileInfo) {
  return { name: file.name, size: Number(file.size) || undefined, hash: md5Hash(file.md5) };
}

const found = (file?: FileInfo): CheckResult => (file ? { online: true, ...metadata(file) } : { online: false });

function credentials(ctx: Ctx): { user: string; premiumKey: string } | null {
  const account = ctx.account.get();
  if (!account) return null;
  if (!account.user || !account.secret) throw new AccountError({ de: 'NitroFlare: E-Mail und Passwort fehlen', en: 'NitroFlare: e-mail and password missing' });
  return { user: account.user.trim(), premiumKey: account.secret };
}

interface KeyInfo {
  status?: string;
  trafficLeft?: number | string;
  expiryDate?: string | number;
}

const keyInfo = (ctx: Ctx, login: { user: string; premiumKey: string }) => api<KeyInfo>(ctx, 'getKeyInfo', login);
const isPremium = (key: KeyInfo) => key.status === 'active';

/** Errors of the free download's pages (JD handleErrors). */
function checkFree(html: string): void {
  if (/The captcha wasn't entered correctly|You have to fill the captcha/i.test(html)) {
    throw new TemporaryError({ de: 'NitroFlare: Captcha falsch', en: 'NitroFlare: wrong captcha' });
  }
  if (/File doesn't exist/i.test(html)) throw notFound();
  if (/This file is available with (?:premium key|Premium) only/i.test(html)) throw new PluginError('fatal', PREMIUM_ONLY);
  const limits: Array<[RegExp, number, { de: string; en: string }]> = [
    [/You have to wait \d+ minutes?/i, 0, { de: 'NitroFlare: Wartezeit bis zum nächsten Download', en: 'NitroFlare: waiting for the next download' }],
    // Without a time (JD: ERROR_IP_BLOCKED with its default of an hour).
    [/Free downloading is not possible/i, 60, { de: 'NitroFlare: Free-Download gerade nicht möglich', en: 'NitroFlare: no free download possible right now' }],
    [
      /You can't use free download with a VPN|To continue this download please/i,
      60,
      { de: 'NitroFlare: kein Free-Download über VPN', en: 'NitroFlare: no free downloads through a VPN' },
    ],
    [/Your ip (?:has|is) been blocked/i, 30, { de: 'NitroFlare: IP gesperrt', en: 'NitroFlare: IP blocked' }],
    [/Free download is currently unavailable due to overloading/i, 5, { de: 'NitroFlare: Server überlastet', en: 'NitroFlare: server overloaded' }],
    [/You don't have an entry ticket/i, 2, { de: 'NitroFlare: Download-Sitzung abgelaufen', en: 'NitroFlare: download session expired' }],
  ];
  const [pattern, minutes, message] = limits.find(([limit]) => limit.test(html)) ?? [];
  if (pattern && message) throw new HosterLimitError(message, seconds(minutes || Number(/You have to wait (\d+)/i.exec(html)?.[1])));
}

/** The captcha of the free page: a widget, else the site's own picture. */
async function freeCaptcha(ctx: Ctx, html: string, pageUrl: string): Promise<Record<string, string>> {
  const widget = findCaptcha(html);
  const captcha = await ctx.captcha.solve(widget ? { ...widget, pageUrl } : { kind: 'image', imageUrl: `${SITE}/plugins/cool-captcha/captcha.php`, pageUrl });
  return { captcha, ...(widget && { 'g-recaptcha-response': captcha, [CAPTCHA_FIELD[widget.kind]]: captcha }) };
}

async function freeLink(ctx: Ctx, id: string, pageUrl: string): Promise<string> {
  await ctx.http.post(`${SITE}/ajax/setCookie.php`, { fileId: id }, { headers: XHR });
  const page = await ctx.http.post(pageUrl, { goToFreePage: '' });
  checkFree(page.body);
  const headers = { ...XHR, Referer: page.url };
  checkFree((await ctx.http.post(FREE, { method: 'startTimer', fileId: id }, { headers })).body);
  // The countdown first: a token lasts two minutes, about as long as the longest countdown.
  await ctx.wait(Number(/data-timer="(\d+)"/.exec(page.body)?.[1] ?? /var timerSeconds = (\d+)/.exec(page.body)?.[1] ?? 120));
  const res = await ctx.http.post(FREE, { method: 'fetchDownload', ...(await freeCaptcha(ctx, page.body, page.url)) }, { headers });
  checkFree(res.body);
  const link = match(res.body, /href="(https?:\/\/[^"]+)"[^>]*>\s*Click here to download/i, /"(https?:\/\/[a-z0-9-]+\.nitroflare\.com\/[^"]+)"/i);
  if (!link) throw new TemporaryError({ de: 'NitroFlare: kein Download-Link erhalten', en: 'NitroFlare: no download link received' }, seconds(5));
  return link;
}

interface FolderPage {
  files?: Array<{ name?: string; url?: string; size?: string }>;
  total?: number | string;
  name?: string;
}

async function folderPage(ctx: Ctx, userId: string, folder: string, page: number): Promise<FolderPage> {
  const form = { userId, folder, page: String(page), perPage: String(PER_PAGE) };
  const res = await ctx.http.post(`${SITE}/ajax/folder.php`, form, { headers: XHR });
  if (res.status === 404) throw folderGone();
  try {
    return res.json<FolderPage>();
  } catch {
    throw new TemporaryError({ de: 'NitroFlare: Ordner nicht lesbar', en: 'NitroFlare: folder unreadable' }, seconds(5));
  }
}

export default definePlugin({
  id: 'nitroflare',
  name: 'NitroFlare',
  version: 3,
  domains: ['nitroflare.com', 'nitroflare.net', 'nitro.download'],
  matches: [FILE, FOLDER],
  accountRequired: false,
  // JD controlFree: guests start one download at a time, else every file asks for its captcha.
  serial: true,
  maxFreeDownloads: 1,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des NitroFlare-Accounts, kein Premium-Key. Verlangt NitroFlare ein Captcha, löst du es im Browser.',
      en: 'E-mail and password of the NitroFlare account, not a premium key. If NitroFlare asks for a captcha, solve it in the browser.',
    },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    const login = credentials(ctx);
    if (!login) throw new AccountError({ de: 'NitroFlare: kein Account', en: 'NitroFlare: no account' });
    const key = await keyInfo(ctx, login);
    // `0` without premium.
    const until = parseDate(`${key.expiryDate}`);
    const left = Number(key.trafficLeft ?? Number.NaN);
    return {
      valid: true,
      premium: isPremium(key),
      validUntil: until,
      trafficLeft: Number.isFinite(left) ? left : undefined,
    };
  },

  async check(link, ctx) {
    return found(await info(ctx, fileId(link)));
  },

  async checkMany(links, ctx) {
    const ids = links.map((link) => (FILE.test(link) ? fileId(link) : null));
    const files = await infos(ctx, [...new Set(ids.filter((id) => id !== null))]);
    return ids.map((id) => (id === null ? null : found(files.get(id))));
  },

  async crawl(link, ctx) {
    const [, userId, folder] = FOLDER.exec(link) ?? [];
    if (!userId || !folder) return { files: [{ url: link }] };
    const first = await folderPage(ctx, userId, folder, 1);
    const pages = [first];
    const count = Math.min(MAX_PAGES, Math.ceil(Number(first.total ?? 0) / PER_PAGE));
    for (const page of Array.from({ length: Math.max(0, count - 1) }, (_, i) => i + 2)) pages.push(await folderPage(ctx, userId, folder, page));
    const files = pages
      .flatMap((page) => page.files ?? [])
      .filter((file) => file.url)
      .map((file): CrawledFile => ({ url: resolveUrl(`${SITE}/`, file.url ?? ''), name: file.name, size: parseSize(file.size) }));
    if (!files.length) throw folderGone();
    return { packageName: first.name, files };
  },

  async resolve(link, ctx) {
    const id = fileId(link);
    const login = credentials(ctx);
    const file = await info(ctx, id);
    if (!file) throw notFound();
    // The API only serves premium; an account without it downloads like a guest (JD handlePremium),
    // unless free downloads are switched off.
    if (login && isPremium(await keyInfo(ctx, login))) {
      const { url } = await api<{ url?: string }>(ctx, 'getDownloadLink', { file: id, ...login });
      if (!url) throw new TemporaryError({ de: 'NitroFlare: kein Download-Link erhalten', en: 'NitroFlare: no download link received' }, seconds(5));
      return { url, ...metadata(file) };
    }
    if (login && !ctx.freeFallback) {
      throw new AccountError({
        de: 'NitroFlare: Account ist nicht Premium und kostenlose Downloads sind ausgeschaltet',
        en: 'NitroFlare: the account is not premium and free downloads are switched off',
      });
    }
    if (file.premiumOnly) throw new PluginError('fatal', PREMIUM_ONLY);
    const url = await freeLink(ctx, id, file.url ? resolveUrl(`${SITE}/`, file.url) : `${SITE}/view/${id}`);
    return { url, ...metadata(file), maxConnections: 1, ranges: false, free: true };
  },
});
