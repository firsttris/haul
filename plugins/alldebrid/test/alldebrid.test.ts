import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { API, bestStream, supportedHosts } from '../src/index';

const ACCOUNT = { id: 1, user: '', secret: ' KEY/+1 ' };
const AUTH = 'agent=Haul&apikey=KEY%2F%2B1';
const LINK = 'https://rapidgator.net/file/abc/Film.mkv.html';
const ok = (data: unknown) => ({ body: JSON.stringify({ status: 'success', data }) });
const err = (code: string, message = 'Message from AllDebrid') => ({ body: JSON.stringify({ status: 'error', error: { code, message } }) });
const unlock = (answer: { status?: number; body: string }) => plugin.resolve(LINK, fakeCtx({ [`POST ${API}/link/unlock?${AUTH}`]: answer }, ACCOUNT));

describe('AllDebrid', () => {
  it('is a multihoster without links of its own', () => {
    expect(plugin.multihoster).toBe(true);
    expect(plugin.matches).toEqual([]);
  });

  it('unlocks a link with the API key and the saved password', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ link: LINK, password: 'geheim' });
          return ok({ link: 'https://xyz.debrid.it/dl/abc/Film.mkv', filename: 'Film.mkv', filesize: 7340032, max_chunks: 4 });
        },
      },
      ACCOUNT,
    );
    ctx.savedPassword = 'geheim';
    expect(await plugin.resolve(LINK, ctx)).toEqual({
      url: 'https://xyz.debrid.it/dl/abc/Film.mkv',
      name: 'Film.mkv',
      size: 7340032,
      maxConnections: 4,
    });
    // Without a password none is sent; without max_chunks pyLoad's 16.
    const plain = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ link: LINK });
          return ok({ link: 'https://xyz.debrid.it/dl/abc/x', filename: '', filesize: 0 });
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, plain)).toEqual({ url: 'https://xyz.debrid.it/dl/abc/x', name: undefined, size: undefined, maxConnections: 16 });
  });

  it('reads premium, expiry and the hosters that are up', async () => {
    const ctx = fakeCtx(
      {
        [`GET ${API}/user?${AUTH}`]: ok({ user: { username: 'ich', isPremium: true, premiumUntil: 1893456000 } }),
        [`GET ${API}/hosts?${AUTH}`]: ok({
          hosts: {
            rapidgator: { name: 'rapidgator', type: 'premium', domains: ['rapidgator.net', 'rg.to'], status: true },
            down: { name: 'down', type: 'premium', domains: ['down.example'], status: false },
            free: { name: 'free', type: 'free', domains: ['free.example'] },
          },
          streams: { youtube: { domains: ['youtube.com', 'youtu.be'], status: true }, off: { domains: ['off.example'], status: false } },
        }),
      },
      ACCOUNT,
    );
    expect(await plugin.checkAccount!(ctx)).toEqual({
      valid: true,
      premium: true,
      validUntil: 1893456000 * 1000,
      hosts: ['rapidgator.net', 'rg.to', 'free.example', 'youtube.com', 'youtu.be'],
    });
    expect(supportedHosts({})).toEqual([]);
  });

  it('maps the API errors with their message', async () => {
    await expect(unlock(err('AUTH_BAD_APIKEY'))).rejects.toMatchObject({ haulKind: 'account' });
    await expect(unlock(err('LINK_DOWN'))).rejects.toMatchObject({ haulKind: 'offline' });
    await expect(unlock(err('LINK_HOST_LIMIT_REACHED'))).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 3600 });
    await expect(unlock(err('SOMETHING_NEW', 'New problem'))).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 600,
      message: expect.stringContaining('New problem (SOMETHING_NEW)'),
    });
    await expect(unlock(err('constructor'))).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(unlock({ status: 502, body: '<html>Bad Gateway</html>' })).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(plugin.resolve(LINK, fakeCtx({}, null))).rejects.toMatchObject({ haulKind: 'account' });
  });
});

