import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { API, supportedHosts } from '../src/index';

const ACCOUNT = { id: 1, user: '', secret: ' KEY/+1 ' };
const AUTH = 'agent=Haul&apikey=KEY%2F%2B1';
const LINK = 'https://rapidgator.net/file/abc/Film.mkv.html';
const ok = (data: unknown) => ({ body: JSON.stringify({ status: 'success', data }) });
const err = (code: string, message = 'Message from AllDebrid') => ({ body: JSON.stringify({ status: 'error', error: { code, message } }) });
const unlock = (answer: { status?: number; body: string }) => plugin.resolve(LINK, fakeCtx({ [`POST ${API}/link/unlock?${AUTH}`]: answer }, ACCOUNT));

describe('AllDebrid', () => {
  it('is a multihoster without links of its own', () => {
    expect(plugin.multihoster).toBe(true);
    expect(plugin.matches).toEqual([]);
  });

  it('unlocks a link with the API key and the saved password', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ link: LINK, password: 'geheim' });
          return ok({ link: 'https://xyz.debrid.it/dl/abc/Film.mkv', filename: 'Film.mkv', filesize: 7340032, max_chunks: 4 });
        },
      },
      ACCOUNT,
    );
    ctx.savedPassword = 'geheim';
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: 'https://xyz.debrid.it/dl/abc/Film.mkv',
      name: 'Film.mkv',
      size: 7340032,
      maxConnections: 4,
    });
    // Without a password none is sent; without max_chunks pyLoad's 16.
    const plain = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ link: LINK });
          return ok({ link: 'https://xyz.debrid.it/dl/abc/x', filename: '', filesize: 0 });
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, plain)).toEqual({ url: 'https://xyz.debrid.it/dl/abc/x', name: undefined, size: undefined, maxConnections: 16 });
  });

  it('does not take stream-only links', async () => {
    await expect(unlock(ok({ link: '', id: 'x', streams: [{ quality: 720 }] }))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 43200 });
  });

  it('reads premium, expiry and the hosters that are up', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/user?${AUTH}`]: ok({ user: { username: 'ich', isPremium: true, premiumUntil: 1893456000 } }),
        [`GET ${API}/hosts?${AUTH}`]: ok({
          hosts: {
            rapidgator: { name: 'rapidgator', type: 'premium', domains: ['rapidgator.net', 'rg.to'], status: true },
            down: { name: 'down', type: 'premium', domains: ['down.example'], status: false },
            free: { name: 'free', type: 'free', domains: ['free.example'] },
          },
          streams: { youtube: { domains: ['youtube.com'] } },
        }),
      },
      ACCOUNT,
    );
    expect(await plugin.checkAccount!(ctx)).toEqual({
      valid: true,
      premium: true,
      validUntil: 1893456000 * 1000,
      hosts: ['rapidgator.net', 'rg.to', 'free.example'],
    });
    expect(supportedHosts({})).toEqual([]);
  });

  it('maps the API errors with their message', async () => {
    await expect(unlock(err('AUTH_BAD_APIKEY'))).rejects.toMatchObject({ haulKind: 'account' });
    await expect(unlock(err('LINK_DOWN'))).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(unlock(err('LINK_HOST_LIMIT_REACHED'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
    await expect(unlock(err('SOMETHING_NEW', 'New problem'))).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 600,
      message: expect.stringContaining('New problem (SOMETHING_NEW)'),
    });
    await expect(unlock(err('constructor'))).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(unlock({ status: 502, body: '<html>Bad Gateway</html>' })).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(plugin.resolve(LINK, fakeCtx({}, null))).rejects.toMatchObject({ haulKind: 'account' });
  });
});
