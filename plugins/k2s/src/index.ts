/**
 * Keep2Share (k2s.cc) and its sister sites FileBoom, TezFiles and Publish2: free downloads through
 * the public API, no account.
 *
 * References: JD's Keep2ShareCc.java / K2SApi.java (mirror/jdownloader master, 2026-12) and
 * pyLoad's Keep2ShareCc.py 0.48 (commit 20940c15, 2026-07-23); API docs: keep2share.github.io/api.
 *
 * - The sister sites have the same API on their own domain (JD FileBoomMe, TezFilesCom; answered
 *   alike on 2026-12-24), publish2.me's files are asked for at tezfiles.com.
 * - Every call is a JSON `POST <site>/api/v2/<method>`; errors come as HTTP 406 with
 *   `{status:'error', errorCode, message}`.
 * - `getFilesInfo` gives name, size, availability and `access` (`public`, `premium`, `private`)
 *   for the check; an invalid id is answered with HTTP 400 (`errorCode` 2), which JD takes as
 *   "file not found".
 * - `getUrl {file_id}` is the whole free download. What it answers depends on the load and on
 *   what this IP downloaded before:
 *   1. the direct URL at once (seen from a home IP: free speed is in the URL, `rate_limit=51200`),
 *   2. `errorCode` 30: an image captcha is needed. `requestCaptcha` gives `challenge` and a PNG
 *      (`captcha_url`); the answer goes into the next `getUrl` as `captcha_challenge` and
 *      `captcha_response`. `errorCode` 31 is a wrong answer, JD asks again,
 *   3. `free_download_key` and `time_wait` ("Captcha accepted, please wait"): wait, then `getUrl`
 *      again with the key. JD waits 2 seconds more than `time_wait`; a wait over 3 minutes is
 *      the free limit between downloads and is not sat out in front of the file.
 * - Limits (JD handleErrorsAPI): `errorCode` 21, 22 and 42 carry the reason in `errors[0].code`:
 *   1 download count and 2 traffic exceeded (JD: IP blocked, its own free wait is 1 hour),
 *   5 wait `timeRemaining` seconds, 6 one free download at a time, 3 and 7 premium only,
 *   8 private, 9 store subscribers only.
 * - The free file comes from a `filestore.app` server with one connection (`concurrency=1`), as
 *   JD's getMaxChunks does, and needs no header or cookie.
 * - Premium (login with its own captchas) is not done: this plugin is for free downloads.
 */

import type { CheckResult, Ctx, FileHash, HttpResponse } from '@haul/plugin-sdk';
import { checkCloudflare, definePlugin, HosterLimitError, OfflineError, PluginError, TemporaryError } from '@haul/plugin-sdk';

// keep2.cc is a dead domain (JD getDeadDomains); `/file/info/<id>` is JD's second link form.
const LINK = /^https?:\/\/(?:www\.)?((?:k2s|keep2share|k2share|keep2s)\.cc|(?:fileboom|fboom|publish2)\.me|tezfiles\.com)\/file\/(?:info\/)?([a-z0-9]+)/i;
/** The site whose API knows a domain's files; k2s.cc for the rest. */
const SITES: Record<string, string> = {
  'fboom.me': 'https://fboom.me',
  'fileboom.me': 'https://fileboom.me',
  'publish2.me': 'https://tezfiles.com',
  'tezfiles.com': 'https://tezfiles.com',
};
/** JD's FREE_RECONNECTWAIT_MILLIS: how long the free limit between downloads lasts. */
const LIMIT_WAIT = 60 * 60;
/** A `time_wait` above this is the limit between downloads, not a countdown (JD: 180 s). */
const MAX_COUNTDOWN = 180;
/** Wrong captcha answers before the call is given up and tried again later. */
const CAPTCHA_TRIES = 3;

interface SubError {
  code: number;
  message?: string;
  /** Seconds, as a string like "2521.000000". */
  timeRemaining?: string;
}

interface Reply {
  status: string;
  code: number;
  message?: string;
  errorCode?: number;
  errors?: SubError[];
  url?: string;
  free_download_key?: string;
  time_wait?: number;
  challenge?: string;
  captcha_url?: string;
  files?: FileInfo[];
}

interface FileInfo {
  id: string;
  /** The id that was asked for, when the file has another one by now (JD). */
  requested_id?: string | null;
  name: string | null;
  size: number | null;
  is_available: boolean;
  access: string | null;
  is_folder: boolean | null;
  md5: string | null;
  isAvailableForFree?: boolean;
}

interface Target {
  site: string;
  id: string;
}

function target(link: string): Target {
  const m = LINK.exec(link);
  if (!m) throw new PluginError('fatal', { de: `kein Keep2Share-Link: ${link}`, en: `not a Keep2Share link: ${link}` });
  return { site: SITES[m[1].toLowerCase()] ?? 'https://k2s.cc', id: m[2] };
}

