import { HosterLimitError, type HttpRequest, OfflineError, type PluginError, pickLang, TemporaryError } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin from '../src/index';

const ID = '1649607e3cc02';
const LINK = `https://k2s.cc/file/${ID}`;
const API = 'https://k2s.cc/api/v2';
const DIRECT = 'https://str-123.filestore.app/abc/def/ghi?temp_url_expires=1&filename=video.mp4&concurrency=1&rate_limit=51200';

const json = (body: unknown, status = 200) => ({ status, body: JSON.stringify(body), headers: { 'content-type': 'application/json' } });
const error = (errorCode: number, message: string, extra: object = {}) => json({ status: 'error', code: 406, message, errorCode, ...extra }, 406);

// Answers recorded from k2s.cc (2026-12-17), the signed parts of the URL cut.
const FILE = {
  id: ID,
  name: 'video.mp4',
  size: 22718619,
  is_available: true,
  access: 'public',
  is_folder: false,
  md5: null,
  isAvailableForFree: true,
  parent_id: null,
};
const info = (file: object = FILE) => json({ status: 'success', code: 200, files: [file] });
const INFO = `POST ${API}/getFilesInfo`;
const GET_URL = `POST ${API}/getUrl`;
const CAPTCHA = `POST ${API}/requestCaptcha`;
const body = (req: HttpRequest) => req.json as Record<string, unknown>;

describe('k2s', () => {
  it('matches the k2s domains and file links only', () => {
    const re = plugin.matches[0];
    for (const url of [
      LINK,
      `https://www.k2s.cc/file/${ID}/video.mp4`,
      `http://keep2share.cc/file/${ID}`,
      `https://k2share.cc/file/${ID}`,
      `https://keep2s.cc/file/info/${ID}`,
      `https://fileboom.me/file/${ID}`,
      `https://fboom.me/file/${ID}`,
      `https://tezfiles.com/file/${ID}`,
      `https://publish2.me/file/${ID}`,
    ]) {
      expect(re.test(url), url).toBe(true);
    }
    // Folders and foreign sites.
    for (const url of [`https://k2s.cc/folder/${ID}`, `https://tezfiles.com/folder/${ID}`, `https://example.com/file/${ID}`]) {
      expect(re.test(url), url).toBe(false);
    }
  });

  it('is a plugin for free downloads, one at a time', () => {
    expect(plugin.accountRequired).toBe(false);
    expect(plugin.serial).toBe(true);
    expect(plugin.maxFreeDownloads).toBe(1);
    expect(plugin.freeParallelAfterSecs).toBe(2 * 3600);
  });
});

describe('k2s link check', () => {
  it('asks each site once for all its links', async () => {
    const files: Record<string, object[]> = {
      'https://k2s.cc': [{ ...FILE, id: 'newid', requested_id: ID }],
      'https://tezfiles.com': [{ ...FILE, id: 'b1b1b1b1b1b1b', name: 'b.rar', is_available: false }],
    };
    const ctx = fakeCtx(
      Object.fromEntries(
        Object.entries(files).map(([site, list]) => [`POST ${site}/api/v2/getFilesInfo`, json({ status: 'success', code: 200, files: list })]),
      ),
    );
    const links = [LINK, 'https://tezfiles.com/file/b1b1b1b1b1b1b', 'https://k2s.cc/file/c1c1c1c1c1c1c'];
    expect(await plugin.checkMany!(links, ctx)).toEqual([{ online: true, name: 'video.mp4', size: 22718619 }, { online: false }, { online: false }]);
    expect(ctx.requests.map(body)).toEqual([{ ids: [ID, 'c1c1c1c1c1c1c'] }, { ids: ['b1b1b1b1b1b1b'] }]);
  });

  it('takes links offline when none of the ids is valid', async () => {
    const ctx = fakeCtx({ [INFO]: error(2, 'Invalid request params') });
    expect(await plugin.checkMany!([LINK, 'https://k2s.cc/file/xxxx'], ctx)).toEqual([{ online: false }, { online: false }]);
  });
});

describe('k2s sister sites', () => {
  it.each([
    ['fboom.me', 'https://fboom.me'],
    ['fileboom.me', 'https://fileboom.me'],
    ['tezfiles.com', 'https://tezfiles.com'],
    ['publish2.me', 'https://tezfiles.com'],
  ])('asks the API of %s at %s', async (domain, site) => {
    const answers = [error(30, 'captcha required'), json({ status: 'success', code: 200, url: DIRECT })];
    const ctx = fakeCtx({
      [`POST ${site}/api/v2/getFilesInfo`]: info(),
      [`POST ${site}/api/v2/requestCaptcha`]: json({ status: 'success', code: 200, challenge: 'c1', captcha_url: `${site}/api/v2/captcha.html?id=c1` }),
      [`POST ${site}/api/v2/getUrl`]: () => answers.shift()!,
    });
    expect((await plugin.resolve(`https://${domain}/file/${ID}`, ctx)).url).toBe(DIRECT);
    expect(ctx.captchas[0]).toMatchObject({ pageUrl: `${site}/file/${ID}` });
  });
});

