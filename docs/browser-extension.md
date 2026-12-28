# Browser extension

The Haul extension for Chrome, Edge and Firefox connects your browser to your Haul server:

- **Click'n'Load**: buttons on link sites that send the links to JDownloader
  (`127.0.0.1:9666`) send them to Haul instead. Nothing has to run on your computer.
- **Right-click → Send to Haul** on a link, on selected text (every link in it) or on the page.
- **Popup**: paste any text with links and send them, send the current page, open Haul.
- **Captchas**: reCaptcha, hCaptcha and Turnstile that Haul asks you for open on the hoster's page,
  where the extension shows only the captcha and sends the answer to Haul, in place of the
  [userscript](captchas.md#in-your-browser).

The links land in the **link grabber** with the page they came from, unless you turn on
*Start sent links right away instead of keeping them in the link grabber* in the extension's settings.

**iPhone, iPad and Safari**: the extension is not available there. An [Apple Shortcut](shortcut.md) sends
links to Haul from the share sheet.

The extension collects no data and talks only to your Haul server: [Privacy of the extension](extension-privacy.md).

**With the [AppImage](installation.md#desktop-appimage) on your own PC** the extension is optional:
link sites reach Haul's Click'n'Load on `127.0.0.1:9666` directly, and links you copy land in the
link grabber by themselves. The extension still adds *Send to Haul* on the right-click menu, which
collects every link of a selection or a whole page in one go and keeps the page they came from.

## Install

- **Chrome, Brave, Vivaldi**: from the **[Chrome Web Store](https://chromewebstore.google.com/detail/haul/cflalbdekjhngkhmlncpbknggmlfnhmj)**
- **Edge**: from **[Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/haul/eegnpapbdnhfikpohjdoghilmgokiehm)**
- **Firefox** (128 or later): from **[Firefox Add-ons](https://addons.mozilla.org/en-US/firefox/addon/haul-download-manager/)**

Without the store, every [release](https://github.com/firsttris/haul/releases) has `haul-extension-chrome.zip` and
`haul-extension-firefox.zip`; the build of the latest commit is attached to the
[Browser extension workflow](https://github.com/firsttris/haul/actions/workflows/extension.yml) runs.

**Chrome, Edge, Brave, Vivaldi from the zip**

1. Unzip `haul-extension-chrome.zip` into a folder you keep.
2. Open `chrome://extensions`, turn on **Developer mode**, click **Load unpacked** and pick the folder.

**Firefox from the zip**: Firefox installs only signed add-ons for good, so take the store unless you test a build
of your own:

- **Firefox Developer Edition, Nightly or ESR**: set `xpinstall.signatures.required` to `false` in
  `about:config`, then open `about:addons` → ⚙ → **Install Add-on From File…** and pick the zip.
- **Any Firefox, until the next restart**: `about:debugging#/runtime/this-firefox` →
  **Load Temporary Add-on…** → pick `manifest.json` from the unzipped folder.

**From source**: `bun install && bun run build:extension` builds `extension/dist/chrome` and
`extension/dist/firefox`.

## Set up

[Install](#install) the extension, then:

1. In Haul, open **Settings → Integration** and click **Connect extension**. (While the extension is not
   set up, **Settings → Captchas** has the button too.)
2. A page of the extension opens and asks *Connect with Haul at http://…?* Check that this is the address
   of your Haul, click **Connect** and allow what the browser asks for.

That is all: the extension has the address you opened Haul with and an API token of its own, listed as
*Browser extension, Brave, Linux* or the like under **Settings → Integration → API tokens**, where you
remove it to disconnect that browser. It has the rights of any API token. Every browser gets its own, and connecting one leaves the others
alone. Connecting the same browser again adds another token; remove the old one.

*Connected: 0 active, 0 queued* means everything is set. **Settings → Integration → Test Click'n'Load in this
browser** in Haul now says that the extension handles Click'n'Load.

### By hand

The other way, for a Haul older than the button, and with the [AppImage](installation.md#desktop-appimage),
whose window does not have your browser's extensions.

1. In Haul, open **Settings → Integration → Click'n'Load from the desktop** and create an API token.
2. Open the extension's settings (the popup's *Settings* link, or right-click the toolbar icon →
   *Options*) and enter:
   - **Haul address**, as you open it in the browser, e.g. `http://server.local:8080`
   - **API token** from step 1
3. Click **Save** and allow what the browser asks for:
   - access to your Haul server, to send the links;
   - in Firefox, if not given on install, access to all websites, for Click'n'Load and captchas
     (Chrome grants it on install). With both turned off, the extension does not ask for it.

When Haul has [proxy profiles](proxies.md), the extension's settings also have **Proxy for sent links**:
*Haul's default*, *Direct* or one profile. The popup can change it for a single send.

### How connecting is secured

Any website can look like Haul, so the extension believes nothing a page says:

- Its page opens only after a real click on the button. A script cannot click it. Only one question is open
  at a time: a click for the same address brings it forward, one for another address replaces it, and the
  new page says so. A request counts only from the tab in front of the window you are using, and none
  while you are on the question itself, so that a page cannot swap it later behind your back.
- The address it asks about is the one the browser reports for the page, without any path. If the extension
  is connected to another address already, it shows both. Nothing changes until you click **Connect** there.
  The button waits a moment, longer while you keep clicking or hold a key, and then needs a click, tap or
  key press of its own.
- No token passes through the page. Haul hands the page a one-time code that works once, for five
  minutes, and ends when you log out; the extension exchanges it for its token after you confirmed.

Behind a [reverse proxy with single sign-on](installation.md#single-sign-on-at-the-proxy) the same rule as
for the extension's other requests lets the exchange through.

## How Click'n'Load works here

A Click'n'Load button makes the page send the links to `http://127.0.0.1:9666/flash/add` or
`/flash/addcrypted2`, by a form, `fetch` or `XMLHttpRequest`. The extension takes these requests
over inside the page, before the browser sends them, and passes their form fields to Haul's
`/api/cnl/flash/…` with the API token, and the page gets the usual Click'n'Load answer.

Haul decrypts CNL2 as always, in its own QuickJS instance without host functions.

With Click'n'Load turned off in the extension's settings, pages reach `127.0.0.1:9666` as before,
so a local JDownloader or [`haul-cnl`](click-n-load.md#haul-cnl-for-developers) still works.

## How captchas work here

Haul's **Solve** opens the hoster's page with the task after `#haul-captcha=…`. The extension's
content script finds it at the start of the page, stops the page, shows the captcha widget in its place
and watches the widget's answer field. The answer goes through the extension's background to
`/api/captcha/solve` at the Haul address set up here, with the task's one-time secret; the page has no
say in where it goes. On Haul's own pages the extension leaves a mark, so **Settings → Captchas** can
tell it is installed. With *Solve Haul's captchas on the hoster's page* turned off, or without an
address, it leaves captchas to the userscript.

## Troubleshooting

- **Haul says no extension answered**: install or update the extension and reload Haul's page. In
  Firefox it also needs access to all websites (see below).
- **Nothing happens on a Click'n'Load button**: reload the page after installing or setting up the
  extension. The extension's badge shows ✓ or ! for a few seconds after each send.
- **!** on the badge, or an error in the popup: open the settings and click **Test connection**. It
  tells whether the address is wrong, Haul is unreachable or the token was replaced.
- **Firefox says Haul is not reachable, Chrome connects**: versions up to 0.1.8 let Firefox turn
  the requests to a Haul address with `http://` into `https://`, which a server without HTTPS
  does not answer. Update the extension; until then Haul behind a reverse proxy with HTTPS works.
- **Solve opens the full hoster page**: reload Haul's tab after installing the extension, and
  check that *Solve Haul's captchas on the hoster's page* is on. In Firefox the permission for all
  websites is needed, as for Click'n'Load.
- **Firefox and Click'n'Load**: check `about:addons` → Haul → *Permissions* that
  *Access your data for all websites* is on.
- Haul logs each forwarded request as `Click'n'Load request … origin=chrome-extension://…`
  (or `moz-extension://`).
