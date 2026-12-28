/**
 * The background's half of "Connect extension": opens the extension's page that asks the user, one
 * at a time. The request waits in `storage.session`, which content scripts cannot read and which is
 * gone with the browser.
 */
import type { ConnectState } from './connect-relay';
import { normalizeServer } from './settings';

/** As long as Haul's code lives. */
const PENDING_MS = 5 * 60_000;
const KEY = 'connect';

export interface PendingConnect {
  base: string;
  code: string;
  expiresAt: number;
  tabId?: number;
}

export interface ConnectMessage {
  type?: string;
  code?: unknown;
  base?: unknown;
}

export async function pendingConnect(): Promise<PendingConnect | undefined> {
  const pending = (await chrome.storage.session.get(KEY))[KEY] as PendingConnect | undefined;
  return pending && pending.expiresAt > Date.now() ? pending : undefined;
}

export const forgetPending = () => chrome.storage.session.remove(KEY);

/**
 * The address to ask about, or null: only the top frame of a web page may ask, and only for an
 * address of its own origin, which the browser tells in `sender`.
 */
export function askedFor(msg: ConnectMessage, sender: chrome.runtime.MessageSender): string | null {
  if (!sender.tab || sender.frameId !== 0 || !sender.url || typeof msg.base !== 'string') return null;
  try {
    const base = new URL(msg.base);
    if (!/^https?:$/.test(base.protocol) || base.origin !== new URL(sender.url).origin) return null;
    return normalizeServer(base.href);
  } catch {
    return null;
  }
}

/** Whether the tab that asks the user is still there; shows it if so. */
const showOpenTab = async (tabId: number) =>
  chrome.tabs.update(tabId, { active: true }).then(
    () => true,
    () => false,
  );

const opening = { now: false };

export async function openConnect(msg: ConnectMessage, sender: chrome.runtime.MessageSender): Promise<ConnectState> {
  const base = askedFor(msg, sender);
  const code = msg.code;
  if (!base || typeof code !== 'string' || !/^[0-9a-f]{64}$/.test(code)) return 'failed';
  if (opening.now) return 'busy';
  opening.now = true;
  try {
    const waiting = await pendingConnect();
    // What the user is reading must not change under their eyes: the first request stays.
    if (waiting?.tabId !== undefined && (await showOpenTab(waiting.tabId))) return 'busy';
    const pending: PendingConnect = { base, code, expiresAt: Date.now() + PENDING_MS };
    // Before the page opens, which reads it.
    await chrome.storage.session.set({ [KEY]: pending });
    const tab = await chrome.tabs.create({ url: chrome.runtime.getURL('options.html#connect') });
    await chrome.storage.session.set({ [KEY]: { ...pending, tabId: tab.id } });
    return 'opened';
  } finally {
    opening.now = false;
  }
}
