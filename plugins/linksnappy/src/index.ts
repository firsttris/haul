/**
 * LinkSnappy (linksnappy.com), a multihoster: one Elite account downloads from many hosters.
 *
 * Reference: JD LinkSnappyCom $Revision: 52502 $. Downloads are not tested with a real account yet.
 *
 * - `GET /AUTHENTICATE?username=&password=` logs in; the session is a cookie. The API takes the
 *   password only in the URL, so no error message may contain it.
 * - `GET /USERDETAILS`: `expire` (Unix seconds, "expired", "lifetime" or 2177388000 for
 *   lifetime) and `trafficleft` (bytes, or "unlimited").
 * - `GET /FILEHOSTS`: per domain `Status`, `canDownload`, `Quota` and `Usage` (a quota that is no
 *   number is none) and `connlimit`, the connections per file.
 * - `GET /linkgen?genLinks=<JSON>`: `links[0].generated` is the direct link. With `cacheDL`
 *   LinkSnappy fetches the file itself first and the link works only when `/CACHEDLSTATUS?id=<hash>`
 *   says 100 percent.
 */
import type { Ctx } from '@haul/plugin-sdk';
import { AccountError, definePlugin, hosterLink, OfflineError, TemporaryError, WRONG_PASSWORD, withPassword } from '@haul/plugin-sdk';

const API = 'https://linksnappy.com/api';
const LIFETIME = 2177388000;
/** How often and how long to ask for a file LinkSnappy fetches first: 3 minutes in all. */
const CACHE_STEP = 10;
const CACHE_TRIES = 18;

interface Answer<T> {
  status?: string;
  error?: string | false;
  return?: T;
  links?: Generated[];
}

interface Generated {
  status?: string;
  error?: string | false;
  generated?: string;
  cacheDL?: unknown;
  hash?: string;
}

interface Host {
  Status?: string | number;
  canDownload?: string | number;
  Quota?: string | number | null;
  Usage?: string | number;
  connlimit?: string | number;
}

interface User {
  expire?: string | number;
  trafficleft?: number | string;
}

type Hosts = Record<string, Host>;

const both = (text: string) => ({ de: `LinkSnappy: ${text}`, en: `LinkSnappy: ${text}` });

async function api<T>(ctx: Ctx, endpoint: string): Promise<Answer<T>> {
  try {
    const response = await ctx.http.get(API + endpoint, { followRedirects: false, headers: { Accept: 'application/json' } });
    return response.json();
  } catch {
    // Without the cause: it can name the URL, and that of the login carries the password.
    throw new TemporaryError({ de: 'LinkSnappy: API antwortet nicht', en: 'LinkSnappy: API not answering' }, 60);
  }
}

async function login(ctx: Ctx): Promise<User> {
  const existing = await api<User>(ctx, '/USERDETAILS');
  if (existing.status === 'OK' && existing.return) return existing.return;

  const account = ctx.account.get();
  if (!account?.user || !account.secret) {
    throw new AccountError({ de: 'LinkSnappy: Benutzername und Passwort fehlen', en: 'LinkSnappy: user name and password missing' });
  }
  const answer = await api(ctx, `/AUTHENTICATE?username=${encodeURIComponent(account.user)}&password=${encodeURIComponent(account.secret)}`);
  if (answer.status !== 'OK') {
    const why = answer.error ? ` (${answer.error})` : '';
    const message = { de: `LinkSnappy: Anmeldung fehlgeschlagen${why}`, en: `LinkSnappy: login failed${why}` };
    // An AccountError turns the account off; other errors pass (JD: the account rests for 10 minutes).
    if (/username or password/i.test(why)) throw new AccountError(message);
    throw new TemporaryError(message, 10 * 60);
  }
  const user = await api<User>(ctx, '/USERDETAILS');
  if (user.status !== 'OK' || !user.return) {
    throw new TemporaryError({ de: 'LinkSnappy: Account-Daten nicht abrufbar', en: 'LinkSnappy: account details unavailable' }, 60);
  }
  return user.return;
}

function usable(host: Host): boolean {
  const quota = host.Quota == null || host.Quota === '' ? Number.NaN : Number(host.Quota);
  const usedUp = Number.isFinite(quota) && quota <= Number(host.Usage ?? 0);
  return Number(host.Status) === 1 && Number(host.canDownload ?? 1) === 1 && !usedUp;
}

