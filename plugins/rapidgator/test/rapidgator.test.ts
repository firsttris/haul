import type { HttpRequest } from '@haul/plugin-sdk';
import { pickLang } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { checkErrors, fileUrl } from '../src/index';

const LINK = 'https://rg.to/file/0123456789abcdef0123456789abcdef/test-file.zip.html';
const URL = 'https://rapidgator.net/file/0123456789abcdef0123456789abcdef';
const DIRECT = 'https://pr06.rapidgator.net/download/abc/test-file.zip';
const ACCOUNT = { id: 1, user: ' user@example.com ', secret: 'pa ss&word' };

// The file page as pyLoad parses it: title, size, and the JS variables of the countdown.
const PAGE = `<html><head><title>Download file test-file.zip</title></head><body>
<div class="text-block file-descr"><div>File size: <strong>1.5 MB</strong></div></div>
<script type="text/javascript">
    var startTimerUrl = '/download/AjaxStartTimer';
    var getDownloadUrl = '/download/AjaxGetDownloadLink';
    var captchaUrl = '/download/captcha';
    var secs = 30;
    var fid = 123456789;
</script></body></html>`;
const CAPTCHA_PAGE = `<form id="captchaform" action="/download/captcha" method="post">
<input type="hidden" name="YII_CSRF_TOKEN" value="csrf1">
<input type="hidden" name="DownloadCaptchaForm[captcha]" value="">
<div class="cf-turnstile" data-sitekey="0x4AAAAAAA"></div>
<input type="submit" value="Download"></form>`;
const LINK_PAGE = `<script>function getUrl(){ return '${DIRECT}'; }</script>`;
const json = (data: unknown) => ({ body: JSON.stringify(data), headers: { 'content-type': 'application/json' } });
const api = (status: number, response: unknown = null, details: string | null = null) => json({ response, status, details });

/** The free flow up to the captcha page. */
const freeRoutes = (captcha: Record<string, unknown> = {}) => ({
  [`GET ${URL}`]: { body: PAGE },
  'GET https://rapidgator.net/download/AjaxStartTimer?fid=123456789': (req: HttpRequest) => {
    expect(req.headers?.['X-Requested-With']).toBe('XMLHttpRequest');
    return json({ state: 'started', sid: 'timer-sid' });
  },
  'GET https://rapidgator.net/download/AjaxGetDownloadLink?sid=timer-sid': json({ state: 'done' }),
  'GET https://rapidgator.net/download/captcha': { body: CAPTCHA_PAGE },
  ...captcha,
});

describe('rapidgator links', () => {
  it('matches every domain and rewrites it to rapidgator.net', () => {
    const m = (l: string) => plugin.matches.some((re) => re.test(l));
    expect(m(LINK)).toBe(true);
    expect(m('https://www.rapidgator.net/file/abc123')).toBe(true);
    expect(m('https://rapidgator.asia/file/abc123/x.rar.html')).toBe(true);
    expect(m('https://example.com/file/abc123')).toBe(false);
    expect(m('https://rapidgator.net/article/premium')).toBe(false);
    expect(fileUrl(LINK)).toBe(URL);
    expect(fileUrl('https://rapidgator.asia/file/abc123/x.rar.html')).toBe('https://rapidgator.net/file/abc123');
  });
});

