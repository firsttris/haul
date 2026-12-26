/**
 * KrakenFiles: free downloads with a captcha, premium without one.
 *
 * Reference: JD KrakenfilesCom $Revision: 52214 $ (mirror 2026-12), pyLoad KrakenfilesCom. Checked
 * live on 2026-12-24: the check of an online and an unknown file, and the download form. The
 * download after the captcha and accounts are not tested.
 *
 * - `GET /json/<id>`: `{ title, size, hash }`, where `hash` is the id; `[]` when it is gone.
 * - The file page's form `dl-form` goes to `/download/<id>` with a Turnstile token and answers
 *   `{ status, url }` or `{ status: 'error', msg }`. One connection, no resume.
 * - Login: the form `login-form` with a reCaptcha. JD reads premium from "<n> days left".
 */
import type { AccountInfo, Ctx, HttpResponse } from '@haul/plugin-sdk';
import {
  AccountError,
  CAPTCHA_FIELD,
  checkCloudflare,
  definePlugin,
  findCaptcha,
  match,
  OfflineError,
  PluginError,
  parseForms,
  parseSize,
  resolveUrl,
  TemporaryError,
} from '@haul/plugin-sdk';

const SITE = 'https://krakenfiles.com';
const FILE = /^https?:\/\/(?:www\.)?krakenfiles\.com\/view\/([a-z0-9]+)(?:[/?#]|$)/i;
const DAY = 24 * 60 * 60 * 1000;

const notFound = () => new OfflineError({ de: 'KrakenFiles: Datei nicht gefunden', en: 'KrakenFiles: file not found' });

function fileId(link: string): string {
  const id = FILE.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', { de: 'kein KrakenFiles-Datei-Link', en: 'not a KrakenFiles file link' });
  return id;
}

function json<T>(res: HttpResponse): T {
  checkCloudflare(res, 'KrakenFiles');
  try {
    return res.json<T>();
  } catch {
    const http = `HTTP ${res.status}`;
    throw new TemporaryError({ de: `KrakenFiles: unerwartete Antwort (${http})`, en: `KrakenFiles: unexpected answer (${http})` }, 5 * 60);
  }
}

async function info(ctx: Ctx, id: string): Promise<{ name?: string; size?: number } | null> {
  const res = await ctx.http.get(`${SITE}/json/${id}`);
  if (res.status === 404) return null;
  const file = json<{ title?: string; size?: string; hash?: string }>(res);
  return file.hash?.toLowerCase() === id.toLowerCase() ? { name: file.title, size: parseSize(file.size) } : null;
}

const loggedIn = (res: HttpResponse) => /\/logout"/.test(res.body);

async function login(ctx: Ctx): Promise<HttpResponse> {
  const account = ctx.account.get();
  if (!account?.user || !account.secret)
    throw new AccountError({ de: 'KrakenFiles: E-Mail und Passwort fehlen', en: 'KrakenFiles: e-mail and password missing' });
  const page = await ctx.http.get(`${SITE}/login`);
  checkCloudflare(page, 'KrakenFiles');
  const form = parseForms(page.body).find(({ html }) => /<form[^>]*id="login-form"/i.test(html));
  if (!form) throw new TemporaryError({ de: 'KrakenFiles: kein Login-Formular', en: 'KrakenFiles: no login form' }, 5 * 60);
  const captcha = findCaptcha(form.html) ?? findCaptcha(page.body);
  const token = captcha && { [CAPTCHA_FIELD[captcha.kind]]: await ctx.captcha.solve({ ...captcha, pageUrl: page.url }) };
  const fields = { ...form.fields, email: account.user.trim(), password: account.secret, valid_form_click: 'send', ...token };
  const res = await ctx.http.post(resolveUrl(page.url, form.action || page.url), fields);
  if (loggedIn(res)) return res;
  const reason = match(res.body, /class="text-danger"[^>]*>\s*(?:<em[^>]*><\/em>)?([^<]+)<\/span>/i) ?? `HTTP ${res.status}`;
  throw new AccountError({ de: `KrakenFiles: Anmeldung fehlgeschlagen (${reason})`, en: `KrakenFiles: login failed (${reason})` });
}

/** The account's premium state; logs in when the kept session is gone. */
async function account(ctx: Ctx): Promise<{ premium: boolean; validUntil?: number }> {
  const home = await ctx.http.get(`${SITE}/`);
  checkCloudflare(home, 'KrakenFiles');
  const page = loggedIn(home) ? home : await login(ctx);
  const days = /(\d+) days? left/i.exec(page.body)?.[1];
  // JD counts the day that has begun too.
  return { premium: days !== undefined, validUntil: days ? Date.now() + (Number(days) + 1) * DAY : undefined };
}

export default definePlugin({
  id: 'krakenfiles',
  name: 'KrakenFiles',
  version: 1,
  domains: ['krakenfiles.com'],
  matches: [FILE],
  accountRequired: false,
  account: {
    userLabel: { de: 'E-Mail', en: 'E-mail' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'E-Mail und Passwort des KrakenFiles-Accounts. Das Captcha der Anmeldung löst du im Browser; mit Premium brauchen Downloads keins.',
      en: 'E-mail and password of the KrakenFiles account. Solve the captcha of the login in the browser; downloads with premium need none.',
    },
  },

  async checkAccount(ctx): Promise<AccountInfo> {
    return { valid: true, ...(await account(ctx)) };
  },

  async check(link, ctx) {
    const file = await info(ctx, fileId(link));
    return file ? { online: true, ...file } : { online: false };
  },

  async resolve(link, ctx) {
    const id = fileId(link);
    const acc = ctx.account.get();
    const premium = acc ? (await account(ctx)).premium : false;
    if (acc && !premium && !ctx.freeFallback) {
      throw new AccountError({
        de: 'KrakenFiles: Account ist nicht Premium und kostenlose Downloads sind ausgeschaltet',
        en: 'KrakenFiles: the account is not premium and free downloads are switched off',
      });
    }
    const file = await info(ctx, id);
    if (!file) throw notFound();
    const page = await ctx.http.get(`${SITE}/view/${id}/file.html`);
    checkCloudflare(page, 'KrakenFiles');
    if (page.status === 404) throw notFound();
    const form = parseForms(page.body).find(({ action }) => action?.includes('/download/'));
    if (!form?.action) throw new TemporaryError({ de: 'KrakenFiles: kein Download-Formular', en: 'KrakenFiles: no download form' }, 5 * 60);
    const captcha = premium ? undefined : findCaptcha(form.html);
    const token = captcha && { [CAPTCHA_FIELD[captcha.kind]]: await ctx.captcha.solve({ ...captcha, pageUrl: page.url }) };
    const headers = { 'X-Requested-With': 'XMLHttpRequest', Referer: page.url };
    const answer = json<{ url?: string; msg?: string }>(await ctx.http.post(resolveUrl(page.url, form.action), { ...form.fields, ...token }, { headers }));
    if (/captcha not valid/i.test(answer.msg ?? '')) throw new TemporaryError({ de: 'KrakenFiles: Captcha falsch', en: 'KrakenFiles: wrong captcha' });
    if (!answer.url) {
      const reason = answer.msg ?? '';
      throw new TemporaryError(
        { de: `KrakenFiles: kein Download-Link erhalten (${reason})`, en: `KrakenFiles: no download link received (${reason})` },
        5 * 60,
      );
    }
    return { url: resolveUrl(page.url, answer.url), name: file.name, maxConnections: 1, ranges: false };
  },
});
