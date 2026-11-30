import { describe, expect, it } from 'vitest';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import plugin from '../src/index';

const FILE_URL = 'https://rapidgator.net/file/abc12345/test-file.zip.html';
const SITE = 'https://rapidgator.net';

// Echte Seitenstruktur (2026-11-30 im Browser beobachtet):
// JS-Variablen: fid, is_premium, secs, premium_download_link
// AJAX-Endpoints: /download/AjaxStartTimer, /download/AjaxGetDownloadLink, /download/captcha

const FILE_PAGE = `<!DOCTYPE html><html><head>
<meta name="__token" content="testtoken123">
<title>Download file test-file.zip</title>
</head><body>
<div class="text-block file-descr">
<p style="word-wrap: break-word">
<strong>Downloading:</strong>
<a href="">test-file.zip</a>
</p>
<div>File size: <strong>1.5 MB</strong></div>
</div>
<div class="text-block download-prepare">
<table>
<tr><th class="free"><a href="#" class="link act-link btn-free">SLOW SPEED DOWNLOAD</a></th></tr>
</table>
</div>
<script type="text/javascript">
    var startTimerUrl = '/download/AjaxStartTimer';
    var getDownloadUrl = '/download/AjaxGetDownloadLink';
    var captchaUrl = '/download/captcha';
    var secs = 45;
    var mil_secs = 0;
    var download_link = '';
    var sid = '';
    var fid = 123456789;
    var premium_download_link = '';
    var is_premium = 0;
    var is_solo = 0;
</script>
</body></html>`;

const PREMIUM_FILE_PAGE = FILE_PAGE.replace(
  "var premium_download_link = ''",
  "var premium_download_link = 'https://pr06.rapidgator.net/dl/abc/test-file.zip'",
).replace("var is_premium = 0", "var is_premium = 1");

const OFFLINE_PAGE = `<!DOCTYPE html><html><body>
<h1>File not found</h1>
<p>The file you requested was deleted.</p>
</body></html>`;

describe('rapidgator matches', () => {
  it('matches file URLs on both domains', () => {
    expect(plugin.matches?.some((r) => r.test(FILE_URL))).toBe(true);
    expect(plugin.matches?.some((r) => r.test('https://rg.to/file/xyz789/file.rar.html'))).toBe(true);
  });
  it('does not match foreign URLs', () => {
    expect(plugin.matches?.some((r) => r.test('https://example.com/file/abc'))).toBe(false);
  });
});

describe('rapidgator check', () => {
  it('reports online with name and size from the real page structure', async () => {
    const ctx = fakeCtx({ [`GET ${FILE_URL}`]: { body: FILE_PAGE } });
    const result = await plugin.check!(FILE_URL, ctx);
    expect(result.online).toBe(true);
    expect(result.name).toBe('test-file.zip');
    expect(result.size).toBeGreaterThan(0);
  });
  it('reports offline for deleted files', async () => {
    const ctx = fakeCtx({ [`GET ${FILE_URL}`]: { body: OFFLINE_PAGE } });
    await expect(plugin.check!(FILE_URL, ctx)).rejects.toThrow(/not found|deleted/i);
  });
});

describe('rapidgator resolve (AJAX free flow)', () => {
  it('starts timer, waits, and gets the direct link via AJAX', async () => {
    const DIRECT = 'https://pr06.rapidgator.net/dl/abc123/test-file.zip';
    const ctx = fakeCtx({
      [`GET ${FILE_URL}`]: { body: FILE_PAGE },
      [`GET ${SITE}/download/AjaxStartTimer?fid=123456789`]: {
        body: JSON.stringify({ state: 'started', sid: 'test-sid-123' }),
        headers: { 'Content-Type': 'application/json' },
      },
      [`GET ${SITE}/download/AjaxGetDownloadLink?sid=test-sid-123`]: {
        body: JSON.stringify({ state: 'done', link: DIRECT }),
        headers: { 'Content-Type': 'application/json' },
      },
    });
    const result = await plugin.resolve!(FILE_URL, ctx);
    expect(result.url).toBe(DIRECT);
    expect(result.name).toBe('test-file.zip');
  });
});

describe('rapidgator resolve (premium)', () => {
  it('returns the premium_download_link directly without AJAX calls', async () => {
    const DIRECT = 'https://pr06.rapidgator.net/dl/abc/test-file.zip';
    const ctx = fakeCtx({
      [`GET ${FILE_URL}`]: { body: PREMIUM_FILE_PAGE },
    });
    const result = await plugin.resolve!(FILE_URL, ctx);
    expect(result.url).toBe(DIRECT);
  });
});