describe('rapidgator check without account', () => {
  it('reads name and size from the file page', async () => {
    const ctx = fakeCtx({ [`GET ${URL}`]: { body: PAGE } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'test-file.zip', size: 1572864 });
    expect(ctx.jar.get('lang')).toBe('en');
  });

  it('is offline when the site redirects to the premium page (seen 2026-11-30) or answers 404', async () => {
    expect(
      await plugin.check!(
        LINK,
        fakeCtx({ [`GET ${URL}`]: { body: '<title>Rapidgator: Buy premium account</title>', url: 'https://rapidgator.net/article/premium' } }),
      ),
    ).toEqual({ online: false });
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${URL}`]: { body: '<h1>404 File not found</h1>', status: 404 } }))).toEqual({ online: false });
  });
});

describe('rapidgator free download', () => {
  it('waits out the countdown, has the user solve the Turnstile and posts the form', async () => {
    const ctx = fakeCtx(
      freeRoutes({
        'POST https://rapidgator.net/download/captcha': (req: HttpRequest) => {
          expect(req.form).toEqual({
            YII_CSRF_TOKEN: 'csrf1',
            'DownloadCaptchaForm[captcha]': '',
            'cf-turnstile-response': 'CAPTCHA-TOKEN',
            'DownloadCaptchaForm[verifyCode]': 'CAPTCHA-TOKEN',
          });
          return { body: LINK_PAGE };
        },
      }),
    );
    const r = await plugin.resolve(LINK, ctx);
    // Free links refuse Range requests (HTTP 400, issue #93): the core must send none.
    expect(r).toMatchObject({ url: DIRECT, name: 'test-file.zip', size: 1572864, maxConnections: 1, ranges: false, free: true });
    expect(plugin.maxFreeDownloads).toBe(1);
    expect(plugin.freeParallelAfterSecs).toBe(10 * 3600);
    expect(r.headers?.Referer).toBe('https://rapidgator.net/download/captcha');
    expect(ctx.waits).toEqual([30]);
    expect(ctx.captchas).toEqual([{ kind: 'turnstile', siteKey: '0x4AAAAAAA', pageUrl: 'https://rapidgator.net/download/captcha' }]);
  });

  it('takes the link straight away when the captcha page already has it', async () => {
    const ctx = fakeCtx(freeRoutes({ 'GET https://rapidgator.net/download/captcha': { body: LINK_PAGE } }));
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: DIRECT, ranges: false });
    expect(ctx.captchas).toEqual([]);
  });

  // A wait uses up no attempt, and each of these tries asks somebody for a captcha.
  it.each([400, 403, 503])('gives up in the end when the captcha is answered with HTTP %s', async (status) => {
    const ctx = fakeCtx(freeRoutes({ 'POST https://rapidgator.net/download/captcha': { status, body: '<h1>Error</h1>' } }));
    const error = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(ctx.captchas).toHaveLength(1);
    expect(error).toMatchObject({ haulKind: 'temporary' });
    expect(error.haulWait).toBeUndefined();
  });

  it('tries again when the captcha was not accepted', async () => {
    const ctx = fakeCtx(freeRoutes({ 'POST https://rapidgator.net/download/captcha': { body: 'The verification code is incorrect.' } }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('leaves a long countdown to the hoster wait instead of blocking', async () => {
    const ctx = fakeCtx(freeRoutes({ 'GET https://rapidgator.net/download/AjaxStartTimer?fid=123456789': json({ sid: 'timer-sid', secs: 3600 }) }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600, haulScope: 'hoster' });
    expect(ctx.waits).toEqual([]);
  });
});

describe('rapidgator free limits', () => {
  const res = (body: string, status = 200, url = URL) =>
    ({ status, url, headers: {}, body, file: false, ok: () => true, text: () => body, json: () => JSON.parse(body), header: () => null }) as never;
  const err = (body: string, status?: number) => {
    try {
      checkErrors(res(body, status));
    } catch (e) {
      return e as { haulKind: string; haulWait?: number; haulScope?: string; message: string };
    }
    return null;
  };

  it('knows the limits pyLoad knows', () => {
    expect(err('You have reached your hourly downloads limit')).toMatchObject({ haulScope: 'hoster', haulWait: 3600 });
    const daily = err('You have reached your daily downloads limit');
    expect(daily?.haulScope).toBe('hoster');
    expect(daily?.haulWait).toBeGreaterThan(0);
    expect(daily?.haulWait).toBeLessThanOrEqual(86400);
    expect(err('You can`t download more than 1 file at a time in free mode.')).toMatchObject({ haulScope: 'hoster', haulWait: 900, haulParallel: true });
    expect(err('Delay between downloads must be not less than 15 min')).toMatchObject({ haulScope: 'hoster', haulWait: 900 });
    expect(err('This file can be downloaded by premium only</div>')).toMatchObject({ haulKind: 'fatal' });
    expect(err('maintenance', 503)).toMatchObject({ haulKind: 'temporary' });
    expect(err(PAGE)).toBeNull();
  });

  it('writes every message in German and English', () => {
    const e = err('You have reached your hourly downloads limit')!;
    expect(pickLang(e.message, 'de')).toBe('RapidGator: stündliches Download-Limit erreicht');
    expect(pickLang(e.message, 'en')).toBe('RapidGator: hourly download limit reached');
  });
});

