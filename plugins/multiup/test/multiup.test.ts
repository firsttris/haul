import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const A = 'a'.repeat(32);
const B = 'b'.repeat(32);
const SITE = 'https://multiup.io';
const button = (host: string, link: string, validity: string) => `<a class="btn"\n nameHost="${host}"\n link="${link}"\n validity="${validity}" href="#">`;
const mirrors = (id: string) => ({
  body: [
    button('UseNet', `/download-fast/${id}/archive.zip`, 'valid'),
    button('rapidgator.net', `https://rapidgator.net/file/${id}`, 'valid'),
    button('1fichier.com', `https://1fichier.com/?${id.slice(0, 20)}&amp;af=1`, 'unknown'),
    button('nitroflare.com', `https://nitroflare.com/view/${id}`, 'invalid'),
    button('unknown.example', `https://unknown.example/${id}`, 'valid'),
  ].join(''),
});

describe('MultiUp', () => {
  it('matches every link form', () => {
    const matches = (url: string) => plugin.matches.some((re) => re.test(url));
    for (const path of [
      `download/${A}/archive.zip`,
      `en/mirror/${A}`,
      `fr/download/${A}`,
      A,
      `fichiers/download/${A}_archive.zip`,
      `?lien=${A}_archive.zip`,
      `en/project/${A}`,
    ]) {
      expect(matches(`${SITE}/${path}`), path).toBe(true);
    }
    expect(matches(`https://multiup.org/download/${A}`)).toBe(true);
    expect(matches(`https://example.com/download/${A}`)).toBe(false);
    expect(matches(`${SITE}/en/faq`)).toBe(false);
  });

  it('returns the living mirrors at hosters Haul knows, for their plugins to check', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/en/mirror/${A}`]: mirrors(A) });
    expect(await plugin.crawl!(`https://multiup.org/download/${A}/archive.zip`, ctx)).toEqual({
      files: [{ url: `https://rapidgator.net/file/${A}` }, { url: `https://1fichier.com/?${A.slice(0, 20)}&af=1` }],
    });
  });

  it('is offline without a usable mirror or file', async () => {
    const none = fakeCtx({ [`GET ${SITE}/en/mirror/${A}`]: { body: button('rapidgator.net', 'https://rapidgator.net/file/x', 'invalid') } });
    await expect(plugin.crawl!(`${SITE}/${A}`, none)).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(plugin.crawl!(`${SITE}/${A}`, fakeCtx({ [`GET ${SITE}`]: { status: 404 } }))).rejects.toMatchObject({ haulKind: 'offline' });
  });

  it('expands a project', async () => {
    const project = `<meta name="description"\n content="Show files in the project My project (${'c'.repeat(32)})">
      <a href="/en/project/${'c'.repeat(32)}"></a><a href="/download/${A}/one.zip"></a><a href="/download/${B}/two.zip"></a>`;
    const ctx = fakeCtx({
      [`GET ${SITE}/en/project/`]: { body: project },
      [`GET ${SITE}/en/mirror/${A}`]: mirrors(A),
      [`GET ${SITE}/en/mirror/${B}`]: mirrors(B),
    });
    const result = await plugin.crawl!(`${SITE}/project/${'c'.repeat(32)}`, ctx);
    expect(result.packageName).toBe('My project');
    expect(result.files).toHaveLength(4);
  });

  it('says when the site asks for a captcha first', async () => {
    const ctx = fakeCtx({ [`GET ${SITE}/en/mirror/${A}`]: { body: '<div class="h-captcha" data-sitekey="KEY"></div>' } });
    await expect(plugin.crawl!(`${SITE}/${A}`, ctx)).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('keeps the other files of a project when one is gone', async () => {
    const ctx = fakeCtx({
      [`GET ${SITE}/en/project/`]: { body: `<a href="/download/${A}/one.zip"></a><a href="/download/${B}/two.zip"></a>` },
      [`GET ${SITE}/en/mirror/${A}`]: { status: 404 },
      [`GET ${SITE}/en/mirror/${B}`]: mirrors(B),
    });
    expect((await plugin.crawl!(`${SITE}/project/${'c'.repeat(32)}`, ctx)).files).toHaveLength(2);
  });

  it("knows JDownloader's fourth domain", () => {
    expect(plugin.matches.some((re) => re.test(`https://goflix.sbs/en/mirror/${A}`))).toBe(true);
  });
});
