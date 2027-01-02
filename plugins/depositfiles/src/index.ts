/**
 * DepositFiles (depositfiles.com, now served from dfiles.com): free downloads without an account.
 *
 * References: JDownloader's DepositFiles.java and pyLoad's DepositfilesCom.py; the page flow
 * below was recorded on the real site 2026-12-17, as a guest, in a browser and with curl.
 *
 * 1. File page `https://dfiles.com/en/files/<id>` (the language prefix fixes the texts, the
 *    other domains redirect there). The name is written by `eval(unescape('%u0064…'))` as
 *    `<b title="name">`, the size is `<div class="file_size">File size: <b>1.00 MB</b>`; a
 *    missing file answers 200 with `<span class="html_download_api-not_exists">`.
 * 2. `POST gateway_result=1` to the same URL is the free button. The answer has the countdown
 *    (`window.new_delay = 5`, 60 seconds in older times) and a page-bound `var fid = '<md5>'`.
 * 3. After the countdown `GET /get_file.php?fid=<fid>` gives the Cloudflare Turnstile form
 *    (site key in `window.CLOUDFLARE_TURNSTILE_SITE_KEY`); with the token as `cf-turnstile-response`
 *    (and `g-recaptcha-response=null`, as the page's own script sends it) the same URL answers the
 *    fragment with `<form id="downloader_file_form" action="https://fileshare<n>.dfiles.com/auth-…-guest/…/name">`.
 *    The auth link is bound to the IP. The form is a POST, a plain GET with ranges works too.
 * 4. Free downloads: one connection (JD getMaxChunks for guests), one download at a time.
 *    The limit pages (`html_download_api-limit_*`) are from JD and pyLoad, not seen live.
 */

import type { Ctx, HttpResponse, Resolved } from '@haul/plugin-sdk';
import { checkAnswered, decodeHtml, definePlugin, HosterLimitError, OfflineError, PluginError, parseSize, TemporaryError } from '@haul/plugin-sdk';

const FILE = /^https?:\/\/(?:www\.)?(?:depositfiles\.(?:com|org)|dfiles\.(?:com|eu|ru))\/(?:[a-z]{2}\/)?files\/([a-z0-9]{6,})(?:[/?#]|$)/i;
const SITE = 'https://dfiles.com';

/** `https://dfiles.com/en/files/<id>`; every domain and language shows the same file. */
export function fileUrl(link: string): string | null {
  const id = FILE.exec(link)?.[1];
  return id ? `${SITE}/en/files/${id}` : null;
}

function mustFileUrl(link: string): string {
  const url = fileUrl(link);
  if (!url) throw new PluginError('fatal', { de: `kein DepositFiles-Link: ${link}`, en: `not a DepositFiles link: ${link}` });
  return url;
}

const isOffline = (html: string): boolean => html.includes('html_download_api-not_exists');

/** The file name script is `eval(unescape('%u0064…'))` around a `document.write` of the name. */
function unescapeScripts(html: string): string {
  return html.replace(/unescape\('((?:%u[0-9A-F]{4})+)'\)/gi, (_, enc: string) =>
    enc.replace(/%u([0-9A-F]{4})/gi, (_m, h: string) => String.fromCharCode(parseInt(h, 16))),
  );
}

export function fileInfo(html: string): { name?: string; size?: number } {
  const text = unescapeScripts(html);
  const name = /class="file_name">[^<]*<b title="([^"]+)"/i.exec(text)?.[1];
  const size = /class="file_size">[^<]*<b>([\d.,]+\s*[KMGT]?B)<\/b>/i.exec(text)?.[1];
  return { name: name ? decodeHtml(name) : undefined, size: size ? parseSize(size) : undefined };
}

