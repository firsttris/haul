import { type FakeRoute, fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user@example.com', secret: 'secret' };
const API = 'https://app.hitfile.net/api';
const LINK = 'https://hitfile.net/aBc12De';
const MIRROR = 'https://hitfile.net/download/redirect/token/aBc12De';
const FINAL = 'https://s1.example/archive.zip?md5=d41d8cd98f00b204e9800998ecf8427e';
const json = (data: unknown, status = 200): FakeRoute => ({ status, body: JSON.stringify(data) });
const INFO = json({ file: { name: 'archive.zip', size: 1048576 }, downloadUrls: [MIRROR] });

describe('Hitfile', () => {
  it('matches every domain and link form', () => {
    const matches = (url: string) => plugin.matches[0].test(url);
    for (const domain of ['hitfile.net', 'hil.to', 'hif.to', 'htfl.net', 'hitf.to', 'hitf.cc']) expect(matches(`https://${domain}/aBc12De`), domain).toBe(true);
    for (const path of ['aBc12De/archive.zip.html', 'aBc12De.html', 'download/free/aBc12De']) expect(matches(`https://hitfile.net/${path}`), path).toBe(true);
    expect(matches('https://example.com/aBc12De')).toBe(false);
    expect(matches('https://turbobit.net/aBc12De.html')).toBe(false);
  });

  it.each([LINK, 'https://hil.to/aBc12De', 'https://hitfile.net/aBc12De/archive.zip.html', 'https://hitfile.net/download/free/aBc12De'])(
    'keeps the case of the id in %s',
    async (link) => {
      const ctx = fakeCtx({ [`POST ${API}/download/info`]: INFO });
      expect(await plugin.check!(link, ctx)).toEqual({ online: true, name: 'archive.zip', size: 1048576 });
      expect(ctx.requests[0].json).toMatchObject({ fileId: 'aBc12De' });
    },
  );

  it('takes no page of the site for a file', async () => {
    await expect(plugin.check!('https://hitfile.net/premium', fakeCtx({}))).rejects.toMatchObject({ haulKind: 'fatal' });
  });

  it('knows offline files', async () => {
    const ctx = fakeCtx({ [`POST ${API}/download/info`]: json({ error_name: 'file_is_not_available_for_download', data: [] }, 400) });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: false });
  });

  it('downloads with Turbo access', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/user/info`]: json({ premium: { status: 'active', expiredAt: '2099-12-30 12:00:00' } }),
        [`POST ${API}/download/info`]: INFO,
        [`GET ${MIRROR}`]: { status: 302, headers: { location: FINAL } },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: FINAL, hash: { type: 'md5' } });
  });
});
