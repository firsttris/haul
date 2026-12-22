import type { HttpRequest } from '@haul/plugin-sdk';
import { pickLang } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'me', secret: 'pa ss&word' };
const API = 'https://linksnappy.com/api';
const LINK = 'https://rapidgator.net/file/abc/Film.mkv.html';
const CDN = 'https://dl.linksnappy.com/xyz/Film.mkv';
const json = (data: unknown) => ({ body: JSON.stringify(data) });
const USER = json({ status: 'OK', error: false, return: { expire: 4102444800, trafficleft: 'unlimited' } });
const host = (more: object = {}) => ({ Status: '1', canDownload: 1, Quota: 'unlimited', Usage: 0, connlimit: 6, ...more });
const HOSTS = json({ status: 'OK', error: false, return: { 'rapidgator.net': host() } });
const routes = (link: object) => ({
  [`GET ${API}/USERDETAILS`]: USER,
  [`GET ${API}/FILEHOSTS`]: HOSTS,
  [`GET ${API}/linkgen?genLinks=`]: json({ links: [link] }),
});
const resolve = (link: object) => plugin.resolve(LINK, fakeCtx(routes(link), ACCOUNT));

describe('LinkSnappy downloads', () => {
  it('is a multihoster without links of its own', () => {
    expect(plugin.multihoster).toBe(true);
    expect(plugin.matches).toEqual([]);
  });

  it('turns a link into a direct one, with the connections the hoster allows', async () => {
    const ctx = fakeCtx(routes({ status: 'OK', error: false, generated: CDN }), ACCOUNT);
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: CDN, maxConnections: 6 });
    const sent = ctx.requests.find((r) => r.url.includes('/linkgen'))!.url.split('genLinks=')[1];
    expect(JSON.parse(decodeURIComponent(sent))).toEqual({ link: LINK, type: '' });
  });

  it('takes a plain http link too', async () => {
    const url = 'http://dl.linksnappy.com/xyz/Film.mkv';
    expect(await resolve({ status: 'OK', error: false, generated: url })).toMatchObject({ url });
  });

  it('waits while LinkSnappy fetches the file first', async () => {
    const progress = [20, 100];
    const ctx = fakeCtx(
      {
        ...routes({ status: 'OK', error: false, generated: CDN, cacheDL: 1, hash: 'h1' }),
        [`GET ${API}/CACHEDLSTATUS?id=h1`]: () => json({ status: 'OK', error: false, return: { percent: progress.shift() } }),
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
    expect(ctx.waits).toEqual([10]);
  });

  it('tries again later when fetching takes too long', async () => {
    const ctx = fakeCtx(
      {
        ...routes({ status: 'OK', error: false, generated: CDN, cacheDL: 1, hash: 'h1' }),
        [`GET ${API}/CACHEDLSTATUS?id=h1`]: json({ status: 'OK', error: false, return: { percent: 1 } }),
      },
      ACCOUNT,
    );
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 300 });
  });

  it('asks for the password of a protected file', async () => {
    const ctx = fakeCtx(
      {
        ...routes({}),
        [`GET ${API}/linkgen?genLinks=`]: (req: HttpRequest) =>
          json({
            links: [req.url.includes('secret') ? { status: 'OK', error: false, generated: CDN } : { status: 'ERROR', error: 'This file requires password' }],
          }),
      },
      ACCOUNT,
    );
    ctx.passwordAnswers.push('secret');
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
  });

  it('says in both languages that no link came', async () => {
    const error = (await resolve({ status: 'OK', error: false }).catch((e: Error) => e)) as Error;
    expect(error).toMatchObject({ haulKind: 'temporary', haulWait: 300 });
    expect(pickLang(error.message, 'de')).not.toBe(pickLang(error.message, 'en'));
  });

  it('reports what LinkSnappy says about a link', async () => {
    const fail = (error: string) => resolve({ status: 'ERROR', error });
    await expect(fail('File not found')).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(fail('Your Account has Expired')).rejects.toMatchObject({ haulKind: 'account' });
    await expect(fail('No server available for this filehost')).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 300,
      message: expect.stringContaining('No server available'),
    });
  });
});

describe('LinkSnappy account', () => {
  it('logs in when the session is gone', async () => {
    const answers = [json({ status: 'ERROR', error: 'Not logged in' }), USER];
    const ctx = fakeCtx(
      {
        [`GET ${API}/USERDETAILS`]: () => answers.shift()!,
        [`GET ${API}/AUTHENTICATE?username=me&password=pa%20ss%26word`]: json({ status: 'OK', error: false }),
        [`GET ${API}/FILEHOSTS`]: HOSTS,
      },
      ACCOUNT,
    );
    expect(await plugin.checkAccount!(ctx)).toMatchObject({ valid: true, premium: true, validUntil: 4102444800000, hosts: ['rapidgator.net'] });
  });

  it('reports a rejected login', async () => {
    const ctx = fakeCtx({ [`GET ${API}/`]: json({ status: 'ERROR', error: 'Incorrect Username or Password' }) }, ACCOUNT);
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'account', message: expect.stringContaining('Incorrect Username') });
  });

  it('takes only a wrong user name or password as a rejected account (JD handleErrors)', async () => {
    const login = (error: string) => plugin.checkAccount!(fakeCtx({ [`GET ${API}/`]: json({ status: 'ERROR', error }) }, ACCOUNT));
    for (const error of ['Two-Factor Verification Required', 'Service is under maintenance']) {
      await expect(login(error)).rejects.toMatchObject({ haulKind: 'temporary', message: expect.stringContaining(error) });
    }
  });

  it('lists the hosters that work and have quota left', async () => {
    const list = {
      'a.com': host(),
      'b.com': host({ Quota: null }),
      'c.com': host({ Quota: 10, Usage: 5 }),
      'down.com': host({ Status: '0' }),
      'elite.com': host({ canDownload: 0 }),
      'used.com': host({ Quota: 10, Usage: 10 }),
    };
    const ctx = fakeCtx({ [`GET ${API}/USERDETAILS`]: USER, [`GET ${API}/FILEHOSTS`]: json({ status: 'OK', return: list }) }, ACCOUNT);
    expect((await plugin.checkAccount!(ctx)).hosts).toEqual(['a.com', 'b.com', 'c.com']);
  });

  it('shows an expired account as free, a lifetime one as premium', async () => {
    const check = (expire: string) =>
      plugin.checkAccount!(fakeCtx({ [`GET ${API}/USERDETAILS`]: json({ status: 'OK', return: { expire } }), [`GET ${API}/FILEHOSTS`]: HOSTS }, ACCOUNT));
    expect(await check('expired')).toMatchObject({ valid: true, premium: false, hosts: [] });
    expect(await check('lifetime')).toMatchObject({ valid: true, premium: true, validUntil: undefined });
  });
});
