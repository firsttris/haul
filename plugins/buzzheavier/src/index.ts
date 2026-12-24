/**
 * BuzzHeavier: free downloads and folders without an account.
 *
 * Reference: JD BuzzheavierCom $Revision: 52799 $ and BuzzheavierComFolder $Revision: 52823 $
 * (mirror 2026-12). The site is behind Cloudflare's browser check, which a Cloudflare solver
 * passes. Checked live on 2026-12-24 with FlareSolverr: a missing file. Online files, folders and
 * downloads are not tested.
 *
 * - Files and folders have the same links; a folder's page has a table with its files.
 * - The page shows name (`<meta name="title">`), size and often a SHA-1.
 * - `/<id>/download`, called as the site's htmx does, names the file's URL in `Hx-Redirect`.
 * - Cloudflare checked Haul's own requests again although they had the solver's clearance, so every
 *   page came from the solver. FlareSolverr 3.5.2 sends no HX headers and returns no response
 *   headers, so `Hx-Redirect` would be missing: a download may only work where the check is off.
 */
import type { CrawledFile, Ctx, HttpResponse } from '@haul/plugin-sdk';
import { checkCloudflare, decodeHtml, definePlugin, match, OfflineError, PluginError, parseSize, resolveUrl, TemporaryError } from '@haul/plugin-sdk';

/** The site's current address (its pages say BZZHR); a solver passes the check here more reliably. */
const SITE = 'https://bzzhr.co';
/** A solver reports a missing file's page with status 200, so its text counts (seen 2026-12-24; the last one is JD's). */
const GONE = /<title>\s*Not Found\s*<\/title>|Whatever lived here has returned to the void|>\s*File Not Found Or Deleted/i;
const LINK = /^https?:\/\/(?:www\.)?(?:buzzheavier\.com|bzzhr\.(?:co|to))\/([a-z0-9]{12})(?:[/?#]|$)/i;
const MAX_DEPTH = 8;

const notFound = () => new OfflineError({ de: 'BuzzHeavier: Datei nicht gefunden', en: 'BuzzHeavier: file not found' });

/** The page of a file or folder, or null when it is gone. */
async function page(ctx: Ctx, link: string): Promise<HttpResponse | null> {
  const id = LINK.exec(link)?.[1];
  if (!id) throw new PluginError('fatal', { de: 'kein BuzzHeavier-Link', en: 'not a BuzzHeavier link' });
  const res = await ctx.http.get(`${SITE}/${id}`);
  checkCloudflare(res, 'BuzzHeavier');
  if (res.status === 404 || /\/notfound$/i.test(res.url) || GONE.test(res.body)) return null;
  if (!res.ok()) throw new TemporaryError(`BuzzHeavier: HTTP ${res.status}`, 5 * 60);
  return res;
}

const titleOf = (html: string) => match(html, /<meta[^>]+name="title"[^>]+content="([^"]+)"/i);

function metadata(html: string) {
  const sha1 = match(html, /SHA-1:?\s*<\/strong>\s*<code>\s*([a-f0-9]{40})/i);
  return {
    name: titleOf(html),
    size: parseSize(match(html, /Size - ([^<|]+?)\s*\|/i)),
    hash: sha1 ? { type: 'sha1' as const, value: sha1.toLowerCase() } : undefined,
  };
}

/** The rows of a folder's table; none on a file's page. */
function rows(html: string): Array<{ url: string; name: string; size?: number }> {
  const table = /<table\b[\s\S]*<\/table>/i.exec(html)?.[0] ?? '';
  return table.split(/<tr\b/i).flatMap((row) => {
    const [, path, name] = /<a\b[^>]*href="(\/[a-z0-9]{12})"[^>]*>([^<]+)<\/a>/i.exec(row) ?? [];
    const size = parseSize(match(row, /<td class="text-center"[^>]*>\s*([\d.,]+\s*[KMGT]?i?B)\s*<\/td>/i));
    return path ? [{ url: SITE + path, name: decodeHtml(name).trim(), size }] : [];
  });
}

async function walk(ctx: Ctx, items: ReturnType<typeof rows>, path: string[]): Promise<CrawledFile[]> {
  const files: CrawledFile[] = [];
  for (const item of items) {
    // A row without a size may be a folder: its page tells.
    const inner = item.size === undefined && path.length < MAX_DEPTH ? rows((await page(ctx, item.url))?.body ?? '') : [];
    if (inner.length) files.push(...(await walk(ctx, inner, [...path, item.name])));
    else files.push({ ...item, path: path.join('/') || undefined });
  }
  return files;
}

export default definePlugin({
  id: 'buzzheavier',
  name: 'BuzzHeavier',
  version: 1,
  domains: ['bzzhr.co', 'buzzheavier.com', 'bzzhr.to'],
  matches: [LINK],
  accountRequired: false,

  async check(link, ctx) {
    const res = await page(ctx, link);
    return res ? { online: true, ...metadata(res.body) } : { online: false };
  },

  async crawl(link, ctx) {
    const res = await page(ctx, link);
    if (!res) throw notFound();
    const items = rows(res.body);
    if (!items.length) return { files: [{ url: link, ...metadata(res.body) }] };
    return { packageName: titleOf(res.body), files: await walk(ctx, items, []) };
  },

  async resolve(link, ctx) {
    const res = await page(ctx, link);
    if (!res) throw notFound();
    const start = resolveUrl(
      res.url,
      match(res.body, /hx-get\s*=\s*"([^"]*download[^"]*)"/i) ?? `${res.url.replace(/[?#].*$/, '').replace(/\/$/, '')}/download`,
    );
    const headers = { 'HX-Request': 'true', 'HX-Current-URL': res.url, Referer: res.url };
    const answer = await ctx.http.get(start, { headers, followRedirects: false });
    checkCloudflare(answer, 'BuzzHeavier');
    const location = answer.header('hx-redirect') ?? (answer.status >= 300 && answer.status < 400 ? answer.header('location') : null);
    if (!location && !answer.file) {
      const http = `HTTP ${answer.status}`;
      throw new TemporaryError({ de: `BuzzHeavier: kein Download-Link erhalten (${http})`, en: `BuzzHeavier: no download link received (${http})` }, 5 * 60);
    }
    // The page's size is rounded, so the file's own counts.
    const { name, hash } = metadata(res.body);
    return { url: location ? resolveUrl(start, location) : start, name, hash, headers: { Referer: res.url } };
  },
});
