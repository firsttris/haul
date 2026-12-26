import { AccountError, TemporaryError } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const API = 'https://www.mega-debrid.eu/api.php';
const LOGIN = `GET ${API}?action=connectUser`;
const HOSTS = `GET ${API}?action=getHostersList`;
const GENERATE = `POST ${API}?action=getLink&token=`;
const ACCOUNT = { id: 1, user: 'user+name', secret: 'p&ss +word' };
const LINK = 'https://files.example.com/f/abc?x=1&y=2';
const DIRECT = 'https://s1.mega-debrid.eu/download/file/abc';
const EXPIRY = 4102444800;

const json = (fields: object) => ({ body: JSON.stringify({ response_code: 'ok', ...fields }) });
const login = (token: string) => json({ token, vip_end: String(EXPIRY) });

it('registers as an account-only multihoster with bilingual account labels', () => {
  expect(plugin).toMatchObject({
    name: 'Mega-Debrid',
    domains: ['mega-debrid.eu'],
    matches: [],
    accountRequired: true,
    multihoster: true,
    account: {
      userLabel: { de: expect.any(String), en: expect.any(String) },
      secretLabel: { de: expect.any(String), en: expect.any(String) },
      help: { de: expect.any(String), en: expect.any(String) },
    },
  });
});

describe('account checks', () => {
  it('uses encoded credentials, reports the expiry and lists domains of available hosters', async () => {
    const ctx = fakeCtx(
      {
        [LOGIN]: login('sample'),
        [HOSTS]: json({
          hosters: [
            { status: 'up', domains: ['files.example.com', 'mirror.example.com'] },
            { status: 'UP', domains: ['upper.example.com'] },
            { status: 'down', domains: ['down.example.com'] },
            { status: 'up' },
          ],
        }),
      },
      ACCOUNT,
    );

    await expect(plugin.checkAccount?.(ctx)).resolves.toEqual({
      valid: true,
      premium: true,
      validUntil: EXPIRY * 1000,
      hosts: ['files.example.com', 'mirror.example.com', 'upper.example.com'],
    });
    expect(ctx.requests).toMatchObject([
      { method: 'GET', followRedirects: false },
      { method: 'GET', url: `${API}?action=getHostersList` },
    ]);
    expect(Object.fromEntries(new URL(ctx.requests[0].url).searchParams)).toEqual({
      action: 'connectUser',
      login: ACCOUNT.user,
      password: ACCOUNT.secret,
    });
  });

  it.each([0, 946684800])('does not advertise hosts for a free or expired account (expiry %i)', async (vip_end) => {
    const ctx = fakeCtx({ [LOGIN]: json({ token: 'sample', vip_end }) }, ACCOUNT);

    await expect(plugin.checkAccount?.(ctx)).resolves.toMatchObject({ valid: true, premium: false, hosts: [] });
    expect(ctx.requests).toHaveLength(1);
  });

  it.each([json({ response_code: 'UNKNOWN_USER' }), { status: 401, body: 'Unauthorized' }])(
    'classifies rejected credentials as an account error',
    async (response) => {
      const ctx = fakeCtx({ [LOGIN]: response }, ACCOUNT);

      await expect(plugin.checkAccount?.(ctx)).rejects.toBeInstanceOf(AccountError);
    },
  );

  it.each([json({ response_code: 'UNALLOWED_IP' }), { status: 405, body: 'Method Not Allowed' }])('treats an IP block as temporary', async (response) => {
    const ctx = fakeCtx({ [LOGIN]: response }, ACCOUNT);

    await expect(plugin.checkAccount?.(ctx)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 60 });
  });
});

