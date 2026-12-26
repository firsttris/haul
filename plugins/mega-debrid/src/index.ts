/**
 * Mega-Debrid API: https://www.mega-debrid.eu/index.php?page=api
 * JDownloader MegaDebridEu r54377 and pyLoad MegaDebridEu account 0.38 / downloader 0.60.
 * Use the public host list as JDownloader does and renew rejected tokens as pyLoad does.
 */
import type { Ctx } from '@haul/plugin-sdk';
import { AccountError, definePlugin, hosterLink, memo, query, TemporaryError } from '@haul/plugin-sdk';

const API = 'https://www.mega-debrid.eu/api.php';
const RETRY = 60;

interface Answer {
  response_code: string;
  token?: string;
  vip_end?: number | string;
  hosters?: { status?: string; domains?: string[] }[];
  debridLink?: string;
}

async function api(ctx: Ctx, params: Record<string, string>, form?: Record<string, string>): Promise<Answer> {
  const res = await ctx.http
    .request({
      method: form ? 'POST' : 'GET',
      url: `${API}?${query(params)}`,
      form,
      headers: { Accept: 'application/json' },
      followRedirects: false,
    })
    .catch(() => {
      throw new TemporaryError({ de: 'Mega-Debrid: API nicht erreichbar', en: 'Mega-Debrid: API unreachable' }, RETRY);
    });
  if (res.status === 401 && params.action === 'connectUser') throw invalidLogin();
  if (res.status === 405) throw blockedIp();

  try {
    const answer = res.json<Answer | null>();
    if (answer?.response_code === 'UNALLOWED_IP') throw blockedIp();
    if (typeof answer?.response_code === 'string') return answer;
  } catch (error) {
    if (error instanceof TemporaryError) throw error;
  }

  throw new TemporaryError({ de: 'Mega-Debrid: ungültige API-Antwort', en: 'Mega-Debrid: invalid API response' }, RETRY);
}

function invalidLogin(): AccountError {
  return new AccountError({
    de: 'Mega-Debrid: Benutzername oder Passwort ungültig',
    en: 'Mega-Debrid: invalid username or password',
  });
}

function blockedIp(): TemporaryError {
  return new TemporaryError(
    {
      de: 'Mega-Debrid: IP-Adresse nicht erlaubt. Gib die öffentliche IP-Adresse von Haul in deinem Mega-Debrid-Konto frei.',
      en: "Mega-Debrid: IP address not allowed. Approve Haul's public IP address in your Mega-Debrid account.",
    },
    RETRY,
  );
}

async function login(ctx: Ctx) {
  const account = ctx.account.get();
  if (!account?.user || !account.secret) {
    throw new AccountError({
      de: 'Mega-Debrid: Benutzername und Passwort fehlen',
      en: 'Mega-Debrid: username and password required',
    });
  }

  const answer = await api(ctx, { action: 'connectUser', login: account.user, password: account.secret });
  if (answer.response_code === 'UNKNOWN_USER') throw invalidLogin();
  if (answer.response_code !== 'ok' || !answer.token) {
    throw new TemporaryError({ de: 'Mega-Debrid: Anmeldung fehlgeschlagen', en: 'Mega-Debrid: login failed' }, RETRY);
  }

  const expiry = Number(answer.vip_end) * 1000;
  const validUntil = Number.isSafeInteger(expiry) && expiry > 0 ? expiry : undefined;
  const secondsLeft = Math.ceil(((validUntil ?? 0) - Date.now()) / 1000);
  const token = answer.token;
  memo.set(ctx, API, 'token', encodeURIComponent(token), Math.max(0, secondsLeft));

  return { token, premium: secondsLeft > 0, validUntil };
}

async function premiumToken(ctx: Ctx): Promise<string> {
  const { token, premium } = await login(ctx);
  if (!premium) {
    throw new AccountError({
      de: 'Mega-Debrid: Premium-Konto erforderlich',
      en: 'Mega-Debrid: premium account required',
    });
  }

  return token;
}

export default definePlugin({
  id: 'mega-debrid',
  name: 'Mega-Debrid',
  version: 1,
  matches: [],
  domains: ['mega-debrid.eu'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Benutzername', en: 'Username' },
    secretLabel: { de: 'Passwort', en: 'Password' },
    help: {
      de: 'Benutzername und Passwort für ein Premium-Konto bei mega-debrid.eu.',
      en: 'Username and password for a premium account at mega-debrid.eu.',
    },
  },

  async checkAccount(ctx) {
    const { premium, validUntil } = await login(ctx);
    if (!premium) return { valid: true, premium, validUntil, hosts: [] };

    const answer = await api(ctx, { action: 'getHostersList' });
    if (answer.response_code !== 'ok' || !Array.isArray(answer.hosters)) {
      throw new TemporaryError({ de: 'Mega-Debrid: Hosterliste nicht abrufbar', en: 'Mega-Debrid: host list unavailable' }, RETRY);
    }

    const hosts = answer.hosters
      .filter((host) => host.status?.toLowerCase() === 'up')
      .flatMap((host) => host.domains ?? [])
      .filter((domain): domain is string => typeof domain === 'string' && domain.length > 0);
    return { valid: true, premium, validUntil, hosts };
  },

  async resolve(link, ctx) {
    const cachedToken = memo.get(ctx, API, 'token');
    const token = cachedToken ? decodeURIComponent(cachedToken) : await premiumToken(ctx);

    const originalLink = hosterLink(link);
    const password = await ctx.password.saved();
    const form: Record<string, string> = password ? { link: originalLink, password } : { link: originalLink };
    const generate = (token: string) => api(ctx, { action: 'getLink', token }, form);
    const first = await generate(token);
    const answer = first.response_code === 'TOKEN_ERROR' ? await generate(await premiumToken(ctx)) : first;

    if (answer.response_code === 'UNRESTRICTING_ERROR_1') {
      throw new TemporaryError({ de: 'Mega-Debrid: kein Server für diesen Hoster verfügbar', en: 'Mega-Debrid: no server available for this host' }, RETRY);
    }

    const url = answer.debridLink;
    if (answer.response_code !== 'ok' || typeof url !== 'string' || !/^https?:\/\/[^/\s]/i.test(url)) {
      throw new TemporaryError({ de: 'Mega-Debrid: keinen Download-Link erhalten', en: 'Mega-Debrid: no download link received' }, RETRY);
    }

    return { url };
  },
});
