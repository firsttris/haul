import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const LINK = 'https://clicknupload.click/abcdefghijkl';
const CDN = 'https://s1.clicknupload.click/d/0123456789abcdef/archive.zip';
const form = (op: string, more = '') =>
  `<form name="F1" method="POST"><input type="hidden" name="op" value="${op}"><input type="hidden" name="id" value="abcdefghijkl">
   <input type="hidden" name="fname" value="archive.zip"><input type="submit" name="method_free" value="Free Download">${more}</form>`;

describe('ClicknUpload', () => {
  it('matches old and new domains', () => {
    for (const domain of ['clicknupload.click', 'clicknupload.to', 'clicknupload.cfd', 'clickndownload.org']) {
      expect(plugin.matches[0].test(`https://${domain}/abcdefghijkl`), domain).toBe(true);
    }
    expect(plugin.matches[0].test('https://example.com/abcdefghijkl')).toBe(false);
  });

  it('checks at the current domain', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: form('download1') } });
    expect(await plugin.check!('https://clicknupload.co/abcdefghijkl', ctx)).toMatchObject({ online: true, name: 'archive.zip' });
  });

  it('knows a removed file', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: '<b style="font-size:27px">File Not Found</b>' } });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: false });
  });

  it('takes the size from the second page', async () => {
    const answers = [`<span>size</span><span>700 MB</span>${form('download2')}`, `<a href="${CDN}">download</a>`];
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: form('download1') }, [`POST ${LINK}`]: () => ({ body: answers.shift() }) });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip', size: 700 * 1024 ** 2, maxConnections: 1 });
  });
});
