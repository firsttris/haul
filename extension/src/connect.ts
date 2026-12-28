/**
 * The background's half of "Connect extension": opens the extension's page that asks the user. The
 * request waits in `storage.session`, which content scripts cannot read and which is gone with the
 * browser. There is one at a time, and its tab is bound to it by the id in its address, so what
 * a tab shows and the code it exchanges belong together:
 * - A click for the same address brings the open question forward.
 * - A click for another address replaces it: the older page closes itself (`onReplaced`), and the
 *   new one says which question it took the place of. So a click in Haul never ends on another
 *   site's question.
 */
import type { ConnectState } from './connect-relay';

/** As long as Haul's code lives. */
const PENDING_MS = 5 * 60_000;
const KEY = 'connect';

export interface PendingConnect {
  id: string;
  base: string;
  code: string;
  expiresAt: number;
  /** The address of the question this one took the place of. */
  replaces?: string;
}

export interface ConnectMessage {
  type?: string;
  code?: unknown;
}

export async function pendingConnect(): Promise<PendingConnect | undefined> {
  const pending = (await chrome.storage.session.get(KEY))[KEY] as PendingConnect | undefined;
  return pending && pending.expiresAt > Date.now() ? pending : undefined;
}

/** Forgets the request with this id, not a newer one. */
export async function forgetPending(id: string): Promise<void> {
  if ((await pendingConnect())?.id === id) await chrome.storage.session.remove(KEY);
}

/** Calls `replaced` once another request has taken the place of this one. */
export function onReplaced(id: string, replaced: () => void): void {
  chrome.storage.onChanged.addListener((changes, area) => {
    const next = changes[KEY]?.newValue as PendingConnect | undefined;
    if (area === 'session' && next && next.id !== id) replaced();
  });
}

/** Asks the page of this request to come forward; false when none is there (closed, or done). */
const showQuestion = (id: string): Promise<boolean> =>
  chrome.runtime.sendMessage({ type: 'connectShow', id }).then(
    (r: { shown?: boolean } | undefined) => r?.shown === true,
    () => false,
  );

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

async function open(base: string, code: string): Promise<void> {
  const waiting = await pendingConnect();
  if (waiting?.base === base && (await showQuestion(waiting.id))) return;
  const id = crypto.randomUUID();
  const replaces = waiting && waiting.base !== base ? waiting.base : undefined;
  const pending: PendingConnect = { id, base, code, expiresAt: Date.now() + PENDING_MS, replaces };
  // Before the page opens, which reads it.
  await chrome.storage.session.set({ [KEY]: pending });
  await chrome.tabs.create({ url: chrome.runtime.getURL(`options.html#connect=${id}`) });
}

/** Requests are opened in the order they arrive, so that the last click is the one that stays. */
const queue = { last: Promise.resolve() as Promise<unknown> };

export function openConnect(msg: ConnectMessage, sender: chrome.runtime.MessageSender): Promise<ConnectState> {
  const base = askedFor(sender);
  const code = msg.code;
  if (!base || typeof code !== 'string' || !/^[0-9a-f]{64}$/.test(code)) return Promise.resolve('failed');
  const opened = queue.last.then(async () => {
    await open(base, code);
    return 'opened' as const;
  });
  queue.last = opened.catch(() => {});
  return opened;
}
