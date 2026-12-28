/**
 * The options page opened by "Connect extension" (`options.html#connect=<id>`): asks whether to connect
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
 * waits, and then takes a press that began on it: a page that opened the question with a click
 * must not get the clicks, taps or held keys that simply go on. A click with neither pointer nor
 * key, as screen readers and voice control may send, counts once nothing was pressed for as long.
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
  await forgetPending(pending.id);
}

/** What the card says about the address the extension has now. */
export function switchNote(current: string, asked: string): string {
  if (!current) return '';
  return current === asked ? t('connectSame') : t('connectSwitch', current, asked);
}

/** Holds `button` back as above; returns whether a click on it may count now. */
function holdBack(button: HTMLButtonElement, working: () => boolean): () => boolean {
  const timer: { id?: ReturnType<typeof setTimeout> } = {};
  const press = { own: false };
  /** When a pointer or key was last used, anywhere on the page. */
  const input = { at: 0 };
  const settle = () => {
    if (working()) return;
    press.own = false;
    button.disabled = true;
    clearTimeout(timer.id);
    timer.id = setTimeout(() => {
      button.disabled = false;
    }, SETTLE_MS);
  };
  window.addEventListener('focus', settle);
  document.addEventListener('visibilitychange', settle);
  const used = () => {
    input.at = Date.now();
  };
  // A disabled button gets no press (style.css lets it through to the page).
  const again = () => {
    used();
    if (button.disabled) settle();
  };
  window.addEventListener('pointerdown', again, true);
  window.addEventListener('keydown', again, true);
  window.addEventListener('pointerup', used, true);
  window.addEventListener('keyup', used, true);
  const began = () => {
    press.own = !button.disabled;
  };
  button.addEventListener('pointerdown', began);
  button.addEventListener('keydown', (e) => {
    // A key held down repeats, and Enter clicks with every repeat.
    if (e.repeat) e.preventDefault();
    else began();
  });
  settle();
  return () => press.own || (!button.disabled && Date.now() - input.at >= SETTLE_MS);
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

/**
 * Answers the background for as long as this question is open: whether the user is on it, and
 * comes forward when asked to.
 */
function answerBackground(id: string, asking: () => boolean) {
  chrome.runtime.onMessage.addListener((msg: { type?: string; id?: string }, _sender, reply) => {
    if (msg?.id !== id || !asking()) return undefined;
    if (msg.type === 'connectLooking') reply({ looking: document.visibilityState === 'visible' && document.hasFocus() });
    if (msg.type !== 'connectShow') return undefined;
    void chrome.tabs.getCurrent().then(async (tab) => {
      if (tab?.id !== undefined) await chrome.tabs.update(tab.id, { active: true });
      // It may be in another window; Firefox for Android has none.
      if (tab?.windowId !== undefined) await chrome.windows?.update(tab.windowId, { focused: true });
      reply({ shown: true });
    });
    return true; // answers asynchronously
  });
}

/** The question's texts: the address, what it replaces, and which question it took the place of. */
function describe(pending: PendingConnect, current: string) {
  $('connectTitle').textContent = t('connectTitle', pending.base);
  const notes = { connectSwitch: switchNote(current, pending.base), connectReplaced: pending.replaces ? t('connectReplaced', pending.replaces) : '' };
  for (const [id, note] of Object.entries(notes)) {
    $(id).textContent = note;
    $(id).hidden = !note;
  }
  $('connectAsk').hidden = false;
}

function ask(pending: PendingConnect, current: string, connected: () => Promise<void>) {
  describe(pending, current);
  const yes = $<HTMLButtonElement>('connectYes');
  const state = { running: false, over: false };
  const pressed = holdBack(yes, () => state.running);
  onReplaced(pending.id, () => {
    if (!state.running) void closeTab();
  });
  answerBackground(pending.id, () => !state.over);
  // A newer request may have come before this page listened for it.
  void pendingConnect().then((now) => {
    if (now && now.id !== pending.id) void closeTab();
  });
  yes.addEventListener('click', (e) => {
    if (!e.isTrusted || state.running || !pressed()) return;
    const allowed = chrome.permissions.request({ origins: [originPattern(pending.base)] });
    state.running = true;
    yes.disabled = true;
    void connect(pending, allowed)
      .then(async () => {
        state.over = true;
        done();
        say(true, t('connectDone'));
        // The button that had the focus is gone.
        $('connectStatus').focus();
        await connected();
      })
      .catch(async (err: unknown) => {
        console.error(err);
        say(false, err instanceof HaulError ? t(err.key) : String(err));
        // The code is used up: the next click in Haul must open a question of its own.
        if (err instanceof HaulError && err.key === 'codeRejected') {
          state.over = true;
          await forgetPending(pending.id);
          return;
        }
        state.running = false;
        yes.disabled = false;
      });
  });
  $('connectNo').addEventListener('click', () => {
    state.over = true;
    void forgetPending(pending.id).then(closeTab);
  });
}

/** Shows the question if this page was opened for it; `connected` refills the settings. */
export async function offerConnect(connected: () => Promise<void>): Promise<void> {
  const id = /^#connect=(.+)$/.exec(location.hash)?.[1];
  if (!id) return;
  $('connect').hidden = false;
  const pending = await pendingConnect();
  if (pending?.id !== id) return say(false, t('connectNothing'));
  $('form').hidden = true;
  const { server, token } = await loadSettings();
  ask(pending, token ? server : '', connected);
}
