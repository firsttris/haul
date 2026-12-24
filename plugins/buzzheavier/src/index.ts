/**
 * BuzzHeavier: free downloads and folders without an account.
 *
 * Reference: JD BuzzheavierCom $Revision: 52799 $ and BuzzheavierComFolder $Revision: 52823 $
 * (mirror 2026-12). The site is behind Cloudflare's browser check, which a Cloudflare solver
 * passes. Checked live on 2026-12-24 with FlareSolverr: an own test file and a missing one. Folders
 * are not tested.
 *
 * - Files and folders have the same links; a folder's page has a table with its files.
 * - The page shows name (`<meta name="title">`), size, MD5 and SHA-256 (JD's version: a SHA-1).
 * - `/<id>/download`, called as the site's htmx does, names the file's URL in `Hx-Redirect`.
 * - Cloudflare checked Haul's own requests again although they had the solver's clearance, so every
 *   page came from the solver. FlareSolverr 3.5.2 sends no HX headers and returns no response
 *   headers, and it fails itself on the download's address: downloads only work where the check is off.
 */
import type { CrawledFile, Ctx, FileHash, HttpResponse } from '@haul/plugin-sdk';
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

/** The checksum of the page: SHA-256 and MD5 now, SHA-1 in JD's version of it. */
function hashOf(html: string): FileHash | undefined {
  const kinds: Array<[FileHash['type'], string, number]> = [
    ['sha256', 'SHA-256', 64],
    ['sha1', 'SHA-1', 40],
    ['md5', 'MD5', 32],
  ];
  return kinds.flatMap(([type, label, length]) => {
    const value = match(html, new RegExp(`${label}:?\\s*</strong>\\s*<code[^>]*>\\s*([a-f0-9]{${length}})\\b`, 'i'));
    return value ? [{ type, value: value.toLowerCase() }] : [];
  })[0];
}

const metadata = (html: string) => ({
  name: titleOf(html),
  size: parseSize(match(html, /<span class="size">([^<]+)</i, /Size - ([^<|]+?)\s*\|/i)),
  hash: hashOf(html),
});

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

/**
 * The answer that names the file. The core hands it to the solver when Cloudflare checks it, which
 * then fails: there is no page to show. Trying again would not change that.
 */
async function downloadPage(ctx: Ctx, url: string, headers: Record<string, string>): Promise<HttpResponse> {
  try {
    return await ctx.http.get(url, { headers, followRedirects: false });
  } catch (error) {
    if (!/Cloudflare/i.test(String(error))) throw error;
    throw new PluginError('fatal', {
      de: 'BuzzHeavier: Cloudflare sperrt den Download, auch der Solver kam nicht durch. Lade die Datei im Browser.',
      en: 'BuzzHeavier: Cloudflare blocks the download, the solver did not get through either. Download the file in the browser.',
    });
  }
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
    const answer = await downloadPage(ctx, start, headers);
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
