import type { Settings } from './settings';

/** A failure with a key into `_locales` (and details for the log). */
export class HaulError extends Error {
  constructor(
    readonly key: 'notConfigured' | 'unauthorized' | 'unreachable' | 'serverError' | 'noLinks' | 'noPermission' | 'codeRejected' | 'noToken' | 'loginPage',
    detail?: string,
  ) {
    super(detail ?? key);
  }
}

/** `fetch`, with Haul not answering as a failure of its own. */
const reach = (url: string, init: RequestInit): Promise<Response> =>
  fetch(url, init).catch((e: unknown) => {
    throw new HaulError('unreachable', String(e));
  });

/**
 * Refuses a web page as an answer: Haul's API gives none to what the extension asks. A login page
 * of a proxy is one, often after a redirect that `fetch` followed, and would count as success.
 */
function fromApi(res: Response): Response {
  if (res.ok && res.headers.get('content-type')?.startsWith('text/html')) throw new HaulError('loginPage');
  return res;
}

async function call(s: Settings, path: string, init: RequestInit = {}): Promise<Response> {
  if (!s.server || !s.token) throw new HaulError('notConfigured');
  const res = await reach(`${s.server}${path}`, {
    ...init,
    headers: { ...(init.headers as Record<string, string>), Authorization: `Bearer ${s.token}` },
  });
  if (res.status === 401) throw new HaulError('unauthorized');
  if (!res.ok) throw new HaulError('serverError', `HTTP ${res.status}: ${(await res.text()).slice(0, 200)}`);
  return fromApi(res);
}

/**
 * Exchanges the code of "Connect extension" for a token of this browser. The code goes as
 * `Bearer`, which a reverse proxy with single sign-on lets through for the extension anyway.
 */
export async function redeemCode(server: string, code: string, browser: string): Promise<string> {
  const res = await reach(`${server}/api/extension/connect`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${code}` },
    body: JSON.stringify({ browser }),
    // The code and the token go to the confirmed address, nowhere it forwards to.
    redirect: 'manual',
  });
  const answer = (await res.json().catch(() => null)) as { token?: unknown; error?: unknown } | null;
  // Haul says why it refuses; a proxy in front of it answers with its own page.
  if (res.status === 403 && typeof answer?.error === 'string') throw new HaulError('codeRejected');
  if (!res.ok || typeof answer?.token !== 'string' || !answer.token) throw new HaulError('noToken', `HTTP ${res.status}`);
  return answer.token;
}

export interface Stats {
  active: number;
  queued: number;
}

/** Checks address and token; also used for the popup's status line. */
export async function stats(s: Settings): Promise<Stats> {
  const res = await call(s, '/api/stats');
  return (await res.json()) as Stats;
}

export interface ProxyProfile {
  id: number;
  name: string;
}

/** The proxy profiles set up in Haul, for the choice in the popup and on the options page. */
export async function proxies(s: Settings): Promise<ProxyProfile[]> {
  return (await (await call(s, '/api/proxies')).json()) as ProxyProfile[];
}

/** Adds links to Haul, into the link grabber unless `start` is set. */
export async function sendLinks(s: Settings, links: string[], sourcePage?: string, proxy: number | null = s.proxy): Promise<number> {
  if (links.length === 0) throw new HaulError('noLinks');
  const res = await call(s, '/api/links', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ links: links.join('\n'), start: s.start, source: 'extension', sourcePage, proxy: proxy ?? undefined }),
  });
  return ((await res.json()) as { packageId: number }).packageId;
}

/**
 * Passes a Click'n'Load request on, like haul-cnl: the same form body to `/api/cnl/flash/<action>`.
 * The page's address goes along as `source`, since the extension cannot send its Referer.
 */
export async function forwardCnl(s: Settings, action: 'add' | 'addcrypted2', body: string, page: string): Promise<void> {
  const form = new URLSearchParams(body);
  if (!form.get('source')) form.set('source', page);
  if (s.proxy !== null) form.set('proxy', String(s.proxy));
  await call(s, `/api/cnl/flash/${action}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: form.toString(),
  });
}

/** What became of a captcha's answer; `rejected` when Haul gives no reason we know. */
export type CaptchaResult = 'taken' | 'solved' | 'expired' | 'rejected';

/** The reason in Haul's refusal; none from a Haul older than the extension. */
async function refusal(res: Response): Promise<CaptchaResult> {
  const body = (await res.json().catch(() => null)) as { reason?: unknown } | null;
  return body?.reason === 'solved' || body?.reason === 'expired' ? body.reason : 'rejected';
}

/**
 * Sends a captcha's answer to Haul, as the userscript does: `/api/captcha/solve` needs no token,
 * the task's one-time secret is the proof. Always to the server set up in the extension. Resolves
 * to what Haul made of it; throws `unreachable` when it does not answer.
 */
export async function answerCaptcha(s: Pick<Settings, 'server'>, id: string, secret: string, token: string): Promise<CaptchaResult> {
  if (!s.server) throw new HaulError('notConfigured');
  const res = await reach(`${s.server}/api/captcha/solve`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ id, secret, token }),
  });
  return fromApi(res).status === 204 ? 'taken' : refusal(res);
}