describe('link resolution', () => {
  it('reuses the account token and forwards the original link and its saved password', async () => {
    const ctx = fakeCtx(
      {
        [LOGIN]: login('sample+/='),
        [HOSTS]: json({ hosters: [] }),
        [GENERATE]: json({ debridLink: DIRECT }),
      },
      ACCOUNT,
    );
    ctx.savedPassword = 'file password';
    await plugin.checkAccount?.(ctx);

    await expect(plugin.resolve(LINK, ctx)).resolves.toEqual({ url: DIRECT });
    expect(ctx.requests).toHaveLength(3);
    expect(ctx.requests[2]).toMatchObject({
      method: 'POST',
      form: { link: LINK, password: 'file password' },
      followRedirects: false,
    });
    expect(new URL(ctx.requests[2].url).searchParams.get('token')).toBe('sample+/=');
  });

  it('strips the file key Haul adds to a MEGA folder link', async () => {
    const link = 'https://mega.nz/folder/F0lder12#folder-key/file/N0de0001';
    const ctx = fakeCtx({ [LOGIN]: login('sample'), [`${GENERATE}sample`]: json({ debridLink: DIRECT }) }, ACCOUNT);

    await expect(plugin.resolve(`${link}&k=file-key`, ctx)).resolves.toEqual({ url: DIRECT });
    expect(ctx.requests[1].form).toEqual({ link });
  });

  it('renews a rejected token and retries the same form once', async () => {
    const freshUrl = `${API}?action=getLink&token=fresh%2B%2F%3D`;
    const ctx = fakeCtx(
      { [LOGIN]: login('fresh+/='), [`${GENERATE}stale`]: json({ response_code: 'TOKEN_ERROR' }), [`POST ${freshUrl}`]: json({ debridLink: DIRECT }) },
      ACCOUNT,
    );
    ctx.jar.set('haul_token', 'stale');

    await expect(plugin.resolve(LINK, ctx)).resolves.toEqual({ url: DIRECT });
    expect(ctx.requests).toMatchObject([
      { method: 'POST', url: `${API}?action=getLink&token=stale`, form: { link: LINK } },
      { method: 'GET', url: expect.stringContaining('action=connectUser') },
      { method: 'POST', url: freshUrl, form: { link: LINK } },
    ]);
  });

  it('rejects resolve with an account error when the account is not premium', async () => {
    const ctx = fakeCtx({ [LOGIN]: json({ token: 'sample', vip_end: 0 }) }, ACCOUNT);

    await expect(plugin.resolve(LINK, ctx)).rejects.toBeInstanceOf(AccountError);
    expect(ctx.requests).toHaveLength(1);
  });

  it.each([json({ response_code: 'UNRESTRICTING_ERROR_1' }), json({}), json({ debridLink: 'javascript:alert(1)' })])(
    'reports a one-minute wait when no valid link is available',
    async (response) => {
      const ctx = fakeCtx({ [LOGIN]: login('sample'), [`${GENERATE}sample`]: response }, ACCOUNT);

      const result = plugin.resolve(LINK, ctx);
      await expect(result).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 60 });
      await expect(result).rejects.not.toHaveProperty('haulScope');
    },
  );

  it.each([json({ response_code: 'UNALLOWED_IP' }), { status: 405, body: 'Method Not Allowed' }])(
    'reports a one-minute wait when Mega-Debrid rejects the IP',
    async (response) => {
      const ctx = fakeCtx({ [LOGIN]: login('sample'), [`${GENERATE}sample`]: response }, ACCOUNT);

      await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({
        haulKind: 'temporary',
        haulWait: 60,
        message: expect.stringContaining("Approve Haul's public IP address"),
      });
    },
  );

  it('reports malformed API responses without exposing their content', async () => {
    const ctx = fakeCtx({ [LOGIN]: { body: 'Unexpected response with private account data' } }, ACCOUNT);

    const result = plugin.resolve(LINK, ctx);
    await expect(result).rejects.toBeInstanceOf(TemporaryError);
    await expect(result).rejects.not.toThrow('private account data');
  });

  it('wraps network errors in TemporaryError without leaking login credentials', async () => {
    const ctx = fakeCtx(
      {
        [LOGIN]: (req) => {
          throw new Error(`connect failed for ${req.url}`);
        },
      },
      ACCOUNT,
    );

    const result = plugin.resolve(LINK, ctx);
    await expect(result).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 60 });
    await expect(result).rejects.not.toThrow(encodeURIComponent(ACCOUNT.secret));
  });
});
