import type { HttpRequest } from '@haul/plugin-sdk';
import { fakeCtx } from '@haul/plugin-sdk/testing';
import { describe, expect, it } from 'vitest';
import plugin, { findDownloadLink, parseLink } from '../src/index';

const API = 'https://www.mediafire.com/api/1.5';
const ok = (response: object) => ({ body: JSON.stringify({ response: { result: 'Success', current_api_version: '1.5', ...response } }) });
const INFO = {
  quickkey: 'q1w2e3r4t5y6u7i',
  filename: 'Film.part1.rar',
  size: '104857600',
  privacy: 'public',
  password_protected: 'no',
};
const DL = 'https://download2393.mediafire.com/abcDEF123/q1w2e3r4t5y6u7i/Film.part1.rar';
// Current page: the link base64-encoded on the button (as parsed by mediafire_bulk_downloader).
const PAGE = `<div class="download_link"><a class="input popsok" aria-label="Download file" href="https://www.mediafire.com/download_repair.php?x" id="downloadButton" data-scrambled-url="${Buffer.from(DL).toString('base64')}" rel="nofollow">Download (100MB)</a></div>`;
const LINK = 'https://www.mediafire.com/file/q1w2e3r4t5y6u7i/Film.part1.rar/file';

describe('mediafire links', () => {
  it('recognises the URL forms JD supports', () => {
    expect(parseLink(LINK)).toEqual({ kind: 'file', id: 'q1w2e3r4t5y6u7i' });
    expect(parseLink('https://mediafire.com/download/q1w2e3r4t5y6u7i')).toEqual({ kind: 'file', id: 'q1w2e3r4t5y6u7i' });
    expect(parseLink('https://www.mediafire.com/view/?q1w2e3')).toBeUndefined();
    expect(parseLink('https://www.mediafire.com/download.php?q1w2e3')).toEqual({ kind: 'file', id: 'q1w2e3' });
    expect(parseLink('https://www.mediafire.com/?q1w2e3r4t5y6u7i')).toEqual({ kind: 'file', id: 'q1w2e3r4t5y6u7i' });
    expect(parseLink('https://www.mediafire.com/?abcdefghijklm')).toEqual({ kind: 'folder', key: 'abcdefghijklm' });
    expect(parseLink('https://www.mediafire.com/?abcdefghijklm,q1w2e3')).toEqual({ kind: 'ids', ids: ['abcdefghijklm', 'q1w2e3'] });
    expect(parseLink('https://app.mediafire.com/folder/abcdefghijklm/My+Stuff')).toEqual({ kind: 'folder', key: 'abcdefghijklm' });
    expect(parseLink('https://www.mediafire.com/folder/abcdefghijklm/shared')).toEqual({ kind: 'folder', key: 'abcdefghijklm' });
    expect(parseLink(DL)).toEqual({ kind: 'file', id: 'q1w2e3r4t5y6u7i', direct: DL });
    expect(plugin.matches.some((re) => re.test('https://mfi.re/file/abc'))).toBe(true);
    expect(plugin.matches.some((re) => re.test(DL))).toBe(true);
    expect(plugin.matches.some((re) => re.test('https://example.com/file/abc'))).toBe(false);
  });

  it('names its folder links', () => {
    const folder = (url: string) => plugin.folders!.some((re) => re.test(url));
    for (const url of [
      'https://app.mediafire.com/folder/abcdefghijklm/My+Stuff',
      'https://www.mediafire.com/?sharekey=abcdefghijklm',
      'https://www.mediafire.com/?abcdefghijklm',
      'https://www.mediafire.com/?q1w2e3,q1w2e4',
    ]) {
      expect(folder(url), url).toBe(true);
    }
    for (const url of [LINK, DL, 'https://www.mediafire.com/?q1w2e3r4t5y6u7i', 'https://www.mediafire.com/download.php?q1w2e3']) {
      expect(folder(url), url).toBe(false);
    }
  });

  it('checks many links with one request', async () => {
    const ctx = fakeCtx({
      [`GET ${API}/file/get_info`]: ok({ file_infos: [INFO] }),
      [`POST ${API}/file/get_info`]: ok({ file_infos: [INFO] }),
    });
    const gone = 'https://www.mediafire.com/file/gonegonegone000/x.rar/file';
    expect(await plugin.checkMany!([gone, LINK, 'https://www.mediafire.com/folder/abcdefghijklm'], ctx)).toMatchObject([
      { online: false },
      { online: true, name: 'Film.part1.rar', size: 104857600 },
      null,
    ]);
    expect(ctx.requests).toHaveLength(1);
    expect(JSON.stringify(ctx.requests[0])).toMatch(/gonegonegone000(?:,|%2C)q1w2e3r4t5y6u7i/);
  });

  it('finds the download link in current and older page layouts', () => {
    expect(findDownloadLink(PAGE)).toBe(DL);
    expect(findDownloadLink(`<a class="input" href="${DL}" id="downloadButton">`)).toBe(DL);
    expect(findDownloadLink(`<a aria-label="Download file"\n href="${DL}">`)).toBe(DL);
    expect(findDownloadLink(`<script>var kNO = "${DL}";</script>`)).toBe(DL);
    expect(findDownloadLink(`<p>${DL}</p>`)).toBe(DL);
    expect(findDownloadLink('<html>nothing</html>')).toBeUndefined();
  });
});