describe('rapidgator premium', () => {
  const login = {
    'POST https://rapidgator.net/api/v2/user/login': (req: HttpRequest) => {
      expect(req.form).toEqual({ login: 'user@example.com', password: 'pa ss&word' });
      return api(200, { token: 'sid1' });
    },
  };
  const fileInfo = api(200, { file: { name: 'test-file.zip', size: 1572864, hash: 'D41D8CD98F00B204E9800998ECF8427E' } });

  it('logs in by POST, never with the password in a URL, and downloads through the API', async () => {
    const ctx = fakeCtx(
      {
        ...login,
        [`GET https://rapidgator.net/api/v2/file/info?token=sid1&file_id=${URL.split('/').at(-1)}`]: fileInfo,
        [`GET https://rapidgator.net/api/v2/file/download?token=sid1&file_id=${URL.split('/').at(-1)}`]: api(200, { download_url: DIRECT }),
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: DIRECT,
      headers: { 'User-Agent': expect.any(String) },
      name: 'test-file.zip',
      size: 1572864,
      hash: { type: 'md5', value: 'd41d8cd98f00b204e9800998ecf8427e' },
    });
    expect(ctx.requests.every((r) => !r.url.includes('password'))).toBe(true);
    // The session is kept: a second download needs no login.
    await plugin.resolve(LINK, ctx);
    expect(ctx.requests.filter((r) => r.url.endsWith('/user/login'))).toHaveLength(1);
  });

  it('logs in again once when the kept session has expired', async () => {
    let infoCalls = 0;
    const ctx = fakeCtx(
      {
        'POST https://rapidgator.net/api/v2/user/login': () => api(200, { token: infoCalls ? 'sid2' : 'sid1' }),
        'GET https://rapidgator.net/api/v2/user/info?token=': (req: HttpRequest) => {
          infoCalls++;
          return req.url.endsWith('sid1')
            ? api(401, null, 'Session not exist')
            : api(200, { user: { is_premium: true, premium_end_time: 4102444800, traffic: { left: '1099511627776' } } });
        },
      },
      ACCOUNT,
    );
    const info = await plugin.checkAccount!(ctx);
    expect(info).toMatchObject({ valid: true, premium: true, validUntil: 4102444800000, trafficLeft: 1099511627776 });
    expect(infoCalls).toBe(2);
  });

  it('reports a wrong password as an invalid account', async () => {
    const ctx = fakeCtx({ 'POST https://rapidgator.net/api/v2/user/login': api(401, null, 'Error: Login or password is wrong') }, ACCOUNT);
    const info = await plugin.checkAccount!(ctx);
    expect(info.valid).toBe(false);
    expect(pickLang(info.message!, 'de')).toBe('RapidGator: Anmeldung fehlgeschlagen (Error: Login or password is wrong)');
  });

  it('shows an expired account as free', async () => {
    const ctx = fakeCtx(
      {
        ...login,
        'GET https://rapidgator.net/api/v2/user/info?token=sid1': api(200, { user: { is_premium: false, premium_end_time: 1000000000, traffic: { left: 0 } } }),
      },
      ACCOUNT,
    );
    expect(await plugin.checkAccount!(ctx)).toMatchObject({ valid: true, premium: false, trafficLeft: undefined });
  });

  it('checks links through the API and knows offline files', async () => {
    const ctx = fakeCtx({ ...login, 'GET https://rapidgator.net/api/v2/file/info?token=sid1': api(404, null, 'File not found') }, ACCOUNT);
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: false });
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'offline' });
  });

  it('downloads as a guest when the API has no download for a free account', async () => {
    for (const refusal of [api(404, null, 'File not found'), api(403, null, 'Error: User is not PREMIUM')]) {
      const ctx = fakeCtx(
        {
          ...login,
          'GET https://rapidgator.net/api/v2/file/info?token=sid1': fileInfo,
          'GET https://rapidgator.net/api/v2/file/download?token=sid1': refusal,
          ...freeRoutes({ 'GET https://rapidgator.net/download/captcha': { body: LINK_PAGE } }),
        },
        ACCOUNT,
      );
      expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: DIRECT, ranges: false });
    }
  });

  /** A session API where only the newest token works; an old one gets `refusal` for a download. */
  const sessions = (refusal: ReturnType<typeof api>) => {
    const state = { logins: 0 };
    const ctx = fakeCtx(
      {
        'POST https://rapidgator.net/api/v2/user/login': () => api(200, { token: `sid${++state.logins}` }),
        'GET https://rapidgator.net/api/v2/file/info?token=': fileInfo,
        'GET https://rapidgator.net/api/v2/file/download?token=': (req: HttpRequest) =>
          req.url.includes('token=sid1&') ? refusal : api(200, { download_url: `${DIRECT}?premium` }),
        ...freeRoutes({ 'GET https://rapidgator.net/download/captcha': { body: LINK_PAGE } }),
      },
      ACCOUNT,
    );
    return ctx;
  };

  it.each(['Error: This download session is not for you', 'Error: Session not found'])('logs in again when the API says "%s" (JD)', async (details) => {
    expect((await plugin.resolve(LINK, sessions(api(403, null, details)))).url).toBe(`${DIRECT}?premium`);
  });

  it('keeps a session no longer than 45 minutes: an old one gets a 404 for a file that exists (JD)', async () => {
    const ctx = sessions(api(404, null, 'File not found'));
    const maxAge = new Map<string, number>();
    const set = ctx.cookies.set;
    ctx.cookies.set = (url, cookie) => {
      maxAge.set(cookie.split('=')[0], Number(/Max-Age=(\d+)/.exec(cookie)?.[1] ?? Number.POSITIVE_INFINITY));
      set(url, cookie);
    };
    await plugin.check!(LINK, ctx);
    // An hour later: the jar has dropped what was to be kept for less.
    for (const [name, seconds] of maxAge) if (seconds < 3600) ctx.jar.delete(name);
    expect((await plugin.resolve(LINK, ctx)).url).toBe(`${DIRECT}?premium`);
  });

  it('downloads as a guest when the file is too large for a free account (JD "You can download files up to")', async () => {
    const ctx = fakeCtx(
      {
        ...login,
        'GET https://rapidgator.net/api/v2/file/info?token=sid1': fileInfo,
        'GET https://rapidgator.net/api/v2/file/download?token=sid1': api(403, null, 'Error: You can download files up to 1 GB in free mode'),
        [`GET ${URL}`]: { body: 'You can download files up to 1 GB in free mode' },
      },
      ACCOUNT,
    );
    // The file page then says it for good, instead of a retry every minute.
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'fatal' });
  });

  it('says in both languages when account details are missing', async () => {
    const ctx = fakeCtx({ ...login, 'GET https://rapidgator.net/api/v2/user/info?token=sid1': api(200, {}) }, ACCOUNT);
    const error = (await plugin.checkAccount!(ctx).catch((e: Error) => e)) as Error;
    expect(pickLang(error.message, 'de')).not.toBe(pickLang(error.message, 'en'));
  });

  it('downloads as a guest when the API answers 423 (pyLoad)', async () => {
    const ctx = fakeCtx(
      {
        ...login,
        'GET https://rapidgator.net/api/v2/file/info?token=sid1': fileInfo,
        'GET https://rapidgator.net/api/v2/file/download?token=sid1': api(423, null, 'You have reached the daily limit'),
        ...freeRoutes({ 'GET https://rapidgator.net/download/captcha': { body: LINK_PAGE } }),
      },
      ACCOUNT,
    );
    expect((await plugin.resolve(LINK, ctx)).url).toBe(DIRECT);
  });

  it('keeps the account limit when free downloads are switched off', async () => {
    const refused = async (details: string) => {
      const ctx = fakeCtx(
        {
          ...login,
          'GET https://rapidgator.net/api/v2/file/info?token=sid1': fileInfo,
          'GET https://rapidgator.net/api/v2/file/download?token=sid1': api(423, null, details),
        },
        ACCOUNT,
      );
      ctx.freeFallback = false;
      const error = (await plugin.resolve(LINK, ctx).catch((e: Error) => e)) as { haulKind?: string; haulWait?: number; haulScope?: string };
      expect(ctx.captchas).toEqual([]);
      expect(ctx.requests.every((r) => r.url.includes('/api/v2/'))).toBe(true);
      return error;
    };
    expect(await refused('You have reached the hourly limit')).toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
    const daily = await refused('You have reached the daily limit');
    expect(daily.haulKind).toBe('temporary');
    expect(daily.haulWait).toBeGreaterThan(0);
    expect(daily.haulWait).toBeLessThanOrEqual(24 * 3600);
    // A 423 without a named period still waits instead of retrying at once.
    expect(await refused('Too much traffic')).toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
  });

  it('names a non-premium account when free downloads are switched off', async () => {
    const ctx = fakeCtx(
      {
        ...login,
        'GET https://rapidgator.net/api/v2/file/info?token=sid1': fileInfo,
        'GET https://rapidgator.net/api/v2/file/download?token=sid1': api(403, null, 'Error: User is not PREMIUM'),
      },
      ACCOUNT,
    );
    ctx.freeFallback = false;
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'account' });
    expect(ctx.requests.every((r) => r.url.includes('/api/v2/'))).toBe(true);
  });
});

describe('rapidgator captcha for nothing', () => {
  it.each([
    ['429', { status: 429, body: '<h1>Too Many Requests</h1>' }],
    ['a Cloudflare check', { status: 403, headers: { 'cf-mitigated': 'challenge' }, body: '<title>Just a moment...</title>' }],
  ])('uses up an attempt when the solved captcha is answered with %s', async (_, a) => {
    const ctx = fakeCtx(freeRoutes({ 'POST https://rapidgator.net/download/captcha': a }));
    const e = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(ctx.captchas).toHaveLength(1);
    expect({ kind: e.haulKind, wait: e.haulWait }).toMatchObject({ wait: undefined });
  });
});

describe('rapidgator limits after the captcha', () => {
  it.each([200, 403, 429, 503])('keeps the hourly limit named with HTTP %s', async (status) => {
    const ctx = fakeCtx(freeRoutes({ 'POST https://rapidgator.net/download/captcha': { status, body: 'You have reached your hourly downloads limit' } }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulWait: 3600, haulScope: 'hoster' });
  });
});
