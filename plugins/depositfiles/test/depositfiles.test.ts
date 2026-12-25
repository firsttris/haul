import type { HttpRequest } from '@haul/plugin-sdk';
import { pickLang } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { downloadLink, fileInfo, fileUrl } from '../src/index';

const LINK = 'http://depositfiles.com/files/srob3x7w1';
const PAGE_URL = 'https://dfiles.com/en/files/srob3x7w1';
const FID = '7bee83fd7e822315c272e2b5e0a53f65';
const DIRECT = 'https://fileshare2100.dfiles.com/auth-17975121931ec3cc295ce91fcd87e2f3-203.0.113.7-63261557-199910571-guest/FS210-1/haul-probe.bin';
const GET_FILE = `https://dfiles.com/get_file.php?fid=${FID}`;

// `document.write('<div class="file_name">File name: <b title="haul-probe.bin">haul-probe.bin</b></div>');`
// as the site hides it from scrapers: every character as %uXXXX.
const escaped = (text: string) => [...text].map((c) => `%u${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, '0')}`).join('');
const FILE_PAGE = `<title>dfiles.com</title><div class="file_info"><div class="file">
<script type="text/javascript">eval( unescape('${escaped(`document.write('<div class="file_name">File name: <b title="haul-probe.bin">haul-probe.bin</b></div>');`)}') );</script>
<div class="file_size">File size: <b>1.00 MB</b></div></div></div>
<a class="df_button" id="free_btn">Regular download</a>`;
const OFFLINE_PAGE = `<div class="info">This file does not exist, the access to the following file is limited or it has been removed
due to infringement of copyright. <span class="html_download_api-not_exists"></span></div>`;
// Trimmed from the real answer to `gateway_result=1` (2026-12-17).
const GATEWAY = `<script>window.CLOUDFLARE_TURNSTILE_SITE_KEY = '0x4AAAAAABpm3gTLyzhq7c8b';</script>
<script>window.new_delay = 5;</script><td><span id="download_waiter_remain">5</span></td>
<script type="text/javascript">var fid = '${FID}', msg = 'Please wait...';</script>`;
const CAPTCHA_FORM = `<div id="recaptcha_container" style="display: none;"><form action="" onsubmit="return false;">
<div id="download_cloudflare_captcha"></div>
<input type="button" value="Continue" onclick="verify_human('${FID}', 'Please wait...'); return false;"></form></div>`;
const DOWNLOAD_FORM = `<form id="downloader_file_form" action="${DIRECT}" method="post" onsubmit="download_started();">
<a class="df_button df_button_lines form_submit">Download the file</a></form>`;

const gatewayPost = (req: HttpRequest) => {
  expect(req.form).toEqual({ gateway_result: '1' });
  return { body: GATEWAY };
};

function routes(extra: Record<string, unknown> = {}) {
  return {
    [`GET ${PAGE_URL}`]: { body: FILE_PAGE },
    [`POST ${PAGE_URL}`]: gatewayPost,
    [`GET ${GET_FILE}&abspeed=0`]: { body: CAPTCHA_FORM },
    [`GET ${GET_FILE}&g-recaptcha-response=null&cf-turnstile-response=CAPTCHA-TOKEN`]: { body: DOWNLOAD_FORM },
    ...extra,
  };
}

describe('depositfiles links', () => {
  it('matches every domain, with and without language prefix', () => {
    const m = (l: string) => plugin.matches.some((re) => re.test(l));
    expect(m(LINK)).toBe(true);
    expect(m('https://depositfiles.org/de/files/srob3x7w1')).toBe(true);
    expect(m('https://dfiles.eu/files/srob3x7w1')).toBe(true);
    expect(m('https://www.dfiles.com/ru/files/srob3x7w1/')).toBe(true);
    expect(m('https://example.com/files/srob3x7w1')).toBe(false);
    expect(m('https://dfiles.com/gold/payment.php')).toBe(false);
  });

  it('turns every link into the English file page', () => {
    expect(fileUrl(LINK)).toBe(PAGE_URL);
    expect(fileUrl('https://dfiles.eu/de/files/srob3x7w1?x=1')).toBe(PAGE_URL);
    expect(fileUrl('https://example.com/files/srob3x7w1')).toBeNull();
  });
});