/** One API call. The answer is returned as it is, errors included; only a broken answer throws. */
async function api(ctx: Ctx, site: string, method: string, json: Record<string, unknown>): Promise<Reply> {
  const res: HttpResponse = await ctx.http.post(`${site}/api/v2/${method}`, null, { json });
  // JD: HTTP 429 is "too many requests" after any call, wait 3 minutes.
  if (res.status === 429) throw new TemporaryError({ de: 'Keep2Share: zu viele Anfragen', en: 'Keep2Share: too many requests' }, 3 * 60);
  // A server error is a retry later, whatever its body says.
  if (res.status >= 500) {
    checkCloudflare(res, 'Keep2Share');
    throw new TemporaryError({ de: `Keep2Share: Serverfehler (HTTP ${res.status})`, en: `Keep2Share: server error (HTTP ${res.status})` }, 5 * 60);
  }
  try {
    return res.json<Reply>();
  } catch {
    checkCloudflare(res, 'Keep2Share');
    throw new TemporaryError({ de: `Keep2Share: ungültige Antwort (HTTP ${res.status})`, en: `Keep2Share: invalid answer (HTTP ${res.status})` }, 5 * 60);
  }
}

const available = (file?: FileInfo) => (file?.is_available && !file.is_folder ? file : null);

/** The entries of `getFilesInfo`; none when every id is invalid (JD). */
async function infos(ctx: Ctx, site: string, ids: string[]): Promise<FileInfo[]> {
  const r = await api(ctx, site, 'getFilesInfo', { ids });
  if (r.errorCode === 2) return [];
  if (r.status !== 'success') throw new TemporaryError(`Keep2Share: ${r.message ?? r.status}`, 5 * 60);
  return r.files ?? [];
}

/** The file's entry in `getFilesInfo`, or null when it is gone (or the id is invalid, like JD). */
const info = async (ctx: Ctx, { site, id }: Target) => available((await infos(ctx, site, [id]))[0]);

const found = (file: FileInfo | null): CheckResult =>
  file ? { online: true, name: file.name ?? undefined, size: file.size ?? undefined, hash: md5Of(file) } : { online: false };

/** JD setMD5Hash; the API sends `null` for most files. */
const md5Of = (f: FileInfo): FileHash | undefined => (f.md5 && /^[a-f0-9]{32}$/i.test(f.md5) ? { type: 'md5', value: f.md5.toLowerCase() } : undefined);

const PREMIUM_ONLY = { de: 'Keep2Share: Datei nur mit Premium-Konto ladbar', en: 'Keep2Share: file can only be downloaded with a premium account' };
const NEXT_DOWNLOAD = { de: 'Keep2Share: Wartezeit bis zum nächsten Download', en: 'Keep2Share: waiting for the next download' };

/** Free downloads of files only premium users get, or private ones: JD refuses before the captcha. */
function checkAccess(f: FileInfo): void {
  if (f.access === 'private') {
    throw new PluginError('fatal', { de: 'Keep2Share: private Datei', en: 'Keep2Share: private file' });
  }
  if (f.access === 'premium' || f.isAvailableForFree === false) {
    throw new PluginError('fatal', PREMIUM_ONLY);
  }
}

/** The captcha the user types, for the next `getUrl`. */
async function solveCaptcha(ctx: Ctx, { site, id }: Target): Promise<Record<string, string>> {
  const r = await api(ctx, site, 'requestCaptcha', {});
  if (!r.challenge || !r.captcha_url) throw new TemporaryError({ de: 'Keep2Share: kein Captcha erhalten', en: 'Keep2Share: no captcha received' }, 5 * 60);
  // JD: the API names the picture with http://; k2s.cc redirects to https anyway.
  const imageUrl = r.captcha_url.replace(/^http:/i, 'https:');
  const answer = await ctx.captcha.solve({ kind: 'image', imageUrl, pageUrl: `${site}/file/${id}` });
  return { captcha_challenge: r.challenge, captcha_response: answer.trim() };
}

