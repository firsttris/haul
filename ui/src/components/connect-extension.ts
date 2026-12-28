/**
 * What Haul's page and the browser extension say to each other for "Connect extension"
 * (extension/src/connect-relay.ts). The extension marks the clicked button, the page asks Haul for
 * a one-time code and hands it over, and the extension opens its own page to ask the user.
 */

/** Set by the extension on a clicked `data-haul-connect` button, with its version. */
const READY = 'data-haul-connect-ready';

export type HandOver = 'opened' | 'failed';

/** The token the extension has got since the click: newer than `after`, named as Haul names them. */
export function newToken<T extends { id: number; name: string }>(tokens: T[], after: number, label: string): T | undefined {
  return tokens.find((t) => t.id > after && t.name.startsWith(`${label}, `));
}

/** Whether an extension took the click; the mark is taken off for the next one. */
export function answered(button: Pick<Element, 'getAttribute' | 'removeAttribute'>): boolean {
  const found = button.getAttribute(READY) !== null;
  button.removeAttribute(READY);
  return found;
}

/** Passes the code to the extension and waits for what became of it, never for ever. */
export function handOver(code: string, win: Window = window, timeoutMs = 10_000): Promise<HandOver> {
  return new Promise((resolve) => {
    const done = (state: HandOver) => {
      win.removeEventListener('message', listen);
      clearTimeout(timer);
      resolve(state);
    };
    const listen = (e: MessageEvent) => {
      const data = e.data as { haulConnect?: unknown; state?: unknown } | null;
      if (e.source !== win || data?.haulConnect !== 'result') return;
      done(data.state === 'opened' ? 'opened' : 'failed');
    };
    const timer = setTimeout(() => done('failed'), timeoutMs);
    win.addEventListener('message', listen);
    win.postMessage({ haulConnect: 'code', code }, win.location.origin);
  });
}