describe('depositfiles page parsing', () => {
  it('reads name and size, also from a localised page', () => {
    expect(fileInfo(FILE_PAGE)).toEqual({ name: 'haul-probe.bin', size: 1024 * 1024 });
    expect(fileInfo(FILE_PAGE.replace('File size: <b>1.00 MB', 'Dimensione del file: <b>1,5 GB'))).toMatchObject({ size: Math.round(1.5 * 1024 ** 3) });
  });

  it('finds the download form action, entities decoded', () => {
    expect(downloadLink(DOWNLOAD_FORM)).toBe(DIRECT);
    expect(downloadLink(DOWNLOAD_FORM.replace('bin"', 'bin?a=1&amp;b=2"'))).toBe(`${DIRECT}?a=1&b=2`);
    expect(downloadLink(CAPTCHA_FORM)).toBeUndefined();
  });
});

describe('depositfiles check', () => {
  it('reads an online file', async () => {
    const ctx = fakeCtx({ [`GET ${PAGE_URL}`]: { body: FILE_PAGE } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'haul-probe.bin', size: 1048576 });
  });

  it('sees a missing file', async () => {
    const ctx = fakeCtx({ [`GET ${PAGE_URL}`]: { body: OFFLINE_PAGE } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: false });
  });
});

describe('depositfiles resolve', () => {
  it('runs the free flow: gateway, countdown, Turnstile, link', async () => {
    const ctx = fakeCtx(routes());
    const r = await plugin.resolve(LINK, ctx);
    expect(r).toEqual({ url: DIRECT, headers: { Referer: PAGE_URL }, name: 'haul-probe.bin', size: 1048576, maxConnections: 1 });
    expect(ctx.waits).toEqual([5]);
    expect(ctx.captchas).toEqual([{ kind: 'turnstile', siteKey: '0x4AAAAAABpm3gTLyzhq7c8b', pageUrl: PAGE_URL }]);
    const ajax = ctx.requests.filter((q) => q.url.includes('get_file.php'));
    expect(ajax).toHaveLength(2);
    for (const q of ajax) expect(q.headers).toMatchObject({ Referer: PAGE_URL, 'X-Requested-With': 'XMLHttpRequest' });
  });

  it('skips the captcha when the first answer already has the form', async () => {
    const ctx = fakeCtx(routes({ [`GET ${GET_FILE}&abspeed=0`]: { body: DOWNLOAD_FORM } }));
    expect((await plugin.resolve(LINK, ctx)).url).toBe(DIRECT);
    expect(ctx.captchas).toHaveLength(0);
  });

  it('falls back to a 60 second countdown when the page does not say', async () => {
    const ctx = fakeCtx(
      routes({ [`POST ${PAGE_URL}`]: { body: GATEWAY.replace(/window\.new_delay = 5;/, '').replace(/id="download_waiter_remain">5/, 'id="x">') } }),
    );
    await plugin.resolve(LINK, ctx);
    expect(ctx.waits).toEqual([60]);
  });

  it('says the file is gone', async () => {
    const ctx = fakeCtx({ [`GET ${PAGE_URL}`]: { body: OFFLINE_PAGE } });
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'offline' });
  });

  it('waits out the limit of free downloads for the whole hoster', async () => {
    const limit = `<span class="html_download_api-limit_interval">1800</span>`;
    const ctx = fakeCtx(routes({ [`POST ${PAGE_URL}`]: { body: limit } }));
    const err = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(err).toMatchObject({ haulKind: 'temporary', haulScope: 'hoster', haulWait: 1800 });
    expect(pickLang(err.message, 'en')).toContain('limit');
    expect(pickLang(err.message, 'de')).toContain('Limit');
  });

  it('waits when another download runs from the IP', async () => {
    const ctx = fakeCtx(routes({ [`GET ${GET_FILE}&abspeed=0`]: { body: '<span class="html_download_api-limit_parallel"></span>' } }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulScope: 'hoster', haulWait: 60 });
  });

  it('retries later when the captcha is not accepted', async () => {
    const ctx = fakeCtx(routes({ [`GET ${GET_FILE}&g-recaptcha-response=null&cf-turnstile-response=CAPTCHA-TOKEN`]: { body: CAPTCHA_FORM } }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: undefined });
  });

  it('fails on a page without a download id', async () => {
    const ctx = fakeCtx(routes({ [`POST ${PAGE_URL}`]: { body: '<html></html>' } }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'fatal' });
  });

  it('turns a server error into a retry', async () => {
    const ctx = fakeCtx(routes({ [`GET ${PAGE_URL}`]: { status: 503, body: '' } }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('takes a Cloudflare check instead of the page as temporary', async () => {
    const challenge = { status: 403, body: '<title>Just a moment...</title>', headers: { 'cf-mitigated': 'challenge' } };
    const ctx = fakeCtx(routes({ [`GET ${PAGE_URL}`]: challenge, [`POST ${PAGE_URL}`]: challenge }));
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(plugin.check!(LINK, fakeCtx({ [`GET ${PAGE_URL}`]: challenge }))).rejects.toMatchObject({ haulKind: 'temporary' });
  });
});

describe('depositfiles errors that do not mean the file', () => {
  const OUT = { status: 404, body: '<html><title>Technical Maintenance</title><h1>Technical Maintenance</h1></html>' };
  const CF = { status: 404, body: '<html><script src="/cdn-cgi/challenge-platform/x.js"></script><div id="cf-error-details">Error</div></html>' };
  it.each([OUT, CF])('an outage with 404 does not make the file offline (check)', async (a) => {
    const said = await Promise.resolve(plugin.check!(LINK, fakeCtx({ 'GET http': a }))).then(
      (r) => (r.online ? 'online' : 'offline'),
      (e) => e.haulKind,
    );
    expect(said).not.toBe('offline');
  });
  it('a 404 of the download step does not make a file offline whose page was just there', async () => {
    const ctx = fakeCtx(routes({ [`GET ${GET_FILE}&abspeed=0`]: { status: 404, body: '<h1>404 Not Found</h1>' } }) as never);
    const e = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(e.haulKind).not.toBe('offline');
  });
  // A wait uses up no attempt, and each of these tries asks somebody for a captcha.
  it.each([
    ['HTTP 503', { status: 503, body: '<h1>Error</h1>' }],
    ['HTTP 429', { status: 429, body: '<h1>Error</h1>' }],
    ['no link', { body: '<p>wrong</p>' }],
  ])('uses up an attempt when the solved captcha is answered with %s', async (_, answer) => {
    const solved = `GET ${GET_FILE}&g-recaptcha-response=null&cf-turnstile-response=CAPTCHA-TOKEN`;
    const ctx = fakeCtx(routes({ [solved]: answer }) as never);
    const e = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(ctx.captchas).toHaveLength(1);
    expect(e.haulKind).toBe('temporary');
    expect(e.haulWait).toBeUndefined();
  });
});

describe('depositfiles: a limit named in the body of an error status', () => {
  const LIMIT = '<span class="html_download_api-limit_interval">3600</span>';
  const SOLVED = `GET ${GET_FILE}&g-recaptcha-response=null&cf-turnstile-response=CAPTCHA-TOKEN`;
  const steps = [
    ['gateway', `POST ${PAGE_URL}`],
    ['before captcha', `GET ${GET_FILE}&abspeed=0`],
    ['solved', SOLVED],
  ];
  it.each(steps.flatMap(([n, r]) => [403, 429, 503].map((s) => [n, s, r] as const)))('%s HTTP %s keeps the wait the hoster names', async (_, status, r) => {
    const e = await plugin.resolve(LINK, fakeCtx(routes({ [r]: { status, body: LIMIT } }) as never)).catch((e) => e);
    expect({ wait: e.haulWait, scope: e.haulScope }).toEqual({ wait: 3600, scope: 'hoster' });
  });
});
