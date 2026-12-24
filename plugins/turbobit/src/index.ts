/**
 * Turbobit, premium ("Turbo") only. The API, the login and the downloads are Hitfile's too, see
 * `@haul/plugin-sdk/turbobit` for them and the references.
 */
import { createTurbobitPlugin } from '@haul/plugin-sdk/turbobit';

const DOMAINS = ['turbobit.net', 'turbo.to', 'turb.to', 'turb.cc', 'trbt.cc', 'turbobit.cc', 'turbobit.pw'];
const HOST = DOMAINS.map((domain) => domain.replaceAll('.', '\\.')).join('|');
const FILE = new RegExp(
  `^https?://(?:(?:www|new|app|cdn|m)\\.)?(?:${HOST})/(?:download/free/([a-z0-9]+)(?:[/?#]|$)|([a-z0-9]+)(?:/[^/?#]+)?\\.html(?:[?#]|$))`,
  'i',
);

export default createTurbobitPlugin({
  id: 'turbobit',
  name: 'Turbobit',
  version: 3,
  domains: DOMAINS,
  link: FILE,
  fileId(link) {
    const match = FILE.exec(link);
    return match?.[1] ?? match?.[2];
  },
});
