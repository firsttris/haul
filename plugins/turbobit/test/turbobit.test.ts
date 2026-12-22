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
