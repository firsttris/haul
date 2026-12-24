import { type FakeRoute, fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const LINK = 'https://katfile.com/abcdefghijkl';
const CDN = 'https://s1.katfile.com/d/0123456789abcdef/archive.zip';
const FILE_PAGE = `<title>Download </title><p>(1.5 GB)</p>
<script>var FILE_ID = "abcdefghijkl"; var REFERER = ""; var USR_LOGIN = ""; var FNAME = "archive.zip";</script>`;
const DOWNLOAD2 = `<form name="F1" method="POST"><input type="hidden" name="op" value="download2"><input type="hidden" name="id" value="abcdefghijkl">
<input type="hidden" name="method_free" value="1"><div class="g-recaptcha" data-sitekey="KEY"></div></form><script>var estimated_time = 600;</script>`;

const page = (body: string): Record<string, FakeRoute> => ({ [`GET ${LINK}`]: { body } });

describe('Katfile', () => {
  it('matches every domain', () => {
    for (const tld of ['com', 'co', 'biz', 'space', 'ws', 'vip', 'online', 'cloud']) {
      expect(plugin.matches[0].test(`https://katfile.${tld}/abcdefghijkl/archive.zip.html`), tld).toBe(true);
    }
    expect(plugin.matches[0].test('https://example.com/abcdefghijkl')).toBe(false);
  });

  it('reads the name from the script', async () => {
    expect(await plugin.check!(LINK, fakeCtx(page(FILE_PAGE)))).toMatchObject({ online: true, name: 'archive.zip', size: 1.5 * 1024 ** 3 });
  });

  it('knows the picture of a removed file', async () => {
    expect(await plugin.check!(LINK, fakeCtx(page('<img src="../images/404-remove.png" alt="File has been removed">')))).toEqual({ online: false });
  });

  it('goes the free way: script variables, countdown in tenths, device id', async () => {
    const answers = [DOWNLOAD2, `<a href="${CDN}">download</a>`];
    const ctx = fakeCtx({ ...page(FILE_PAGE), [`POST ${LINK}`]: () => ({ body: answers.shift() }) });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip', maxConnections: 1 });
    const [first, second] = ctx.requests.filter((r) => r.method === 'POST').map((r) => r.form);
    expect(first).toEqual({ op: 'download1', usr_login: '', id: 'abcdefghijkl', fname: 'archive.zip', referer: '', method_free: '1' });
    expect(second?.device_id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
    expect(second?.['g-recaptcha-response']).toBe('CAPTCHA-TOKEN');
    expect(ctx.waits[0]).toBeGreaterThan(50);
    expect(ctx.waits[0]).toBeLessThanOrEqual(60);
  });

  it('gives up on files for premium users', async () => {
    const ctx = fakeCtx(page('<h3>This file is available for Premium</h3>'));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'fatal' });
  });

  it('reads expiry and traffic of the account', async () => {
    const account = `<a href="/?op=logout">Logout</a><TR><TD>Premium Package until <b>2099-12-30 12:00:00</b></TD></TR>
      <span>Traffic available today</span><small>50.0 / 200 GB today</small>`;
    const ctx = fakeCtx({ 'GET https://katfile.com/?op=my_account': { body: account } }, { id: 1, user: 'user', secret: 'secret' });
    expect(await plugin.checkAccount!(ctx)).toMatchObject({ premium: true, validUntil: Date.UTC(2099, 11, 30, 12), trafficLeft: 150 * 1024 ** 3 });
  });

  // JD findFormDownload2Premium (2022-01-07): a captcha in premium mode too.
  it('solves the captcha of the premium download', async () => {
    const premium = `<a href="/?op=logout">Logout</a><form name="F1" method="POST"><input type="hidden" name="op" value="download2">
      <input type="hidden" name="id" value="abcdefghijkl"><div class="g-recaptcha" data-sitekey="KEY"></div></form>`;
    const ctx = fakeCtx({ ...page(premium), [`POST ${LINK}`]: { body: `<a href="${CDN}">download</a>` } }, { id: 1, user: 'user', secret: 'secret' });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
    expect(ctx.requests.find((r) => r.method === 'POST')?.form?.['g-recaptcha-response']).toBe('CAPTCHA-TOKEN');
  });
});
