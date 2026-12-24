/**
 * AkiraBox: free downloads without an account.
 *
 * References: the official API (akirabox.to/developers, read on 2026-12-24) for the check, and the
 * site's own script for the rest; neither JD nor pyLoad has a plugin. Checked live on 2026-12-24:
 * the check, a folder of two pages, and that the download call asks for its captcha. The download
 * after the captcha is not tested.
 *
 * - `GET /api/files?url=<file link>`: `{ status, name, size: "1.97 GB" }`, HTTP 404 when it is gone.
 * - `POST /api/files/<id>/download` with `{}`: `{ url }`, or `{ captcha: true }`. Then a Turnstile
 *   token goes along as `captcha`.
 * - A folder page carries its items as JSON inside Next.js's `self.__next_f.push([1, "…"])`, 20 per
 *   `?page=`.
 */
import type { CrawledFile, Ctx } from '@haul/plugin-sdk';
import { definePlugin, match, OfflineError, PluginError, parseSize, TemporaryError } from '@haul/plugin-sdk';

const SITE = 'https://akirabox.to';
const LINK = /^https?:\/\/(?:www\.)?akirabox\.(?:com|to)\/([a-z0-9]+)\/(file|folder)(?:[/?#]|$)/i;
/** The Turnstile of the download button (the site's script). */
const SITE_KEY = '0x4AAAAAAFCEoSHFCWK4n32K';
const MAX_PAGES = 100;
const MAX_DEPTH = 8;

interface Download {
  url?: string;
  captcha?: boolean;
  error?: string;
}

const notFound = () => new OfflineError({ de: 'AkiraBox: Datei nicht gefunden', en: 'AkiraBox: file not found' });

function target(link: string): { id: string; folder: boolean } {
  const [, id, kind] = LINK.exec(link) ?? [];
  if (!id) throw new PluginError('fatal', { de: 'kein AkiraBox-Link', en: 'not an AkiraBox link' });
  return { id, folder: kind.toLowerCase() === 'folder' };
}

const filePage = (id: string) => `${SITE}/${id}/file`;

async function info(ctx: Ctx, id: string): Promise<{ name?: string; size?: number } | null> {
  const res = await ctx.http.get(`${SITE}/api/files?url=${encodeURIComponent(filePage(id))}`);
  if (res.status === 404) return null;
  if (!res.ok()) throw new TemporaryError(`AkiraBox: HTTP ${res.status}`, 5 * 60);
  const file = res.json<{ name?: string; size?: string }>();
  return { name: file.name, size: parseSize(file.size) };
}

async function download(ctx: Ctx, id: string, body: { captcha?: string }): Promise<Download> {
  const res = await ctx.http.post(`${SITE}/api/files/${id}/download`, null, { json: body, headers: { Referer: filePage(id) } });
  if (res.status === 404) throw notFound();
  try {
    return res.json<Download>();
  } catch {
    throw new TemporaryError(`AkiraBox: HTTP ${res.status}`, 5 * 60);
  }
}

interface Item {
  id: string;
  name: string;
  size?: number;
  folder: boolean;
}

/** The JSON text of a page, from the strings its scripts push. */
const pageData = (html: string) => [...html.matchAll(/self\.__next_f\.push\(\[1,("(?:[^"\\]|\\.)*")\]\)/g)].map((m) => JSON.parse(m[1]) as string).join('');

const STRING = '"(?:[^"\\\\]|\\\\.)*"';
const ITEM = new RegExp(
  `\\{"id":"([A-Za-z0-9]+)","numericId":\\d+,"name":(${STRING}),"extension":(${STRING}|null),"size":(\\d+|null),"kind":"(file|folder)"`,
  'g',
);

const itemsIn = (data: string): Item[] =>
  [...data.matchAll(ITEM)].map(([, id, name, extension, size, kind]) => {
    const ending = JSON.parse(extension) as string | null;
    const folder = kind === 'folder';
    return { id, name: `${JSON.parse(name)}${ending && !folder ? `.${ending}` : ''}`, size: size === 'null' || folder ? undefined : Number(size), folder };
  });

async function folderPage(ctx: Ctx, id: string, page: number) {
  const res = await ctx.http.get(`${SITE}/${id}/folder${page > 1 ? `?page=${page}` : ''}`);
  if (res.status === 404) throw new OfflineError({ de: 'AkiraBox: Ordner nicht gefunden', en: 'AkiraBox: folder not found' });
  if (!res.ok()) throw new TemporaryError(`AkiraBox: HTTP ${res.status}`, 5 * 60);
  const data = pageData(res.body);
  const [, total, perPage] = /"total":(\d+),"page":\d+,"perPage":(\d+)/.exec(data) ?? [];
  return {
    title: match(res.body, /<title>([^<]*?)\s*·\s*AkiraBox\s*<\/title>/i),
    items: itemsIn(data),
    pages: total ? Math.min(MAX_PAGES, Math.ceil(Number(total) / Number(perPage))) : 1,
  };
}

async function walk(ctx: Ctx, id: string, path: string[]): Promise<{ title?: string; files: CrawledFile[] }> {
  const first = await folderPage(ctx, id, 1);
  const items = [...first.items];
  for (const page of Array.from({ length: Math.max(0, first.pages - 1) }, (_, i) => i + 2)) items.push(...(await folderPage(ctx, id, page)).items);
  const files: CrawledFile[] = [];
  for (const item of items) {
    if (!item.folder) files.push({ url: filePage(item.id), name: item.name, size: item.size, path: path.join('/') || undefined });
    else if (path.length < MAX_DEPTH) files.push(...(await walk(ctx, item.id, [...path, item.name])).files);
  }
  return { title: first.title, files };
}

export default definePlugin({
  id: 'akirabox',
  name: 'AkiraBox',
  version: 1,
  domains: ['akirabox.to', 'akirabox.com'],
  matches: [LINK],
  accountRequired: false,

  async check(link, ctx) {
    const file = await info(ctx, target(link).id);
    return file ? { online: true, ...file } : { online: false };
  },

  async crawl(link, ctx) {
    const { id, folder } = target(link);
    if (!folder) return { files: [{ url: link }] };
    const { title, files } = await walk(ctx, id, []);
    if (!files.length) throw new OfflineError({ de: 'AkiraBox: Ordner ist leer', en: 'AkiraBox: folder is empty' });
    return { packageName: title, files };
  },

  async resolve(link, ctx) {
    const { id } = target(link);
    const file = await info(ctx, id);
    if (!file) throw notFound();
    const first = await download(ctx, id, {});
    const answer = first.captcha
      ? await download(ctx, id, { captcha: await ctx.captcha.solve({ kind: 'turnstile', siteKey: SITE_KEY, pageUrl: filePage(id) }) })
      : first;
    if (answer.url) return { url: answer.url, name: file.name };
    if (answer.captcha) throw new TemporaryError({ de: 'AkiraBox: Captcha nicht angenommen', en: 'AkiraBox: captcha not accepted' });
    const reason = answer.error ?? '';
    throw new TemporaryError({ de: `AkiraBox: kein Download-Link erhalten (${reason})`, en: `AkiraBox: no download link received (${reason})` }, 5 * 60);
  },
});
