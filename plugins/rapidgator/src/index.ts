/**
 * rapidgator.net (also rg.to): free and premium downloads.
 *
 * References: pyLoad's RapidgatorNet downloader + account plugins (v0.25)
 * and JD's RapidgatorFile.java. Flow observed on the real site (2026-11-30).
 *
 * Premium uses the RapidGator JSON API (like pyLoad):
 *   GET /api/user/login?username=<email>&password=<pass> → {session_id}
 *   GET /api/user/info?sid=<sid>                          → {expire_date, traffic_left}
 *   GET /api/file/download?sid=<sid>&url=<file_url>       → {url} (direct link!)
 *
 * Free uses the website AJAX flow (observed in the browser):
 *   GET file page → var fid, var secs
 *   GET /download/AjaxStartTimer?fid=<fid> → {sid}
 *   wait secs
 *   GET /download/AjaxGetDownloadLink?sid=<sid> → {state:"done"} → captcha page
 *   (Cloudflare Turnstile captcha — practically unsolvable without a browser)
 */
import {
  AccountError,
  definePlugin,
  HosterLimitError,
  OfflineError,
  parseSize,
  PluginError,
  TemporaryError,
} from '@haul/plugin-sdk';
import type { AccountInfo, Ctx, HttpResponse, Resolved } from '@haul/plugin-sdk';

const SITE = 'https://rapidgator.net';
const API = 'https://rapidgator.net/api';
const HOSTS = '(?:www\\.)?(?:rapidgator\\.net|rg\\.to)';

/** File URLs: /file/<id>/<name>.html or /file/<id>.html */
const FILE_URL = new RegExp(`^https?://${HOSTS}/file/([a-z0-9]{6,14})`, 'i');

const USER_AGENT =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36';

const ajaxHeaders = {
  'User-Agent': USER_AGENT,
  Accept: 'application/json, text/javascript, */*; q=0.01',
};

// ---- helpers -------------------------------------------------------------------------------

function findName(html: string): string | undefined {
  return (
    /Downloading:\s*<\/strong>\s*<a[^>]*>\s*([^<]+?)\s*<\/a>/i.exec(html)?.[1] ??
    /<title>\s*Download\s+file\s+(.+?)\s*<\/title>/i.exec(html)?.[1]
  );
}

function findSize(html: string): number | undefined {
  const size = /File\s+size:\s*<strong>([^<]+)<\/strong>/i.exec(html)?.[1];
  return size ? parseSize(size.trim()) : undefined;
}

function pageErrors(html: string, res: HttpResponse): void {
  if (/File\s+not\s+found|file\s+was\s+deleted|file\s+has\s+been\s+removed/i.test(html)) {
    throw new OfflineError({ de: 'RapidGator: Datei nicht gefunden', en: 'RapidGator: file not found' });
  }
  const wait = /You\s+(?:have\s+to\s+wait|have\s+reached).*?(\d+)\s*(second|minute)/i.exec(html);
  if (wait) {
    const n = Number(wait[1]);
    throw new HosterLimitError(
      { de: `RapidGator: Limit, warte ${n} ${/min/i.test(wait[2]) ? 'Min' : 'Sek'}`, en: `RapidGator: limit, wait ${n} ${/min/i.test(wait[2]) ? 'min' : 'sec'}` },
      /min/i.test(wait[2]) ? n * 60 : n,
    );
  }
  if (res.status >= 500) throw new TemporaryError(`RapidGator: HTTP ${res.status}`);
}

// ---- API (premium) ---------------------------------------------------------------------------

interface ApiResponse {
  response_status: number;
  response?: Record<string, unknown>;
  response_details?: string;
}

async function apiGet(ctx: Ctx, path: string, params: Record<string, string>): Promise<ApiResponse> {
  const qs = Object.entries(params).map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join('&');
  const res = await ctx.http.get(`${API}${path}?${qs}`, { headers: ajaxHeaders });
  try {
    return res.json<ApiResponse>();
  } catch {
    throw new TemporaryError(`RapidGator API: HTTP ${res.status}`);
  }
}