describe('k2s check', () => {
  it('reads name and size of an online file', async () => {
    const ctx = fakeCtx({
      [INFO]: (req) => {
        expect(body(req)).toEqual({ ids: [ID] });
        return info();
      },
    });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'video.mp4', size: 22718619, hash: undefined });
  });

  it('passes on the MD5 when the API has one', async () => {
    const ctx = fakeCtx({ [INFO]: info({ ...FILE, md5: 'C961184B73EC453916DE23E06CA44A6E' }) });
    expect((await plugin.check!(LINK, ctx)).hash).toEqual({ type: 'md5', value: 'c961184b73ec453916de23e06ca44a6e' });
  });

  it('knows a file that is gone', async () => {
    const gone = { id: 'aaaaaaaaaaaaa', name: null, size: null, is_available: false, access: null, is_folder: null, md5: null };
    expect(await plugin.check!(`https://k2s.cc/file/aaaaaaaaaaaaa`, fakeCtx({ [INFO]: info(gone) }))).toEqual({ online: false });
  });

  it('takes an id the API rejects (HTTP 400) and a folder as offline', async () => {
    const invalid = json({ message: 'Invalid request params', status: 'error', code: 400, errorCode: 2 }, 400);
    expect(await plugin.check!('https://k2s.cc/file/xyz', fakeCtx({ [INFO]: invalid }))).toEqual({ online: false });
    expect(await plugin.check!(LINK, fakeCtx({ [INFO]: info({ ...FILE, is_folder: true }) }))).toEqual({ online: false });
  });

  it('is only temporary when the API is down', async () => {
    const ctx = fakeCtx({ [INFO]: { status: 502, body: '<html>Bad gateway</html>' } });
    await expect(plugin.check!(LINK, ctx)).rejects.toBeInstanceOf(TemporaryError);
  });
});

describe('k2s resolve', () => {
  it('downloads without captcha when the API gives the URL at once', async () => {
    const ctx = fakeCtx({
      [INFO]: info(),
      [GET_URL]: (req) => {
        expect(body(req)).toEqual({ file_id: ID });
        return json({ status: 'success', code: 200, url: DIRECT });
      },
    });
    expect(await plugin.resolve(LINK, ctx)).toEqual({ url: DIRECT, name: 'video.mp4', size: 22718619, hash: undefined, maxConnections: 1 });
    expect(ctx.captchas).toEqual([]);
    expect(ctx.waits).toEqual([]);
  });

  it('asks for the image captcha when the API wants one, then counts down and uses the key', async () => {
    const calls: Record<string, unknown>[] = [];
    const ctx = fakeCtx({
      [INFO]: info(),
      [CAPTCHA]: json({ status: 'success', code: 200, challenge: '52cc6a7cd84a7', captcha_url: 'http://k2s.cc/api/v2/captcha.html?id=52cc6a7cd84a7' }),
      [GET_URL]: (req) => {
        calls.push(body(req));
        if (calls.length === 1) return error(30, 'You need send request for free download with captcha fields');
        if (calls.length === 2) {
          return json({ status: 'success', code: 200, message: 'Captcha accepted, please wait', free_download_key: 'KEY', time_wait: 30 });
        }
        return json({ status: 'success', code: 200, url: DIRECT });
      },
    });
    ctx.captchaToken = 'x7Kp';
    expect((await plugin.resolve(LINK, ctx)).url).toBe(DIRECT);
    expect(calls).toEqual([
      { file_id: ID },
      { file_id: ID, captcha_challenge: '52cc6a7cd84a7', captcha_response: 'x7Kp' },
      { file_id: ID, free_download_key: 'KEY' },
    ]);
    // The picture comes over https, and the captcha belongs to the file's page.
    expect(ctx.captchas).toEqual([{ kind: 'image', imageUrl: 'https://k2s.cc/api/v2/captcha.html?id=52cc6a7cd84a7', pageUrl: LINK }]);
    // JD waits two seconds more than the API says.
    expect(ctx.waits).toEqual([32]);
  });

  it('asks again after a wrong captcha, three times at most', async () => {
    let captchas = 0;
    const ctx = fakeCtx({
      [INFO]: info(),
      [CAPTCHA]: () => json({ status: 'success', code: 200, challenge: `c${++captchas}`, captcha_url: `http://k2s.cc/api/v2/captcha.html?id=c${captchas}` }),
      [GET_URL]: (req) => (body(req).captcha_response ? error(31, 'Invalid captcha code') : error(30, 'captcha required')),
    });
    const err = await plugin.resolve(LINK, ctx).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(TemporaryError);
    expect(ctx.captchas).toHaveLength(3);
  });

  it('does not sit out the free limit between downloads', async () => {
    const ctx = fakeCtx({
      [INFO]: info(),
      [GET_URL]: json({ status: 'success', code: 200, message: 'Captcha accepted, please wait', free_download_key: 'KEY', time_wait: 2400 }),
    });
    const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as HosterLimitError;
    expect(err).toBeInstanceOf(HosterLimitError);
    expect(err.haulWait).toBe(2402);
    expect(ctx.waits).toEqual([]);
  });
});