describe('mediafire crawl and check', () => {
  it('passes on the SHA-256 of the API (JD HashInfo.parse)', async () => {
    const sha = 'E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855';
    const ctx = fakeCtx({ [`GET ${API}/file/get_info.php`]: ok({ file_info: { ...INFO, hash: sha } }) });
    expect(await plugin.check!(LINK, ctx)).toMatchObject({ hash: { type: 'sha256', value: sha.toLowerCase() } });
    expect((await plugin.crawl!(LINK, ctx)).files[0].hash).toEqual({ type: 'sha256', value: sha.toLowerCase() });
  });

  it('names a single file through the API', async () => {
    const ctx = fakeCtx({ [`GET ${API}/file/get_info.php?quick_key=q1w2e3r4t5y6u7i&response_format=json`]: ok({ file_info: INFO }) });
    expect(await plugin.crawl!(LINK, ctx)).toEqual({ files: [{ url: LINK, name: 'Film.part1.rar', size: 104857600 }] });
    expect(await plugin.check!(LINK, ctx)).toEqual({ online: true, name: 'Film.part1.rar', size: 104857600 });
  });

  it('reports deleted and unknown files as offline', async () => {
    const deleted = fakeCtx({ [`GET ${API}/file/get_info.php`]: ok({ file_info: { ...INFO, delete_date: '2026-01-02 10:00:00' } }) });
    await expect(plugin.crawl!(LINK, deleted)).rejects.toMatchObject({ haulKind: 'offline' });
    const unknown = fakeCtx({
      [`GET ${API}/file/get_info.php`]: {
        status: 403,
        body: JSON.stringify({ response: { action: 'file/get_info', message: 'Unknown or Invalid QuickKey', error: 110, result: 'Error' } }),
      },
    });
    expect((await plugin.check!(LINK, unknown)).online).toBe(false);
    await expect(plugin.resolve(LINK, unknown)).rejects.toMatchObject({ haulKind: 'offline' });
  });

  it('crawls a folder with paging and subfolders', async () => {
    const content = (req: HttpRequest) => {
      const q = new URL(req.url).searchParams;
      const key = q.get('folder_key');
      const type = q.get('content_type');
      const chunk = q.get('chunk');
      if (key === 'abcdefghijklm' && type === 'files' && chunk === '1') return ok({ folder_content: { files: [INFO], more_chunks: 'yes' } });
      if (key === 'abcdefghijklm' && type === 'files' && chunk === '2')
        return ok({
          folder_content: {
            files: [
              { ...INFO, quickkey: 'zzz2', filename: 'Film.part2.rar', size: '10' },
              { ...INFO, quickkey: 'gone1', filename: 'old.txt', delete_date: '2025-05-05 00:00:00' },
            ],
            more_chunks: 'no',
          },
        });
      if (key === 'abcdefghijklm' && type === 'folders')
        return ok({ folder_content: { folders: [{ folderkey: 'subfolder1234', name: 'Extras' }], more_chunks: 'no' } });
      if (key === 'subfolder1234' && type === 'files')
        return ok({ folder_content: { files: [{ ...INFO, quickkey: 'nfo1', filename: 'Film Info.nfo', size: 5 }], more_chunks: 'no' } });
      return ok({ folder_content: { more_chunks: 'no' } });
    };
    const ctx = fakeCtx({
      [`GET ${API}/folder/get_info.php?folder_key=abcdefghijklm`]: ok({ folder_info: { name: 'My Film', file_count: '3', folder_count: '1' } }),
      [`GET ${API}/folder/get_info.php?folder_key=subfolder1234`]: ok({ folder_info: { name: 'Extras' } }),
      [`GET ${API}/folder/get_content.php`]: content,
    });
    const r = await plugin.crawl!('https://www.mediafire.com/folder/abcdefghijklm/My+Film', ctx);
    expect(r.packageName).toBe('My Film');
    expect(r.files).toEqual([
      { url: LINK, name: 'Film.part1.rar', size: 104857600 },
      { url: 'https://www.mediafire.com/file/zzz2/Film.part2.rar/file', name: 'Film.part2.rar', size: 10 },
      { url: 'https://www.mediafire.com/file/nfo1/Film%20Info.nfo/file', name: 'Film Info.nfo', size: 5 },
    ]);
  });

  it('treats an unknown folder as offline', async () => {
    const ctx = fakeCtx({
      [`GET ${API}/folder/get_info.php`]: {
        status: 403,
        body: JSON.stringify({ response: { message: 'Session Token is missing', error: 104, result: 'Error' } }),
      },
    });
    await expect(plugin.crawl!('https://www.mediafire.com/folder/abcdefghijklm', ctx)).rejects.toMatchObject({ haulKind: 'offline' });
  });
});

