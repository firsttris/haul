import type { HttpRequest } from '@haul/plugin-sdk';
import { type FakeRoute, fakeCtx, type Handler } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user@example.com', secret: '123456789012345678901234567890' };
const API = 'https://app.turbobit.net/api';
const LINK = 'https://turbo.to/abc123def456/archive.zip.html';
const MIRROR = 'https://turbobit.net/download/redirect/token/abc123def456';
const SECOND = 'https://turbobit.net/download/redirect/other/abc123def456';
const FINAL = 'https://s1.example/archive.zip?md5=d41d8cd98f00b204e9800998ecf8427e';
const json = (data: unknown, status = 200): FakeRoute => ({ status, body: JSON.stringify(data) });
const redirect = (location: string): FakeRoute => ({ status: 302, headers: { location } });
const ACTIVE = json({ premium: { status: 'active', expiredAt: '2099-12-30 12:00:00' } });
const LOGGED_OUT: FakeRoute = { url: 'https://app.turbobit.net/?login=true', body: '<html></html>' };
const INFO = json({ file: { name: 'archive.zip', size: 1048576 }, downloadUrls: [MIRROR, SECOND, MIRROR] });
const ctxWith = (routes: Record<string, FakeRoute | Handler>) =>
  fakeCtx({ [`GET ${API}/user/info`]: ACTIVE, [`POST ${API}/download/info`]: INFO, ...routes }, ACCOUNT);
/** Logged out until the login answered without an error. */
const loginCtx = (answers: FakeRoute[], more: Record<string, FakeRoute | Handler> = {}) => {
  const users = [LOGGED_OUT, ACTIVE];
  return fakeCtx(
    {
      [`GET ${API}/user/info`]: () => users.shift()!,
      [`GET ${API}/premium/info`]: json({ dayTrafficLeft: '12,5', dayTrafficLimit: '50' }),
      [`POST ${API}/auth/login`]: () => answers.shift()!,
      ...more,
    },
    ACCOUNT,
  );
};

describe('Turbobit links', () => {
  it('matches every domain and no other site', () => {
    const matches = (url: string) => plugin.matches[0].test(url);
    expect(
      ['https://turbobit.net/abc123.html', LINK, 'https://turb.to/abc123.html', 'https://new.turbobit.net/abc123.html', 'https://trbt.cc/abc123.html'].every(
        matches,
      ),
    ).toBe(true);
    expect(matches('https://turbobit.net/download/free/abc123')).toBe(true);
    expect(matches('https://example.com/abc123.html')).toBe(false);
  });

  it('checks a file without the account', async () => {
    const ctx = fakeCtx({
      [`POST ${API}/download/info`]: (req: HttpRequest) => {
        expect(req.json).toEqual({ fileId: 'abc123def456', referrer: null, site: null, shortDomain: '' });
        return INFO;
      },
    });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'archive.zip', size: 1048576 });
  });

  it('knows offline files', async () => {
    const offline = { [`POST ${API}/download/info`]: json({ error_name: 'file_is_not_available_for_download', data: [] }, 400) };
    expect(await plugin.check!(LINK, fakeCtx(offline))).toEqual({ online: false });
    await expect(plugin.resolve(LINK, ctxWith(offline))).rejects.toMatchObject({ haulKind: 'offline' });
  });
});

