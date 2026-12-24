/**
 * FreeDlink (freedl.ink, frdl.my), an XFileSharing site: free downloads without an account.
 *
 * Reference: JD FreedlInk $Revision: 53890 $ (mirror 2026-12). The site's own API
 * (freedl.ink/pages/api) only knows the files of the API key's owner, so it is not used.
 * Checked live on 2026-12-24: an online file's page and a removed file (HTTP 404); freedl.ink
 * redirects file links to frdl.my. The download after the captcha is not tested, nor is premium.
 *
 * - There is no download1. The page has several download2 forms: `FREE1` is the free one, `F1` and
 *   `F11` sell premium (JD findFormDownload2Free). It goes with `download_free=1`.
 * - An hCaptcha and the countdown `var sec = 60;` (or `seconds.html(60)`, JD regexWaittime).
 */
import { definePlugin, parseForms } from '@haul/plugin-sdk';
import { createXfsPlugin, DEFAULT_NAMES, DEFAULT_SIZES } from '@haul/plugin-sdk/xfs';

export default definePlugin(
  createXfsPlugin({
    id: 'frdl',
    name: 'FreeDlink',
    version: 1,
    domains: ['frdl.my', 'freedl.ink', 'frdl.io', 'frdl.is', 'frdl.to', 'frdl.hk'],
    accountRequired: false,
    free: true,
    // JD getMaxChunks: 1 for guests and free accounts, no limit with premium.
    freeMaxConnections: 1,
    namePatterns: [/<div class="maxtxt">([^<]+)</i, ...DEFAULT_NAMES],
    sizePatterns: [/<span class="badge bg-warning text-dark">([^<]+)</i, ...DEFAULT_SIZES],
    freeHooks: {
      download2(page, _fileId, found) {
        const free = parseForms(page.body).find((form) => /<form[^>]*name="FREE1"/i.test(form.html)) ?? found;
        return free && { fields: { ...free.fields, download_free: '1' }, action: free.action ?? undefined, html: free.html };
      },
      countdown(html) {
        const seconds = /seconds\.html\(\s*(\d+)\s*\)/.exec(html)?.[1] ?? /var sec = (\d+);/.exec(html)?.[1];
        return seconds ? Number(seconds) : undefined;
      },
    },
  }),
);
