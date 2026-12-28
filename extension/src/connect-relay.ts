/**
 * The content script's half of "Connect extension" (logic of connect-page.ts).
 *
 * Every website can pretend to be Haul, so nothing a page says is believed:
 * - The extension's page only opens after a real click (`isTrusted`) on an element marked
 *   `data-haul-connect`, and once per click.
 * - The address is where this script runs, as the browser says, never what the page sends.
 * - Nothing is stored here: the user confirms the address in the extension's own page.
 *
 * The page answers the click with a one-time code of its Haul (`postMessage`). The code is no
 * token: the extension exchanges it for one after the user confirmed.
 */

/** How long after the click the page may send its code. */
export const ARM_MS = 30_000;

/** Set on the clicked element, so the page knows the extension is there without waiting. */
export const READY = 'data-haul-connect-ready';

export type ConnectState = 'opened' | 'busy' | 'failed';

/**
 * Haul's address: the origin and, behind a proxy with a path, what comes before the settings
 * page the button is on.
 */
export const haulBase = (at: { origin: string; pathname: string }): string =>
  `${at.origin}${at.pathname.replace(/\/einstellungen(\/.*)?$/, '').replace(/\/+$/, '')}`;

export interface RelayHost {
  /** The window the script runs in; only its own messages count. */
  self: unknown;
  location: () => { origin: string; pathname: string };
  version: string;
  now: () => number;
  open: (request: { type: 'connect'; code: string; base: string }) => Promise<{ state?: ConnectState } | undefined>;
  answer: (state: ConnectState) => void;
}

export function createRelay(host: RelayHost) {
  const armed = { until: 0 };
  return {
    click(e: { isTrusted: boolean; target: unknown }) {
      if (!e.isTrusted) return;
      const target = e.target as { closest?: (selector: string) => Element | null } | null;
      const button = target?.closest?.('[data-haul-connect]');
      if (!button) return;
      button.setAttribute(READY, host.version);
      armed.until = host.now() + ARM_MS;
    },
    message(e: { source: unknown; origin: string; data: unknown }) {
      if (e.source !== host.self || e.origin !== host.location().origin) return;
      const data = e.data as { haulConnect?: unknown; code?: unknown } | null;
      if (data?.haulConnect !== 'code' || typeof data.code !== 'string') return;
      if (host.now() > armed.until) return;
      armed.until = 0;
      void host
        .open({ type: 'connect', code: data.code, base: haulBase(host.location()) })
        .then((r) => host.answer(r?.state ?? 'failed'))
        .catch(() => host.answer('failed'));
    },
  };
}