describe('k2s resolve errors', () => {
  it('waits the time the API names between downloads', async () => {
    const ctx = fakeCtx({
      [INFO]: info(),
      [GET_URL]: error(42, 'Download is not available', { errors: [{ code: 5, timeRemaining: '2521.000000' }] }),
    });
    const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as HosterLimitError;
    expect(err).toBeInstanceOf(HosterLimitError);
    expect(err.haulWait).toBe(2521);
    expect(pickLang(err.message, 'en')).toBe('Keep2Share: waiting for the next download');
  });

  it('holds the hoster back for the hour of its free limit when the traffic is used up', async () => {
    const ctx = fakeCtx({
      [INFO]: info(),
      [GET_URL]: error(21, 'Download is not available', { errors: [{ code: 2, message: 'Traffic limit exceed' }] }),
    });
    const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as HosterLimitError;
    expect(err).toBeInstanceOf(HosterLimitError);
    expect(err.haulWait).toBe(3600);
  });

  it('takes an HTTP 400 answer to a good request as temporary, as JD does', async () => {
    const ctx = fakeCtx({
      [INFO]: info(),
      [GET_URL]: json({ message: 'Invalid request params', status: 'error', code: 400, errorCode: 2 }, 400),
    });
    const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as TemporaryError;
    expect(err).toBeInstanceOf(TemporaryError);
    expect(err.haulWait).toBe(300);
  });

  it('takes a server error of the API (HTTP 5xx with JSON) as temporary', async () => {
    const ctx = fakeCtx({
      [INFO]: info(),
      [GET_URL]: json({ message: 'Internal server error', status: 'error', code: 500 }, 500),
    });
    const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as PluginError;
    expect(err.haulKind).toBe('temporary');
  });

  it('fails for files only premium users get, without trying the captcha', async () => {
    for (const file of [
      { ...FILE, access: 'premium' },
      { ...FILE, isAvailableForFree: false },
    ]) {
      const ctx = fakeCtx({ [INFO]: info(file) });
      const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as PluginError;
      expect(err.haulKind).toBe('fatal');
      expect(pickLang(err.message, 'de')).toContain('Premium');
    }
    const priv = fakeCtx({ [INFO]: info({ ...FILE, access: 'private' }) });
    expect(((await plugin.resolve(LINK, priv).catch((e: unknown) => e)) as PluginError).haulKind).toBe('fatal');
  });

  it('fails when the API says premium only after the captcha', async () => {
    const ctx = fakeCtx({ [INFO]: info(), [GET_URL]: error(42, 'Download not available', { errors: [{ code: 7 }] }) });
    expect(((await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as PluginError).haulKind).toBe('fatal');
  });

  it('is offline when the file is gone', async () => {
    const gone = { id: ID, name: null, size: null, is_available: false, access: null, is_folder: null, md5: null };
    await expect(plugin.resolve(LINK, fakeCtx({ [INFO]: info(gone) }))).rejects.toBeInstanceOf(OfflineError);
    // Gone between the check and the download.
    const ctx = fakeCtx({ [INFO]: info(), [GET_URL]: error(20, 'File not found') });
    await expect(plugin.resolve(LINK, ctx)).rejects.toBeInstanceOf(OfflineError);
  });

  it('recognises a Cloudflare page instead of the API', async () => {
    const page = '<html><head><title>Just a moment...</title></head><body>Checking your browser</body></html>';
    const ctx = fakeCtx({ [INFO]: { status: 403, body: page, headers: { 'cf-mitigated': 'challenge' } } });
    const err = (await plugin.resolve(LINK, ctx).catch((e: unknown) => e)) as TemporaryError;
    expect(err).toBeInstanceOf(TemporaryError);
  });
});
