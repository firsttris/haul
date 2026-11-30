/**
 * megaup.net: free downloads, the middle page behind Cloudflare's browser check.
 *
 * Reference: pyLoad's MegaupNet downloader (0.03); JD lists megaup.net as a YetiShare site with a
 * broken API. Flow seen on the real site 2026-11-30 (pyLoad's obfuscated form is gone):
 *
 * 1. The file page `https://megaup.net/<id>/<name>` (not behind Cloudflare) shows
 *    `<name> (<size>)`, `var seconds = 2;` and, for the end of that countdown, the link
 *    `https://download.megaup.net/?url=<token>`. An unknown id answers 404 "Error - MegaUp".
 * 2. `download.megaup.net` is always behind Cloudflare's browser check (403,
 *    `cf-mitigated: challenge`). A Cloudflare solver passes it (in the core); without one the
 *    download waits with a hint. Behind it: "Download Page - MegaUp", a second countdown
 *    (`countdownTime=0x6`) and the direct link in `#afterdownload`:
 *    `https://megadl.<tld>/download/<name>?download_token=…`.
 * 3. That file server is not behind the check: plain requests, ranges and several connections at
 *    once work, `Content-Disposition` has the name.
 */

import type { Ctx, HttpResponse, Resolved } from '@haul/plugin-sdk';
import { checkCloudflare, decodeHtml, definePlugin, OfflineError, PluginError, parseSize, TemporaryError } from '@haul/plugin-sdk';

const FILE = /^https?:\/\/(?:www\.)?megaup\.net\/([a-z0-9]{20,40})(?:[/?#]|$)/i;
const MIDDLE = /https:\/\/download\.megaup\.net\/\?url=[^'"\s<>]+/;

/** `https://megaup.net/<id>`; the name part is not needed (checked 2026-11-30). */
export function fileUrl(link: string): string | null {
  const id = FILE.exec(link)?.[1];
  return id ? `https://megaup.net/${id}` : null;
}

function mustFileUrl(link: string): string {
  const url = fileUrl(link);
  if (!url) throw new PluginError('fatal', { de: `kein megaup-Datei-Link: ${link}`, en: `not a megaup file link: ${link}` });
  return url;
}

function isOffline(res: HttpResponse): boolean {
  return res.status === 404 || /<title>\s*Error - MegaUp\s*<\/title>/i.test(res.body) || /no longer available/i.test(res.body);
}

/** Name and size: `<strong> Name.rar (19.90 GB) </strong>`, else the title. */
export function fileInfo(html: string): { name?: string; size?: number } {
  const strong = /<strong>\s*([^<]+?)\s+\(([\d.,]+\s*[KMGT]?B)\)\s*<\/strong>/i.exec(html);
  const title = /<title>\s*(.+?)\s+-\s+MegaUp\s*<\/title>/i.exec(html)?.[1];
  const name = strong?.[1] ?? title;
  return { name: name ? decodeHtml(name) : undefined, size: strong ? parseSize(strong[2]) : undefined };
}

/** The direct link on the download page: the "click here" link, else the one in the script. */
export function directLink(html: string): string | undefined {
  const here = /id="afterdownload"[\s\S]*?<a\s+href="(https?:\/\/[^"]+)"/i.exec(html)?.[1];
  return decodeHtml(here ?? /'(https:\/\/megadl\.[a-z]+\/download\/[^']+)'/i.exec(html)?.[1] ?? '') || undefined;
}

async function filePage(ctx: Ctx, url: string): Promise<HttpResponse> {
  const res = await ctx.http.get(url);
  if (isOffline(res)) throw new OfflineError({ de: 'megaup: Datei nicht gefunden', en: 'megaup: file not found' });
  if (res.status >= 500) throw new TemporaryError({ de: `megaup: Serverfehler ${res.status}`, en: `megaup: server error ${res.status}` }, 5 * 60);
  return res;
}

export default definePlugin({
  id: 'megaup',
  name: 'MegaUp',
  version: 1,
  domains: ['megaup.net'],
  matches: [FILE],
  accountRequired: false,

  async check(link, ctx) {
    const res = await ctx.http.get(mustFileUrl(link));
    if (isOffline(res)) return { online: false };
    return { online: true, ...fileInfo(res.body) };
  },

  async resolve(link, ctx): Promise<Resolved> {
    const page = await filePage(ctx, mustFileUrl(link));
    const info = fileInfo(page.body);
    const middle = MIDDLE.exec(page.body)?.[0];
    if (!middle) throw new PluginError('fatal', { de: 'megaup: Download-Link nicht auf der Seite', en: 'megaup: download link missing on the page' });
    await ctx.wait(Number(/var\s+seconds\s*=\s*(\d+)/.exec(page.body)?.[1] ?? 2));

    // Behind Cloudflare's check: the core's solver passes it, else this says how to set one up.
    const download = await ctx.http.get(middle, { headers: { Referer: page.url } });
    checkCloudflare(download, 'megaup');
    if (isOffline(download)) throw new OfflineError({ de: 'megaup: Datei nicht gefunden', en: 'megaup: file not found' });
    const url = directLink(download.body);
    if (!url) throw new PluginError('fatal', { de: 'megaup: kein Direktlink auf der Download-Seite', en: 'megaup: no direct link on the download page' });
    // The page's own countdown before it shows the link (countdownTime=0x6).
    const countdown = /countdownTime\s*=\s*(0x[0-9a-f]+|\d+)/i.exec(download.body)?.[1];
    await ctx.wait(countdown ? Number(countdown) : 6);
    return { url, headers: { Referer: 'https://download.megaup.net/' }, name: info.name, size: info.size };
  },
});
