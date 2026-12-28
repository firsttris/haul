/**
 * The background's half of "Connect extension": opens the extension's page that asks the user. The
 * request waits in `storage.session`, which content scripts cannot read and which is gone with the
 * browser. There is one at a time: a newer click replaces it, and the page that asked about the
 * older one closes itself (`onReplaced`). So a click in Haul never ends on another site's question,
 * and no page's content changes under the user's eyes.
 */
import type { ConnectState } from './connect-relay';

/** As long as Haul's code lives. */
const PENDING_MS = 5 * 60_000;
const KEY = 'connect';

export interface PendingConnect {
  base: string;
  code: string;
  expiresAt: number;
}

export interface ConnectMessage {
  type?: string;
  code?: unknown;
}

export async function pendingConnect(): Promise<PendingConnect | undefined> {
  const pending = (await chrome.storage.session.get(KEY))[KEY] as PendingConnect | undefined;
  return pending && pending.expiresAt > Date.now() ? pending : undefined;
}

/** Forgets the request with this code, not a newer one. */
export async function forgetPending(code: string): Promise<void> {
  if ((await pendingConnect())?.code === code) await chrome.storage.session.remove(KEY);
}

/** Calls `replaced` once another request has taken the place of the one with this code. */
export function onReplaced(code: string, replaced: () => void): void {
  chrome.storage.onChanged.addListener((changes, area) => {
    const next = changes[KEY]?.newValue as PendingConnect | undefined;
    if (area === 'session' && next && next.code !== code) replaced();
  });
}

/**
 * The address to ask about, or null: only the top frame of a web page may ask, and the address is
 * the origin the browser names for it. Nothing the page says or does to its path goes into it (and
 * Haul runs at the root of its origin).
 */
export function askedFor(sender: chrome.runtime.MessageSender): string | null {
  if (!sender.tab || sender.frameId !== 0 || !sender.url) return null;
  try {
    const url = new URL(sender.url);
    return /^https?:$/.test(url.protocol) ? url.origin : null;
  } catch {
    return null;
  }
}

/** Requests are opened in the order they arrive, so that the last click is the one that stays. */
const queue = { last: Promise.resolve() as Promise<unknown> };

export function openConnect(msg: ConnectMessage, sender: chrome.runtime.MessageSender): Promise<ConnectState> {
  const base = askedFor(sender);
  const code = msg.code;
  if (!base || typeof code !== 'string' || !/^[0-9a-f]{64}$/.test(code)) return Promise.resolve('failed');
  const opened = queue.last.then(async (): Promise<ConnectState> => {
    const pending: PendingConnect = { base, code, expiresAt: Date.now() + PENDING_MS };
    // Before the page opens, which reads it.
    await chrome.storage.session.set({ [KEY]: pending });
    await chrome.tabs.create({ url: chrome.runtime.getURL('options.html#connect') });
    return 'opened';
  });
  queue.last = opened.catch(() => {});
  return opened;
}
