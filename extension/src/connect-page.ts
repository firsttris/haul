/** Content script on every page, top frame only: waits for Haul's "Connect extension" button. */
import { createRelay } from './connect-relay';

const relay = createRelay({
  self: window,
  location: () => location,
  version: chrome.runtime.getManifest().version,
  now: Date.now,
  open: (request) => chrome.runtime.sendMessage(request),
  answer: (state) => window.postMessage({ haulConnect: 'result', state }, location.origin),
});

// Capture on the window: before the page's own handlers, which look for the mark.
window.addEventListener('click', (e) => relay.click(e), true);
window.addEventListener('message', (e) => relay.message(e));
