import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const LINK = 'https://frdl.my/abcdefghijkl';
const CDN = 'https://s1.frdl.my/d/0123456789abcdef/archive.zip';
// The file page, trimmed from a real one (2026-12-24).
// The commented-out script with its odd end is the site's.
const PAGE = `<!--<script src="/js/countdown.js"></script-->
<div class="maxtxt">archive.zip</div><span class="badge bg-warning text-dark">124.8 MB</span>
<form name="F1" method="POST" action=""><input type="hidden" name="op" value="download2"><input type="hidden" name="id" value="abcdefghijkl"></form>
<form name="FREE1" method="POST" action=""><input type="hidden" name="op" value="download2"><input type="hidden" name="id" value="abcdefghijkl">
<input type="hidden" name="download_free" value=""><input type="hidden" name="adblock_detected">
<div class="h-captcha" data-sitekey="KEY"></div></form>
<script>var sec = 60;//(60);</script>`;

describe('FreeDlink', () => {
  it('matches every domain', () => {
    for (const domain of ['freedl.ink', 'frdl.my', 'frdl.io', 'frdl.is', 'frdl.to', 'frdl.hk']) {
      expect(plugin.matches[0].test(`https://${domain}/abcdefghijkl`), domain).toBe(true);
    }
    expect(plugin.matches[0].test('https://example.com/abcdefghijkl')).toBe(false);
  });

  it('reads name and size, and a 404 as offline', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: PAGE } });
    expect(await plugin.check!('https://freedl.ink/abcdefghijkl', ctx)).toMatchObject({
      online: true,
      name: 'archive.zip',
      size: Math.round(124.8 * 1024 ** 2),
    });
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${LINK}`]: { status: 404, body: 'File Not Found' } }))).toEqual({ online: false });
  });

  it('sends the free form, not the premium one', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: PAGE }, [`POST ${LINK}`]: { body: `<a href="${CDN}">download</a>` } });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip' });
    expect(ctx.captchas).toEqual([{ kind: 'hcaptcha', siteKey: 'KEY', pageUrl: LINK }]);
    expect(ctx.requests.at(-1)?.form).toMatchObject({ op: 'download2', download_free: '1', adblock_detected: '0', 'h-captcha-response': 'CAPTCHA-TOKEN' });
    expect(ctx.waits[0]).toBeGreaterThan(50);
  });
});