describe('mediafire resolve', () => {
  const info = { [`GET ${API}/file/get_info.php`]: ok({ file_info: INFO }) };

  it('takes the scrambled link from the file page', async () => {
    const ctx = fakeCtx({ ...info, 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: PAGE } });
    const r = await plugin.resolve(LINK, ctx);
    expect(r).toMatchObject({ url: DL, name: 'Film.part1.rar', size: 104857600, maxConnections: 15 });
    expect(r.headers?.['User-Agent']).toMatch(/Mozilla/);
  });

  it('ticks the checkbox captcha', async () => {
    const captcha = `<form name="form_captcha" method="post" action="/file/q1w2e3r4t5y6u7i">
      <input type="hidden" name="security" value="sec1"><input type="checkbox" id="customCaptchaCheckbox">
      <label for="customCaptchaCheckbox">I'm not a robot</label></form>`;
    const ctx = fakeCtx({
      ...info,
      'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: captcha },
      'POST https://www.mediafire.com/file/q1w2e3r4t5y6u7i': (req) => {
        expect(req.form).toEqual({ security: 'sec1', mf_captcha_response: '1' });
        return { body: PAGE };
      },
    });
    expect((await plugin.resolve(LINK, ctx)).url).toBe(DL);
  });

  it('has the user solve a reCaptcha (JD) and posts it', async () => {
    const ctx = fakeCtx({
      ...info,
      'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': {
        body: '<form name="form_captcha" method="post" action="/file/q1w2e3r4t5y6u7i"><div class="g-recaptcha" data-sitekey="6Lmf"></div></form>',
      },
      'POST https://www.mediafire.com/file/q1w2e3r4t5y6u7i': (req) => {
        expect(req.form?.['g-recaptcha-response']).toBe('CAPTCHA-TOKEN');
        return { body: PAGE };
      },
    });
    expect((await plugin.resolve(LINK, ctx)).url).toBe(DL);
    expect(ctx.captchas[0]).toEqual({ kind: 'recaptcha', siteKey: '6Lmf', pageUrl: 'https://www.mediafire.com/file/q1w2e3r4t5y6u7i' });
  });

  it('switches the User-Agent at the IP limit', async () => {
    const seen: string[] = [];
    const ctx = fakeCtx({
      ...info,
      'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': (req) => {
        seen.push(req.headers!['User-Agent']);
        return { body: seen.length < 3 ? '<script>var limitReachedTTL = 600;</script>' : PAGE };
      },
    });
    const r = await plugin.resolve(LINK, ctx);
    expect(new Set(seen).size).toBe(3);
    // The download uses the User-Agent that got through.
    expect(r.headers?.['User-Agent']).toBe(seen[2]);
  });

  it('reports the IP limit when every User-Agent is blocked', async () => {
    const ctx = fakeCtx({ ...info, 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: 'var limitReachedTTL = 600;' } });
    await expect(plugin.resolve(LINK, ctx)).rejects.toThrow(/Limit dieser IP/);
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulWait: 600, haulScope: 'hoster' });
  });

  it('maps errno pages and temporary pages', async () => {
    const page = (route: object) => fakeCtx({ ...info, 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': route });
    await expect(plugin.resolve(LINK, page({ url: 'https://www.mediafire.com/error.php?errno=320', body: '<html>' }))).rejects.toMatchObject({
      haulKind: 'offline',
    });
    await expect(plugin.resolve(LINK, page({ url: 'https://www.mediafire.com/error.php?errno=999', body: '<html>' }))).rejects.toThrow(/privat/);
    await expect(plugin.resolve(LINK, page({ url: 'https://www.mediafire.com/download_repair.php?flag=9', body: '<html>' }))).rejects.toMatchObject({
      haulKind: 'temporary',
    });
    await expect(plugin.resolve(LINK, page({ body: '<p class="error-title">Temporarily Unavailable</p>' }))).rejects.toMatchObject({
      haulKind: 'temporary',
    });
    await expect(
      plugin.resolve(LINK, page({ url: 'https://www.mediafire.com/file/q1w2e3r4t5y6u7i?session_token=S3cret', body: '<html>nothing</html>' })),
    ).rejects.toThrow(/Download-Link nicht gefunden \(https:\/\/www\.mediafire\.com\/file\/q1w2e3r4t5y6u7i\)/);
  });

  describe('password-protected files (JD handlePW)', () => {
    const PROMPT = `<div class="passwordPrompt"><form name="form_password" method="post" action="">
      <input type="password" name="downloadp"><input type="submit" value="Unlock"></form></div>`;
    const FILE_PAGE = 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i';

    it('asks, and takes the redirect to the download after the right password', async () => {
      const sent: HttpRequest[] = [];
      const ctx = fakeCtx({
        ...info,
        [FILE_PAGE]: { body: PROMPT },
        'POST https://www.mediafire.com/file/q1w2e3r4t5y6u7i': (req) => {
          sent.push(req);
          return req.form!.downloadp === 'right' ? { status: 302, headers: { location: DL } } : { body: PROMPT };
        },
      });
      ctx.passwordAnswers = ['bad', 'right'];
      expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: DL, name: 'Film.part1.rar' });
      expect(sent.map((r) => r.form!.downloadp)).toEqual(['bad', 'right']);
      expect(sent[0].followRedirects).toBe(false);
      expect(ctx.passwordAsks).toEqual([{ wrong: false }, { wrong: true }]);
      expect(ctx.savedPassword).toBe('right');
    });

    it('follows a redirect back to the unlocked file page', async () => {
      let unlocked = false;
      const ctx = fakeCtx({
        ...info,
        [FILE_PAGE]: () => ({ body: unlocked ? PAGE : PROMPT }),
        'POST https://www.mediafire.com/file/q1w2e3r4t5y6u7i': () => {
          unlocked = true;
          return { status: 302, headers: { location: '/file/q1w2e3r4t5y6u7i/Film.part1.rar/file' } };
        },
      });
      ctx.savedPassword = 'right';
      expect((await plugin.resolve(LINK, ctx)).url).toBe(DL);
      expect(ctx.passwordAsks).toEqual([]);
    });

    it('fails after three wrong passwords', async () => {
      const ctx = fakeCtx({ ...info, [FILE_PAGE]: { body: PROMPT }, 'POST https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: PROMPT } });
      ctx.passwordAnswers = ['a', 'b', 'c'];
      await expect(plugin.resolve(LINK, ctx)).rejects.toThrow(/Passwort falsch/);
      expect(ctx.savedPassword).toBeNull();
    });
  });

  it('refuses private and malware files', async () => {
    const priv = fakeCtx({ [`GET ${API}/file/get_info.php`]: ok({ file_info: { ...INFO, privacy: 'private' } }) });
    await expect(plugin.resolve(LINK, priv)).rejects.toThrow(/private Datei/);
    const mal = fakeCtx({ ...info, 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: '<div class="MalwareAdvisory">' } });
    await expect(plugin.resolve(LINK, mal)).rejects.toThrow(/Schadsoftware/);
  });

  it('uses a working direct link without loading the page', async () => {
    const ctx = fakeCtx({ [`HEAD ${DL}`]: { file: true } });
    expect((await plugin.resolve(DL, ctx)).url).toBe(DL);
    expect(ctx.requests).toHaveLength(1);
  });

  it('downloads a hotlinked file page directly', async () => {
    const ctx = fakeCtx({ ...info, 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { file: true } });
    expect((await plugin.resolve(LINK, ctx)).url).toBe('https://www.mediafire.com/file/q1w2e3r4t5y6u7i');
  });
});

