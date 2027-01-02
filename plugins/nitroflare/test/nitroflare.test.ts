import type { HttpRequest } from '@haul/plugin-sdk';
import { type FakeRoute, fakeCtx, type Handler } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user@example.com', secret: 'pass word' };
const SITE = 'https://nitroflare.com';
const API = `${SITE}/api/v2`;
const LINK = `${SITE}/view/ABC123DEF456/archive.zip`;
const CDN = 'https://s1.nitroflare.com/d/token/archive.zip';
const json = (data: unknown): FakeRoute => ({ body: JSON.stringify(data) });
const success = (result: unknown) => json({ type: 'success', result });
const failure = (code: number, message = 'message') => json({ type: 'error', code, message });
const FILE = { status: 'online', name: 'archive.zip', size: '1048576', md5: 'D41D8CD98F00B204E9800998ECF8427E', premiumOnly: false, url: LINK };
const info = (file: object = FILE) => ({ [`GET ${API}/getFileInfo?files=ABC123DEF456`]: success({ files: { ABC123DEF456: file } }) });
const METADATA = { name: 'archive.zip', size: 1048576, hash: { type: 'md5', value: 'd41d8cd98f00b204e9800998ecf8427e' } };

describe('NitroFlare links', () => {
  it('matches files and folders of every domain', () => {
    const matches = (url: string) => plugin.matches.some((re) => re.test(url));
    for (const url of [LINK, 'https://nitroflare.net/watch/ABC123', 'https://nitro.download/view/ABC123', `${SITE}/folder/12/L2ZvbGRlcg==`]) {
      expect(matches(url), url).toBe(true);
    }
    expect(matches('https://example.com/view/ABC123')).toBe(false);
  });

  it('checks with the API', async () => {
    expect(await plugin.check!(LINK, fakeCtx(info()))).toEqual({ online: true, ...METADATA });
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${API}/getFileInfo`]: success({ files: [] }) }))).toEqual({ online: false });
  });

  it('checks many links with one request', async () => {
    const ctx = fakeCtx({ [`GET ${API}/getFileInfo?files=ABC123DEF456%2CGONE1`]: success({ files: { ABC123DEF456: FILE } }) });
    expect(await plugin.checkMany!([LINK, `${SITE}/view/gone1`, `${SITE}/folder/12/L2ZvbGRlcg==`], ctx)).toEqual([
      { online: true, ...METADATA },
      { online: false },
      null,
    ]);
  });

  it('expands a folder over its pages', async () => {
    const ctx = fakeCtx({
      [`POST ${SITE}/ajax/folder.php`]: (req: HttpRequest) =>
        json({ name: 'My folder', total: 101, files: [{ name: `${req.form?.page}.zip`, url: `view/P${req.form?.page}`, size: '1 MB' }] }),
    });
    expect(await plugin.crawl!(`${SITE}/folder/12/L2ZvbGRlcg==`, ctx)).toEqual({
      packageName: 'My folder',
      files: [
        { url: `${SITE}/view/P1`, name: '1.zip', size: 1048576 },
        { url: `${SITE}/view/P2`, name: '2.zip', size: 1048576 },
      ],
    });
  });
});

describe('NitroFlare folders', () => {
  it('knows a deleted folder', async () => {
    const ctx = fakeCtx({ [`POST ${SITE}/ajax/folder.php`]: { status: 404, body: '<h1>Not Found</h1>' } });
    await expect(plugin.crawl!(`${SITE}/folder/12/L2ZvbGRlcg==`, ctx)).rejects.toMatchObject({ haulKind: 'offline' });
  });
});

describe('NitroFlare premium', () => {
  const KEY = { [`GET ${API}/getKeyInfo`]: success({ status: 'active', expiryDate: '2099-12-30 12:00:00' }) };
  const DOWNLOAD = `GET ${API}/getDownloadLink?file=ABC123DEF456&user=user%40example.com&premiumKey=pass%20word`;

  it('takes the link from the API', async () => {
    const ctx = fakeCtx({ ...info(), ...KEY, [DOWNLOAD]: success({ url: CDN }) }, ACCOUNT);
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: CDN, ...METADATA });
  });

  it('solves the captcha of the API and asks again', async () => {
    const answers = [failure(12, 'Captcha required.'), success({ url: CDN })];
    const ctx = fakeCtx(
      { ...info(), ...KEY, [DOWNLOAD]: () => answers.shift()!, [`POST ${API}/solveCaptcha`]: { body: 'passed' }, [`GET ${API}/solveCaptcha`]: { body: '' } },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
    expect(ctx.captchas).toMatchObject([{ kind: 'recaptcha' }]);
    expect(ctx.requests.find((r) => r.method === 'POST')?.form).toEqual({ response: 'CAPTCHA-TOKEN' });
  });

  it.each([
    [1, 'account'],
    [4, 'offline'],
    [8, 'account'],
    [99, 'temporary'],
  ])('takes error %i as %s', async (code, haulKind) => {
    await expect(plugin.resolve(LINK, fakeCtx({ ...info(), ...KEY, [DOWNLOAD]: failure(code) }, ACCOUNT))).rejects.toMatchObject({ haulKind });
  });

  it('reads the account', async () => {
    const key = success({ status: 'active', trafficLeft: 5000, trafficMax: 9000, expiryDate: '2099-12-30 12:00:00' });
    const ctx = fakeCtx({ [`GET ${API}/getKeyInfo`]: key }, ACCOUNT);
    expect(await plugin.checkAccount!(ctx)).toEqual({ valid: true, premium: true, trafficLeft: 5000, validUntil: Date.UTC(2099, 11, 30, 12) });
    const free = fakeCtx({ [`GET ${API}/getKeyInfo`]: success({ status: 'inactive', expiryDate: 0 }) }, ACCOUNT);
    expect(await plugin.checkAccount!(free)).toMatchObject({ premium: false, validUntil: undefined });
  });
});

describe('NitroFlare free downloads', () => {
  const PAGE = '<script>var timerSeconds = 60;</script><div class="g-recaptcha" data-sitekey="KEY"></div>';
  const free = (fetched: string, page = PAGE, more: Record<string, FakeRoute | Handler> = {}) =>
    fakeCtx({
      ...info(),
      [`POST ${SITE}/ajax/setCookie.php`]: { body: '' },
      [`POST ${LINK}`]: { body: page },
      [`POST ${SITE}/ajax/freeDownload.php`]: (req: HttpRequest) => ({ body: req.form?.method === 'startTimer' ? '1' : fetched }),
      ...more,
    });

  it('waits, solves the captcha and takes the link', async () => {
    const ctx = free(`<a href="${CDN}">Click here to download</a>`);
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: CDN, ...METADATA, maxConnections: 1, ranges: false, free: true });
    expect(ctx.waits).toEqual([60]);
    expect(ctx.requests.at(-1)?.form).toEqual({ method: 'fetchDownload', captcha: 'CAPTCHA-TOKEN', 'g-recaptcha-response': 'CAPTCHA-TOKEN' });
  });

  it("shows the site's own picture when there is no widget", async () => {
    const ctx = free(`<a href="${CDN}">Click here to download</a>`, '<div data-timer="30"></div>');
    await plugin.resolve(LINK, ctx);
    expect(ctx.waits).toEqual([30]);
    expect(ctx.captchas).toMatchObject([{ kind: 'image', imageUrl: `${SITE}/plugins/cool-captcha/captcha.php` }]);
  });

  it.each([
    ["The captcha wasn't entered correctly", 'temporary', undefined],
    ["File doesn't exist", 'offline', undefined],
    ['You have to wait 25 minutes to download your next file', 'temporary', 1500],
    ['Free downloading is not possible. You have to wait 25 minutes', 'temporary', 1500],
    ['This file is available with Premium only', 'fatal', undefined],
    ["You can't use free download with a VPN", 'temporary', 3600],
    ['Your ip has been blocked', 'temporary', 1800],
  ])('understands "%s"', async (text, haulKind, haulWait) => {
    await expect(plugin.resolve(LINK, free(text))).rejects.toMatchObject({ haulKind, ...(haulWait && { haulWait }) });
  });

  it('does not try files for premium users', async () => {
    const ctx = fakeCtx(info({ ...FILE, premiumOnly: true }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'fatal' });
  });

  // JD handleErrors: ERROR_IP_BLOCKED, the hoster waits; only the "Premium only" texts mean premium.
  it('takes "Free downloading is not possible" without a time as a limit, not as a premium file', async () => {
    await expect(plugin.resolve(LINK, free('Free downloading is not possible.'))).rejects.toMatchObject({
      haulKind: 'temporary',
      haulScope: 'hoster',
      haulWait: 3600,
    });
  });

  // JD handlePremium: a free account downloads like a guest, the API only serves premium.
  it('downloads the free way with an account without premium', async () => {
    const ctx = fakeCtx(
      {
        ...info(),
        [`GET ${API}/getKeyInfo`]: success({ status: 'inactive', expiryDate: 0 }),
        [`GET ${API}/getDownloadLink`]: failure(1, 'Access denied'),
        [`POST ${SITE}/ajax/setCookie.php`]: { body: '' },
        [`POST ${LINK}`]: { body: PAGE },
        [`POST ${SITE}/ajax/freeDownload.php`]: (req: HttpRequest) => ({
          body: req.form?.method === 'startTimer' ? '1' : `<a href="${CDN}">Click here to download</a>`,
        }),
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, maxConnections: 1, ranges: false });
  });

  it('keeps a free account off the guest path when free downloads are switched off', async () => {
    const ctx = fakeCtx(
      {
        ...info(),
        [`GET ${API}/getKeyInfo`]: success({ status: 'inactive', expiryDate: 0 }),
      },
      ACCOUNT,
    );
    ctx.freeFallback = false;
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'account' });
  });

  // JD controlFree: else every file asks for its captcha at once and only one download may start.
  it('asks guests for one captcha at a time', () => {
    expect(plugin.serial).toBe(true);
  });
});
