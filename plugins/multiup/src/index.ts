/**
 * MultiUp, a mirror service: a link is turned into the file's links at the real hosters.
 *
 * References: the official API (multiup.io/en/api), JD MultiupOrgCrawler and MultiupOrg (mirror
 * 2026-12), pyLoad MultiUpOrg. Checked live on 2026-12-24: files, a project and unknown links.
 *
 * - `/en/mirror/<hash>` lists the mirrors: `nameHost`, `link` and `validity` (valid, invalid,
 *   unknown) on each button. The API's check-file knows the hosters but not the links.
 * - Mirrors the site knows to be dead and hosters without a Haul plugin are left out (a link
 *   without a plugin would load the hoster's page as the file). The rest comes back without a name,
 *   so that each hoster's plugin checks its own link.
 * - `/project/<hash>` is a list of such files.
 * - The site can ask for a captcha before the mirrors (JD); that has not been seen and is only
 *   reported.
 */
import type { CrawledFile, Ctx } from '@haul/plugin-sdk';
import { decodeHtml, definePlugin, findCaptcha, match, OfflineError, PluginError, TemporaryError } from '@haul/plugin-sdk';

const SITE = 'https://multiup.io';
const HOST = '^https?://(?:www\\.)?(?:multiup\\.(?:io|eu|org)|goflix\\.sbs)';
const PROJECT = new RegExp(`${HOST}/(?:[a-z]{2}/)?project/([a-f0-9]{32})`, 'i');
const FILE = new RegExp(`${HOST}/(?:(?:[a-z]{2}/)?(?:download|mirror)/|(?:[a-z]{2}/)?fichiers/download/|\\?lien=|(?:[a-z]{2}/)?)([a-f0-9]{32})`, 'i');
/** Hosters MultiUp uploads to that Haul has a plugin for. */
const HOSTERS = [
  '1fichier.com',
  'akirabox.com',
  'akirabox.to',
  'alfafile.net',
  'buzzheavier.com',
  'bzzhr.co',
  'bzzhr.to',
  'clicknupload.click',
  'clickndownload.org',
  'datanodes.to',
  'ddownload.com',
  'depositfiles.com',
  'fileboom.me',
  'filejoker.net',
  'filekeeper.net',
  'fileq.net',
  'filer.net',
  'frdl.my',
  'freedl.ink',
  'gofile.io',
  'hitfile.net',
  'ironfiles.net',
  'k2s.cc',
  'katfile.biz',
  'katfile.cloud',
  'katfile.co',
  'katfile.com',
  'katfile.online',
  'katfile.space',
  'katfile.vip',
  'katfile.ws',
  'krakenfiles.com',
  'mediafire.com',
  'mega.nz',
  'megaup.net',
  'nitroflare.com',
  'rapidgator.net',
  'rapidrar.com',
  'send.cm',
  'send.now',
  'tezfiles.com',
  'turbobit.net',
];

const attribute = (tag: string, name: string) => decodeHtml(new RegExp(`\\b${name}="([^"]*)"`, 'i').exec(tag)?.[1] ?? '');

function isSupported(link: string): boolean {
  const host = /^https?:\/\/(?:www\.)?([^/:?#]+)/i.exec(link)?.[1]?.toLowerCase();
  return !!host && HOSTERS.includes(host);
}

async function load(ctx: Ctx, path: string): Promise<string> {
  const res = await ctx.http.get(`${SITE}/en/${path}`);
  if (res.status === 404) throw new OfflineError({ de: 'MultiUp: Datei nicht gefunden', en: 'MultiUp: file not found' });
  if (!res.ok()) throw new TemporaryError(`MultiUp: HTTP ${res.status}`, 5 * 60);
  return res.body;
}

async function mirrors(ctx: Ctx, hash: string): Promise<CrawledFile[]> {
  const html = await load(ctx, `mirror/${hash}`);
  const buttons = [...html.matchAll(/<[a-z]+\b[^>]*\bnameHost="[^>]*>/gi)].map(([tag]) => ({
    link: attribute(tag, 'link'),
    validity: attribute(tag, 'validity'),
  }));
  if (!buttons.length && findCaptcha(html)) {
    throw new TemporaryError(
      { de: 'MultiUp: Captcha vor den Mirrors, noch nicht unterstützt', en: 'MultiUp: captcha before the mirrors, not supported yet' },
      60 * 60,
    );
  }
  const links = buttons.filter(({ link, validity }) => validity !== 'invalid' && isSupported(link)).map(({ link }) => link);
  return [...new Set(links)].map((url) => ({ url }));
}

const noMirror = () =>
  new OfflineError({ de: 'MultiUp: kein Mirror bei einem unterstützten Hoster online', en: 'MultiUp: no mirror online at a supported hoster' });

export default definePlugin({
  id: 'multiup',
  name: 'MultiUp',
  version: 1,
  domains: ['multiup.io', 'multiup.eu', 'multiup.org', 'goflix.sbs'],
  matches: [PROJECT, FILE],
  accountRequired: false,

  async crawl(link, ctx) {
    const project = PROJECT.exec(link)?.[1];
    if (!project) {
      const files = await mirrors(ctx, FILE.exec(link)?.[1] ?? '');
      if (!files.length) throw noMirror();
      return { files };
    }
    const html = await load(ctx, `project/${project}`);
    const hashes = new Set([...html.matchAll(/href="[^"]*\/download\/([a-f0-9]{32})/gi)].map((m) => m[1]));
    const files: CrawledFile[] = [];
    // A file that is gone must not take the rest of the project with it.
    const orNone = (error: unknown): CrawledFile[] => {
      if (error instanceof OfflineError) return [];
      throw error;
    };
    for (const hash of hashes) files.push(...(await mirrors(ctx, hash).catch(orNone)));
    if (!files.length) throw noMirror();
    return { packageName: match(html, /content="Show files in the project (.+?) \([a-f0-9]{32}\)"/i), files };
  },

  async resolve() {
    throw new PluginError('fatal', {
      de: 'MultiUp: Link neu hinzufügen, damit Haul die Mirrors sucht',
      en: 'MultiUp: add the link again so that Haul finds its mirrors',
    });
  },
});
