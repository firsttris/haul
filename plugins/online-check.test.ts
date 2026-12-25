/**
 * What every plugin's link check says when the hoster does not answer the question: "unknown", so an
 * error, never "online" or "offline". A link that counts as checked is not asked about again.
 */
import { describe, expect, it } from 'vitest';
import type { PluginDefinition } from '../packages/plugin-sdk/src/index';
import { type FakeRoute, fakeCtx } from '../packages/plugin-sdk/src/testing';

const LINKS: Record<string, string> = {
  '1fichier': 'https://1fichier.com/?abc123def456',
  akirabox: 'https://akirabox.com/AbCdEf123456/file',
  alfafile: 'https://alfafile.net/file/AbC1',
  buzzheavier: 'https://buzzheavier.com/abcdefghijkl',
  clicknupload: 'https://clicknupload.click/abcdefghijkl',
  datanodes: 'https://datanodes.to/abcdefghijkl',
  ddownload: 'https://ddownload.com/abcdefghijkl',
  depositfiles: 'https://dfiles.com/en/files/srob3x7w1',
  filejoker: 'https://filejoker.net/abcdefghijkl',
  filekeeper: 'https://filekeeper.net/abcdefghijkl',
  fileq: 'https://fileq.net/abcdefghijkl',
  filer: 'https://filer.net/get/abcdefghijklmnop',
  frdl: 'https://frdl.my/abcdefghijkl',
  gdrive: 'https://drive.google.com/file/d/1AbCdEfGhIjKlMnOpQrStUvWxYz012345/view',
  gofile: 'https://gofile.io/d/AbC123',
  hitfile: 'https://hitfile.net/aBc12De',
  ironfiles: 'https://ironfiles.net/file/download/id/123',
  k2s: 'https://k2s.cc/file/0123456789abc',
  katfile: 'https://katfile.com/abcdefghijkl',
  krakenfiles: 'https://krakenfiles.com/view/AbCdE12345/file.html',
  mdiaload: 'https://down.mdiaload.com/abcdefghijkl',
  mediafire: 'https://www.mediafire.com/file/q1w2e3r4t5y6u7i/a.rar/file',
  mega: 'https://mega.nz/file/AbCdEfGh#AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8',
  megaup: 'https://megaup.net/0123456789abcdef0123456789abcdef',
  nitroflare: 'https://nitroflare.com/view/ABC123',
  rapidgator: 'https://rapidgator.net/file/0123456789abcdef0123456789abcdef',
  rapidrar: 'https://rapidrar.com/abcdefghijkl',
  send: 'https://send.now/abcdefghijkl',
  turbobit: 'https://turbobit.net/abc123def456.html',
};

const NO_ANSWER: Array<[string, FakeRoute]> = [
  ['429 Too Many Requests', { status: 429, body: '<html><title>429 Too Many Requests</title></html>' }],
  ['503 Service Unavailable', { status: 503, body: '<html><title>503 Service Temporarily Unavailable</title></html>' }],
  [
    'a Cloudflare check',
    {
      status: 403,
      headers: { 'cf-mitigated': 'challenge' },
      body: '<html><title>Just a moment...</title><script src="/cdn-cgi/challenge-platform/h/b/orchestrate"></script></html>',
    },
  ],
];

const modules = import.meta.glob<{ default: PluginDefinition }>('./*/src/index.ts', { eager: true });
const checking = Object.entries(modules)
  .map(([path, module]) => ({ folder: path.split('/')[1], plugin: module.default }))
  .filter(({ plugin }) => plugin.check);

describe('the link check without an answer from the hoster', () => {
  it('is tested for every plugin that has one', () => {
    expect(checking.map(({ folder }) => folder).sort()).toEqual(Object.keys(LINKS).sort());
  });

  describe.each(checking)('$folder', ({ folder, plugin }) => {
    it('knows the link', () => {
      expect(plugin.matches.some((pattern) => new RegExp(pattern).test(LINKS[folder]))).toBe(true);
    });

    it.each(NO_ANSWER)('says nothing about the file on %s', async (_, answer) => {
      const ctx = fakeCtx({ 'GET http': answer, 'POST http': answer });
      const said = await Promise.resolve(plugin.check?.(LINKS[folder], ctx)).catch((error) => error.haulKind ?? `bug: ${error}`);
      expect(['temporary', 'fatal', 'account']).toContain(said);
      expect(ctx.requests).not.toEqual([]);
    });

    it.skipIf(!plugin.checkMany).each(NO_ANSWER)('says nothing about many files on %s', async (_, answer) => {
      const ctx = fakeCtx({ 'GET http': answer, 'POST http': answer });
      const other = LINKS[folder].replace(/\w{3}$/, '999');
      const said = await Promise.resolve(plugin.checkMany?.([LINKS[folder], other], ctx)).catch((error) => error.haulKind ?? `bug: ${error}`);
      expect(['temporary', 'fatal', 'account']).toContain(said);
      expect(ctx.requests).not.toEqual([]);
    });
  });
});
