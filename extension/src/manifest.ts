// The manifest for Chrome and Firefox; it differs only where the browsers do (service worker vs.
// event page, Firefox's add-on id and content security policy). `build.ts` writes it.

const pages = ['http://*/*', 'https://*/*'];

export const manifest = (browser: string, version: string) => ({
  manifest_version: 3,
  name: '__MSG_extName__',
  description: '__MSG_extDescription__',
  version,
  default_locale: 'en',
  icons: { 16: 'icons/icon16.png', 32: 'icons/icon32.png', 48: 'icons/icon48.png', 128: 'icons/icon128.png' },
  action: { default_popup: 'popup.html', default_title: '__MSG_extName__' },
  options_ui: { page: 'options.html', open_in_tab: true },
  // Firefox's default for Manifest V3 adds `upgrade-insecure-requests`, which turns the requests
  // to a Haul server on plain HTTP (`http://raspberrypi:8080`) into HTTPS ones that fail. The same
  // policy without it; Chrome has no such default.
  ...(browser === 'firefox' && { content_security_policy: { extension_pages: "script-src 'self'" } }),
  background: browser === 'firefox' ? { scripts: ['background.js'], type: 'module' } : { service_worker: 'background.js', type: 'module' },
  permissions: ['contextMenus', 'storage'],
  // The Haul server's address is only known after setup; the settings page asks for it then.
  optional_host_permissions: pages,
  content_scripts: [
    // Click'n'Load: sites post the links to 127.0.0.1:9666. The page script intercepts that
    // in the page itself (fetch, XHR, forms), the relay passes it to the background.
    { matches: pages, js: ['cnl-page.js'], run_at: 'document_start', all_frames: true, world: 'MAIN' },
    { matches: pages, js: ['cnl-relay.js'], run_at: 'document_start', all_frames: true },
    // "Connect extension" in Haul: a click on its button opens the extension's page that asks.
    { matches: pages, js: ['connect-page.js'], run_at: 'document_start' },
    // Haul's captchas on the hoster's page (the task is in the URL fragment); top frame only.
    // The widget's script loads in the page's world; before captcha-page.js, which stops the page.
    { matches: pages, js: ['captcha-widget.js'], run_at: 'document_start', world: 'MAIN' },
    { matches: pages, js: ['captcha-page.js'], run_at: 'document_start' },
  ],
  ...(browser === 'firefox' && {
    browser_specific_settings: {
      gecko: {
        // haul@firsttris.github.io is taken on addons.mozilla.org by an add-on of another account
        id: 'haul-extension@firsttris.github.io',
        // world: MAIN for content scripts
        strict_min_version: '128.0',
        data_collection_permissions: { required: ['none'] },
      },
    },
  }),
});