/** The connections per file LinkSnappy allows for the link's hoster; one if it does not say (JD). */
async function connections(ctx: Ctx, link: string): Promise<number> {
  const domain = /^https?:\/\/(?:www\.)?([^/:?#]+)/i.exec(link)?.[1].toLowerCase() ?? '';
  const hosts = (await api<Hosts>(ctx, '/FILEHOSTS')).return ?? {};
  const entry = Object.entries(hosts).find(([host]) => domain === host || domain.endsWith(`.${host}`));
  return Math.max(1, Math.floor(Number(entry?.[1].connlimit)) || 1);
}

/** Throws for what LinkSnappy says about a link (JD handleErrors). */
function fail(error: string): never {
  if (/file not found|file deleted/i.test(error)) throw new OfflineError(both(error));
  if (/account has expired|upgrade to elite/i.test(error)) throw new AccountError(both(error));
  throw new TemporaryError(both(error), 5 * 60);
}

/** Waits until LinkSnappy has fetched the file from the hoster. */
async function cached(ctx: Ctx, hash: string): Promise<void> {
  // let: a loop that waits between the questions
  for (let i = 0; i < CACHE_TRIES; i++) {
    const status = await api<{ percent?: number | string }>(ctx, `/CACHEDLSTATUS?id=${encodeURIComponent(hash)}`);
    if (typeof status.error === 'string' && status.error) fail(status.error);
    // Without a status there is nothing to wait for (JD "Bad cache state").
    if (!status.return || Number(status.return.percent) >= 100) return;
    await ctx.wait(CACHE_STEP);
  }
  throw new TemporaryError({ de: 'LinkSnappy: Datei wird noch vorbereitet', en: 'LinkSnappy: the file is still being prepared' }, 5 * 60);
}

export default definePlugin({
  id: 'linksnappy',
  name: 'LinkSnappy',
  version: 3,
  matches: [],
  domains: ['linksnappy.com'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Benutzername', en: 'User name' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'Benutzername und Passwort von linksnappy.com. Links der Hoster, die LinkSnappy unterstützt, laden dann über LinkSnappy, wenn du kein eigenes Premium-Konto für den Hoster hast. Nötig ist ein Elite-Account.',
      en: 'User name and password of linksnappy.com. Links of the hosters LinkSnappy supports then load through LinkSnappy unless you have a premium account of the hoster itself. Needs an Elite account.',
    },
  },

  async checkAccount(ctx) {
    const user = await login(ctx);
    const expiry = Number(user.expire);
    const lifetime = user.expire === 'lifetime' || expiry === LIFETIME;
    const validUntil = !lifetime && expiry > 0 ? expiry * 1000 : undefined;
    const premium = lifetime || (validUntil ?? 0) > Date.now();
    const list = premium ? (await api<Hosts>(ctx, '/FILEHOSTS')).return : {};
    if (!list) throw new TemporaryError({ de: 'LinkSnappy: Hosterliste nicht abrufbar', en: 'LinkSnappy: list of hosters unavailable' }, 60);
    return {
      valid: true,
      premium,
      validUntil,
      hosts: Object.keys(list).filter((domain) => usable(list[domain])),
      trafficLeft: typeof user.trafficleft === 'number' ? Math.max(0, Math.floor(user.trafficleft)) : undefined,
    };
  },

  async resolve(link, ctx) {
    await login(ctx);
    const generate = async (password?: string): Promise<Generated | typeof WRONG_PASSWORD> => {
      const answer = await api(ctx, `/linkgen?genLinks=${encodeURIComponent(JSON.stringify({ link: hosterLink(link), type: '', linkpass: password }))}`);
      const result = answer.links?.[0];
      const error = result?.error || answer.error;
      if (typeof error === 'string' && /password/i.test(error)) return WRONG_PASSWORD;
      if (result?.status?.toUpperCase() === 'OK' && result.generated) return result;
      if (error) return fail(error);
      throw new TemporaryError({ de: 'LinkSnappy: kein Download-Link erhalten', en: 'LinkSnappy: no download link received' }, 5 * 60);
    };
    const first = await generate();
    const result = first === WRONG_PASSWORD ? await withPassword(ctx, 'LinkSnappy', generate) : first;
    if (result.cacheDL !== undefined && result.hash) await cached(ctx, result.hash);
    return { url: result.generated!, maxConnections: await connections(ctx, link) };
  },
});
