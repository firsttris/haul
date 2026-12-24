import type { HttpRequest } from '@haul/plugin-sdk';
import { type FakeRoute, fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const SITE = 'https://akirabox.to';
const LINK = `${SITE}/AbCdEf123456/file`;
const CDN = 'https://s1.example/archive.zip';
const DOWNLOAD = `POST ${SITE}/api/files/AbCdEf123456/download`;
const json = (data: unknown, status = 200): FakeRoute => ({ status, body: JSON.stringify(data) });
const INFO = { [`GET ${SITE}/api/files?url=${encodeURIComponent(LINK)}`]: json({ status: 200, name: 'archive.zip', size: '1.5 GB' }) };

const item = (id: string, name: string, extension: string | null, size: number | null, kind = 'file') => ({ id, numericId: 1, name, extension, size, kind });
/** A folder's page: its data is a JSON string inside a script, as Next.js sends it. */
const folder = (title: string, items: object[], paging = { total: items.length, page: 1, perPage: 20 }): FakeRoute => {
  const data = `{"sort":"created_at",${JSON.stringify(paging).slice(1)},{"items":${JSON.stringify(items)}}`;
  return { body: `<title>${title} · AkiraBox</title><script>self.__next_f.push([1,${JSON.stringify(data)}])</script>` };
};

describe('AkiraBox', () => {
  it('matches files and folders of both domains', () => {
    expect(plugin.matches[0].test(LINK)).toBe(true);
    expect(plugin.matches[0].test('https://akirabox.com/AbCdEf123456/folder')).toBe(true);
    expect(plugin.matches[0].test('https://akirabox.to/developers')).toBe(false);
    expect(plugin.matches[0].test('https://example.com/AbCdEf123456/file')).toBe(false);
  });

  it('checks with the official API', async () => {
    expect(await plugin.check!('https://akirabox.com/AbCdEf123456/file', fakeCtx(INFO))).toEqual({ online: true, name: 'archive.zip', size: 1.5 * 1024 ** 3 });
    const gone = { [`GET ${SITE}/api/files`]: json({ status: 404, message: 'File not found' }, 404) };
    expect(await plugin.check!(LINK, fakeCtx(gone))).toEqual({ online: false });
  });

  it('expands a folder with its pages and subfolders', async () => {
    const ctx = fakeCtx({
      [`GET ${SITE}/TOP/folder`]: folder('My "folder"', [item('F1', 'one "a".part1', 'rar', 5), item('SUB', 'Extras', null, null, 'folder')], {
        total: 21,
        page: 1,
        perPage: 20,
      }),
      [`GET ${SITE}/TOP/folder?page=2`]: folder('My "folder"', [item('F2', 'two', null, 6)], { total: 21, page: 2, perPage: 20 }),
      [`GET ${SITE}/SUB/folder`]: folder('Extras', [item('F3', 'three', 'zip', 7)]),
    });
    expect(await plugin.crawl!(`${SITE}/TOP/folder`, ctx)).toEqual({
      packageName: 'My "folder"',
      files: [
        { url: `${SITE}/F1/file`, name: 'one "a".part1.rar', size: 5, path: undefined },
        { url: `${SITE}/F3/file`, name: 'three.zip', size: 7, path: 'Extras' },
        { url: `${SITE}/F2/file`, name: 'two', size: 6, path: undefined },
      ],
    });
  });

  it('solves the captcha when the download asks for it', async () => {
    const ctx = fakeCtx({
      ...INFO,
      [DOWNLOAD]: (req: HttpRequest) =>
        (req.json as { captcha?: string }).captcha === 'CAPTCHA-TOKEN' ? json({ url: CDN }) : json({ ok: false, captcha: true }, 403),
    });
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: CDN, name: 'archive.zip' });
    expect(ctx.captchas).toMatchObject([{ kind: 'turnstile', pageUrl: LINK }]);
  });

  it('needs no captcha when there is none', async () => {
    const ctx = fakeCtx({ ...INFO, [DOWNLOAD]: json({ url: CDN }) });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN });
    expect(ctx.captchas).toEqual([]);
  });

  it('tries later when the captcha is not accepted or no link comes', async () => {
    await expect(plugin.resolve(LINK, fakeCtx({ ...INFO, [DOWNLOAD]: json({ captcha: true }, 403) }))).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(plugin.resolve(LINK, fakeCtx({ ...INFO, [DOWNLOAD]: json({ error: 'busy' }, 503) }))).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 300,
    });
  });
});