describe('Turbobit downloads', () => {
  it('takes the link and the checksum from the mirror, without a Referer', async () => {
    const ctx = ctxWith({ [`GET ${MIRROR}`]: redirect(FINAL) });
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: FINAL,
      name: 'archive.zip',
      size: 1048576,
      hash: { type: 'md5', value: 'd41d8cd98f00b204e9800998ecf8427e' },
    });
    expect(ctx.requests.at(-1)).toMatchObject({ followRedirects: false });
    expect(ctx.requests.at(-1)?.headers?.Referer).toBeUndefined();
  });

  it('takes a mirror that sends the file itself', async () => {
    expect(await plugin.resolve(LINK, ctxWith({ [`GET ${MIRROR}`]: { file: true } }))).toMatchObject({ url: MIRROR });
  });

  it('goes on to the next mirror when one is busy', async () => {
    const ctx = ctxWith({ [`GET ${MIRROR}`]: { status: 503 }, [`GET ${SECOND}`]: redirect(FINAL) });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: FINAL });
    const busy = ctxWith({ [`GET ${MIRROR}`]: { status: 503 }, [`GET ${SECOND}`]: { status: 503 } });
    await expect(plugin.resolve(LINK, busy)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 30 });
  });

  it('encodes a raw percent sign in a mirror, else the site answers 400 (JD handleDownload)', async () => {
    const mirror = 'https://turbobit.net/download/redirect/to%ken/abc123def456';
    const ctx = ctxWith({
      [`POST ${API}/download/info`]: json({ file: { name: 'archive.zip', size: 1048576 }, downloadUrls: [mirror] }),
      [`GET ${mirror}`]: { status: 400 },
      [`GET ${mirror.replace('%', '%25')}`]: redirect(FINAL),
    });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: FINAL });
  });

  it('goes on to the next mirror when one leads to an error page (JD initMirrorDownload)', async () => {
    const ctx = ctxWith({ [`GET ${MIRROR}`]: redirect('/error/download/expired'), [`GET ${SECOND}`]: redirect(FINAL) });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: FINAL });
  });

  it('takes no mirrors and no premium for a file as the limit (JD handleDownload)', async () => {
    const info = json({ premium: false, file: { name: 'archive.zip', size: 1048576 }, downloadUrls: null });
    await expect(plugin.resolve(LINK, ctxWith({ [`POST ${API}/download/info`]: info }))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 1800 });
  });

  it('waits when a limit is reached', async () => {
    const limit = { haulKind: 'temporary', haulWait: 1800 };
    await expect(plugin.resolve(LINK, ctxWith({ [`GET ${MIRROR}`]: redirect('/error/download/ip') }))).rejects.toMatchObject(limit);
    const banned = ctxWith({ [`GET ${API}/user/info`]: json({ premium: { status: 'banned' } }) });
    await expect(plugin.resolve(LINK, banned)).rejects.toMatchObject(limit);
  });

  it('needs Turbo access', async () => {
    const free = ctxWith({ [`GET ${API}/user/info`]: json({ premium: { status: 'inactive', expiredAt: null } }) });
    await expect(plugin.resolve(LINK, free)).rejects.toMatchObject({ haulKind: 'account' });
    expect(await plugin.checkAccount!(free)).toEqual({ valid: true, premium: false, validUntil: undefined, trafficLeft: undefined });
  });
});

describe('Turbobit login', () => {
  it('logs in when the session is gone and reads expiry and traffic', async () => {
    const ctx = loginCtx([json({})]);
    expect(await plugin.checkAccount!(ctx)).toEqual({ valid: true, premium: true, validUntil: Date.UTC(2099, 11, 30, 12), trafficLeft: 12_500_000_000 });
    expect(ctx.requests.find((r) => r.url.endsWith('/auth/login'))?.json).toEqual({
      email: ACCOUNT.user,
      password: '123456789012345678901234',
      captcha: true,
      captchaResponse: '',
      captchaIndex: 0,
    });
  });

  it.each(['null', '[]', '{}'])('takes %s as the answer of a login that worked', async (body) => {
    expect(await plugin.checkAccount!(loginCtx([{ body }]))).toMatchObject({ valid: true, premium: true });
  });

  it('lets the user solve the captcha of the login', async () => {
    const captcha = { [`GET ${API}/captcha`]: json({ driver: 'turnstile', publicKey: 'KEY', index: 2 }) };
    const ctx = loginCtx([json({ error_name: 'validation_failed', data: { needCaptcha: true } }, 422), json({})], captcha);
    expect(await plugin.checkAccount!(ctx)).toMatchObject({ valid: true, premium: true });
    expect(ctx.captchas).toEqual([{ kind: 'turnstile', siteKey: 'KEY', pageUrl: 'https://turbobit.net/login' }]);
    expect(ctx.requests.filter((r) => r.url.endsWith('/auth/login'))[1].json).toMatchObject({ captchaResponse: 'CAPTCHA-TOKEN', captchaIndex: 2 });
  });

  it('knows hCaptcha too', async () => {
    const captcha = { [`GET ${API}/captcha`]: json({ driver: 'hcaptcha', publicKey: 'KEY', index: 3 }) };
    const ctx = loginCtx([json({ error_name: 'invalid_captcha' }, 422), json(null)], captcha);
    expect(await plugin.checkAccount!(ctx)).toMatchObject({ valid: true });
    expect(ctx.captchas[0]).toMatchObject({ kind: 'hcaptcha' });
  });

  it('gives up after three captchas', async () => {
    const again = json({ error_name: 'invalid_captcha', data: [] }, 422);
    const ctx = loginCtx([again, again, again, again], { [`GET ${API}/captcha`]: json({ driver: 'recaptcha', publicKey: 'KEY', index: 1 }) });
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'account' });
    expect(ctx.captchas).toHaveLength(3);
  });

  it('reports a wrong password, and a site that is down as temporary', async () => {
    await expect(plugin.checkAccount!(loginCtx([json({ error_name: 'password_incorrect', data: [] }, 422)]))).rejects.toMatchObject({
      haulKind: 'account',
      message: expect.stringContaining('password_incorrect'),
    });
    await expect(plugin.checkAccount!(loginCtx([{ status: 502, body: 'Bad Gateway' }]))).rejects.toMatchObject({ haulKind: 'temporary' });
  });
});
