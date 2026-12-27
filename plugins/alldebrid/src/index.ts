/**
 * AllDebrid (alldebrid.com), a multihoster: one account downloads from many hosters.
 *
 * References: the API v4.1 (https://docs.alldebrid.com/) as pyLoad's AlldebridCom downloader
 * (0.70, 0348cbc) and account (0.48) plugins and JDownloader's AllDebridCom.java (mirror 7849956)
 * use it.
 *
 * - The account is an API key from https://alldebrid.com/apikeys. Every request carries it as
 *   `apikey` and names the client as `agent`, as pyLoad does.
 * - Answers are `{ status: 'success', data }` or `{ status: 'error', error: { code, message } }`.
 * - `GET user`: `user.isPremium`, `user.premiumUntil` (Unix seconds).
 * - `GET hosts`: `hosts` and `streams` (video sites) by name, each with `domains`, `status` (up)
 *   and `type`; pyLoad takes those that are up or free (the video sites with `streams_also`).
 * - `POST link/unlock` with `link` and `password`: `link`, `filename`, `filesize`, `max_chunks`
 *   (pyLoad allows 16 without it).
 * - Video sites: `link/unlock` answers with an empty `link`, an `id` and `streams`, one per quality
 *   (`quality` a number like 1080, `ext`, `filesize`). Haul takes the highest, pyLoad's default
 *   ("Highest"). `POST link/streaming` with `id` and `stream` gives the `link`, or a `delayed` id
 *   while AllDebrid prepares the file: `POST link/delayed` with it is asked every 5 s until it
 *   has a `link` (pyLoad waits without end; Haul gives up after 3 minutes and tries again later).
 *   `link/unlock` answers with such a `delayed` id as well for hosters whose link takes time.
 * - `LINK_PASS_PROTECTED`: the user is asked for the password (three tries, `withPassword`).
 * - `LINK_TOO_MANY_DOWNLOADS`: JDownloader treats it as a per-file temporary error rather than a
 *   5-minute hoster disable (`downloadErrorsFileUnavailable`); hosters like RapidGator can keep a
 *   slot briefly after a transfer ends, so Haul retries `link/unlock` once after 3 s and waits
 *   15 s if still busy.
 * - `LINK_DOWN` is offline (pyLoad); for the other codes the API's own message is shown, and
 *   limits wait, so Haul leaves the hoster to its plugin or another multihoster meanwhile.
 */

import type { AccountInfo, Ctx, Resolved } from '@haul/plugin-sdk';
import { AccountError, definePlugin, hosterLink, OfflineError, query, TemporaryError, WRONG_PASSWORD, withPassword } from '@haul/plugin-sdk';

export const API = 'https://api.alldebrid.com/v4.1';
const AGENT = 'Haul';
const HOUR = 3600;
/** pyLoad's chunk_limit. */
const CONNECTIONS = 16;

interface Answer<T> {
  status?: string;
  data?: T;
  error?: { code?: string; message?: string };
}

interface Stream {
  id?: string;
  quality?: number | string;
  ext?: string;
  filesize?: number;
}

interface Unlocked {
  link?: string;
  id?: string;
  filename?: string;
  filesize?: number;
  max_chunks?: number;
  streams?: Stream[];
  delayed?: string | number;
}

interface Prepared {
  link?: string;
  delayed?: string | number;
  status?: number;
  max_chunks?: number;
}

/** How often and how long to ask for a stream AllDebrid prepares (`link/delayed`). */
const DELAY_STEP = 5;
const DELAY_TRIES = 36;

interface Host {
  domains?: string[];
  status?: boolean;
  type?: string;
}

/** How Haul handles an error code: the account, the file, or a wait for this hoster. */
const ERRORS: Record<string, { account?: boolean; offline?: boolean; wait?: number }> = {
  AUTH_MISSING_APIKEY: { account: true },
  AUTH_BAD_APIKEY: { account: true },
  AUTH_USER_BANNED: { account: true },
  AUTH_BLOCKED: { wait: 12 * HOUR },
  MUST_BE_PREMIUM: { account: true },
  FREE_TRIAL_LIMIT_REACHED: { wait: 12 * HOUR },
  NO_SERVER: { wait: 12 * HOUR },
  LINK_DOWN: { offline: true },
  LINK_HOST_NOT_SUPPORTED: { wait: 12 * HOUR },
  LINK_HOST_UNAVAILABLE: { wait: 15 * 60 },
  LINK_HOST_FULL: { wait: 15 * 60 },
  LINK_HOST_LIMIT_REACHED: { wait: HOUR },
  LINK_TOO_MANY_DOWNLOADS: { wait: 15 },
  LINK_PASS_PROTECTED: { wait: HOUR },
};

