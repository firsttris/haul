import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const SITE = 'https://bzzhr.co';
const LINK = `${SITE}/abcdefghijkl`;
const CDN = 'https://s1.example/archive.zip';
const SHA1 = 'da39a3ee5e6b4b0d3255bfef95601890afd80709';
const PAGE = `<meta name="title" content="archive.zip"><li>Size - 1.5 GB | Views - 12</li><strong>SHA-1:</strong> <code>${SHA1}</code>
<a hx-get="/abcdefghijkl/download?t=1">Download</a>`;
const row = (id: string, name: string, size: string) => `<tr><td><a href="/${id}" class="x">${name}</a></td><td class="text-center">${size}</td></tr>`;

describe('BuzzHeavier', () => {
  it('matches every domain', () => {
    for (const domain of ['buzzheavier.com', 'bzzhr.co', 'bzzhr.to']) expect(plugin.matches[0].test(`https://${domain}/abcdefghijkl`), domain).toBe(true);
    expect(plugin.matches[0].test(`${SITE}/help`)).toBe(false);
    expect(plugin.matches[0].test('https://example.com/abcdefghijkl')).toBe(false);
  });

  it('reads name, size and checksum', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: PAGE } });
    expect(await plugin.check!('https://buzzheavier.com/abcdefghijkl', ctx)).toEqual({
      online: true,
      name: 'archive.zip',
      size: 1.5 * 1024 ** 3,
      hash: { type: 'sha1', value: SHA1 },
    });
  });

  it('reads the page as it is since 2026-12: size on the button, SHA-256 before MD5', async () => {
    const page = `<meta name="title" content="archive.zip"><a class="download-btn" hx-get="/abcdefghijkl/download?t=1">Download File <span class="size">1.0MB</span></a>
      <p><strong>MD5:</strong><code class="break-all">${'a'.repeat(32)}</code></p><p><strong>SHA-256:</strong><code class="break-all">${'b'.repeat(64)}</code></p>`;
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: page } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'archive.zip', size: 1048576, hash: { type: 'sha256', value: 'b'.repeat(64) } });
  });

  it('says when Cloudflare blocks the download itself', async () => {
    const ctx = fakeCtx({
      [`GET ${LINK}`]: { body: PAGE },
      [`GET ${LINK}/download`]: () => {
        throw new Error('Cloudflare solver: Error solving the challenge');
      },
    });
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'fatal' });
  });

  it.each([{ status: 404 }, { url: `${SITE}/notfound` }, { body: '<h1>File Not Found Or Deleted</h1>' }, { body: '<title>Not Found</title>' }])(
    'knows a missing file by %o',
    async (route) => {
      expect(await plugin.check!(LINK, fakeCtx({ [`GET ${LINK}`]: route }))).toEqual({ online: false });
    },
  );

  it('does not take the Cloudflare check for a missing file', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { status: 403, headers: { 'cf-mitigated': 'challenge' } } });
    await expect(plugin.check!(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('expands a folder with a folder inside', async () => {
    const ctx = fakeCtx({
      [`GET ${LINK}`]: {
        body: `<meta name="title" content="My folder"><table>${row('aaaaaaaaaaaa', 'one &amp; two.zip', '1 MB')}${row('bbbbbbbbbbbb', 'Extras', '-')}</table>`,
      },
      [`GET ${SITE}/bbbbbbbbbbbb`]: { body: `<table>${row('cccccccccccc', 'three.zip', '2 MB')}</table>` },
    });
    expect(await plugin.crawl!(LINK, ctx)).toEqual({
      packageName: 'My folder',
      files: [
        { url: `${SITE}/aaaaaaaaaaaa`, name: 'one & two.zip', size: 1048576, path: undefined },
        { url: `${SITE}/cccccccccccc`, name: 'three.zip', size: 2097152, path: 'Extras' },
      ],
    });
  });

  it('returns a single file as it is', async () => {
    expect((await plugin.crawl!(LINK, fakeCtx({ [`GET ${LINK}`]: { body: PAGE } }))).files).toMatchObject([{ url: LINK, name: 'archive.zip' }]);
  });

  it('takes the link from Hx-Redirect', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: PAGE }, [`GET ${LINK}/download?t=1`]: { status: 204, headers: { 'Hx-Redirect': CDN } } });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip', hash: { type: 'sha1' } });
    expect(ctx.requests.at(-1)?.headers).toMatchObject({ 'HX-Request': 'true', Referer: LINK });
  });

  it('tries later without a link', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: PAGE }, [`GET ${LINK}/download`]: { status: 500 } });
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });
});