describe('AllDebrid videos', () => {
  const VIDEO = 'https://www.youtube.com/watch?v=abc';
  const STREAMS = {
    link: '',
    id: 'U1',
    filename: 'Clip',
    streams: [
      { id: 's360', quality: 360, ext: 'mp4', filesize: 1000 },
      { id: 's1080', quality: 1080, ext: 'mp4', filesize: 9000 },
      { id: 'audio', quality: 'audio', ext: 'm4a', filesize: 50 },
      { id: 's720', quality: 720, ext: 'mp4', filesize: 5000 },
    ],
  };

  it('takes the best quality of a video', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: ok(STREAMS),
        [`POST ${API}/link/streaming?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ id: 'U1', stream: 's1080' });
          return ok({ link: 'https://xyz.debrid.it/dl/v/Clip.mp4', filename: 'Clip.mp4', filesize: 9000 });
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(VIDEO, ctx)).toEqual({ url: 'https://xyz.debrid.it/dl/v/Clip.mp4', name: 'Clip.mp4', size: 9000, maxConnections: 16 });
    expect(ctx.waits).toEqual([]);
    expect(bestStream([{ id: 'a', quality: 'audio' }])).toEqual({ id: 'a', quality: 'audio' });
    expect(bestStream([])).toBeUndefined();
  });

  it('waits while AllDebrid prepares a video', async () => {
    let asked = 0;
    const ctx = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: ok({ ...STREAMS, filename: 'Clip.mp4' }),
        [`POST ${API}/link/streaming?${AUTH}`]: ok({ delayed: 77 }),
        [`POST ${API}/link/delayed?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ id: '77' });
          asked++;
          return asked < 3 ? ok({ status: 1, time_left: 20 }) : ok({ status: 2, link: 'https://xyz.debrid.it/dl/v/ready.mp4' });
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(VIDEO, ctx)).toMatchObject({ url: 'https://xyz.debrid.it/dl/v/ready.mp4', name: 'Clip.mp4' });
    expect(ctx.waits).toEqual([5, 5, 5]);
  });

  it('gives up on a video that takes too long or fails', async () => {
    const slow = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: ok(STREAMS),
        [`POST ${API}/link/streaming?${AUTH}`]: ok({ delayed: 77 }),
        [`POST ${API}/link/delayed?${AUTH}`]: ok({ status: 1 }),
      },
      ACCOUNT,
    );
    await expect(plugin.resolve(VIDEO, slow)).rejects.toMatchObject({ haulKind: 'temporary', haulWait: 300 });
    expect(slow.waits.reduce((a, b) => a + b, 0)).toBe(180);
    const broken = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: ok(STREAMS),
        [`POST ${API}/link/streaming?${AUTH}`]: ok({ delayed: 77 }),
        [`POST ${API}/link/delayed?${AUTH}`]: ok({ status: 3 }),
      },
      ACCOUNT,
    );
    await expect(plugin.resolve(VIDEO, broken)).rejects.toMatchObject({ haulKind: 'temporary' });
    await expect(unlock(ok({ link: '', id: 'x', streams: [] }))).rejects.toMatchObject({ haulKind: 'temporary' });
  });
});

describe('AllDebrid review', () => {
  it('waits for a delayed link of link/unlock', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: ok({ link: '', filename: 'Film.mkv', filesize: 7340032, delayed: 42 }),
        [`POST ${API}/link/delayed?${AUTH}`]: ok({ status: 2, link: 'https://xyz.debrid.it/dl/abc/Film.mkv' }),
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: 'https://xyz.debrid.it/dl/abc/Film.mkv', name: 'Film.mkv', size: 7340032 });
  });

  it('asks for the password of a protected link instead of pausing the hoster', async () => {
    const ctx = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: (req: HttpRequest) =>
          req.form?.password === 'geheim' ? ok({ link: 'https://xyz.debrid.it/dl/abc/Film.mkv', filename: 'Film.mkv' }) : err('LINK_PASS_PROTECTED'),
      },
      ACCOUNT,
    );
    ctx.passwordAnswers = ['falsch', 'geheim'];
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: 'https://xyz.debrid.it/dl/abc/Film.mkv' });
    expect(ctx.passwordAsks).toEqual([{ wrong: false }, { wrong: true }]);
  });

  it('retries LINK_TOO_MANY_DOWNLOADS once after a short pause and waits 15 s if still busy', async () => {
    const recovered = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: (req: HttpRequest) => {
          expect(req.form).toEqual({ link: LINK });
          return recovered.requests.length === 1
            ? err('LINK_TOO_MANY_DOWNLOADS', 'Too many concurrent downloads')
            : ok({ link: 'https://xyz.debrid.it/dl/abc/Film.mkv', filename: 'Film.mkv', filesize: 7340032 });
        },
      },
      ACCOUNT,
    );
    expect(await plugin.resolve(LINK, recovered)).toMatchObject({ url: 'https://xyz.debrid.it/dl/abc/Film.mkv', name: 'Film.mkv' });
    expect(recovered.waits).toEqual([3]);
    expect(recovered.requests).toHaveLength(2);

    const stillBusy = fakeCtx(
      {
        [`POST ${API}/link/unlock?${AUTH}`]: err('LINK_TOO_MANY_DOWNLOADS', 'Too many concurrent downloads'),
      },
      ACCOUNT,
    );
    await expect(plugin.resolve(LINK, stillBusy)).rejects.toMatchObject({
      haulKind: 'temporary',
      haulWait: 15,
      message: expect.stringContaining('LINK_TOO_MANY_DOWNLOADS'),
    });
    expect(stillBusy.waits).toEqual([3]);
    expect(stillBusy.requests).toHaveLength(2);
  });
});
