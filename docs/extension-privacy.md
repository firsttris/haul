---
description: >-
  Privacy policy and permissions of the Haul browser extension. No tracking, no analytics, no server
  of the developer. What it stores, what it sends to your own Haul server, and why it asks for
  access to all websites.
---

# Privacy of the browser extension

_Last updated: January 2, 2027_

This is the privacy policy of the [Haul browser extension](browser-extension.md) for Chrome, Edge
and Firefox, published by Tristan Teufel.

The extension collects **no data**. There is no tracking, no analytics and no server operated by
the developer. It sends your links, settings and captcha answers to one server only: the Haul server
whose address you enter, which you run yourself. When Haul's *Solve* opens a captcha, the page also loads the captcha
provider's own script, see [below](#what-the-extension-sends-and-to-whom).

## What the extension stores

| Data | Where | Why |
|---|---|---|
| The address of your Haul server and its API token | The browser's local extension storage (`storage.local`), on this device only; it is not synced | To send links to your Haul server |
| Your settings: Click'n'Load, start right away, captchas, and the proxy for sent links | Same | To remember your settings |

Removing the extension deletes all of it.

## What the extension sends, and to whom

Only to the Haul server you set up, and only for these actions:

- **Send to Haul** (right-click menu or popup): the links you chose, a link, the links of your
  selection or the address of the page, and the address of the page they came from.
- **Click'n'Load**: when a page sends links to `127.0.0.1:9666`, as websites do for JDownloader,
  the fields of that request and the address of the page. Of requests to any other address
  only the address is compared, in your browser; they are left alone.
- **Captchas**: when Haul's *Solve* opened a hoster's page for a captcha, the answer of the captcha
  widget with the task's id and one-time secret.
- **Status**: the popup and the settings page ask your Haul server for the number of active and
  queued downloads and for its proxy profiles.

All of these except the captcha answer carry your API token; links and Click'n'Load also carry the proxy
you chose.

The extension itself sends nothing to the developer, to the extension stores or to any other third party.
When it shows a captcha, it has the hoster's page load the widget of the provider the hoster uses: Google
(reCaptcha), hCaptcha or Cloudflare (Turnstile). As on any page with such a captcha, that provider sees your
IP address, your browser and the hoster's page, and its own privacy policy applies. This script runs in the
page, not in the extension. The extension does not record your browsing history, does not read the content of the pages
you visit beyond the above, and uses no cookies.

## Permissions

| Permission | Why |
|---|---|
| **Access to all websites** (content scripts on `http://*/*` and `https://*/*`) | Click'n'Load buttons can be on any website and a captcha is on any hoster's page; the extension cannot know these addresses in advance. On these pages it compares the address of each request with `127.0.0.1:9666` (also `localhost` and `[::1]`), looks for the captcha task Haul put in the page's address, and reads the links in your selection when you choose *Send links in selection to Haul*. All of this happens in your browser. While Click'n'Load is on and set up, every page can see that Click'n'Load is available, as with JDownloader. With captchas on, it leaves a mark with its version on your own Haul server's pages, so Haul can tell that it is installed. With Click'n'Load off, requests go out unchanged and nothing is passed on; with captchas off, no captcha is shown or answered. |
| **Access to your Haul server's address** (optional host permission) | To send the links to it; asked when you save or test the address. Firefox then also asks for access to all websites, if it is missing and Click'n'Load or captchas are on |
| **Context menus** (`contextMenus`) | For *Send to Haul* on links, selections and pages |
| **Storage** (`storage`) | To save the address, the token and your settings |

Firefox shows the granted permissions under `about:addons` → Haul → *Permissions*, where the access
to all websites can be turned off.

## Open source

All code is in the [GitHub repository](https://github.com/firsttris/haul/tree/main/extension), and
the packages uploaded to the stores are built from it by a
[public workflow](development.md#browser-extension-stores). The history of this policy is visible
in the Git log. Questions: [open an issue](https://github.com/firsttris/haul/issues).
