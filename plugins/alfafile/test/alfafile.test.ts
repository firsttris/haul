import { type FakeRoute, fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user@example.com', secret: 'secret' };
const SITE = 'https://alfafile.net';
const API = `${SITE}/api/v1`;
const LINK = `${SITE}/file/AbC1`;
const CDN = 'https://s1.alfafile.net/dl/token/archive.zip';
const PAGE = '<strong id="st_file_name" title="archive.zip">archive.zip</strong><span class="size">1.5 MB</span>';
const json = (response: unknown, status = 200, details: string | null = null): FakeRoute => ({ body: JSON.stringify({ response, status, details }) });

describe('Alfafile links', () => {
  it('matches files and folders', () => {
    const matches = (url: string) => plugin.matches.some((re) => re.test(url));
    expect(matches(LINK)).toBe(true);
    expect(matches(`${SITE}/folder/AbC2`)).toBe(true);
    expect(matches('https://example.com/file/AbC1')).toBe(false);
  });

  it('reads name and size from the page', async () => {
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${LINK}`]: { body: PAGE } }))).toEqual({ online: true, name: 'archive.zip', size: 1.5 * 1024 ** 2 });
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${LINK}`]: { status: 404 } }))).toEqual({ online: false });
  });

  it('expands a folder', async () => {
    const body = `<i class="ico_folder"></span>My folder<em>2</em><a href="/file/a1">1</a><a href="${SITE}/file/a2">2</a><a href="/file/a1">again</a>`;
    const ctx = fakeCtx({ [`GET ${SITE}/folder/F1`]: { body } });
    expect(await plugin.crawl!(`${SITE}/folder/F1`, ctx)).toEqual({
      packageName: 'My folder',
      files: [{ url: `${SITE}/file/a1` }, { url: `${SITE}/file/a2` }],
    });
    expect(await plugin.crawl!(LINK, fakeCtx({}))).toEqual({ files: [{ url: LINK }] });
  });
});

describe('Alfafile folders', () => {
  it('does not call a folder deleted when the site has a problem', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/folder/F1`]: { status: 503, body: 'Service Unavailable' } });
    await expect(plugin.crawl!(`${SITE}/folder/F1`, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });
});

describe('Alfafile premium', () => {
  const FILE = json({ file: { name: 'archive.zip', size: 1048576, hash: 'd41d8cd98f00b204e9800998ecf8427e' } });
  const LOGIN = json({ token: 'NEW', user: { is_premium: true } });
  const PREMIUM = { [`GET ${API}/user/info`]: json({ user: { is_premium: true } }) };

  it('logs in and takes the link from the API', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/user/login?login=user%40example.com&password=secret`]: LOGIN,
        ...PREMIUM,
        [`GET ${API}/file/info`]: FILE,
        [`GET ${API}/file/download`]: json({ download_url: CDN }),
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: CDN,
      name: 'archive.zip',
      size: 1048576,
      hash: { type: 'md5', value: 'd41d8cd98f00b204e9800998ecf8427e' },
      maxConnections: 5,
    });
    // One login for all calls: the token is kept.
    expect(ctx.requests.filter((r) => r.url.includes('user/login'))).toHaveLength(1);
  });

  it('logs in again when the kept token has ended, and reads JSON behind a stray "1"', async () => {
    const user = { is_premium: true, premium_end_time: 4102444800, traffic: { total: 10, left: 5 } };
    const ctx = fakeCtx(
      {
        [`GET ${API}/user/login`]: LOGIN,
        [`GET ${API}/user/info?token=OLD`]: json(null, 401, "Unauthorized. Token doesn't exist"),
        [`GET ${API}/user/info?token=NEW`]: { body: `1${JSON.stringify({ response: { user }, status: 200 })}` },
      },
      ACCOUNT,
    );
    ctx.jar.set('haul_token', 'OLD');
    expect(await plugin.checkAccount!(ctx)).toEqual({ valid: true, premium: true, validUntil: 4102444800000, trafficLeft: 5 });
  });

  it('tells a wrong login, a missing file and a wait apart', async () => {
    const failing = (route: FakeRoute) => fakeCtx({ [`GET ${API}/user/login`]: LOGIN, ...PREMIUM, [`GET ${API}/file/info`]: route }, ACCOUNT);
    await expect(plugin.checkAccount!(fakeCtx({ [`GET ${API}/user/login`]: json(null, 401, 'Unauthorized') }, ACCOUNT))).rejects.toMatchObject({
      haulKind: 'account',
    });
    await expect(plugin.resolve(LINK, failing(json(null, 404, 'Not found')))).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(plugin.resolve(LINK, failing(json(null, 409, 'Conflict. Try again in 7 minutes')))).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 420,
    });
  });
});