/** Throws the SDK error for an API error, with the API's message. */
export function fail(code: string | undefined, message?: string): never {
  const how = code && Object.hasOwn(ERRORS, code) ? ERRORS[code] : {};
  const text = [message, code && `(${code})`].filter(Boolean).join(' ') || 'unknown error';
  const msg = { de: `AllDebrid: ${text}`, en: `AllDebrid: ${text}` };
  if (how.account) throw new AccountError(msg);
  if (how.offline) throw new OfflineError(msg);
  if (code === 'LINK_PASS_PROTECTED') throw new PasswordError(msg, how.wait);
  if (code === 'LINK_TOO_MANY_DOWNLOADS') throw new TooManyDownloadsError(msg, how.wait);
  throw new TemporaryError(msg, how.wait ?? 10 * 60);
}

/** A protected link without the right password: `resolve` asks the user for it. */
class PasswordError extends TemporaryError {}

/** A busy slot (e.g. a hoster still closing the previous transfer): `unlock` retries once briefly. */
class TooManyDownloadsError extends TemporaryError {}

async function api<T>(ctx: Ctx, method: 'GET' | 'POST', path: string, form?: Record<string, string>): Promise<T> {
  const account = ctx.account.get();
  if (!account?.secret) throw new AccountError({ de: 'AllDebrid: API-Key fehlt', en: 'AllDebrid: API key missing' });
  const auth = { agent: AGENT, apikey: account.secret.trim() };
  const res = await ctx.http.request({
    method,
    url: `${API}/${path}?${query(auth)}`,
    headers: { Accept: 'application/json' },
    form,
  });
  let answer: Answer<T>;
  try {
    answer = res.json() as Answer<T>;
  } catch {
    throw new TemporaryError({ de: `AllDebrid: unerwartete Antwort (HTTP ${res.status})`, en: `AllDebrid: unexpected answer (HTTP ${res.status})` }, 5 * 60);
  }
  if (answer?.status !== 'success' || answer.data === undefined) fail(answer?.error?.code, answer?.error?.message);
  return answer.data;
}

/** The domains of the hosters that are up, or free to use (pyLoad's default). */
export function supportedHosts(hosts: Record<string, Host>): string[] {
  const out: string[] = [];
  for (const name of Object.keys(hosts)) {
    const h = hosts[name];
    if (h?.status === true || h?.type === 'free') out.push(...(h.domains ?? []).filter((d) => typeof d === 'string'));
  }
  return out;
}

/** The stream with the highest quality; numbered qualities before others (pyLoad: "Highest"). */
export function bestStream(streams: Stream[]): Stream | undefined {
  const usable = streams.filter((s) => s?.id !== undefined);
  const numbered = usable.filter((s) => typeof s.quality === 'number').sort((a, b) => (b.quality as number) - (a.quality as number));
  return numbered[0] ?? usable[0];
}

/** A link AllDebrid prepares (`delayed`): asked for every 5 s, for up to 3 minutes. */
async function delayedLink(ctx: Ctx, first: Prepared): Promise<Prepared> {
  let prepared = first;
  for (let i = 0; !prepared.link && prepared.delayed !== undefined; i++) {
    if (prepared.status === 3) fail(undefined, 'the link could not be prepared');
    if (i >= DELAY_TRIES) {
      throw new TemporaryError({ de: 'AllDebrid: Link wird noch vorbereitet', en: 'AllDebrid: the link is still being prepared' }, 5 * 60);
    }
    await ctx.wait(DELAY_STEP);
    const delayed = await api<Prepared>(ctx, 'POST', 'link/delayed', { id: String(prepared.delayed) });
    prepared = { ...delayed, delayed: prepared.delayed };
  }
  return prepared;
}

