/** Content script on every page, top frame only: waits for Haul's "Connect extension" button. */
import { createRelay } from './connect-relay';

const relay = createRelay({
  self: window,
  origin: () => location.origin,
  now: Date.now,
  focused: () => document.hasFocus(),
  open: (request) => chrome.runtime.sendMessage(request),
  answer: (state) => window.postMessage({ haulConnect: 'result', state }, location.origin),
});

// Capture on the window: before the page's own handlers, which look for the mark.
window.addEventListener('click', (e) => relay.click(e), true);
window.addEventListener('message', (e) => relay.message(e));
// Not on capture: the window's own blur only, not that of a field losing the focus.
window.addEventListener('blur', () => relay.away());
window.addEventListener('pagehide', () => relay.away());
document.addEventListener('visibilitychange', () => relay.away());