/** pyLoad signin(): login and store the session id. */
async function apiLogin(ctx: Ctx): Promise<string> {
  const acc = ctx.account.get()!;
  const r = await apiGet(ctx, '/user/login', { username: acc.user.trim(), password: acc.secret });
  if (r.response_status !== 200 || !r.response?.session_id) {
    throw new AccountError({
      de: `RapidGator: Login fehlgeschlagen (${r.response_details ?? r.response_status})`,
      en: `RapidGator: login failed (${r.response_details ?? r.response_status})`,
    });
  }
  const sid = String(r.response.session_id);
  // Session-ID im Cookie-Jar merken (memo)
  await ctx.http.get(`${SITE}/`, { headers: { 'User-Agent': USER_AGENT, Cookie: `rg_api_sid=${sid}` } }).catch(() => {});
  return sid;
}

/** Get or renew the API session id. The sid is stored in the cookie jar
 *  and survives container restarts (cookie jar persists in SQLite). */
async function getSid(ctx: Ctx): Promise<string> {
  // 1. Try the stored sid first (avoids re-login and rate limits)
  const cookies = ctx.cookies.get(`${SITE}/`);
  const storedSid = /(?:^|;\s*)rg_api_sid=([^;]+)/.exec(cookies)?.[1];
  if (storedSid) {
    // Verify it's still valid with a cheap API call
    const check = await apiGet(ctx, '/user/info', { sid: storedSid });
    if (check.response_status === 200) return storedSid;
    // Session expired: clear it and re-login
    ctx.cookies.set(`${SITE}/`, '');
  }
  // 2. Login and store the new sid in the cookie jar
  const acc = ctx.account.get()!;
  const r = await apiGet(ctx, '/user/login', { username: acc.user.trim(), password: acc.secret });
  if (r.response_status !== 200 || !r.response?.session_id) {
    throw new AccountError({
      de: `RapidGator: Login fehlgeschlagen (${r.response_details ?? r.response_status})`,
      en: `RapidGator: login failed (${r.response_details ?? r.response_status})`,
    });
  }
  const sid = String(r.response.session_id);
  // Store the sid in the cookie jar (persists in SQLite across restarts)
  ctx.cookies.set(`${SITE}/`, `rg_api_sid=${sid}`);
  return sid;
}

// ---- plugin definition ----------------------------------------------------------------------

