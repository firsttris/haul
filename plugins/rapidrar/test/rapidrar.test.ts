import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const LINK = 'https://rapidrar.com/abcdefghijkl';
const CDN = 'https://s1.rapidrar.com/d/0123456789abcdef/archive.zip';
const FORM = `<title>Download archive.zip</title><form name="F1" method="POST"><input type="hidden" name="op" value="download2">
  <input type="hidden" name="id" value="abcdefghijkl"><input type="hidden" name="method_free" value="1"></form>`;

describe('RapidRAR', () => {
  it('matches both domains', () => {
    expect(plugin.matches[0].test(LINK)).toBe(true);
    expect(plugin.matches[0].test('https://rapidrar.cloud/abcdefghijkl/archive.zip.html')).toBe(true);
    expect(plugin.matches[0].test('https://example.com/abcdefghijkl')).toBe(false);
  });

  it('tells online from removed files', async () => {
    expect(await plugin.check!(LINK, fakeCtx({ [`GET ${LINK}`]: { body: FORM } }))).toMatchObject({ online: true, name: 'archive.zip' });
    const gone = { [`GET ${LINK}`]: { body: '<span style="font-size:36px">File Not Found</span>' } };
    expect(await plugin.check!(LINK, fakeCtx(gone))).toEqual({ online: false });
  });

  it('downloads without an account', async () => {
    const ctx = fakeCtx({ [`GET ${LINK}`]: { body: FORM }, [`POST ${LINK}`]: { status: 302, headers: { location: CDN } } });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive.zip', maxConnections: 1 });
  });
});
