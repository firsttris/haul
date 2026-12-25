import { describe, expect, it } from 'vitest';
import type { HttpRequest } from '../packages/plugin-sdk/src/index';
import { fakeCtx } from '../packages/plugin-sdk/src/testing';
import alldebrid from './alldebrid/src/index';
import debridLink from './debrid-link/src/index';
import linksnappy from './linksnappy/src/index';
import realDebrid from './real-debrid/src/index';

const LINK = 'https://mega.nz/folder/F0lder12#MDEyMzQ1Njc4OWFiY2RlZg/file/N0de0001';

// The key the MEGA plugin adds to the links of a folder is Haul's own; MEGA's links have none.
describe('links for a multihoster', () => {
  it.each([alldebrid, debridLink, linksnappy, realDebrid])('$id gets the link of a MEGA file as MEGA writes it', async (plugin) => {
    const sent: string[] = [];
    const answer = (req: HttpRequest) => {
      sent.push(decodeURIComponent(JSON.stringify(req)));
      return { body: '{"status":"OK","return":{}}' };
    };
    const ctx = fakeCtx({ 'GET http': answer, 'POST http': answer }, { id: 1, user: 'me', secret: 'key' });
    await plugin.resolve(`${LINK}&k=AAAA_bb-`, ctx).catch(() => {});
    const asked = sent.filter((s) => s.includes('/file/N0de0001'));
    expect(asked).not.toHaveLength(0);
    for (const s of asked) expect(s).not.toContain('&k=');
  });
});
