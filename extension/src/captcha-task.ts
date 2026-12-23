/**
 * Haul's captcha task in a hoster page's URL fragment, the same one the userscript
 * `haul-captcha.user.js` reads: `#haul-captcha=<id>&secret=…&kind=…&sitekey=…&server=…`.
 * Pure functions, shared by the content script and the tests.
 */

/** Set on the page's root element by whoever shows the captcha, the extension or the userscript. */
export const CLAIM = 'data-haul-captcha';
/** Fired on `document` when the extension leaves the captcha to the userscript after all. */
export const RELEASE = 'haul-captcha-release';
/** Set on Haul's own pages, so Settings → Captchas can tell the extension is there. */
export const PRESENT = 'data-haul-extension';

/** Fired on `document` for `captcha-widget.js`, in the page's world: load the widget's script now. */
export const LOAD = 'haul-captcha-load';
/** Its answer when the script could not be loaded (blocked, no connection). */
export const LOAD_FAILED = 'haul-captcha-load-failed';

type Kind = 'recaptcha' | 'hcaptcha' | 'turnstile';

export interface Task {
  id: string;
  secret: string;
  kind: Kind;
  sitekey: string;
  enterprise: boolean;
  /** The Haul that opened the page, as the UI saw itself; only compared, never called. */
  server: string;
  lang: string;
}

/** The task in `hash`, or null when there is none or it is incomplete. */
export function parseTask(hash: string): Task | null {
  if (!/[#&]haul-captcha=/.test(hash)) return null;
  const p: Record<string, string> = {};
  for (const kv of hash.replace(/^#/, '').split('&')) {
    const i = kv.indexOf('=');
    if (i <= 0) continue;
    try {
      p[kv.slice(0, i)] = decodeURIComponent(kv.slice(i + 1));
    } catch {
      return null;
    }
  }
  const kind = p.kind as Kind;
  if (!['recaptcha', 'hcaptcha', 'turnstile'].includes(kind)) return null;
  const id = p['haul-captcha'] ?? '';
  if (!id || !p.secret || !p.sitekey) return null;
  return { id, secret: p.secret, kind, sitekey: p.sitekey, enterprise: p.enterprise === '1', server: p.server ?? '', lang: p.lang ?? '' };
}

export interface Widget {
  /** The widget's script, loaded into the page. */
  src: string;
  /** The class the script turns into the widget. */
  cls: string;
  /** The form field the widget writes its answer into. */
  field: string;
}

export function widget(task: Pick<Task, 'kind' | 'enterprise'>, de: boolean): Widget {
  const hl = de ? 'de' : 'en';
  switch (task.kind) {
    case 'recaptcha':
      return {
        src: `https://www.google.com/recaptcha/${task.enterprise ? 'enterprise' : 'api'}.js?hl=${hl}`,
        cls: 'g-recaptcha',
        field: 'g-recaptcha-response',
      };
    case 'hcaptcha':
      return { src: `https://js.hcaptcha.com/1/api.js?hl=${hl}`, cls: 'h-captcha', field: 'h-captcha-response' };
    case 'turnstile':
      return { src: 'https://challenges.cloudflare.com/turnstile/v0/api.js', cls: 'cf-turnstile', field: 'cf-turnstile-response' };
  }
}

/** The origin of an address, or '' when it is none. */
function origin(address: string): string {
  try {
    return new URL(address).origin;
  } catch {
    return '';
  }
}

/** Whether the task's server is the one the extension is set up for (same scheme, host, port). */
export function sameServer(task: string, configured: string): boolean {
  const a = origin(task);
  return a !== '' && a === origin(configured);
}

/** Whether `page` is Haul's own UI at the configured server. */
export function isHaulPage(page: string, configured: string): boolean {
  return configured !== '' && sameServer(page, configured);
}
