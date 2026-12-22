/**
 * Premium website flow based on the behavior of JDownloader's TurboBitNet and TurbobitCore.
 * https://github.com/mirror/jdownloader/blob/master/src/org/jdownloader/plugins/components/TurbobitCore.java
 */
import type { Ctx } from '@haul/plugin-sdk';
import { AccountError, decodeHtml, definePlugin, OfflineError, PluginError, parseForms, parseSize, TemporaryError } from '@haul/plugin-sdk';

const SITE = 'https://cdn.turbobit.net';
const DOMAINS = ['turbobit.net', 'cdn.turbobit.net', 'turbo.to', 'turb.to', 'turbobit.pw'];
const HOST = DOMAINS.map((domain) => domain.replaceAll('.', '\\.')).join('|');
const FILE = new RegExp(`^https?://(?:www\\.)?(?:${HOST})/(?:download/free/([a-z0-9]+)(?:[/?#]|$)|([a-z0-9]+)(?:/[^/?#]+)?\\.html(?:[?#]|$))`, 'i');
const MIRROR = new RegExp(`^https://(?:[a-z0-9-]+\\.)*(?:${HOST})/download/redirect/[^\\s]+$`, 'i');
const LOGGED_IN = /\/user\/logout\b/i;
const LIMIT = /limit of premium downloads|premium access is blocked|class=["'][^"']*\bbanturbo\b/i;
const CHALLENGE = /g-recaptcha|h-captcha|cf-turnstile|captcha_response/i;

async function login(ctx: Ctx) {
  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError('Turbobit requires a Turbo account');
  const home = await ctx.http.get(SITE);
  if (LOGGED_IN.test(home.body)) return home.body;

  const page = await ctx.http.get(`${SITE}/login`);
  if (LOGGED_IN.test(page.body)) return page.body;
  const form = parseForms(page.body).find((candidate) => candidate.action === '/user/login' || candidate.action === `${SITE}/user/login`);
  if (!form) throw new TemporaryError('Turbobit login form unavailable', 300);
  if (CHALLENGE.test(form.html)) throw new AccountError('Turbobit requires interactive login verification');

  const result = await ctx.http.post(
    `${SITE}/user/login`,
    { ...form.fields, 'user[login]': account.user, 'user[pass]': account.secret },
    { followRedirects: false, headers: { Referer: `${SITE}/login` } },
  );
  if (result.status === 429 || result.status >= 500) throw new TemporaryError('Turbobit login temporarily unavailable', 300);
  const body = result.status >= 300 && result.status < 400 ? (await ctx.http.get(SITE)).body : result.body;
  if (!LOGGED_IN.test(body)) {
    if (CHALLENGE.test(body)) throw new AccountError('Turbobit requires interactive login verification');
    throw new AccountError('Turbobit sign-in failed');
  }
  return body;
}

function premium(html: string) {
  const date = /Turbo access till\s*(\d{1,2})\.(\d{1,2})\.(\d{4})/i.exec(html);
  if (LIMIT.test(html)) throw new TemporaryError('Turbobit premium download limit reached', 1800);
  const validUntil = date ? Date.UTC(Number(date[3]), Number(date[2]) - 1, Number(date[1]) + 1) : undefined;
  return { premium: (validUntil ?? 0) > Date.now(), validUntil };
}

async function filePage(link: string, ctx: Ctx) {
  const match = FILE.exec(link);
  const id = match?.[1] ?? match?.[2];
  if (!id) throw new PluginError('fatal', 'Invalid Turbobit file URL');
  const url = `${SITE}/${id}.html`;
  const page = await ctx.http.get(url);
  if (page.status === 404 || /class=["']code-404["']|(?:Document|File)\s+(?:was\s+)?not found|Файл не найден/i.test(page.body)) {
    throw new OfflineError('Turbobit file not found');
  }
  if (!page.ok()) throw new TemporaryError('Turbobit file page unavailable', 300);
  const title = /<title>\s*Download file\s+([^<]+?)\s*\(([\d.,]+\s*[a-z]+)\)\s*\|/i.exec(page.body);
  const name = title?.[1] ?? /class=["']file-title["'][^>]*>\s*([^<]+)/i.exec(page.body)?.[1];
  const size = title?.[2] ?? /class=["']file-size["'][^>]*>\s*\(?\s*([^<)]+)/i.exec(page.body)?.[1];
  return { url, html: page.body, metadata: { name: name ? decodeHtml(name.trim()) : undefined, size: size ? parseSize(size.trim()) : undefined } };
}

export default definePlugin({
  id: 'turbobit',
  name: 'Turbobit',
  version: 1,
  domains: DOMAINS,
  matches: [FILE],
  accountRequired: true,
  account: {
    userLabel: { de: 'E-Mail', en: 'Email' },
    secretLabel: { de: 'Passwort', en: 'Password' },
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
    if (!premium(await login(ctx)).premium) throw new AccountError('Turbobit requires an active Turbo subscription');
    const page = await filePage(link, ctx);
    if (LIMIT.test(page.html)) throw new TemporaryError('Turbobit premium download limit reached', 1800);

    const candidates = page.html.matchAll(/["']((?:https:\/\/[^"'\s]+)?\/download\/redirect\/[^"'\s]+)["']/gi);
    for (const [, href] of candidates) {
      const decoded = decodeHtml(href);
      const url = decoded.startsWith('/') ? SITE + decoded : decoded;
      if (!MIRROR.test(url)) continue;
      const response = await ctx.http.get(url, { followRedirects: false, headers: { Referer: page.url } });
      if (response.status === 503) throw new TemporaryError('Turbobit connection limit reached', 30);
      const location = response.header('location');
      if (response.status >= 300 && response.status < 400 && location && /^https?:\/\//i.test(location)) {
        return { url: location, ...page.metadata };
      }
    }
    throw new TemporaryError('Turbobit did not return a premium download link', 300);
  },
});