/** A video site's link: the best stream, waited for while AllDebrid prepares it. */
async function streamLink(ctx: Ctx, unlocked: Unlocked): Promise<Resolved> {
  const stream = unlocked.streams ? bestStream(unlocked.streams) : undefined;
  if (!unlocked.id || !stream) fail(undefined, 'no stream to download');
  const prepared = await delayedLink(ctx, await api<Prepared>(ctx, 'POST', 'link/streaming', { id: String(unlocked.id), stream: String(stream.id) }));
  if (!prepared.link) fail(undefined, 'no stream link');
  const ext = stream.ext ? `.${stream.ext.replace(/^\./, '')}` : '';
  const base = unlocked.filename || '';
  return {
    url: prepared.link,
    name: base ? (ext && !base.toLowerCase().endsWith(ext.toLowerCase()) ? base + ext : base) : undefined,
    size: stream.filesize && stream.filesize > 0 ? stream.filesize : undefined,
    maxConnections: prepared.max_chunks && prepared.max_chunks > 0 ? prepared.max_chunks : CONNECTIONS,
  };
}

/** Short pause before one retry on `LINK_TOO_MANY_DOWNLOADS` (e.g. a hoster still closing the previous transfer). */
const BUSY_RETRY_WAIT = 3;

/** `link/unlock` with the download's password; `WRONG_PASSWORD` while the link wants another one. */
async function unlock(ctx: Ctx, link: string, password: string | null): Promise<Unlocked | typeof WRONG_PASSWORD> {
  const form: Record<string, string> = { link: hosterLink(link) };
  if (password) form.password = password;
  const call = () => api<Unlocked>(ctx, 'POST', 'link/unlock', form);
  try {
    try {
      return await call();
    } catch (e) {
      if (!(e instanceof TooManyDownloadsError)) throw e;
      await ctx.wait(BUSY_RETRY_WAIT);
      return await call();
    }
  } catch (e) {
    if (e instanceof PasswordError) return WRONG_PASSWORD;
    throw e;
  }
}

export default definePlugin({
  id: 'alldebrid',
  name: 'AllDebrid',
  version: 3,
  matches: [],
  domains: ['alldebrid.com'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Name (frei wählbar)', en: 'Name (any)' },
    secretLabel: { de: 'API-Key', en: 'API key' },
    help: {
      de: 'Ein API-Key von alldebrid.com/apikeys. Links der Hoster, die AllDebrid unterstützt, laden dann über AllDebrid, wenn du kein eigenes Premium-Konto für den Hoster hast. Videos von Seiten wie YouTube kommen in der besten Qualität.',
      en: 'An API key from alldebrid.com/apikeys. Links of the hosters AllDebrid supports then load through AllDebrid unless you have a premium account of the hoster itself. Videos from sites like YouTube come in the best quality.',
    },
  },

  async resolve(link: string, ctx: Ctx): Promise<Resolved> {
    const saved = await ctx.password.saved();
    let r = await unlock(ctx, link, saved);
    if (r === WRONG_PASSWORD) r = await withPassword(ctx, 'AllDebrid', (password) => unlock(ctx, link, password));
    // A hoster's link AllDebrid still generates: `delayed` as with streams.
    if (!r.link && r.delayed !== undefined) r.link = (await delayedLink(ctx, { delayed: r.delayed })).link;
    if (!r.link) return streamLink(ctx, r);
    return {
      url: r.link,
      name: r.filename || undefined,
      size: r.filesize && r.filesize > 0 ? r.filesize : undefined,
      maxConnections: r.max_chunks && r.max_chunks > 0 ? r.max_chunks : CONNECTIONS,
    };
  },

  async checkAccount(ctx: Ctx): Promise<AccountInfo> {
    const { user } = await api<{ user?: { isPremium?: boolean; premiumUntil?: number } }>(ctx, 'GET', 'user');
    const premium = user?.isPremium === true;
    const until = user?.premiumUntil;
    const { hosts, streams } = await api<{ hosts?: Record<string, Host>; streams?: Record<string, Host> }>(ctx, 'GET', 'hosts');
    return {
      valid: true,
      premium,
      validUntil: premium && until && until > 0 ? until * 1000 : undefined,
      hosts: [...supportedHosts(hosts ?? {}), ...supportedHosts(streams ?? {})],
    };
  },
});
