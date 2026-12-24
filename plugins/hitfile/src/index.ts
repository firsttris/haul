/**
 * Hitfile, premium ("Turbo") only. It is Turbobit's sister site with the same API, login and
 * downloads, see `@haul/plugin-sdk/turbobit`.
 *
 * Reference: JD HitFileNet on TurbobitCore $Revision: 54385 $ (mirror 2026-12) and pyLoad's
 * HitfileNet. Checked against the live API on 2026-12-24: an unknown id and the login's captcha
 * answer as at Turbobit. Not tested with a real account or an online file.
 *
 * - File links have no `.html` (JD downloadurls_need_html_ending) and ids of both cases. The first
 *   path part can also be a page of the site, so JD's list of those is left out here too.
 * - hil.to, hif.to, htfl.net, hitf.to and hitf.cc are the site's short domains; the id stays.
 */
import { createTurbobitPlugin } from '@haul/plugin-sdk/turbobit';

const DOMAINS = ['hitfile.net', 'hil.to', 'hif.to', 'htfl.net', 'hitf.to', 'hitf.cc'];
const HOST = DOMAINS.map((domain) => domain.replaceAll('.', '\\.')).join('|');
const FILE = new RegExp(`^https?://(?:(?:www|new|app|m)\\.)?(?:${HOST})/(?:download/free/)?([a-z0-9]{4,})(?:[/?#]|\\.html|$)`, 'i');
/** Pages of the site (JD getAnnotationUrls). */
const PAGE = /^(?:abuse|download|faq|files|folder|impressum|linkchecker|premium|reseller|rules|rulesdownload|favicon|locale|login|reg|upload)$/i;

export default createTurbobitPlugin({
  id: 'hitfile',
  name: 'Hitfile',
  version: 1,
  domains: DOMAINS,
  link: FILE,
  fileId(link) {
    const id = FILE.exec(link)?.[1];
    return id && !PAGE.test(id) ? id : undefined;
  },
});
