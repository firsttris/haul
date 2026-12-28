/**
 * The options page opened by "Connect extension" (`options.html#connect`): asks whether to connect
 * to the Haul at the address the browser saw, and only on a yes asks for the permission, exchanges
 * the code for a token and stores both.
 */
import { HaulError, redeemCode } from './api';
import { browserName } from './browser-name';
import { forgetPending, onReplaced, type PendingConnect, pendingConnect } from './connect';
import { t } from './i18n';
import { loadSettings, originPattern, saveSettings } from './settings';

/**
 * The button waits this long after the tab comes up, and again after every press or key while it
 * waits: a page that opened it with a click must not get the clicks that simply go on.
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
  await forgetPending(pending.code);
}

/** What the card says about the address the extension has now. */
export function switchNote(current: string, asked: string): string {
  if (!current) return '';
  return current === asked ? t('connectSame') : t('connectSwitch', current, asked);
}

function holdBack(button: HTMLButtonElement, working: () => boolean) {
  const timer: { id?: ReturnType<typeof setTimeout> } = {};
  const settle = () => {
    if (working()) return;
    button.disabled = true;
    clearTimeout(timer.id);
    timer.id = setTimeout(() => {
      button.disabled = false;
    }, SETTLE_MS);
  };
  window.addEventListener('focus', settle);
  document.addEventListener('visibilitychange', settle);
  // A disabled button gets no click (style.css lets the press through to the page).
  const again = () => {
    if (button.disabled) settle();
  };
  window.addEventListener('pointerdown', again, true);
  window.addEventListener('keydown', again, true);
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

const closeTab = async () => {
  const tab = await chrome.tabs.getCurrent();
  if (tab?.id !== undefined) await chrome.tabs.remove(tab.id);
};

function ask(pending: PendingConnect, current: string, connected: () => Promise<void>) {
  $('connectTitle').textContent = t('connectTitle', pending.base);
  const note = switchNote(current, pending.base);
  $('connectSwitch').textContent = note;
  $('connectSwitch').hidden = !note;
  $('connectAsk').hidden = false;
  const yes = $<HTMLButtonElement>('connectYes');
  const exchange = { running: false };
  holdBack(yes, () => exchange.running);
  onReplaced(pending.code, () => {
    if (!exchange.running) void closeTab();
  });
  yes.addEventListener('click', (e) => {
    if (!e.isTrusted) return;
    const allowed = chrome.permissions.request({ origins: [originPattern(pending.base)] });
    exchange.running = true;
    yes.disabled = true;
    void connect(pending, allowed)
      .then(async () => {
        done();
        say(true, t('connectDone'));
        // The button that had the focus is gone.
        $('connectStatus').focus();
        await connected();
      })
      .catch((err: unknown) => {
        console.error(err);
        say(false, err instanceof HaulError ? t(err.key) : String(err));
        exchange.running = false;
        yes.disabled = false;
      });
  });
  $('connectNo').addEventListener('click', () => {
    void forgetPending(pending.code).then(closeTab);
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
