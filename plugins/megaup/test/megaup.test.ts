import { describe, expect, it } from 'vitest';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { pickLang } from '@haul/plugin-sdk';
import type { HttpRequest } from '@haul/plugin-sdk';
import plugin, { directLink, fileInfo, fileUrl } from '../src/index';

const LINK = 'https://megaup.net/0123456789abcdef0123456789abcdef/Film.part1.rar';
const URL = 'https://megaup.net/0123456789abcdef0123456789abcdef';
const MIDDLE = 'https://download.megaup.net/?url=l9OwIz8mqd2LDNCT+vf69KR/NLgjid=';
const DIRECT = 'https://megadl.boats/download/Film.part1.rar?download_token=LMxsFDVgfpCKJHRm3B5Y';

// Trimmed from the real pages (2026-11-30), tokens replaced.
const FILE_PAGE = `<title>Film.part1.rar - MegaUp</title>
<h2> Film.part1.rar </h2>
<table class="download-page-simple-timed"><tbody><tr><th class="col-md-3 responsiveInfoTable">
<strong> Film.part1.rar (19.90 GB) </strong></th></tr></tbody></table>
<script> var seconds = 2; var started = false; function display() {
if (seconds == 0) { $('.download-timer').html("<a class='btn btn--primary' href='${MIDDLE}'>download</a>"); } } </script>`;
const DOWNLOAD_PAGE = `<title>Download Page - MegaUp</title>
<strong class="file-info">Film.part1.rar (19.90 GB)</strong>
<div id="download"><button id="btndownload" class="btn disabled">Creating Download Link (Wait 6 Seconds)</button>
<div id="afterdownload" class="d-none"><div>If the download doesn't start automatically in a few seconds, please
<a href="${DIRECT}">click here</a> to access the download URL directly.</div></div></div>
<script>window.addEventListener('DOMContentLoaded', function () { const _0x2247f0=['430opsXlV','btndownload','${DIRECT}'];
let btnDownload=document[_0x4dee64(0x117)](_0x4dee64(0x109)),countdownTime=0x6; });</script>`;
const CHALLENGE = { status: 403, headers: { 'cf-mitigated': 'challenge' }, body: '<title>Just a moment...</title>' };

describe('megaup links', () => {
  it('matches file links with or without the name, nothing else', () => {
    const m = (l: string) => plugin.matches.some((re) => re.test(l));
    expect(m(LINK)).toBe(true);
    expect(m(URL)).toBe(true);
    expect(m('https://megaup.net/upgrade.php')).toBe(false);
    expect(m('https://download.megaup.net/?url=abc')).toBe(false);
    expect(m('https://example.com/0123456789abcdef0123456789abcdef')).toBe(false);
    expect(fileUrl(LINK)).toBe(URL);
  });

  it('reads name, size and the direct link from the pages', () => {
    expect(fileInfo(FILE_PAGE)).toEqual({ name: 'Film.part1.rar', size: Math.round(19.9 * 1024 ** 3) });
    expect(fileInfo('<title>Other.zip - MegaUp</title>')).toEqual({ name: 'Other.zip', size: undefined });
    expect(directLink(DOWNLOAD_PAGE)).toBe(DIRECT);
    expect(directLink(DOWNLOAD_PAGE.replace(/<div id="afterdownload"[\s\S]*?<\/div><\/div>/, ''))).toBe(DIRECT);
  });
});

describe('megaup check', () => {
  it('reports name and size', async () => {
    const ctx = fakeCtx({ [`GET ${URL}`]: { body: FILE_PAGE } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'Film.part1.rar', size: Math.round(19.9 * 1024 ** 3) });
  });

  it('is offline for an unknown id (404 "Error - MegaUp")', async () => {
    const ctx = fakeCtx({ [`GET ${URL}`]: { status: 404, body: '<title>Error - MegaUp</title>' } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: false });
  });
});

describe('megaup download', () => {
  it('waits both countdowns and takes the direct link from the download page', async () => {
    const ctx = fakeCtx({
      [`GET ${URL}`]: { body: FILE_PAGE },
      [`GET ${MIDDLE}`]: (req: HttpRequest) => {
        expect(req.headers?.Referer).toBe(URL);
        return { body: DOWNLOAD_PAGE };
      },
    });
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: DIRECT,
      headers: { Referer: 'https://download.megaup.net/' },
      name: 'Film.part1.rar',
      size: Math.round(19.9 * 1024 ** 3),
    });
    expect(ctx.waits).toEqual([2, 6]);
  });

  it('without a solver, waits on the Cloudflare check and says how to pass it', async () => {
    const ctx = fakeCtx({ [`GET ${URL}`]: { body: FILE_PAGE }, [`GET ${MIDDLE}`]: CHALLENGE });
    const err = await plugin.resolve(LINK, ctx).catch((e) => e);
    expect(err).toMatchObject({ haulKind: 'temporary', haulWait: 1800 });
    expect(pickLang(err.message, 'de')).toContain('Cloudflare-Solver');
    expect(pickLang(err.message, 'en')).toContain('Cloudflare solver');
  });

  it('is offline when the file page is gone', async () => {
    const ctx = fakeCtx({ [`GET ${URL}`]: { status: 404, body: '<title>Error - MegaUp</title>' } });
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'offline' });
  });
});