export default definePlugin({
  id: 'rapidgator',
  name: 'RapidGator',
  version: 3,
  domains: ['rapidgator.net', 'rg.to'],
  matches: [FILE_URL],
  accountRequired: false,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des RapidGator-Accounts. Premium lädt direkt über die API ohne Wartezeit und Captcha.',
      en: 'E-mail and password of the RapidGator account. Premium downloads directly through the API without waiting or captcha.',
    },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    const sid = await getSid(ctx);
    const r = await apiGet(ctx, '/user/info', { sid });
    if (r.response_status !== 200) {
      return { valid: false, message: r.response_details ?? 'API error' };
    }
    const resp = r.response ?? {};
    const expireDate = resp.expire_date as string | undefined;
    const trafficLeft = resp.traffic_left as number | undefined;
    const premium = expireDate !== undefined && expireDate !== '' && expireDate !== '0000-00-00';
    return {
      valid: true,
      premium,
      trafficLeft: premium && trafficLeft !== undefined ? Math.min(Math.round(trafficLeft * 1024 * 1024 * 1024), Number.MAX_SAFE_INTEGER) : undefined,
      validUntil: expireDate ? (typeof expireDate === 'number' ? expireDate * 1000 : new Date(expireDate).getTime()) : undefined,
      message: premium ? `Premium (bis ${expireDate})` : 'Free',
    };
  },

  async check(link, ctx) {
    // Without account: GET the file page
    const res = await ctx.http.get(link, { headers: { 'User-Agent': USER_AGENT } });
    pageErrors(res.body, res);
    return { online: true, name: findName(res.body), size: findSize(res.body) };
  },

  async resolve(link, ctx): Promise<Resolved> {
    // ---- Premium (API): the pyLoad way ----
    if (ctx.account.get()) {
      const sid = await getSid(ctx);
      // File info (name, size, hash)
      const info = await apiGet(ctx, '/file/info', { sid, url: link });
      let name: string | undefined;
      let size: number | undefined;
      let hash: { type: 'md5'; value: string } | undefined;
      if (info.response_status === 200 && info.response) {
        name = info.response.filename as string | undefined;
        size = info.response.size as number | undefined;
        const md5 = info.response.hash as string | undefined;
        if (md5 && /^[a-f0-9]{32}$/i.test(md5)) hash = { type: 'md5', value: md5 };
      }
      // Direct download link
      const dl = await apiGet(ctx, '/file/download', { sid, url: link });
      if (dl.response_status === 200 && dl.response?.url) {
        return {
          url: String(dl.response.url),
          headers: { 'User-Agent': USER_AGENT },
          name,
          size,
          hash,
          maxConnections: 1,
        };
      }
      if (dl.response_details) {
        if (/not found|deleted/i.test(dl.response_details)) throw new OfflineError(`RapidGator: ${dl.response_details}`);
        throw new TemporaryError(`RapidGator: ${dl.response_details}`);
      }
      // Premium-Account da aber kein Link: NICHT in den Free-Pfad fallen,
      // sondern später neu versuchen (Rate-Limit bei parallelen API-Calls)
      throw new TemporaryError({
        de: 'RapidGator: API lieferte keinen Link (vermutlich Rate-Limit bei parallelen Downloads)',
        en: 'RapidGator: API returned no link (likely rate limit on parallel downloads)',
      });
    }

    // ---- Free (AJAX): wie auf der echten Seite beobachtet ----
    const res = await ctx.http.get(link, { headers: { 'User-Agent': USER_AGENT, Referer: SITE } });
    pageErrors(res.body, res);
    const html = res.body;
    const name = findName(html);
    const size = findSize(html);
    const fid = /var\s+fid\s*=\s*(\d+)/.exec(html)?.[1] ?? FILE_URL.exec(link)?.[1];
    if (!fid) throw new PluginError('fatal', { de: 'RapidGator: File-ID nicht gefunden', en: 'RapidGator: file id not found' });

    // Timer starten
    const startRes = await ctx.http.get(`${SITE}/download/AjaxStartTimer?fid=${fid}`, { headers: { ...ajaxHeaders, Referer: res.url, 'X-Requested-With': 'XMLHttpRequest' } });
    let startData: { state?: string; sid?: string; code?: number };
    try { startData = startRes.json(); } catch { throw new TemporaryError('RapidGator: ungültige Timer-Antwort'); }
    if (startData.state === 'error') {
      throw new HosterLimitError(
        { de: `RapidGator: Timer-Fehler (${startData.code ?? '?'})`, en: `RapidGator: timer error (${startData.code ?? '?'})` },
        60 * 60,
      );
    }
    if (!startData.sid) throw new TemporaryError('RapidGator: keine sid');

    // Countdown
    const secs = Number(/var\s+secs\s*=\s*(\d+)/.exec(html)?.[1] ?? 45);
    if (secs > 180) {
      throw new HosterLimitError(
        { de: `RapidGator: Wartezeit ${Math.round(secs / 60)} Min`, en: `RapidGator: wait ${Math.round(secs / 60)} min` },
        secs,
      );
    }
    await ctx.wait(secs);

    // Download-Link anfordern
    const dlRes = await ctx.http.get(`${SITE}/download/AjaxGetDownloadLink?sid=${startData.sid}`, {
      headers: { ...ajaxHeaders, Referer: res.url, 'X-Requested-With': 'XMLHttpRequest' },
    });
    let dlData: { state?: string; link?: string };
    try { dlData = dlRes.json(); } catch { throw new TemporaryError('RapidGator: ungültige DL-Antwort'); }

    if (dlData.state === 'done') {
      // "done" = Timer fertig → Captcha-Seite (Cloudflare Turnstile)
      // Ohne Browser praktisch nicht lösbar — nur mit Account vermeidbar
      throw new PluginError('fatal', {
        de: 'RapidGator: Cloudflare-Turnstile-Captcha — nur mit Premium-Account umgehbar (in Haul: Konten & Plugins → RapidGator → E-Mail/Passwort)',
        en: 'RapidGator: Cloudflare Turnstile captcha — avoidable with a premium account (Haul: Accounts & plugins → RapidGator → e-mail/password)',
      });
    }

    if (dlData.link) {
      return { url: dlData.link, headers: { 'User-Agent': USER_AGENT, Referer: res.url }, name, size, maxConnections: 1 };
    }

    throw new PluginError('fatal', { de: 'RapidGator: kein Link erhalten', en: 'RapidGator: no link received' });
  },
});
