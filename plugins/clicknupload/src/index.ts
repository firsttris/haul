/**
 * ClicknUpload, an XFileSharing site: free downloads without an account, premium with one.
 *
 * Reference: JD ClicknuploadOrg $Revision: 52239 $ (mirror 2026-12), pyLoad ClicknuploadCom.
 * Checked live on 2026-12-24: the page of a removed file. Free and premium downloads are not tested.
 *
 * - The site changes its domain often; links of the old ones keep their file id. clicknupload.click
 *   is the current one (JD), requests go there.
 * - The size is only on the second page, after download1 (JD scanInfo), so a check knows the name.
 */
import { definePlugin } from '@haul/plugin-sdk';
import { createXfsPlugin, DEFAULT_SIZES } from '@haul/plugin-sdk/xfs';

const UPLOAD = [
  'click',
  'to',
  'cc',
  'co',
  'org',
  'com',
  'me',
  'club',
  'online',
  'download',
  'vip',
  'site',
  'xyz',
  'one',
  'name',
  'space',
  'cfd',
  'red',
  'link',
];
const DOWNLOAD = ['org', 'space', 'click', 'link', 'site', 'online', 'cloud', 'cfd'];

export default definePlugin(
  createXfsPlugin({
    id: 'clicknupload',
    name: 'ClicknUpload',
    version: 4,
    domains: [...UPLOAD.map((tld) => `clicknupload.${tld}`), ...DOWNLOAD.map((tld) => `clickndownload.${tld}`)],
    accountRequired: false,
    free: true,
    // JD ClicknuploadOrg: getMaxSimultaneousFreeAnonymousDownloads = 3.
    maxFreeDownloads: 3,
    // JD getMaxChunks: 1 for guests and free accounts, 5 with premium.
    freeMaxConnections: 1,
    maxConnections: 5,
    sizePatterns: [/>\s*size\s*<\/span>\s*<span>([^<]+)<\/span>/i, ...DEFAULT_SIZES],
  }),
);
