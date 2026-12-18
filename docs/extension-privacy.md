---
description: >-
  Privacy policy and permissions of the Haul browser extension. No tracking, no analytics, no server
  of the developer. What it stores, what it sends to your own Haul server, and why it asks for
  access to all websites.
---

# Privacy of the browser extension

_Last updated: December 18, 2026_

This is the privacy policy of the [Haul browser extension](browser-extension.md) for Chrome, Edge
and Firefox, published by Tristan Teufel.

The extension collects **no data**. There is no tracking, no analytics and no server operated by
the developer. It talks to one server only: the Haul server whose address you enter, which you run
yourself.

## What the extension stores

| Data | Where | Why |
|---|---|---|
| The address of your Haul server and its API token | The browser's local extension storage (`storage.local`), on this device only; it is not synced | To send links to your Haul server |
| Your three switches: Click'n'Load, start right away, captchas | Same | To remember your settings |

Removing the extension deletes all of it.

## What the extension sends, and to whom

Only to the Haul server you set up, and only for these actions:

- **Send to Haul** (right-click menu or popup): the links you chose, a link, the links of your
  selection or the address of the page, and the address of the page they came from.
- **Click'n'Load**: when a page sends links to `127.0.0.1:9666`, as link sites do for JDownloader,
  the fields of that request and the address of the page. Requests of a page to any other address
  are left alone and not read.
- **Captchas**: when Haul's *Solve* opened a hoster's page for a captcha, the answer of the captcha
  widget with the task's id and one-time secret.
- **Status**: the popup and *Test connection* ask your Haul server for the number of active and
  queued downloads.

Nothing is sent to the developer, to the extension stores or to any third party. The extension loads
no remote code. It does not record your browsing history, does not read the content of the pages
you visit beyond the above, and uses no cookies.

## Permissions

| Permission | Why |
|---|---|
| **Access to all websites** (content scripts on `http://*/*` and `https://*/*`) | Click'n'Load buttons are on any link site and a captcha is on any hoster's page; the extension cannot know these addresses in advance. On these pages it only watches for requests to `127.0.0.1:9666` and for the captcha task Haul put in the address. With both switches off it does neither. |
| **Access to your Haul server's address** (optional host permission) | To send the links to it; asked when you save the address, for that address only |
| **Context menus** (`contextMenus`) | For *Send to Haul* on links, selections and pages |
| **Storage** (`storage`) | To save the address, the token and the switches |

Firefox shows the granted permissions under `about:addons` → Haul → *Permissions*, where the access
to all websites can be turned off.

## Open source

All code is in the [GitHub repository](https://github.com/firsttris/haul/tree/main/extension), and
the packages uploaded to the stores are built from it by a
[public workflow](development.md#browser-extension-stores). The history of this policy is visible
in the Git log. Questions: [open an issue](https://github.com/firsttris/haul/issues).