/** Limits of free guests; the texts come from JD's DepositFiles.java. */
function checkLimits(html: string): void {
  const wait = Number(/html_download_api-limit_interval">\s*(\d+)\s*</i.exec(html)?.[1]);
  if (wait) throw new HosterLimitError({ de: 'DepositFiles: Limit für kostenlose Downloads erreicht', en: 'DepositFiles: free download limit reached' }, wait);
  if (html.includes('html_download_api-limit_parallel')) {
    throw new HosterLimitError(
      { de: 'DepositFiles: es läuft schon ein Download von dieser IP', en: 'DepositFiles: another download from this IP is running' },
      60,
      { parallel: true },
    );
  }
}

interface Step {
  form?: Record<string, string>;
  referer?: string;
  xhr?: boolean;
  /** The request hands in a solved captcha. */
  solved?: boolean;
}

/** The file's page, or with `init` a step of its download: only the former can say "offline". */
async function page(ctx: Ctx, url: string, init?: Step): Promise<HttpResponse> {
  const headers: Record<string, string> = { Referer: init?.referer ?? url };
  if (init?.xhr) headers['X-Requested-With'] = 'XMLHttpRequest';
  const res = init?.form ? await ctx.http.post(url, init.form, { headers }) : await ctx.http.get(url, { headers });
  if (isOffline(res.body)) return res;
  // A limit names its own wait, whatever the status it comes with.
  if (res.status >= 400) checkLimits(res.body);
  if (init && (init.solved ? res.status >= 400 : res.status === 404 || res.status === 410)) {
    // Without a wait, so that it counts as an attempt: the next one may cost somebody a captcha again.
    throw new TemporaryError({ de: `DepositFiles: Serverfehler ${res.status}`, en: `DepositFiles: server error ${res.status}` });
  }
  checkAnswered(res, 'DepositFiles');
  return res;
}

/** The download link in the fragment `get_file.php` answers with. */
export function downloadLink(html: string): string | undefined {
  return decodeHtml(/<form[^>]+id="downloader_file_form"[^>]+action="(https?:\/\/[^"]+)"/i.exec(html)?.[1] ?? '') || undefined;
}

export default definePlugin({
  id: 'depositfiles',
  name: 'DepositFiles',
  version: 3,
  domains: ['depositfiles.com', 'depositfiles.org', 'dfiles.com', 'dfiles.eu', 'dfiles.ru'],
  matches: [FILE],
  accountRequired: false,
  // Guests get one download at a time from an IP, the next one hits the limit page.
  serial: true,
  maxFreeDownloads: 1,

  async check(link, ctx) {
    const res = await page(ctx, mustFileUrl(link));
    if (isOffline(res.body)) return { online: false };
    return { online: true, ...fileInfo(res.body) };
  },

  async resolve(link, ctx): Promise<Resolved> {
    const url = mustFileUrl(link);
    const file = await page(ctx, url);
    if (isOffline(file.body)) throw new OfflineError({ de: 'DepositFiles: Datei nicht gefunden', en: 'DepositFiles: file not found' });
    const info = fileInfo(file.body);

    const gateway = await page(ctx, url, { form: { gateway_result: '1' } });
    checkLimits(gateway.body);
    const fid = /var\s+fid\s*=\s*'([0-9a-f]+)'/i.exec(gateway.body)?.[1];
    if (!fid) throw new PluginError('fatal', { de: 'DepositFiles: keine Download-ID auf der Seite', en: 'DepositFiles: no download id on the page' });
    await ctx.wait(Number(/new_delay\s*=\s*(\d+)/.exec(gateway.body)?.[1] ?? /id="download_waiter_remain">\s*(\d+)/.exec(gateway.body)?.[1] ?? 60));

    // The first call is what the page's script does at the end of the countdown (`abspeed=0`: no ad blocker).
    const getFile = `${SITE}/get_file.php`;
    let res = await page(ctx, `${getFile}?fid=${fid}&abspeed=0`, { referer: url, xhr: true });
    let direct = downloadLink(res.body);
    if (!direct) {
      checkLimits(res.body);
      const siteKey = /CLOUDFLARE_TURNSTILE_SITE_KEY\s*=\s*'([^']+)'/.exec(gateway.body)?.[1];
      if (!siteKey) throw new PluginError('fatal', { de: 'DepositFiles: unbekannte Prüfung', en: 'DepositFiles: unknown verification' });
      // The user solves the Turnstile in the browser on dfiles.com (docs/captchas.md).
      const token = await ctx.captcha.solve({ kind: 'turnstile', siteKey, pageUrl: url });
      res = await page(ctx, `${getFile}?fid=${fid}&g-recaptcha-response=null&cf-turnstile-response=${encodeURIComponent(token)}`, {
        referer: url,
        xhr: true,
        solved: true,
      });
      direct = downloadLink(res.body);
      if (!direct) {
        checkLimits(res.body);
        throw new TemporaryError({ de: 'DepositFiles: Captcha nicht angenommen', en: 'DepositFiles: captcha not accepted' });
      }
    }
    return { url: direct, headers: { Referer: url }, name: info.name, size: info.size, maxConnections: 1 };
  },
});
