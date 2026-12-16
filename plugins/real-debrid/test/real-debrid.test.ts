import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { API, supportedHosts } from '../src/index';

const ACCOUNT = { id: 1, user: '', secret: ' TOKEN ' };
const LINK = 'https://rapidgator.net/file/abc/Film.mkv.html';
const json = (body: unknown, status = 200) => ({ status, body: JSON.stringify(body) });
const err = (error: string, error_code: number, status = 503) => json({ error, error_code }, status);
const unrestrict = (answer: { status?: number; body: string }) => plugin.resolve(LINK, fakeCtx({ [`POST ${API}/unrestrict/link`]: answer }, ACCOUNT));

describe('Real-Debrid', () => {
  it('is a multihoster without links of its own', () => {
    expect(plugin.multihoster).toBe(true);
    expect(plugin.matches).toEqual([]);
  });

  it('unrestricts a link with the token and the saved password', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/unrestrict/link`]: (req: HttpRequest) => {
          expect(req.headers?.Authorization).toBe('Bearer TOKEN');
          expect(req.form).toEqual({ link: LINK, password: 'geheim' });
          return json({ download: 'https://abc.download.real-debrid.com/d/XYZ/Film.mkv', filename: 'Film.mkv', filesize: 7340032 });
        },
      },
      ACCOUNT,
    );
    ctx.savedPassword = 'geheim';
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: 'https://abc.download.real-debrid.com/d/XYZ/Film.mkv',
      name: 'Film.mkv',
      size: 7340032,
      maxConnections: 3,
    });
  });

  it('reads premium time and the supported hosters', async () => {
    const before = Date.now();
    const ctx = fakeCtx(
      {
        [`GET ${API}/user`]: json({ username: 'ich', premium: 3600, type: 'premium' }),
        [`GET ${API}/hosts/status`]: json({
          'rapidgator.net': { id: 'rg', supported: 1, status: 'up' },
          '1fichier.com': { id: '1f', supported: 1, status: 'up' },
          'old.example': { id: 'old', supported: 0, status: 'down' },
        }),
      },
      ACCOUNT,
    );
    const info = await plugin.checkAccount!(ctx);
    expect(info).toMatchObject({ valid: true, premium: true, hosts: ['rapidgator.net', '1fichier.com'] });
    expect(info.validUntil! - before).toBeGreaterThanOrEqual(3600 * 1000);
    expect(supportedHosts({})).toEqual([]);
  });

  it('maps the API errors', async () => {
    await expect(unrestrict(err('bad_token', 8, 401))).rejects.toMatchObject({ haulKind: 'account' });
    await expect(unrestrict(err('unavailable_file', 24))).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(unrestrict(err('hoster_limit_reached', 18))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
    await expect(unrestrict(err('something_new', 99))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 600 });
    // A code that is the name of an object property is still an unknown code.
    await expect(unrestrict(json({ error: 'odd', error_code: 'constructor' }, 400))).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(unrestrict({ status: 502, body: '<html>Bad Gateway</html>' })).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(plugin.resolve(LINK, fakeCtx({}, null))).rejects.toMatchObject({ haulKind: 'account' });
  });
});
