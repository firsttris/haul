import type { HttpRequest } from '@haul/plugin-sdk';
import { pickLang } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { afterEach, describe, expect, it, vi } from 'vitest';
import plugin from '../src/index';

afterEach(() => {
  vi.restoreAllMocks();
});

const LINK = 'https://filejoker.net/abcdefghijkl';
const CDN = 'https://s12.filejoker.net/d/0123456789abcdef/haul-probe.bin';

// The file page, trimmed from the real one (2026-12-17).
const FILE_PAGE = `<div class="name-size col-12">
    <p class="file-name text-truncate font-weight-bold">haul-probe.bin</p>
    <p class="mb-1 file-size">1024.0 Kb</p>
  </div>
  <form action="https://filejoker.net/abcdefghijkl" method="post" name="F22">
    <input type="hidden" name="op" value="download1">
    <input type="hidden" name="id" value="abcdefghijkl">
    <input type="hidden" name="fname" value="haul-probe.bin">
    <input type="hidden" name="referer" value="">
    <input type="hidden" name="method_free" value="1">
    <button class="btn btn-light" id="regular-download">Slow Download</button>
  </form>`;

// download1's answer: the form with the xcaptcha, a 120 s countdown and the page's own script.
const DOWNLOAD2_PAGE = `<form action="https://filejoker.net/abcdefghijkl" method="post" name="F1">
    <input type="hidden" name="op" value="download2">
    <input type="hidden" name="id" value="abcdefghijkl">
    <input type="hidden" name="rand" value="nxv45nrg">
    <input type="hidden" name="referer" value="">
    <input type="hidden" name="method_free" value="1">
    <input type="hidden" name="method_premium" value="">
    <div class="row" id="captcha1">
      <script src="https://filejoker.net/xcaptcha/api.js" async defer></script><div class="g-recaptcha" data-callback="imNotARobot" data-sitekey="d1d53ad768bbEskdfm32Mal"></div>
    </div>
    <div id="download_btn"><input type="hidden" name="down_direct" value="1"><button>Get Download Link</button></div>
    <p class="font-weight-bold">Please Wait <span id="count" class="alert-success">120</span> seconds</p>
  </form>
  <script>
    function imNotARobot() {
      $.post( "/ddl", { op:"captcha1", "file_id": "123456789", rand: "nxv45nrg", "lang_id": $("textarea[name='g-recaptcha-response']").val()+'1111' } );
    }
  </script>`;

const picture = (i: number) => `{\n    url: "/xcaptcha/i/0d8040aed39c/pic${i}.png",\n        val: "val${i}"\n},\n`;
const API_JS = `var pics = [\n${Array.from({ length: 12 }, (_, i) => picture(i + 1)).join('\n')}]\nvar per_row = parseInt("4");
var example_pic = $('<img>', {
        src: "/xcaptcha/i/0d8040aed39c/example.png",
        class: 'captcha-item',
    });
$('<textarea>', {
            name: 'g-recaptcha-response',
            text: 'd7494dc5fb7d_' + answer.join('-'),
        });`;

interface Opts {
  captcha?: string;
  download2?: string;
  api?: string;
  final?: string;
}

function ctxFor({ captcha = 'OK', download2 = DOWNLOAD2_PAGE, api = API_JS, final = `<a href="${CDN}">download</a>` }: Opts = {}) {
  const posts: HttpRequest[] = [];
  const ctx = fakeCtx({
    'GET https://filejoker.net/abcdefghijkl': { body: FILE_PAGE },
    'GET https://filejoker.net/xcaptcha/api.js': { body: api },
    'POST https://filejoker.net/ddl': (req) => {
      posts.push(req);
      return { body: captcha };
    },
    'POST https://filejoker.net/abcdefghijkl': (req) => {
      posts.push(req);
      return { body: req.form?.op === 'download1' ? download2 : final };
    },
  });
  return { ctx, posts };
}

