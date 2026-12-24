import { type FakeRoute, fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user', secret: 'secret' };
const SITE = 'https://ironfiles.net';
const LINK = `${SITE}/file/download/id/123/key/a-b_c`;
const START = `${SITE}/download/file/id/123/key/a-b_c`;
const CDN = 'https://s1.example/archive.zip';
const json = (data: unknown): FakeRoute => ({ body: JSON.stringify(data) });
const INFO = { [`GET ${SITE}/api/fileInfo/file/123/key/a-b_c`]: json({ result: true, filename: 'archive.zip', size: 1024 }) };
const LOGGED_OUT = json({ error: true, message: 'Please login' });
const PREMIUM = json({ premium: true, expires: '2099-12-30T12:00:00Z' });

describe('IronFiles', () => {
  it('matches file links', () => {
    expect(plugin.matches[0].test(LINK)).toBe(true);
    expect(plugin.matches[0].test(`${SITE}/file/download/id/123`)).toBe(true);
    expect(plugin.matches[0].test('https://example.com/file/download/id/123')).toBe(false);
  });

  it('checks without the account', async () => {
    expect(await plugin.check!(LINK, fakeCtx(INFO))).toEqual({ online: true, name: 'archive.zip', size: 1048576 });
    const gone = { [`GET ${SITE}/api/fileInfo`]: json({ result: false, message: 'File not available' }) };
    expect(await plugin.check!(LINK, fakeCtx(gone))).toEqual({ online: false });
  });

  it('logs in when the session is gone, then downloads', async () => {
    const states = [LOGGED_OUT, PREMIUM];
    const ctx = fakeCtx(
      {
        ...INFO,
        [`GET ${SITE}/api/accountStatus`]: () => states.shift()!,
        [`POST ${SITE}/api/auth`]: json({ result: true }),
        [`GET ${START}`]: { status: 302, headers: { location: CDN } },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: CDN, name: 'archive.zip', maxConnections: 1 });
    expect(ctx.requests.find((r) => r.method === 'POST')?.form).toEqual({ login: 'user', password: 'secret' });
  });

  it('reads the account', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/api/accountStatus`]: PREMIUM }, ACCOUNT);
    expect(await plugin.checkAccount!(ctx)).toEqual({ valid: true, premium: true, validUntil: Date.UTC(2099, 11, 30, 12) });
  });

  it('refuses a wrong login and an account without premium', async () => {
    const wrong = { [`GET ${SITE}/api/accountStatus`]: LOGGED_OUT, [`POST ${SITE}/api/auth`]: json({ result: false, message: 'Wrong password' }) };
    await expect(plugin.checkAccount!(fakeCtx(wrong, ACCOUNT))).rejects.toMatchObject({ haulKind: 'account' });
    const free = { ...INFO, [`GET ${SITE}/api/accountStatus`]: json({ premium: false }) };
    await expect(plugin.resolve(LINK, fakeCtx(free, ACCOUNT))).rejects.toMatchObject({ haulKind: 'account' });
  });

  it('takes a page instead of the file as temporary', async () => {
    const ctx = fakeCtx({ ...INFO, [`GET ${SITE}/api/accountStatus`]: PREMIUM, [`GET ${START}`]: { body: '<html></html>' } }, ACCOUNT);
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('does not take an account as checked when the login left no session', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/api/accountStatus`]: LOGGED_OUT, [`POST ${SITE}/api/auth`]: json({ result: true }) }, ACCOUNT);
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });
});