describe('mediafire account (JD login / fetchAccountInfo)', () => {
  const acc = { id: 1, user: 'Me@Example.org', secret: 'geheim' };
  const LOGIN_PAGE = `<form id="form_login1" method="post"><input type="hidden" name="security" value=""><input name="login_email"></form>
    <script>var cfg = { security: "sec123" }; mSendDataByPostJSON('/dynamic/client_login/mediafire.php', x);</script>`;
  const routes = (premium: 'yes' | 'no', seen: string[] = []) => ({
    'GET https://www.mediafire.com/login/': { body: LOGIN_PAGE },
    'POST https://www.mediafire.com/dynamic/client_login/mediafire.php': (req: HttpRequest) => {
      expect(req.form).toMatchObject({ login_email: 'Me@Example.org', login_pass: 'geheim', login_remember: 'true', security: 'sec123' });
      return { headers: { 'set-cookie': 'user=abc123; Path=/' }, body: '{}' };
    },
    'GET https://www.mediafire.com/myaccount/': { body: '<script>parent.bqx("0a1b2c3d")</script>' },
    [`GET ${API}/user/get_info.php`]: (req: HttpRequest) => {
      seen.push(req.url);
      return /session_token=0a1b2c3d/.test(req.url)
        ? ok({ user_info: { email: 'me@example.org', premium: premium, bandwidth: '5000' } })
        : { body: JSON.stringify({ response: { result: 'Error', error: 105, message: 'expired' } }) };
    },
  });

  it('logs in through the form and reads premium and traffic', async () => {
    const ctx = fakeCtx(routes('yes'), acc);
    expect(await plugin.checkAccount!(ctx)).toEqual({ valid: true, premium: true, trafficLeft: 5000, message: 'Premium' });
    // The saved session is reused without the form.
    const again = fakeCtx({ [`GET ${API}/user/get_info.php`]: routes('yes')[`GET ${API}/user/get_info.php`] }, acc);
    again.jar.clear();
    for (const [k, v] of ctx.jar) again.jar.set(k, v);
    expect(await plugin.checkAccount!(again)).toMatchObject({ premium: true });
  });

  it('reports wrong credentials', async () => {
    const ctx = fakeCtx({ ...routes('yes'), 'POST https://www.mediafire.com/dynamic/client_login/mediafire.php': { body: '{"error":1}' } }, acc);
    await expect(plugin.checkAccount!(ctx)).rejects.toMatchObject({ haulKind: 'account' });
  });

  it('downloads premium through file/get_links', async () => {
    const ctx = fakeCtx(
      {
        ...routes('yes'),
        [`GET ${API}/file/get_info.php`]: ok({ file_info: INFO }),
        [`GET ${API}/file/get_links.php`]: (req: HttpRequest) => {
          expect(req.url).toContain('link_type=direct_download');
          expect(req.url).toContain('quick_key=q1w2e3r4t5y6u7i');
          return ok({ links: [{ quickkey: 'q1w2e3r4t5y6u7i', direct_download: DL }] });
        },
      },
      acc,
    );
    await plugin.checkAccount!(ctx);
    expect(await plugin.resolve(LINK, ctx)).toMatchObject({ url: DL, name: 'Film.part1.rar' });
  });

  it('downloads like a guest with a free account', async () => {
    const ctx = fakeCtx(
      { ...routes('no'), [`GET ${API}/file/get_info.php`]: ok({ file_info: INFO }), 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: PAGE } },
      acc,
    );
    await plugin.checkAccount!(ctx);
    expect((await plugin.resolve(LINK, ctx)).url).toBe(DL);
  });

  it('keeps a free account off the guest path when free downloads are switched off', async () => {
    const ctx = fakeCtx(
      { ...routes('no'), [`GET ${API}/file/get_info.php`]: ok({ file_info: INFO }), 'GET https://www.mediafire.com/file/q1w2e3r4t5y6u7i': { body: PAGE } },
      acc,
    );
    await plugin.checkAccount!(ctx);
    ctx.freeFallback = false;
    await expect(plugin.resolve(LINK, ctx)).rejects.toMatchObject({ haulKind: 'account' });
  });
});
