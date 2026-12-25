/** A file that is gone with HTTP 404 or 410: "offline", and no download waits for it for ever. */
import { describe, expect, it } from 'vitest';
import type { PluginDefinition } from '../packages/plugin-sdk/src/index';
import { fakeCtx } from '../packages/plugin-sdk/src/testing';
import ddownload from './ddownload/src/index';
import depositfiles from './depositfiles/src/index';
import megaup from './megaup/src/index';
import rapidgator from './rapidgator/src/index';
import rapidrar from './rapidrar/src/index';

const PLUGINS: Array<[string, PluginDefinition, string]> = [
  ['ddownload', ddownload, 'https://ddownload.com/abcdefghijkl'],
  ['depositfiles', depositfiles, 'https://dfiles.com/en/files/srob3x7w1'],
  ['megaup', megaup, 'https://megaup.net/0123456789abcdef0123456789abcdef'],
  ['rapidgator', rapidgator, 'https://rapidgator.net/file/0123456789abcdef0123456789abcdef'],
  ['rapidrar', rapidrar, 'https://rapidrar.com/abcdefghijkl'],
];

describe.each(PLUGINS)('%s', (_, plugin, link) => {
  const answering = (status: number) => {
    const answer = { status, body: '<html><title>Gone</title><h1>Gone</h1></html>' };
    return fakeCtx({ 'GET http': answer, 'POST http': answer });
  };

  // A wait uses up no attempt.
  it.each([404, 410])('does not wait for a file gone with HTTP %s', async (status) => {
    const error = await Promise.resolve(plugin.resolve(link, answering(status))).catch((e) => e);
    expect(error.haulKind).toBeDefined();
    expect(error.haulWait).toBeUndefined();
  });

  it.each([404, 410])('says offline for HTTP %s', async (status) => {
    const said = await Promise.resolve(plugin.check?.(link, answering(status))).catch((e) => ({ online: e.haulKind }));
    expect([false, 'offline']).toContain(said?.online);
  });
});
