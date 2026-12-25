import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const SITE = 'https://down.mdiaload.com';
const LINK = `${SITE}/abcdefghijkl/archive%20one.zip.html`;
const CDN = 'https://s1.mdiaload.com/d/0123456789abcdef/archive.zip';
const row = (cells: string) => ({ body: `<table><tr><td>${SITE}/abcdefghijkl</td>${cells}</tr></table>` });
const ONLINE = row('<td style="color:green;">Found</td><td>1.5 GB</td>');
const GONE = row('<td style="color:red;">Not found!</td><td></td>');
const CHECK = `POST ${SITE}/?op=check_files`;

describe('MdiaLoad', () => {
  it('matches the file host only', () => {
    expect(plugin.matches[0].test(LINK)).toBe(true);
    expect(plugin.matches[0].test('https://mdiaload.com/abcdefghijkl')).toBe(false);
  });

  it('asks the link checker of the site', async () => {
    const ctx = fakeCtx({
      [CHECK]: (req: HttpRequest) => {
        expect(req.form).toMatchObject({ op: 'check_files', list: `${SITE}/abcdefghijkl` });
        return ONLINE;
      },
    });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'archive one.zip', size: 1.5 * 1024 ** 3 });
    expect(await plugin.check!(LINK, fakeCtx({ [CHECK]: GONE }))).toEqual({ online: false });
  });

  it('asks about many links with one request', async () => {
    const other = `${SITE}/mnopqrstuvwx`;
    const cells = (id: string, state: string) => `<tr><td>${SITE}/${id}</td><td>${state}</td><td>1 MB</td></tr>`;
    const ctx = fakeCtx({ [CHECK]: { body: `<table>${cells('mnopqrstuvwx', 'Not found!')}${cells('abcdefghijkl', 'Found')}</table>` } });
    const links = [LINK, other, `${SITE}/zzzzzzzzzzzz`];
    expect(await plugin.checkMany!(links, ctx)).toEqual([{ online: true, name: 'archive one.zip', size: 1024 ** 2 }, { online: false }, null]);
    expect(ctx.requests.map((r) => r.form?.list)).toEqual([links.map((l) => l.slice(0, SITE.length + 13)).join('\n')]);
  });

  it('is not offline when the checker has no answer', async () => {
    await expect(plugin.check!(LINK, fakeCtx({ [CHECK]: { body: '' } }))).rejects.toMatchObject({ haulKind: 'temporary' });
  });

  it('follows the redirect of a file link to its form', async () => {
    const landing = `${SITE}/download5304022`;
    const form =
      '<span class="url-red">archive one.zip</span><form name="F1" method="POST"><input type="hidden" name="op" value="download2"><input type="hidden" name="method_free" value="1"></form>';
    const ctx = fakeCtx({
      [CHECK]: ONLINE,
      [`GET ${SITE}/abcdefghijkl`]: { status: 302, headers: { location: landing } },
      [`GET ${landing}`]: { body: form },
      [`POST ${landing}`]: { status: 302, headers: { location: CDN } },
    });
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: CDN, name: 'archive one.zip' });
    expect(ctx.requests.at(-1)?.form).toMatchObject({ dons: expect.stringMatching(/^\d+$/), ddon1: expect.stringMatching(/^\d+$/) });
    await expect(plugin.resolve(LINK, fakeCtx({ [CHECK]: GONE }))).rejects.toMatchObject({ haulKind: 'offline' });
  });
});