describe('Alfafile free downloads', () => {
  const start = (data: object): FakeRoute => ({ body: JSON.stringify(data) });
  const free = (timer: FakeRoute, more: Record<string, FakeRoute> = {}) =>
    fakeCtx({ [`GET ${LINK}`]: { body: PAGE }, [`GET ${SITE}/download/start_timer/AbC1`]: timer, ...more });

  it('waits, solves the captcha and takes the link', async () => {
    const captcha =
      '<form action="/captcha" method="post"><input type="hidden" name="a" value="b"><div class="g-recaptcha" data-sitekey="KEY"></div><input type="submit" value="send"></form>';
    const ctx = free(start({ html: '30<span>s', redirect_url: '/captcha', timer: 30 }), {
      [`GET ${SITE}/captcha`]: { body: captcha },
      [`POST ${SITE}/captcha`]: { body: `<a href="${CDN}" class="big_button"><span>Download</span></a>` },
    });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip', maxConnections: 1, ranges: false });
    expect(ctx.waits).toEqual([31]);
    expect(ctx.requests.at(-1)?.form).toEqual({ a: 'b', 'g-recaptcha-response': 'CAPTCHA-TOKEN' });
  });

  it.each([
    ['Try again in 12 minutes', 'temporary', 720],
    ["You can't download not more than 1 file at a time", 'temporary', 1200],
    ['You have reached your daily downloads limit. Please try again later.', 'temporary', 10800],
    ['This file can be downloaded by premium users only', 'fatal', undefined],
  ])('understands "%s"', async (html, haulKind, haulWait) => {
    await expect(plugin.resolve(LINK, free(start({ html })))).rejects.toMatchObject({ haulKind, ...(haulWait && { haulWait }) });
  });

  // JD handlePremium: a free account downloads like a guest.
  it('downloads the free way with an account without premium', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/user/login`]: json({ token: 'T', user: { is_premium: false } }),
        [`GET ${API}/user/info`]: json({ user: { is_premium: false } }),
        [`GET ${API}/file/info`]: json({ file: { name: 'archive.zip' } }),
        [`GET ${API}/file/download`]: json(null, 409, "Conflict. DOWNLOAD::ERROR::You can't download not more than 1 file at a time in free mode."),
        [`GET ${LINK}`]: { body: PAGE },
        [`GET ${SITE}/download/start_timer/AbC1`]: start({ html: '', redirect_url: '/next', timer: 5 }),
        [`GET ${SITE}/next`]: { body: `<a href="${CDN}" class="big_button"><span>Download</span></a>` },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, maxConnections: 1, ranges: false });
  });

  it('keeps a free account off the guest path when free downloads are switched off', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/user/login`]: json({ token: 'T', user: { is_premium: false } }),
        [`GET ${API}/user/info`]: json({ user: { is_premium: false } }),
      },
      ACCOUNT,
    );
    ctx.freeFallback = false;
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'account' });
  });

  // JD getMaxSimultanFreeDownloadNum: 1.
  it('asks guests for one captcha at a time', () => {
    expect(plugin.serial).toBe(true);
  });
});