/** What a failed `getUrl` means (JD handleErrorsAPI). Never returns. */
function failed(r: Reply): never {
  const top = r.errorCode ?? 0;
  if (top === 20 || top === 23 || r.message === 'File not available') throw new OfflineError();
  // These put the real reason into the first sub error.
  const sub = top === 21 || top === 22 || top === 42 ? r.errors?.[0] : undefined;
  switch (sub?.code) {
    case 1:
    case 2:
      // Download count or traffic of the free limit used up.
      throw new HosterLimitError({ de: 'Keep2Share: Limit für kostenlose Downloads erreicht', en: 'Keep2Share: free download limit reached' }, LIMIT_WAIT);
    case 5: {
      const wait = Number.parseInt(sub.timeRemaining ?? '', 10);
      throw new HosterLimitError(NEXT_DOWNLOAD, wait > 0 ? wait : 15 * 60);
    }
    case 6:
      throw new HosterLimitError({ de: 'Keep2Share: nur ein kostenloser Download gleichzeitig', en: 'Keep2Share: only one free download at a time' }, 60);
    case 3:
    case 7:
      throw new PluginError('fatal', PREMIUM_ONLY);
    case 4:
    case 8:
      throw new PluginError('fatal', { de: 'Keep2Share: kein Zugriff auf diese Datei', en: 'Keep2Share: no access to this file' });
    case 9:
      throw new PluginError('fatal', { de: 'Keep2Share: Datei nur für Store-Abonnenten', en: 'Keep2Share: file only for store subscribers' });
  }
  // JD: 42 without a reason is "premium users only", seen after the captcha.
  if (top === 42) throw new PluginError('fatal', PREMIUM_ONLY);
  if (top === 21 || top === 22)
    throw new TemporaryError({ de: 'Keep2Share: Datei nicht verfügbar oder gesperrt', en: 'Keep2Share: file not available or blocked' });
  // The free_download_key was refused: start the whole call again.
  if (top === 40) throw new TemporaryError({ de: 'Keep2Share: Download-Schlüssel abgelehnt', en: 'Keep2Share: download key rejected' }, 30);
  // JD: HTTP 400 "may happen after any request even if the request itself is done right".
  if (r.code === 400) throw new TemporaryError({ de: 'Keep2Share: Serverfehler (400)', en: 'Keep2Share: server error (400)' }, 5 * 60);
  throw new PluginError('fatal', `Keep2Share: ${r.message ?? `error ${top}`}`);
}

/** `getUrl` for a free download: captcha and countdown as the API asks for them. */
async function directUrl(ctx: Ctx, file: Target): Promise<string> {
  const { site, id } = file;
  let body: Record<string, unknown> = { file_id: id };
  let wrongCaptchas = 0;
  for (let step = 0; step < 6; step++) {
    const r = await api(ctx, site, 'getUrl', body);
    if (r.url) return r.url;
    if (r.free_download_key) {
      const seconds = r.time_wait ?? 0;
      if (seconds > MAX_COUNTDOWN) {
        throw new HosterLimitError(NEXT_DOWNLOAD, seconds + 2);
      }
      // JD: two seconds more, else the key may still be answered with "please wait".
      await ctx.wait(seconds + 2);
      body = { file_id: id, free_download_key: r.free_download_key };
      continue;
    }
    if (r.errorCode === 30 || r.errorCode === 31) {
      if (r.errorCode === 31 && ++wrongCaptchas >= CAPTCHA_TRIES) {
        throw new TemporaryError({ de: 'Keep2Share: Captcha mehrfach falsch', en: 'Keep2Share: captcha wrong several times' }, 5 * 60);
      }
      body = { file_id: id, ...(await solveCaptcha(ctx, file)) };
      continue;
    }
    failed(r);
  }
  throw new TemporaryError({ de: 'Keep2Share: kein Download-Link erhalten', en: 'Keep2Share: no download link received' }, 5 * 60);
}

export default definePlugin({
  id: 'k2s',
  name: 'Keep2Share',
  version: 3,
  domains: ['k2s.cc', 'keep2share.cc', 'k2share.cc', 'keep2s.cc', ...Object.keys(SITES)],
  matches: [LINK],
  accountRequired: false,
  // JD allows one free download at a time (controlSlot); errorCode 42/6 otherwise.
  serial: true,

  async check(link, ctx) {
    return found(await info(ctx, target(link)));
  },

  async checkMany(links, ctx) {
    const targets = links.map(target);
    const files = new Map<string, FileInfo[]>();
    for (const site of new Set(targets.map((t) => t.site))) {
      const ids = targets.filter((t) => t.site === site).map((t) => t.id);
      files.set(site, await infos(ctx, site, [...new Set(ids)]));
    }
    return targets.map(({ site, id }) => found(available(files.get(site)?.find((f) => f.id === id || f.requested_id === id))));
  },

  async resolve(link, ctx) {
    const wanted = target(link);
    const file = await info(ctx, wanted);
    if (!file) throw new OfflineError();
    checkAccess(file);
    const url = await directUrl(ctx, wanted);
    // JD getMaxChunks: 1 for free downloads (the URL says `concurrency=1` too).
    return { url, name: file.name ?? undefined, size: file.size ?? undefined, hash: md5Of(file), maxConnections: 1 };
  },
});
