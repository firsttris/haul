/**
 * filejoker.net, an XFileSharing site: free downloads without an account.
 *
 * Reference: JD's FileJokerNet (class file of a JDownloader 2 install, "$Revision: 1085 $",
 * read with javap on 2026-12-17; the source is not public) on XFileSharingProBasicSpecialFilejoker
 * (svn_trunk r54330, mirror 2026-12-17). pyLoad was not consulted. Flow, as the site's page and JD do it:
 * - download1 is the form with `op=download1`; the file name is also in its `fname` field, whole
 *   where the page shortens it with "…" (JD mergeFilenames);
 * - download2 asks for the site's own picture captcha, "xcaptcha" (`/xcaptcha/api.js`): the
 *   script lists the pictures (`var pics`, each with an id `val`), an example picture, the answer
 *   prefix (`text: 'xxxx_' + answer.join('-')`) and the pictures per row. JD stitches them into one
 *   image and asks for the numbers of the matching ones; Haul shows them as a grid to click
 *   (`kind: 'grid'`, the answer is the positions);
 * - the answer `<prefix>_<val>-<val>` is not part of the form: the page posts it to `/ddl` as
 *   `op=captcha1` with `rand`, the numeric `file_id` of the page's script and `lang_id=<answer>1111`
 *   (JD handleCaptcha), and gets "OK" or "ERROR: Wrong captcha"; the form then goes with an empty
 *   `g-recaptcha-response`;
 * - the countdown is `<span … class="alert-success">120</span>` (JD regexWaittime);
 * - "Free downloads are impossible at the moment" is the form `op=payments` instead of the
 *   captcha (JD: ten minutes), "Your download has not finished yet" five (JD checkErrors);
 * - JD: one connection and one free download at a time, no resume without premium.
 * Not taken over: the cookie `ab=2` (JD sets it, the page is the same without), the "Security
 * Verification" page (`op=captcha&id=`, an hCaptcha or reCaptcha, JD handleSecurityVerification)
 * and premium accounts, which Haul handles like any XFS site.
 */
import { definePlugin, HosterLimitError, PluginError, resolveUrl, TemporaryError } from '@haul/plugin-sdk';
import type { FreeStep } from '@haul/plugin-sdk/xfs';
import { createXfsPlugin, DEFAULT_NAMES, DEFAULT_SIZES } from '@haul/plugin-sdk/xfs';

/** What the xcaptcha script (`/xcaptcha/api.js`) tells; `null` if it is not what it was. */
function parseXcaptcha(js: string) {
  const pictures = [...js.matchAll(/url:\s*"([^"]+)",\s*val:\s*"([^"]+)"/g)].map((m) => ({ url: m[1] as string, val: m[2] as string }));
  const prefix = /text:\s*'([^']+)'\s*\+\s*answer\.join\('-'\)/.exec(js)?.[1];
  const example = /src:\s*"(\/xcaptcha\/[^"]+\.png)"/.exec(js)?.[1];
  const columns = Number(/per_row\s*=\s*parseInt\("(\d+)"\)/.exec(js)?.[1] ?? 4);
  return pictures.length && prefix && example ? { pictures, prefix, example, columns } : null;
}

/** The answer the page's script builds from the chosen pictures (`answer.join('-')`). */
function xcaptchaAnswer(prefix: string, vals: string[], positions: string): string {
  const chosen = [...new Set(positions.split(',').map(Number))].filter((n) => n >= 1 && n <= vals.length).sort((a, b) => a - b);
  return `${prefix}${chosen.map((n) => vals[n - 1]).join('-')}`;
}

