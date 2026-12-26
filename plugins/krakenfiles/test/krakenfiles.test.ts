import { type FakeRoute, fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ACCOUNT = { id: 1, user: 'user@example.com', secret: 'secret' };
const SITE = 'https://krakenfiles.com';
const LINK = `${SITE}/view/AbCdE12345/file.html`;
const CDN = 'https://s1.krakenfiles.com/force-download/token';
const json = (data: unknown): FakeRoute => ({ body: JSON.stringify(data) });
// The form of the file page, trimmed from a real one (2026-12-24).
const PAGE = `<form action="/download/AbCdE12345" method="POST" id="dl-form"><input type="hidden" name="token" value="TOKEN" />
<input type="hidden" name="userdata" value="" /><input type="hidden" name="fingerprint" value="" /><div class="cf-turnstile mt-2" data-sitekey="KEY"></div></form>`;
const ROUTES = {
  [`GET ${SITE}/json/AbCdE12345`]: json({ title: 'archive.zip', size: '1.5 MB', hash: 'AbCdE12345' }),
  [`GET ${LINK}`]: { body: PAGE },
  [`POST ${SITE}/download/AbCdE12345`]: json({ status: 'ok', url: CDN }),
};
const LOGIN = `<form id="login-form" action="/login" method="post"><input type="hidden" name="_csrf_token" value="CSRF"><div class="g-recaptcha" data-sitekey="KEY2"></div></form>`;
const HOME = '<a href="/logout">Logout</a> 9 days left';

describe('KrakenFiles', () => {
  it('matches file links', () => {
    expect(plugin.matches[0].test(LINK)).toBe(true);
    expect(plugin.matches[0].test(`${SITE}/view/AbCdE12345`)).toBe(true);
    expect(plugin.matches[0].test('https://example.com/view/AbCdE12345/file.html')).toBe(false);
  });

  it('checks with the JSON of the file', async () => {
    expect(await plugin.check!(LINK, fakeCtx(ROUTES))).toEqual({ online: true, name: 'archive.zip', size: 1.5 * 1024 ** 2 });
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${SITE}/json/`]: json([]) }))).toEqual({ online: false });
  });

  it('downloads with a captcha', async () => {
    const ctx = fakeCtx(ROUTES);
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: CDN, name: 'archive.zip', maxConnections: 1, ranges: false });
    expect(ctx.captchas).toEqual([{ kind: 'turnstile', siteKey: 'KEY', pageUrl: LINK }]);
    expect(ctx.requests.at(-1)?.form).toEqual({ token: 'TOKEN', userdata: '', fingerprint: '', 'cf-turnstile-response': 'CAPTCHA-TOKEN' });
  });

  it('says when the captcha was wrong', async () => {
    const ctx = fakeCtx({
      ...ROUTES,
      [`POST ${SITE}/download/`]: json({}),
      [`POST ${SITE}/download/AbCdE12345`]: json({ status: 'error', msg: 'captcha not valid' }),
    });
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('needs no captcha with premium', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/`]: { body: HOME }, ...ROUTES }, ACCOUNT);
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
    expect(ctx.captchas).toEqual([]);
  });

  it('keeps a free account off the guest path when free downloads are switched off', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/`]: { body: '<a href="/logout">Logout</a>' }, ...ROUTES }, ACCOUNT);
    ctx.freeFallback = false;
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'account' });
    expect(ctx.captchas).toEqual([]);
  });

  it('logs in with the captcha of the form', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/`]: { body: '' }, [`GET ${SITE}/login`]: { body: LOGIN }, [`POST ${SITE}/login`]: { body: HOME } }, ACCOUNT);
    const info = await plugin.checkAccount!(ctx);
    expect(info).toMatchObject({ valid: true, premium: true });
    expect(info.validUntil).toBeGreaterThan(Date.now() + 9 * 86400_000);
    expect(ctx.requests.at(-1)?.form).toMatchObject({
      _csrf_token: 'CSRF',
      email: 'user@example.com',
      valid_form_click: 'send',
      'g-recaptcha-response': 'CAPTCHA-TOKEN',
    });
  });

  it('refuses a wrong login with the words of the site', async () => {
    const wrong = { body: '<span class="text-danger"><em class="i"></em>Invalid credentials</span>' };
    const ctx = fakeCtx({ [`GET ${SITE}/`]: { body: '' }, [`GET ${SITE}/login`]: { body: LOGIN }, [`POST ${SITE}/login`]: wrong }, ACCOUNT);
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'account', message: expect.stringContaining('Invalid credentials') });
  });
});
