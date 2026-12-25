/**
 * MdiaLoad (down.mdiaload.com), an XFileSharing site: free downloads without an account.
 *
 * Neither JD's public source nor pyLoad has a plugin for it. Checked live on 2026-12-24:
 * - Every file link, dead or not, redirects to the same landing page and puts the id into a
 *   cookie. So the site's own link checker (`?op=check_files`) tells whether a file is online: a
 *   table row per link, with "Not found!" or the size in the third cell.
 * - mdiaload.com itself is another site now; only the `down` host still has the files.
 * - The landing page leads to the usual download1 and download2 forms. The latter has a Turnstile,
 *   a countdown of 30 seconds and two random numbers (`dons`, `ddon1`) a script fills in.
 * Checked with an own test file up to the captcha.
 */
import type { CheckResult, Ctx } from '@haul/plugin-sdk';
import { definePlugin, match, OfflineError, parseSize, TemporaryError } from '@haul/plugin-sdk';
import { createXfsPlugin, DEFAULT_NAMES } from '@haul/plugin-sdk/xfs';

const SITE = 'https://down.mdiaload.com';
const LINK = /^https?:\/\/down\.mdiaload\.com\/([a-z0-9]{12})(?:\/([^/?#]+))?/i;

const randomUpTo = (max: number) => String(Math.floor(Math.random() * max) + 1);

const base = createXfsPlugin({
  id: 'mdiaload',
  name: 'MdiaLoad',
  version: 2,
  domains: ['down.mdiaload.com'],
  accountRequired: false,
  free: true,
  namePatterns: [/class="url-red">([^<]+)</i, /<h2>\s*Download File ([^<]+)</i, ...DEFAULT_NAMES],
  freeHooks: {
    download2: (_page, _fileId, found) => found && { ...found, fields: { ...found.fields, dons: randomUpTo(1_000_000), ddon1: randomUpTo(2_041_414) } },
  },
});

/** The file name a link ends with, `/<id>/name.zip.html`. */
function nameIn(link: string): string | undefined {
  const name = LINK.exec(link)?.[2]?.replace(/\.html?$/i, '');
  try {
    return name && decodeURIComponent(name);
  } catch {
    return name;
  }
}

async function check(link: string, ctx: Ctx): Promise<CheckResult> {
  const id = LINK.exec(link)?.[1];
  if (!id) return { online: false };
  const list = `${SITE}/${id}`;
  const res = await ctx.http.post(`${SITE}/?op=check_files`, { op: 'check_files', process: 'Check URLs', list });
  const row = [...res.body.matchAll(/<tr\b[^>]*>([\s\S]*?)<\/tr>/gi)].map((m) => m[1]).find((html) => html.includes(id));
  if (!res.ok() || !row) {
    throw new TemporaryError({ de: 'MdiaLoad: Link-Prüfung ohne Ergebnis', en: 'MdiaLoad: link checker without a result' }, 5 * 60);
  }
  if (/not found/i.test(row)) return { online: false };
  return { online: true, name: nameIn(link), size: parseSize(match(row, />\s*([\d.,]+\s*[KMGT]?B)\s*</i)) };
}

export default definePlugin({
  ...base,
  matches: [LINK],
  check,

  async resolve(link, ctx) {
    const file = await check(link, ctx);
    if (!file.online) throw new OfflineError({ de: 'MdiaLoad: Datei nicht gefunden', en: 'MdiaLoad: file not found' });
    const found = await base.resolve(link, ctx);
    return { ...found, name: found.name ?? file.name, size: found.size ?? file.size };
  },
});
