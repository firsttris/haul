import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user@example.com', secret: 'pä:ss' };
const ID = 'abcdef0123456789';
const LINK = `https://filer.net/get/${ID}`;
const API = 'https://filer.net/api';
const CDN = 'https://s1.filer.net/dl/archive.zip';
const answer = (code: number | string, status: string, data: unknown = {}) => ({ body: JSON.stringify({ code, status, data }) });
const FILE = answer(200, 'success', { file_name: 'archive.zip', file_size: 1048576, md5: 'd41d8cd98f00b204e9800998ecf8427e' });
const dl = (route: ReturnType<typeof answer>) => plugin.resolve(LINK, fakeCtx({ [`GET ${API}/dl/${ID}.json`]: route }, ACCOUNT));

describe('filer.net links', () => {
  it('matches file links of the old and new form, no other site', () => {
    const re = plugin.matches[0];
    expect(re.test(LINK)).toBe(true);
    expect(re.test(`https://www.filer.net/dl/${ID}`)).toBe(true);
    expect(re.test(`http://filer.net/app.php/get/${ID}`)).toBe(true);
    expect(re.test(`https://example.com/get/${ID}`)).toBe(false);
    expect(re.test('https://filer.net/folder/abc')).toBe(false);
  });

  it('checks a file without the account', async () => {
    const ctx = fakeCtx({ [`GET ${API}/status/${ID}.json`]: FILE }, ACCOUNT);
    expect(await plugin.check!(LINK, ctx)).toEqual({
      online: true,
      name: 'archive.zip',
      size: 1048576,
      hash: { type: 'md5', value: 'd41d8cd98f00b204e9800998ecf8427e' },
    });
    expect(ctx.requests[0].headers?.Authorization).toBeUndefined();
  });

  it('checks many files with one request', async () => {
    const data = { [ID]: { file_hash: ID, file_name: 'archive.zip', file_size: 1048576 } };
    const ctx = fakeCtx({ [`POST ${API}/multi_status.json`]: answer(200, 'success', data) }, ACCOUNT);
    expect(await plugin.checkMany!([LINK, 'https://filer.net/get/fedcba9876543210'], ctx)).toEqual([
      { online: true, name: 'archive.zip', size: 1048576 },
      { online: false },
    ]);
    expect(ctx.requests).toHaveLength(1);
    expect(ctx.requests[0]).toMatchObject({ json: { hashes: [ID, 'fedcba9876543210'] } });
  });

  // JD: multi_status refuses a list with one entry.
  it('asks for the file itself when all links are the same one', async () => {
    const ctx = fakeCtx({ [`GET ${API}/status/${ID}.json`]: FILE });
    const same = await plugin.checkMany!([LINK, `https://filer.net/dl/${ID}`], ctx);
    expect(same).toMatchObject([{ name: 'archive.zip' }, { name: 'archive.zip' }]);
  });

  it('knows offline files, whether the code is a number or a string', async () => {
    const check = (code: number | string) => plugin.check!(LINK, fakeCtx({ [`GET ${API}/status/${ID}.json`]: answer(code, 'file not found', []) }));
    expect(await check(505)).toEqual({ online: false });
    expect(await check('505')).toEqual({ online: false });
    await expect(dl(answer('505', 'file not found', []))).rejects.toMatchObject({ haulKind: 'offline' });
  });
});

describe('filer.net premium', () => {
  it('takes the direct link from the redirect, with one connection', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/dl/${ID}.json`]: (req: HttpRequest) => {
          expect(req.followRedirects).toBe(false);
          expect(req.headers?.Authorization).toBe(`Basic ${Buffer.from('user@example.com:pä:ss').toString('base64')}`);
          return { status: 302, headers: { location: CDN }, body: FILE.body };
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip', maxConnections: 1 });
  });

  it('asks for the password of a protected file', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/dl/${ID}.json`]: answer(403, 'password required'),
        [`GET ${API}/dl/${ID}.json?password=right%20one`]: { status: 302, headers: { location: CDN } },
      },
      ACCOUNT,
    );
    ctx.passwordAnswers.push('wrong', 'right one');
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
  });

  it('tells limits and faults of the service from a rejected account', async () => {
    await expect(dl(answer(504, 'traffic limit reached'))).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 300,
      message: expect.stringMatching(/traffic/i),
    });
    await expect(dl(answer(403, 'download not allowed'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 900 });
    await expect(dl(answer(503, 'no download server available'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 900 });
    await expect(dl(answer(503, 'premium required'))).rejects.toMatchObject({ haulKind: 'account' });
    await expect(dl(answer(403, 'account suspended'))).rejects.toMatchObject({ haulKind: 'account' });
    await expect(dl(answer(401, 'authentication failed'))).rejects.toMatchObject({ haulKind: 'account' });
  });

  it('keeps the account when the access is denied, maybe only for the IP (JD access_denied)', async () => {
    const ctx = fakeCtx({ [`GET ${API}/profile.json`]: answer(403, 'access denied') }, ACCOUNT);
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
  });

  it('reads a status written with underscores too, like account_breach_locked (JD ApiError.matches)', async () => {
    await expect(dl(answer(403, 'download_not_allowed'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 900 });
  });

  it('reads premium, expiry and traffic; negative traffic is none left', async () => {
    const info = (data: unknown) => plugin.checkAccount!(fakeCtx({ [`GET ${API}/profile.json`]: answer(200, 'success', data) }, ACCOUNT));
    expect(await info({ premium: true, until: 4102444800, traffic_left: 5000 })).toMatchObject({
      valid: true,
      premium: true,
      validUntil: 4102444800000,
      trafficLeft: 5000,
    });
    expect(await info({ premium: true, until: 4102444800, traffic_left: -5000 })).toMatchObject({ trafficLeft: 0 });
    expect(await info({ premium: false, until: false, traffic_left: 0 })).toMatchObject({ valid: true, premium: false, validUntil: undefined });
  });
});
