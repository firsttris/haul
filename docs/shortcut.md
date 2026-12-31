---
title: Send links from iPhone, iPad and Mac
description: >-
  Send links to Haul from the share sheet of iPhone, iPad and Mac with an Apple Shortcut you build
  in a few minutes.
---

# Send links from iPhone, iPad and Mac

With an Apple Shortcut, *Send to Haul* is in the share sheet of Safari and other apps. You need no app,
Xcode or Apple developer account. There is no file to download yet: you build it once, in a few minutes.

It only sends links. Click'n'Load and captchas need the [browser extension](browser-extension.md).

## Before you start

- In Haul under **Settings → Integration → API tokens**, create a token, e.g. named *iPhone*, and copy it:
  it is shown only once.
- Note your Haul address, e.g. `http://server.local:8080`. The device has to reach it, so away from home
  you need your VPN.

## Build the Shortcut

In the **Shortcuts** app (English names):

1. Create a new shortcut and call it **Send to Haul**.
2. In its details (ⓘ), turn on **Show in Share Sheet**. As what it receives, keep only **URLs** and **Text**.
3. Add the action **Get Contents of URL**:
    - URL: your Haul address followed by `/api/links`, e.g. `http://server.local:8080/api/links`
    - Method: **POST**
    - Headers: `Authorization` with the value `Bearer <your token>`
    - Request Body: **JSON**, with a **Text** field `links` set to **Shortcut Input**
4. Add the action **Show Notification** with the result of the step before as its text: you see
   `{"packageId": …}` when it worked, and what went wrong otherwise.

Now share a link and pick **Send to Haul**. It lands in the **link grabber**. To start right away, add a
**Boolean** field `start` set to *true* to the request body.

Text with several links works too: Haul takes every `http://` and `https://` link out of it.

## Passing it on

> [!WARNING]
> The Shortcut holds the token as plain text. Before you share it, replace the address and the token with
> examples. If a token got out, remove it in Haul under **Settings → Integration → API tokens**.