describe('filejoker', () => {
  it('matches its domain and nothing else', () => {
    const re = plugin.matches[0];
    expect(re.test(LINK)).toBe(true);
    expect(re.test('https://www.filejoker.net/abcdefghijkl/haul-probe.bin')).toBe(true);
    expect(re.test('https://example.com/abcdefghijkl')).toBe(false);
  });

  it('checks a file page: name from the form, size from the page', async () => {
    const { ctx } = ctxFor();
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'haul-probe.bin', size: 1024 * 1024 });
  });

  it('keeps the whole name where the page shortens it', async () => {
    const page = FILE_PAGE.replace('>haul-probe.bin</p>', '>haul-pro&#8230;</p>').replace('value="haul-probe.bin"', 'value="haul-probe-with-a-long-name.bin"');
    const ctx = fakeCtx({ 'GET https://filejoker.net/abcdefghijkl': { body: page } });
    expect((await plugin.check!(LINK, ctx)).name).toBe('haul-probe-with-a-long-name.bin');
  });

  it('detects an offline file', async () => {
    const ctx = fakeCtx({ 'GET https://filejoker.net/abcdefghijkl': { body: '<h2>File Not Found</h2>' } });
    expect((await plugin.check!(LINK, ctx)).online).toBe(false);
  });

  it('is a free, serial plugin with one connection', async () => {
    expect(plugin.accountRequired).toBe(false);
    expect(plugin.serial).toBe(true);
    const { ctx } = ctxFor();
    ctx.captchaToken = '1';
    expect((await plugin.resolve(LINK, ctx)).maxConnections).toBe(1);
  });

  it('shows the pictures as a grid, answers by Ajax, waits and posts the form', async () => {
    // The plugin subtracts the time the captcha took from the countdown: with the clock standing
    // still the whole 120 s are left, however slow the runner is (CI saw 119.999)
    vi.spyOn(Date, 'now').mockReturnValue(Date.parse('2026-12-18T12:00:00Z'));
    const { ctx, posts } = ctxFor();
    ctx.captchaToken = '3,1';
    const r = await plugin.resolve(LINK, ctx);

    // The user gets the example and the 12 pictures of the script, in its order, 4 per row.
    expect(ctx.captchas).toHaveLength(1);
    const asked = ctx.captchas[0];
    expect(asked).toMatchObject({
      kind: 'grid',
      imageUrl: 'https://filejoker.net/xcaptcha/i/0d8040aed39c/example.png',
      columns: 4,
    });
    expect((asked as { imageUrls: string[] }).imageUrls).toHaveLength(12);
    expect((asked as { imageUrls: string[] }).imageUrls[0]).toBe('https://filejoker.net/xcaptcha/i/0d8040aed39c/pic1.png');

    // download1, the captcha's Ajax answer (positions 1 and 3, in the page's order), download2.
    const [d1, ajax, d2] = posts;
    expect(d1.form).toMatchObject({ op: 'download1', id: 'abcdefghijkl', method_free: '1' });
    expect(ajax.url).toBe('https://filejoker.net/ddl');
    expect(ajax.form).toEqual({ op: 'captcha1', file_id: '123456789', rand: 'nxv45nrg', lang_id: 'd7494dc5fb7d_val1-val31111' });
    expect(ajax.headers?.['X-Requested-With']).toBe('XMLHttpRequest');
    expect(d2.form).toMatchObject({ op: 'download2', id: 'abcdefghijkl', rand: 'nxv45nrg', down_direct: '1', 'g-recaptcha-response': '' });
    expect(d2.form).not.toHaveProperty('method_premium', 'Premium Download');

    expect(ctx.waits).toEqual([120]);
    expect(r).toMatchObject({ url: CDN, name: 'haul-probe.bin', size: 1024 * 1024, maxConnections: 1 });
  });

  it('ignores a position outside the grid and twice-clicked pictures', async () => {
    const { ctx, posts } = ctxFor();
    ctx.captchaToken = '2,2,99';
    await plugin.resolve(LINK, ctx);
    expect(posts[1].form?.lang_id).toBe('d7494dc5fb7d_val21111');
  });

  it('retries later on a wrong captcha', async () => {
    const { ctx } = ctxFor({ captcha: 'ERROR: Wrong captcha' });
    ctx.captchaToken = '1';
    const err = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(pickLang(err.message, 'en')).toBe('FileJoker: wrong captcha');
    expect(ctx.waits).toEqual([]);
  });

  it('does not take another answer for OK', async () => {
    const { ctx } = ctxFor({ captcha: '<html>Cloudflare</html>' });
    ctx.captchaToken = '1';
    const err = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(pickLang(err.message, 'en')).toBe('FileJoker: captcha not accepted');
  });

  it('stops with a clear message when the captcha script is not understood', async () => {
    const { ctx } = ctxFor({ api: '/* something else */' });
    const err = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(pickLang(err.message, 'en')).toContain('captcha has changed');
    expect(ctx.captchas).toHaveLength(0);
  });

  it('leaves other captchas to the XFS base', async () => {
    const turnstile = DOWNLOAD2_PAGE.replace(
      /<script src="[^"]*xcaptcha[^"]*"[^>]*><\/script><div class="g-recaptcha"[^>]*><\/div>/,
      '<div class="cf-turnstile" data-sitekey="0x4AAA"></div>',
    );
    const { ctx, posts } = ctxFor({ download2: turnstile });
    await plugin.resolve(LINK, ctx);
    expect(ctx.captchas[0]).toMatchObject({ kind: 'turnstile', siteKey: '0x4AAA' });
    expect(posts.map((p) => p.url)).not.toContain('https://filejoker.net/ddl');
  });

  it('waits ten minutes when free downloads are off', async () => {
    const payments = '<form action="/" method="post"><input type="hidden" name="op" value="payments"></form><p>Free downloads are impossible at the moment</p>';
    const { ctx } = ctxFor({ download2: payments });
    const err = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(err).toMatchObject({ haulKind: 'temporary', haulScope: 'hoster', haulWait: 600 });
  });
});
