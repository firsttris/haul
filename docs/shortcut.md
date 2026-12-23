---
title: Send links from iPhone, iPad and Mac
description: >-
  Send links to Haul from the share sheet of iPhone, iPad and Mac with an Apple Shortcut you build
  in a few minutes.
---

# Send links from iPhone, iPad and Mac

With an Apple Shortcut, *Send to Haul* is in the share sheet: share a page in Safari, or a link in any
app that has a share sheet, and Haul gets it. It needs no app, no Xcode and no Apple developer account.

There is no ready-made file to download yet: you build the Shortcut once, it takes a few minutes.

It only sends links. Click'n'Load and captchas need the [browser extension](browser-extension.md).

## Before you start

- In Haul under **Settings → Integration → API tokens**, create a token for the Shortcut, e.g. named
  *iPhone*, and copy it: it is shown only once.
- Note the address of your Haul server, e.g. `http://server.local:8080`. The device has to reach it, so
  away from home you need your VPN.

## Build the Shortcut

In the **Shortcuts** app (the names below are the English ones):

1. Create a new shortcut and call it **Send to Haul**.
2. In its details (ⓘ), turn on **Show in Share Sheet**. As what it receives, keep only **URLs** and
   **Text**.
3. Add the action **Get Contents of URL**:
    - URL: your Haul address followed by `/api/links`, e.g. `http://server.local:8080/api/links`
    - Method: **POST**
    - Headers: `Authorization` with the value `Bearer <your token>`
    - Request Body: **JSON**, with a **Text** field `links` set to **Shortcut Input**
4. Add the action **Show Notification** with the result of the step before as its text: you see
   `{"packageId": …}` when it worked, and what went wrong otherwise.

Now share a link and pick **Send to Haul**. The links land in the **link grabber**. To start them right
away, add a **Boolean** field `start` set to *true* to the request body.

Text with several links works too: Haul takes every `http://` and `https://` link out of it.

## Passing it on

The token is saved in the Shortcut as plain text. Before you share the Shortcut with someone, replace
the address and the token with examples. If a token got out, remove it in Haul under
**Settings → Integration → API tokens**.
