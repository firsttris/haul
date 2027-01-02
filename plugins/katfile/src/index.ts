/**
 * Katfile, an XFileSharing site: free downloads without an account, premium with one.
 *
 * Reference: JD KatfileCom $Revision: 54010 $ (mirror 2026-12), pyLoad KatfileCom. Checked live on
 * 2026-12-24: the page of a removed file, and that .co, .biz, .ws and .online lead to katfile.com.
 * Free and premium downloads are not tested.
 *
 * - The file page has no form for download1: a script posts the variables `FILE_ID`, `FNAME`,
 *   `REFERER` and `USR_LOGIN` to the page itself (JD findFormDownload1Free, 2026-08).
 * - download2 wants a `device_id`, a random UUID the site keeps in the browser.
 * - The countdown `var estimated_time` counts tenths of a second (JD regexWaittime).
 * - A premium download can ask for a captcha too (JD findFormDownload2Premium).
 * - The account page shows the traffic of the day as "used / max" (JD, 2026-10).
 */
import { definePlugin, match, PluginError, parseSize } from '@haul/plugin-sdk';
import { createXfsPlugin, DEFAULT_OFFLINE } from '@haul/plugin-sdk/xfs';

const variable = (html: string, name: string) => match(html, new RegExp(`var\\s+${name}\\s*=\\s*"([^"]*)"`)) ?? '';

/** A random UUID (version 4), as `crypto.randomUUID` gives the site's script. */
const uuid = () =>
  'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (c) => {
    const n = Math.floor(Math.random() * 16);
    return (c === 'x' ? n : (n & 3) | 8).toString(16);
  });

export default definePlugin(
  createXfsPlugin({
    id: 'katfile',
    name: 'Katfile',
    version: 4,
    domains: ['katfile.com', 'katfile.co', 'katfile.biz', 'katfile.space', 'katfile.ws', 'katfile.vip', 'katfile.online', 'katfile.cloud'],
    accountRequired: false,
    free: true,
    // JD XFSConfigKatfile: default 1 simultaneous free download.
    maxFreeDownloads: 1,
    // JD getMaxChunks: 1 for guests and free accounts, 2 with premium.
    freeMaxConnections: 1,
    maxConnections: 2,
    premiumCaptcha: true,
    scriptNamePattern: /var\s+FNAME\s*=\s*"([^"]+)"/,
    offlinePatterns: [/\/404-remove/i, />\s*The file was deleted by its owner/i, ...DEFAULT_OFFLINE],
    validUntilPatterns: [/until\s*(?:<b>)?\s*(\d{4}-\d{2}-\d{2}\s[\d:]+)\s*</i],
    trafficLeft(html) {
      const [, used, max, unit] = />\s*Traffic available(?:\s*today)?\s*<\/span>\s*<small>\s*([\d.]+)\s*\/\s*([\d.]+)\s*([KMGT]?B)/i.exec(html) ?? [];
      return unit ? Math.max(0, (parseSize(`${max} ${unit}`) ?? 0) - (parseSize(`${used} ${unit}`) ?? 0)) : undefined;
    },
    checkErrors(html, res) {
      if (/>\s*This file is available for Premium/i.test(html) || /[?&]op=registration&redirect=/i.test(res.url)) {
        throw new PluginError('fatal', {
          de: 'Katfile: Datei nur mit Premium-Account ladbar',
          en: 'Katfile: file can only be downloaded with a premium account',
        });
      }
    },
    freeHooks: {
      download1(page) {
        const id = variable(page.body, 'FILE_ID');
        if (!id) return undefined;
        const fields = {
          op: 'download1',
          usr_login: variable(page.body, 'USR_LOGIN'),
          id,
          fname: variable(page.body, 'FNAME'),
          referer: variable(page.body, 'REFERER'),
          method_free: '1',
        };
        return { fields, html: '' };
      },
      download2: (_page, _fileId, found) => found && { ...found, fields: { ...found.fields, device_id: found.fields.device_id || uuid() } },
      countdown(html) {
        const tenths = /var estimated_time = (\d+)/.exec(html)?.[1];
        return tenths ? Math.floor(Number(tenths) / 10) : undefined;
      },
    },
  }),
);
