---
description: >-
  The Haul extension for Chrome, Edge and Firefox: Click'n'Load buttons and right-click Send to Haul, with your links going to your own server.
---

# Browser extension

The Haul extension for Chrome, Edge and Firefox sends links from your browser to your Haul server:

- **Click'n'Load**: buttons on websites that send links to JDownloader (`127.0.0.1:9666`) send to Haul instead.
  Nothing has to run on your computer.
- **Right-click → Send to Haul** on a link, on selected text (every link in it) or on the page.
- **Popup**: paste text with links and send them, send the current page, open Haul.
- **Captchas**: reCaptcha, hCaptcha and Turnstile open on the hoster's page, where the extension shows only
  the captcha and sends the answer to Haul. It replaces the [userscript](captchas.md#in-your-browser).

Sent links land in the **link grabber**, with the page they came from. *Start sent links right away instead
of keeping them in the link grabber* in the extension's settings changes that, except for Click'n'Load.

- **iPhone, iPad and Safari**: no extension; an [Apple Shortcut](shortcut.md) sends links from the share sheet.
- **[AppImage](installation.md#desktop-appimage) on your own PC**: optional. Click'n'Load and copied links
  reach Haul without it; it adds *Send to Haul*, which takes a selection or a whole page in one go.
- **Privacy**: it collects no data and sends your links only to your Haul server ([details](extension-privacy.md)).

## Install

- **Chrome, Brave, Vivaldi**: **[Chrome Web Store](https://chromewebstore.google.com/detail/haul/cflalbdekjhngkhmlncpbknggmlfnhmj)**
- **Edge**: **[Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/haul/eegnpapbdnhfikpohjdoghilmgokiehm)**
- **Firefox** (128 or later): **[Firefox Add-ons](https://addons.mozilla.org/en-US/firefox/addon/haul-download-manager/)**

<details><summary>Without the store: from a zip or from source</summary>

Every [release](https://github.com/firsttris/haul/releases) has `haul-extension-chrome.zip` and
`haul-extension-firefox.zip`. The build of the latest commit is attached to the
[Browser extension workflow](https://github.com/firsttris/haul/actions/workflows/extension.yml) runs.

**Chrome, Edge, Brave, Vivaldi**

1. Unzip `haul-extension-chrome.zip` into a folder you keep.
2. Open `chrome://extensions`, turn on **Developer mode**, click **Load unpacked** and pick the folder.

**Firefox** installs only signed add-ons for good, so take the store unless you test your own build:

- **Developer Edition, Nightly or ESR**: set `xpinstall.signatures.required` to `false` in `about:config`,
  then `about:addons` → ⚙ → **Install Add-on From File…** and pick the zip.
- **Any Firefox, until the next restart**: `about:debugging#/runtime/this-firefox` →
  **Load Temporary Add-on…** → pick `manifest.json` from the unzipped folder.

**From source**: `bun install && bun run build:extension` builds `extension/dist/chrome` and
`extension/dist/firefox`.

</details>

## Set up

1. In Haul, open **Settings → Integration → Click'n'Load from the desktop** and create an API token. There
   is only one: a new token replaces it, so use the same one in every browser and in `haul-cnl`.
2. Open the extension's settings (the popup's *Settings* link, or right-click the toolbar icon →
   *Options*) and enter:
   - **Haul address**, as you open it in the browser, e.g. `http://server.local:8080`
   - **API token** from step 1
   - **Proxy for sent links** (shown when Haul has [proxy profiles](proxies.md)): *Haul's default*, *Direct*
     or one profile. The popup can change it for a single send.
3. Click **Save** and allow what the browser asks for:
   - access to your Haul server, to send the links;
   - in Firefox, if not given on install, access to all websites, for Click'n'Load and captchas (Chrome
     grants it on install). With both turned off, the extension does not ask for it.

*Connected: 0 active, 0 queued* means everything is set. In Haul, **Settings → Integration → Test
Click'n'Load in this browser** now says that the extension handles Click'n'Load.

## How Click'n'Load works here

The extension takes a page's requests to `127.0.0.1:9666` over before the browser sends them, and passes them
to Haul with your API token. The page gets the usual Click'n'Load answer.

With Click'n'Load turned off in the extension's settings, pages reach `127.0.0.1:9666` as before, so a local
JDownloader or [`haul-cnl`](click-n-load.md#haul-cnl-for-developers) still works.

## How captchas work here

**Solve** in Haul opens the hoster's page, and the extension shows the captcha there instead of the page.
The answer only goes to the Haul address set up in the extension; the page has no say in that.

With *Solve Haul's captchas on the hoster's page* turned off, or without an address, the extension leaves
captchas to the userscript.

## Troubleshooting

- **Nothing happens on a Click'n'Load button**: reload the page after installing or setting up the
  extension. Its badge shows ✓ or ! for a few seconds after each send.
- **!** on the badge, or an error in the popup: open the settings and click **Test connection**. It tells
  whether the address is wrong, Haul is unreachable or the token was replaced.
- **Firefox says Haul is not reachable, Chrome connects**: update the extension. Versions up to 0.1.8 let
  Firefox turn requests to an `http://` Haul address into `https://`. Until you update, put Haul behind a
  reverse proxy with HTTPS.
- **Solve opens the full hoster page**: reload Haul's tab after installing the extension, and check that
  *Solve Haul's captchas on the hoster's page* is on. Firefox also needs the permission below.
- **Firefox and Click'n'Load or captchas**: in `about:addons` → Haul → *Permissions*,
  *Access your data for all websites* has to be on.
- Haul logs each forwarded request as `Click'n'Load request … origin=chrome-extension://…`
  (or `moz-extension://`).
