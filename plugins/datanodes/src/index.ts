/**
 * datanodes.to, an XFileSharing site: free downloads without an account.
 *
 * Reference: JD's DatanodesTo.java (r53121, mirror 2026-09-28) on XFileSharingProBasic:
 * - download1 is the form `downloadForm`;
 * - download2 gets `g_captch__a=1`; when the page builds it with JavaScript, JD writes it
 *   itself from `rand="…"`, `dl-token="…"` and `captcha-html="…"`;
 * - the countdown is the attribute `countdown="N"`;
 * - the answer to download2 can be JSON `{"url": …}` (possibly URL-encoded, with line breaks);
 * - a simple referer protection: every request says it comes from https://datanodes.to/users;
 * - "Not allowed from domain you're coming from", and "/premium" without any download form
 *   means premium only;
 * - no plugin connection limit (JD getMaxChunks 0; JD's default is one per file, so one for
 *   free downloads here);
 * - captchas (JD handleCaptcha): `g-recaptcha-response` in the page means reCaptcha v2, which the
 *   user solves in the browser; its key may also come from a script (`grecaptcha.render`), which
 *   the XFS base searches then. Anything else goes the XFS default way.
 * - download1 without a `method_free` value gets "Free Download" (JD findFormDownload1Free);
 *   the XFS base does that for every site.
 * Beyond JD (browser request of 2026-09-30, the page's own script): the last post goes with
 * `x-dn-dl: 1`, `Origin`, `Referer: …/download` and an Accept of any type; Haul got "Free downloads
 * are only available through your web browser" while sending none of them. Its `referer` field is
 * the page's `referer="…"` (JD: the page URL), and it has no `g-recaptcha-response` next to the
 * Turnstile token (JD sends both).
 * Not taken over: JD gives Datanodes a random User-Agent (`UserAgents.generate()`, no reason in
 * the source; the only JD plugin that does so).
 */
import { decodeHtml, definePlugin, HosterLimitError, match, PluginError, parseForms } from '@haul/plugin-sdk';
import type { FreeStep } from '@haul/plugin-sdk/xfs';
import { createXfsPlugin, parseWait } from '@haul/plugin-sdk/xfs';

const SITE = 'https://datanodes.to';

export default definePlugin(
  createXfsPlugin({
    id: 'datanodes',
    name: 'Datanodes',
    version: 14,
    domains: ['datanodes.to'],
    fileIdLength: 12,
    accountRequired: false,
    free: true,
    // JD getMaxChunks 0: no plugin limit, JD's own default is one connection per file
    // (GeneralSettings.getMaxChunksPerFile = 1); free servers often refuse a second (503).
    freeMaxConnections: 1,
    maxConnections: 16,
    headers: { Referer: `${SITE}/users` },
    // JD scanInfo 2026-04-20, then the XFS defaults.
    namePatterns: [
      /file-actions link="https?:\/\/[^/]+\/[a-z0-9]{12}\/([^/"]+)"/i,
      /class=["']file-info-name["'][^>]*>([^<]+)</i,
      /<input[^>]+name=["']fname["'][^>]+value=["']([^"']+)["']/i,
      /<h1[^>]*class=["'][^"']*file[^"']*["'][^>]*>([^<]+)</i,
      /<title>\s*Download\s+([^<]+?)\s*<\/title>/i,
    ],
    checkErrors(html, _res, premium) {
      if (/Free downloads are only available through your web browser/i.test(html)) {
        throw new PluginError('fatal', {
          de: 'Datanodes: Free-Downloads nur im Browser („only available through your web browser“)',
          en: 'Datanodes: free downloads only in the browser (“only available through your web browser”)',
        });
      }
      if (/>\s*Not allowed from domain you/i.test(html)) {
        throw new PluginError('fatal', {
          de: 'Datanodes: „Not allowed from domain you’re coming from“',
          en: 'Datanodes: “Not allowed from domain you’re coming from”',
        });
      }
      // With a premium account neither fits: the premium link is on every page.
      if (premium) return;
      // JD isPremiumOnly: a /premium link and no download form at all. Limit pages look the
      // same (the premium link is on every page), so they are told apart first: JD checks
      // premium-only after the limits.
      const forms = parseForms(html);
      const hasDownloadForm = forms.some((f) => /id=["']downloadForm["']/i.test(f.html) || (f.fields.op ?? '').startsWith('download'));
      if (/\/premium/i.test(html) && !hasDownloadForm && !/countdown="\d+"/i.test(html)) {
        const limit = match(
          html,
          />\s*((?:You have reached the download[- ]limit|Download[- ]limit reached|You have to wait|[^<>]*\ball (?:download )?slots\b|[^<>]*\bslots? (?:are )?(?:full|in use))[^<>]*)/i,
        );
        if (limit) {
          throw new HosterLimitError(
            { de: `Datanodes: Download-Limit („${limit}“)`, en: `Datanodes: download limit (“${limit}”)` },
            /\d+\s*(?:sec|min|hour|day)/i.test(limit) ? parseWait(limit) : 15 * 60,
          );
        }
        throw new PluginError('fatal', { de: 'Datanodes: nur mit Premium', en: 'Datanodes: premium only' });
      }
    },
    freeHooks: {
      download1(page) {
        const form =
          parseForms(page.body).find((f) => /id=["']downloadForm["']/i.test(f.html)) ?? parseForms(page.body).find((f) => f.fields.op === 'download1');
        return form && { fields: { ...form.fields }, action: form.action ?? undefined, html: form.html };
      },
      download2(page, fileId, found): FreeStep | undefined {
        if (found) return { ...found, fields: { ...found.fields, g_captch__a: '1' } };
        // JD: the form comes via JavaScript; with a countdown on the page, build it.
        if (!/countdown="\d+"/i.test(page.body)) return undefined;
        const rand = /rand="([^"]+)"/i.exec(page.body)?.[1] ?? '';
        const token = /dl-token="([^"]+)"/i.exec(page.body)?.[1];
        // JD `captcha-html="(.*?)"`; the attribute spans several lines (2026-09: Turnstile script
        // and widget), so read up to the closing quote instead of to the end of the line.
        const captcha = /captcha-html="([^"]*)"/i.exec(page.body)?.[1];
        const referer = /\sreferer="([^"]*)"/i.exec(page.body)?.[1];
        const fields: Record<string, string> = {
          op: 'download2',
          g_captch__a: '1',
          id: fileId,
          rand,
          ...(token ? { dl_token: token } : {}),
          referer: referer !== undefined ? decodeHtml(referer) : page.url,
          method_free: 'Free Download >>',
          method_premium: '',
        };
        const html = captcha ? decodeHtml(captcha) : '';
        return {
          fields,
          html,
          headers: { 'x-dn-dl': '1', Origin: SITE, Referer: `${SITE}/download`, Accept: '*/*' },
          // Only the copy of a Turnstile token; with a reCaptcha, it is the answer itself.
          omit: /cf-turnstile/i.test(html) ? ['g-recaptcha-response'] : undefined,
        };
      },
      countdown: (html) => {
        const n = /countdown="(\d+)"/i.exec(html)?.[1];
        return n ? Number(n) : undefined;
      },
      directLink(res) {
        const body = res.body.trim();
        if (!body.startsWith('{')) return undefined;
        try {
          let url = (JSON.parse(body) as { url?: string }).url;
          if (!url) return undefined;
          if (/^https%3A%2F/i.test(url)) url = decodeURIComponent(url);
          return url.replace(/[\r\n]/g, '');
        } catch {
          return undefined;
        }
      },
    },
  }),
);
