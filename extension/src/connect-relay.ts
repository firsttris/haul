/**
 * The content script's half of "Connect extension" (logic of connect-page.ts).
 *
 * Every website can pretend to be Haul, so nothing a page says is believed:
 * - The extension's page only opens after a real click (`isTrusted`) on an element marked
 *   `data-haul-connect`, and once per click.
 *   The page has a few seconds for its code, and none once the user has left it.
 * - The address is not sent from here: the background takes it from what the browser says about
 *   the sender.
 * - Nothing is stored here: the user confirms the address in the extension's own page.
 *
 * The page answers the click with a one-time code of its Haul (`postMessage`). The code is no
 * token: the extension exchanges it for one after the user confirmed.
 */

/** How long after the click the page may send its code: Haul needs two quick requests. */
export const ARM_MS = 5_000;

/** Set on the clicked element, so the page knows the extension is there without waiting. */
export const READY = 'data-haul-connect-ready';

export type ConnectState = 'opened' | 'failed';

export interface RelayHost {
  /** The window the script runs in; only its own messages count. */
  self: unknown;
  origin: () => string;
  now: () => number;
  /** Whether the user is on this page. */
  focused: () => boolean;
  open: (request: { type: 'connect'; code: string }) => Promise<{ state?: ConnectState } | undefined>;
  answer: (state: ConnectState) => void;
}

export function createRelay(host: RelayHost) {
  const armed = { until: 0 };
  return {
    /** The page lost the focus, was hidden or left: the click no longer counts. */
    away() {
      armed.until = 0;
    },
    click(e: { isTrusted: boolean; target: unknown }) {
      if (!e.isTrusted) return;
      const target = e.target as { closest?: (selector: string) => Element | null } | null;
      const button = target?.closest?.('[data-haul-connect]');
      if (!button) return;
      // Empty: which version is installed is none of the page's business.
      button.setAttribute(READY, '');
      armed.until = host.now() + ARM_MS;
    },
    message(e: { source: unknown; origin: string; data: unknown }) {
      if (e.source !== host.self || e.origin !== host.origin()) return;
      const data = e.data as { haulConnect?: unknown; code?: unknown } | null;
      if (data?.haulConnect !== 'code' || typeof data.code !== 'string') return;
      if (host.now() > armed.until || !host.focused()) return;
      armed.until = 0;
      void host
        .open({ type: 'connect', code: data.code })
        .then((r) => host.answer(r?.state ?? 'failed'))
        .catch(() => host.answer('failed'));
    },
  };
}
