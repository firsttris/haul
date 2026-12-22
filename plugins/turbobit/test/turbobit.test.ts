import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const account = { id: 1, user: 'user@example.com', secret: 'example password' };
const link = 'https://turbo.to/abc123def456/archive.zip.html';
const file = 'https://cdn.turbobit.net/abc123def456.html';
const mirror = 'https://cdn.turbobit.net/download/redirect/abc123def456/token';
const signedIn = '<a href="/user/logout">Logout</a><span>Turbo access till 30.12.2099</span>';

describe('Turbobit premium', () => {
  it('signs in and resolves a mirror without following its file redirect', async () => {
    const ctx = fakeCtx(
      {
        'GET https://cdn.turbobit.net': { body: 'Welcome' },
        'GET https://cdn.turbobit.net/login': { body: '<form action="/user/login" method="post"><input name="csrf" value="token"></form>' },
        'POST https://cdn.turbobit.net/user/login': (req) => {
          expect(req.form).toEqual({ csrf: 'token', 'user[login]': account.user, 'user[pass]': account.secret });
          expect(req.followRedirects).toBe(false);
          return { body: signedIn };
        },
        [`GET ${file}`]: {
          body: `<title>Download file archive.zip (1 MB) | Turbobit.net</title><a href="${mirror}">Download</a>`,
        },
        [`GET ${mirror}`]: (req) => {
          expect(req.followRedirects).toBe(false);
          return { status: 302, headers: { location: 'https://download.example/archive.zip' } };
        },
      },
      account,
    );
    expect(plugin.matches[0].test(link)).toBe(true);
    expect(await plugin.resolve(link, ctx)).toMatchObject({ url: 'https://download.example/archive.zip', name: 'archive.zip' });
  });

  it('reports an offline file without logging in', async () => {
    const ctx = fakeCtx({ [`GET ${file}`]: { status: 404 } });
    expect(await plugin.check!(link, ctx)).toEqual({ online: false });
  });

  it('exposes an interactive sign-in challenge as an account error', async () => {
    const ctx = fakeCtx(
      {
        'GET https://cdn.turbobit.net': { body: 'Welcome' },
        'GET https://cdn.turbobit.net/login': { body: '<form action="/user/login"><div class="g-recaptcha"></div></form>' },
      },
      account,
    );
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'account' });
  });
});

describe('Turbobit mirrors', () => {
  const FINAL = 'https://s1.example/archive.zip?md5=d41d8cd98f00b204e9800998ecf8427e';
  const second = 'https://cdn.turbobit.net/download/redirect/abc123def456/other';
  const page = `<title>Download file archive.zip (1 MB) | Turbobit.net</title><a href="${mirror}">1</a><a href="${second}">2</a>`;
  const ctxWith = (routes: Parameters<typeof fakeCtx>[0]) =>
    fakeCtx({ 'GET https://cdn.turbobit.net': { body: signedIn }, [`GET ${file}`]: { body: page }, ...routes }, account);
  const redirect = (location: string) => ({ status: 302, headers: { location } });

  it('takes the checksum from the link and sends no Referer', async () => {
    const ctx = ctxWith({ [`GET ${mirror}`]: redirect(FINAL) });
    expect(await plugin.resolve(link, ctx)).toMatchObject({ url: FINAL, hash: { type: 'md5', value: 'd41d8cd98f00b204e9800998ecf8427e' } });
    expect(ctx.requests.at(-1)?.headers?.Referer).toBeUndefined();
  });

  it('goes on to the next mirror when one is busy', async () => {
    const ctx = ctxWith({ [`GET ${mirror}`]: { status: 503 }, [`GET ${second}`]: redirect(FINAL) });
    expect(await plugin.resolve(link, ctx)).toMatchObject({ url: FINAL });
    const busy = ctxWith({ [`GET ${mirror}`]: { status: 503 }, [`GET ${second}`]: { status: 503 } });
    await expect(plugin.resolve(link, busy)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 30 });
  });

  it('knows the redirect to the IP limit page', async () => {
    const ctx = ctxWith({ [`GET ${mirror}`]: redirect('https://cdn.turbobit.net/error/download/ip') });
    await expect(plugin.resolve(link, ctx)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 1800 });
  });
});

describe('Turbobit account', () => {
  it('asks for the English site and sends at most 24 characters of the password', async () => {
    const ctx = fakeCtx(
      {
        'GET https://cdn.turbobit.net': { body: 'Welcome' },
        'GET https://cdn.turbobit.net/login': { body: '<form action="/user/login" method="post"></form>' },
        'POST https://cdn.turbobit.net/user/login': { body: signedIn },
      },
      { ...account, secret: '123456789012345678901234567890' },
    );
    expect(await plugin.checkAccount!(ctx)).toMatchObject({ valid: true, premium: true });
    expect(ctx.requests.at(-1)?.form?.['user[pass]']).toBe('123456789012345678901234');
    expect(ctx.requests[0].headers?.Cookie).toContain('user_lang=en');
  });

  it('matches every domain and no other site', () => {
    const re = plugin.matches[0];
    for (const url of ['https://turbobit.net/abc123.html', 'https://turb.to/abc123/a.rar.html', 'https://new.turbobit.net/abc123.html'])
      expect(re.test(url)).toBe(true);
    expect(re.test('https://turbobit.net/download/free/abc123')).toBe(true);
    expect(re.test('https://example.com/abc123.html')).toBe(false);
  });
});