export default definePlugin({
  ...createXfsPlugin({
    id: 'filejoker',
    name: 'FileJoker',
    version: 4,
    domains: ['filejoker.net'],
    fileIdLength: 12,
    accountRequired: false,
    free: true,
    maxFreeDownloads: 1,
    // JD getMaxChunks: 1 for guests, free accounts and premium.
    freeMaxConnections: 1,
    maxConnections: 1,
    // The `fname` field first: the visible name is shortened with "…" when it is long.
    namePatterns: [/<input[^>]+name=["']fname["'][^>]+value=["']([^"']+)["']/i, /class=["']file-name[^"']*["'][^>]*>\s*([^<]+?)\s*</i, ...DEFAULT_NAMES],
    sizePatterns: [/class=["'][^"']*file-size[^"']*["'][^>]*>\s*([^<]+?)\s*</i, ...DEFAULT_SIZES],
    // JD getDllink (2019-08-21, "Special for novafile.com & filejoker.net"): a link on a `s<n>`
    // or `fs<n>` host, the button `btn btn…`, or a path of 50 to 100 characters (a hash).
    directLinkPatterns: [
      /"(https?:\/\/f?s\d+[^/]+\/[^"]+)"/i,
      /href\s*=\s*"(https?:\/\/[^<>"]+)"\s*class\s*=\s*"btn btn[^"]*"/i,
      /"(https?:\/\/[^/]+\/[a-z0-9]{50,100}\/[^"]+)"/i,
    ],
    checkErrors(html) {
      if (/Free downloads are impossible at the moment/i.test(html)) {
        throw new HosterLimitError(
          { de: 'FileJoker: Free-Downloads sind gerade nicht möglich', en: 'FileJoker: free downloads are not possible at the moment' },
          10 * 60,
        );
      }
      if (/>\s*Your download has not finished yet/i.test(html)) {
        throw new TemporaryError({ de: 'FileJoker: „Your download has not finished yet“', en: 'FileJoker: “Your download has not finished yet”' }, 5 * 60);
      }
    },
    freeHooks: {
      countdown(html) {
        const n = /class=["']alert-success["'][^>]*>\s*(\d+)\s*</i.exec(html)?.[1];
        return n ? Number(n) : undefined;
      },
      async captcha(ctx, page, step: FreeStep, fields) {
        if (!page.body.includes('/xcaptcha/api.js')) return false;
        const site = page.url;
        const script = await ctx.http.get(resolveUrl(site, '/xcaptcha/api.js'), { headers: { Referer: site } });
        const x = parseXcaptcha(script.body);
        const fileId = /file_id["']?\s*:\s*["']?(\d+)/.exec(page.body)?.[1];
        if (!x || !fileId) {
          throw new PluginError('fatal', {
            de: 'FileJoker: Das Bild-Captcha hat sich geändert, das Plugin versteht es nicht mehr',
            en: 'FileJoker: the picture captcha has changed, the plugin no longer understands it',
          });
        }
        ctx.log.info('FileJoker: Bild-Captcha – wartet auf Auswahl');
        const positions = await ctx.captcha.solve({
          kind: 'grid',
          imageUrl: resolveUrl(site, x.example),
          imageUrls: x.pictures.map((p) => resolveUrl(site, p.url)),
          columns: x.columns,
          pageUrl: site,
        });
        const answer = xcaptchaAnswer(
          x.prefix,
          x.pictures.map((p) => p.val),
          positions,
        );
        const res = await ctx.http.post(
          resolveUrl(site, '/ddl'),
          { op: 'captcha1', file_id: fileId, rand: step.fields.rand ?? '', lang_id: `${answer}1111` },
          { headers: { 'X-Requested-With': 'XMLHttpRequest', Referer: site } },
        );
        const said = res.body.trim();
        if (/^ERROR: Wrong captcha/i.test(said)) {
          throw new TemporaryError({ de: 'FileJoker: Captcha falsch', en: 'FileJoker: wrong captcha' });
        }
        if (said.toUpperCase() !== 'OK') {
          throw new TemporaryError({ de: 'FileJoker: Captcha nicht angenommen', en: 'FileJoker: captcha not accepted' });
        }
        // JD: the answer went by Ajax; the form itself carries none.
        fields['g-recaptcha-response'] = '';
        return true;
      },
    },
  }),
  serial: true,
});
