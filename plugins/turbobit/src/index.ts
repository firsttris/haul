/**
 * Turbobit, premium ("Turbo") only, through the older version of the website.
 *
 * Reference: JD TurboBitNet $Revision: 52753 $ and TurbobitCore. JD itself now uses the new site's
 * API (app.turbobit.net); this is its older "website V1" flow. The login form and the page of a
 * missing file were seen on the real site; a paid download is not tested yet.
 *
 * - `site_version=1` and `user_lang=en` select that site in English, which the patterns need.
 * - Login: `POST /user/login` with `user[login]` and `user[pass]`, at most 24 characters of the
 *   password. A captcha can be asked for; the user can turn it off in the account's settings.
 * - The file page of a Turbo account links to mirrors, `/download/redirect/…`. Each redirects to
 *   the file (`md5=` in its URL) or to `/error/download/ip`. A Referer must not be sent (JD).
 */
import type { Ctx } from '@haul/plugin-sdk';
import { AccountError, decodeHtml, definePlugin, OfflineError, PluginError, parseForms, parseSize, TemporaryError } from '@haul/plugin-sdk';

const SITE = 'https://cdn.turbobit.net';
const DOMAINS = ['turbobit.net', 'cdn.turbobit.net', 'turbo.to', 'turb.to', 'turbobit.pw'];
const HOST = DOMAINS.map((domain) => domain.replaceAll('.', '\\.')).join('|');
const FILE = new RegExp(`^https?://(?:(?:www|new|m)\\.)?(?:${HOST})/(?:download/free/([a-z0-9]+)(?:[/?#]|$)|([a-z0-9]+)(?:/[^/?#]+)?\\.html(?:[?#]|$))`, 'i');
const MIRROR = new RegExp(`^https://(?:[a-z0-9-]+\\.)*(?:${HOST})/download/redirect/[^\\s]+$`, 'i');
const LOGGED_IN = /\/user\/logout\b/i;
const IP_LIMIT = /^(?:https?:\/\/[^/]+)?\/error\/download\/ip/i;
const LIMIT = /limit of premium downloads|premium access is blocked|class=["'][^"']*\bbanturbo\b/i;
/** The site cuts longer passwords off (JD getAccountPasswordForLogin). */
const PASSWORD_LENGTH = 24;
const CHALLENGE = /g-recaptcha|h-captcha|cf-turnstile|captcha_response/i;

const english = (ctx: Ctx) => {
  ctx.cookies.set(SITE, 'user_lang=en; Path=/');
  ctx.cookies.set(SITE, 'site_version=1; Path=/');
};

const loginCaptcha = () =>
  new AccountError({
    de: 'Turbobit: Die Anmeldung verlangt ein Captcha. Schalte es auf turbobit.net in den Account-Einstellungen ab.',
    en: 'Turbobit: the login asks for a captcha. Turn it off on turbobit.net in the account settings.',
  });

const limitReached = () => new TemporaryError({ de: 'Turbobit: Premium-Downloadlimit erreicht', en: 'Turbobit: premium download limit reached' }, 1800);

async function login(ctx: Ctx) {
  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError({ de: 'Turbobit: E-Mail und Passwort fehlen', en: 'Turbobit: e-mail and password missing' });
  english(ctx);
  const home = await ctx.http.get(SITE);
  if (LOGGED_IN.test(home.body)) return home.body;

  const page = await ctx.http.get(`${SITE}/login`);
  if (LOGGED_IN.test(page.body)) return page.body;
  const form = parseForms(page.body).find((candidate) => candidate.action === '/user/login' || candidate.action === `${SITE}/user/login`);
  if (!form) throw new TemporaryError({ de: 'Turbobit: Anmeldeformular nicht gefunden', en: 'Turbobit: login form not found' }, 300);
  if (CHALLENGE.test(form.html)) throw loginCaptcha();

  const result = await ctx.http.post(
    `${SITE}/user/login`,
    { ...form.fields, 'user[login]': account.user, 'user[pass]': account.secret.slice(0, PASSWORD_LENGTH) },
    { followRedirects: false, headers: { Referer: `${SITE}/login` } },
  );
  if (result.status === 429 || result.status >= 500)
    throw new TemporaryError({ de: 'Turbobit: Anmeldung gerade nicht möglich', en: 'Turbobit: login not possible right now' }, 300);
  const body = result.status >= 300 && result.status < 400 ? (await ctx.http.get(SITE)).body : result.body;
  if (!LOGGED_IN.test(body)) {
    if (CHALLENGE.test(body)) throw loginCaptcha();
    throw new AccountError({ de: 'Turbobit: Anmeldung fehlgeschlagen', en: 'Turbobit: login failed' });
  }
  return body;
}

function premium(html: string) {
  const date = /Turbo access till\s*(\d{1,2})\.(\d{1,2})\.(\d{4})/i.exec(html);
  if (LIMIT.test(html)) throw limitReached();
  const validUntil = date ? Date.UTC(Number(date[3]), Number(date[2]) - 1, Number(date[1]) + 1) : undefined;
  return { premium: (validUntil ?? 0) > Date.now(), validUntil };
}

async function filePage(link: string, ctx: Ctx) {
  const match = FILE.exec(link);
  const id = match?.[1] ?? match?.[2];
  if (!id) throw new PluginError('fatal', { de: 'kein Turbobit-Datei-Link', en: 'not a Turbobit file link' });
  const url = `${SITE}/${id}.html`;
  english(ctx);
  const page = await ctx.http.get(url);
  if (page.status === 404 || /class=["']code-404["']|(?:Document|File)\s+(?:was\s+)?not found|Файл не найден/i.test(page.body)) {
    throw new OfflineError({ de: 'Turbobit: Datei nicht gefunden', en: 'Turbobit: file not found' });
  }
  if (!page.ok()) throw new TemporaryError({ de: 'Turbobit: Dateiseite nicht abrufbar', en: 'Turbobit: file page unavailable' }, 300);
  const title = /<title>\s*Download file\s+([^<]+?)\s*\(([\d.,]+\s*[a-z]+)\)\s*\|/i.exec(page.body);
  const name = title?.[1] ?? /class=["']file-title["'][^>]*>\s*([^<]+)/i.exec(page.body)?.[1];
  const size = title?.[2] ?? /class=["']file-size["'][^>]*>\s*\(?\s*([^<)]+)/i.exec(page.body)?.[1];
  return { url, html: page.body, metadata: { name: name ? decodeHtml(name.trim()) : undefined, size: size ? parseSize(size.trim()) : undefined } };
}

/** The file's mirrors on the page, each once. */
function mirrorUrls(html: string): string[] {
  const hrefs = Array.from(html.matchAll(/["']((?:https:\/\/[^"'\s]+)?\/download\/redirect\/[^"'\s]+)["']/gi), (m) => decodeHtml(m[1]));
  return [...new Set(hrefs.map((href) => (href.startsWith('/') ? SITE + href : href)))].filter((url) => MIRROR.test(url));
}

function md5(url: string) {
  const value = /[?&]md5=([a-f0-9]{32})\b/i.exec(url)?.[1];
  return value ? { type: 'md5' as const, value: value.toLowerCase() } : undefined;
}

export default definePlugin({
  id: 'turbobit',
  name: 'Turbobit',
  version: 1,
  domains: DOMAINS,
  matches: [FILE],
  accountRequired: true,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des Turbobit-Accounts. Zum Herunterladen ist Turbo-Zugang nötig. Verlangt die Anmeldung ein Captcha, schalte es in den Account-Einstellungen ab.',
      en: 'E-mail and password of the Turbobit account. Downloads need Turbo access. If the login asks for a captcha, turn it off in the account settings.',
    },
  },
  async checkAccount(ctx) {
    return { valid: true, ...premium(await login(ctx)) };
  },
  async check(link, ctx) {
    try {
      return { online: true, ...(await filePage(link, ctx)).metadata };
    } catch (error) {
      if (error instanceof OfflineError) return { online: false };
      throw error;
    }
  },
  async resolve(link, ctx) {
    if (!premium(await login(ctx)).premium) throw new AccountError({ de: 'Turbobit: Turbo-Zugang nötig', en: 'Turbobit: Turbo access required' });
    const page = await filePage(link, ctx);
    if (LIMIT.test(page.html)) throw limitReached();

    const mirrors = mirrorUrls(page.html);
    // let: whether a mirror was busy, for the error when none of them works
    let busy = false;
    for (const mirror of mirrors) {
      const response = await ctx.http.get(mirror, { followRedirects: false });
      busy ||= response.status === 503;
      const url = response.status >= 300 && response.status < 400 ? response.header('location') : null;
      if (url && IP_LIMIT.test(url)) throw limitReached();
      if (url && /^https?:\/\//i.test(url)) return { url, ...page.metadata, hash: md5(url) };
    }
    if (busy) throw new TemporaryError({ de: 'Turbobit: zu viele Verbindungen', en: 'Turbobit: too many connections' }, 30);
    throw new TemporaryError({ de: 'Turbobit: kein Download-Link erhalten', en: 'Turbobit: no download link received' }, 300);
  },
});
