import type { Ctx } from '@haul/plugin-sdk';
import { AccountError, definePlugin, TemporaryError, WRONG_PASSWORD, withPassword } from '@haul/plugin-sdk';

const API = 'https://linksnappy.com/api';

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
}

interface Host {
  Status?: string | number;
  canDownload?: string | number;
  Quota?: string | number;
  Usage?: string | number;
}

async function api<T>(ctx: Ctx, endpoint: string): Promise<Answer<T>> {
  try {
    const response = await ctx.http.get(API + endpoint, { followRedirects: false, headers: { Accept: 'application/json' } });
    return response.json();
  } catch {
    // The authentication endpoint carries credentials in the query string.
    throw new TemporaryError('LinkSnappy API unavailable', 60);
  }
}

async function login(ctx: Ctx) {
  type User = { expire?: string | number; trafficleft?: number | string };
  const existing = await api<User>(ctx, '/USERDETAILS');
  if (existing.status === 'OK' && existing.return) return existing.return;

  const account = ctx.account.get();
  if (!account?.user || !account.secret) throw new AccountError('LinkSnappy requires account credentials');
  const login = await api(ctx, `/AUTHENTICATE?username=${encodeURIComponent(account.user)}&password=${encodeURIComponent(account.secret)}`);
  if (login.status !== 'OK') throw new AccountError('LinkSnappy rejected the login. Check your credentials and any email verification request.');

  const user = await api<User>(ctx, '/USERDETAILS');
  if (user.status !== 'OK' || !user.return) throw new TemporaryError('LinkSnappy account details unavailable', 60);
  return user.return;
}

export default definePlugin({
  id: 'linksnappy',
  name: 'LinkSnappy',
  version: 1,
  matches: [],
  domains: ['linksnappy.com'],
  multihoster: true,
  accountRequired: true,
  account: {
    userLabel: { de: 'Benutzername', en: 'Username' },
    secretLabel: { de: 'Passwort', en: 'Password' },
  },
  async checkAccount(ctx) {
    const user = await login(ctx);
    const expiry = Number(user.expire);
    const validUntil = Number.isFinite(expiry) && expiry > 0 && expiry !== 2177388000 ? expiry * 1000 : undefined;
    const premium = user.expire === 'lifetime' || expiry === 2177388000 || (validUntil ?? 0) > Date.now();
    const hosts: string[] = [];
    if (premium) {
      const answer = await api<Record<string, Host>>(ctx, '/FILEHOSTS');
      if (answer.status !== 'OK' || !answer.return) throw new TemporaryError('LinkSnappy host list unavailable', 60);
      for (const [domain, host] of Object.entries(answer.return)) {
        const quota = Number(host.Quota);
        if (Number(host.Status) !== 1 || Number(host.canDownload ?? 1) !== 1) continue;
        if (Number.isFinite(quota) && quota >= 0 && quota <= Number(host.Usage ?? 0)) continue;
        if (/^(?:[a-z0-9-]+\.)+[a-z0-9-]+$/i.test(domain)) hosts.push(domain);
      }
    }
    return {
      valid: true,
      premium,
      validUntil,
      hosts,
      trafficLeft: typeof user.trafficleft === 'number' ? Math.max(0, user.trafficleft) : undefined,
    };
  },
  async resolve(link, ctx) {
    await login(ctx);
    const generate = async (password?: string | null) => {
      const params = JSON.stringify({ link, type: '', linkpass: password ?? undefined });
      const answer = await api(ctx, `/linkgen?genLinks=${encodeURIComponent(params)}`);
      const result = answer.links?.[0];
      const error = result?.error || answer.error;
      if (typeof error === 'string' && /(?:wrong|invalid|required|protected|enter).*password|password.*(?:required|incorrect|wrong)/i.test(error)) {
        return WRONG_PASSWORD;
      }
      if (!result?.generated || !/^https:\/\//i.test(result.generated) || result.status?.toUpperCase() !== 'OK') {
        throw new TemporaryError('LinkSnappy did not generate a download URL', 300);
      }
      return { url: result.generated };
    };
    const result = await generate();
    return result === WRONG_PASSWORD ? withPassword(ctx, 'LinkSnappy', generate) : result;
  },
});
