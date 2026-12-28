/**
 * The options page opened by "Connect extension" (`options.html#connect`): asks whether to connect
 * to the Haul at the address the browser saw, and only on a yes asks for the permission, exchanges
 * the code for a token and stores both.
 */
import { HaulError, redeemCode } from './api';
import { browserName } from './browser-name';
import { forgetPending, type PendingConnect, pendingConnect } from './connect';
import { t } from './i18n';
import { loadSettings, originPattern, saveSettings } from './settings';

/**
 * The button waits this long after the tab comes up: a page that opened it with a click must not
 * get the second click of a double click on "Connect".
 */
export const SETTLE_MS = 1000;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** Connects: called in the click, as Firefox allows `permissions.request` only there. */
export async function connect(pending: PendingConnect, allowed: Promise<boolean>): Promise<void> {
  if (!(await allowed)) throw new HaulError('noPermission');
  const token = await redeemCode(pending.base, pending.code, browserName(navigator));
  const { server } = await loadSettings();
  // Another Haul has other proxy profiles.
  await saveSettings({ server: pending.base, token, ...(server !== pending.base && { proxy: null }) });
  await forgetPending();
}

/** What the card says about the address the extension has now. */
export function switchNote(current: string, asked: string): string {
  if (!current) return '';
  return current === asked ? t('connectSame') : t('connectSwitch', current, asked);
}

function settleFirst(button: HTMLButtonElement) {
  const timer: { id?: ReturnType<typeof setTimeout> } = {};
  const settle = () => {
    button.disabled = true;
    clearTimeout(timer.id);
    timer.id = setTimeout(() => {
      button.disabled = false;
    }, SETTLE_MS);
  };
  window.addEventListener('focus', settle);
  document.addEventListener('visibilitychange', settle);
  settle();
}

function say(ok: boolean, text: string) {
  const status = $('connectStatus');
  status.textContent = text;
  status.className = `status ${ok ? 'ok' : 'bad'}`;
}

/** Closes the question and shows the settings again. */
function done() {
  $('connectAsk').hidden = true;
  $('form').hidden = false;
}

function ask(pending: PendingConnect, current: string, connected: () => Promise<void>) {
  $('connectTitle').textContent = t('connectTitle', pending.base);
  const note = switchNote(current, pending.base);
  $('connectSwitch').textContent = note;
  $('connectSwitch').hidden = !note;
  $('connectAsk').hidden = false;
  const yes = $<HTMLButtonElement>('connectYes');
  settleFirst(yes);
  yes.addEventListener('click', (e) => {
    if (!e.isTrusted) return;
    const allowed = chrome.permissions.request({ origins: [originPattern(pending.base)] });
    yes.disabled = true;
    void connect(pending, allowed)
      .then(async () => {
        done();
        say(true, t('connectDone'));
        await connected();
      })
      .catch((err: unknown) => {
        console.error(err);
        say(false, err instanceof HaulError ? t(err.key) : String(err));
        yes.disabled = false;
      });
  });
  $('connectNo').addEventListener('click', () => {
    void (async () => {
      await forgetPending();
      const tab = await chrome.tabs.getCurrent();
      if (tab?.id !== undefined) await chrome.tabs.remove(tab.id);
    })();
  });
}

/** Shows the question if this page was opened for it; `connected` refills the settings. */
export async function offerConnect(connected: () => Promise<void>): Promise<void> {
  if (location.hash !== '#connect') return;
  $('connect').hidden = false;
  const pending = await pendingConnect();
  if (!pending) return say(false, t('connectNothing'));
  $('form').hidden = true;
  const { server, token } = await loadSettings();
  ask(pending, token ? server : '', connected);
}
