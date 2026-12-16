import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { API } from '../src/index';

const ACCOUNT = { id: 1, user: 'ich', secret: ' KEY123 ' };
const LINK = 'https://rapidgator.net/file/abc/Film.mkv.html';
const ok = (value: unknown) => ({ body: JSON.stringify({ success: true, value }) });
const err = (error: string, status = 400) => ({ status, body: JSON.stringify({ success: false, error }) });

describe('Debrid-Link', () => {
  it('is a multihoster without links of its own', () => {
    expect(plugin.multihoster).toBe(true);
    expect(plugin.matches).toEqual([]);
  });

  it('turns a link into the download URL with the API key', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/downloader/add`]: (req: HttpRequest) => {
          expect(req.headers?.Authorization).toBe('Bearer KEY123');
          expect(req.form).toEqual({ url: LINK });
          return ok({ downloadUrl: 'https://dl3.debrid.link/dl/xyz/Film.mkv', name: 'Film.mkv', size: 734003200, chunk: 4 });
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: 'https://dl3.debrid.link/dl/xyz/Film.mkv',
      name: 'Film.mkv',
      size: 734003200,
      maxConnections: 4,
    });
  });

  it('reads premium, expiry and the hosters', async () => {
    const before = Date.now();
    const ctx = fakeCtx(
      {
        [`GET ${API}/account/infos`]: ok({ pseudo: 'ich', premiumLeft: 86400 }),
        [`GET ${API}/downloader/hostnames`]: ok(['rapidgator.net', '1fichier.com', 42]),
      },
      ACCOUNT,
    );
    const info = await plugin.checkAccount!(ctx);
    expect(info).toMatchObject({ valid: true, premium: true, hosts: ['rapidgator.net', '1fichier.com'] });
    expect(info.validUntil! - before).toBeGreaterThanOrEqual(86400 * 1000);
    const free = fakeCtx({ [`GET ${API}/account/infos`]: ok({ premiumLeft: 0 }), [`GET ${API}/downloader/hostnames`]: ok([]) }, ACCOUNT);
    expect(await plugin.checkAccount!(free)).toMatchObject({ valid: true, premium: false, validUntil: undefined });
  });

  it('maps the API errors', async () => {
    const add = (answer: { status?: number; body: string }) => plugin.resolve(LINK, fakeCtx({ [`POST ${API}/downloader/add`]: answer }, ACCOUNT));
    await expect(add(err('badToken', 401))).rejects.toMatchObject({ haulKind: 'account' });
    await expect(add(err('fileNotFound'))).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(add(err('maxLinkHost'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
    await expect(add(err('disabledHost'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
    await expect(add(err('constructor'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 600 });
    await expect(add(err('somethingNew'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 600 });
    await expect(add({ status: 502, body: '<html>Bad Gateway</html>' })).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(plugin.checkAccount!(fakeCtx({ [`GET ${API}/account/infos`]: err('badToken', 401) }, ACCOUNT))).rejects.toMatchObject({
      haulKind: 'account',
    });
    await expect(plugin.resolve(LINK, fakeCtx({}, null))).rejects.toMatchObject({ haulKind: 'account' });
  });
});
