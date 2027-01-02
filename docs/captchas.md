---
description: >-
  Which captchas Haul solves itself, which you type in, and how reCaptcha, hCaptcha and Turnstile are solved in your own browser.
---

# Captchas

When a hoster asks for a captcha, Haul solves it, a service does, or you do: in Haul's banner or on
the hoster's page.

| Kind | Who solves it |
|---|---|
| Simple text captchas of XFileSharing sites | Haul reads them itself |
| Image captchas (XFileSharing `/captchas/…`, Keep2Share) | A [solving service](#a-solving-service), if you set one up; else you type the text in Haul's banner, no browser extension needed |
| Picture captchas (FileJoker) | You click the matching pictures in Haul's banner, no browser extension needed |
| reCaptcha, Cloudflare Turnstile | A [solving service](#a-solving-service), if you set one up; else you, [in your browser](#in-your-browser) with Haul's extension or the userscript |
| hCaptcha | A [service](#a-solving-service) that has it; else you, [in your browser](#in-your-browser) |

Cloudflare's browser check ("Just a moment…") is no captcha: a
[Cloudflare solver](cloudflare.md) passes it.

## A solving service

Optional: Haul hands captchas to a paid or self-run service before it asks you, so downloads go on
while nobody is at the screen. When the service cannot help, the captcha comes to you as before.
Some hosters forbid such services in their terms; breaking them can cost you your account there.

| Service | Costs | Turnstile | reCaptcha (also Enterprise) | hCaptcha | Image captchas |
|---|---|---|---|---|---|
| [2Captcha](https://2captcha.com) | per captcha | ✅ | ✅ | – | ✅ |
| [CapSolver](https://www.capsolver.com) | per captcha | ✅ | ✅ | – | ✅ |
| [Anti-Captcha](https://anti-captcha.com) | per captcha | ✅ | ✅ | – | ✅ |
| Other service with the same API (CapMonster Cloud, YesCaptcha, …) | depends | ✅ | ✅ | ✅ | ✅ |

The ticks are what each service's API documentation lists (checked 2026-12-18). With "Other service",
untick the kinds yours does not have. Picture captchas (FileJoker) always come to you.

### Setting it up

Under **Settings → Captchas → Captcha solving service**, choose the service, enter its API key and
tick the captcha kinds it gets. Only "other service" needs an address, such as `http://solver:8000`.
The key is stored encrypted and never shown again; leave the field empty to keep it.

Or use the environment, which counts while no service is chosen in the settings. Every kind the
service has then goes to it.

| Variable | Example | Purpose |
|---|---|---|
| `HAUL_CAPTCHA_SOLVER` | `2captcha` | The service: `2captcha`, `capsolver`, `anticaptcha` or `custom` |
| `HAUL_CAPTCHA_SOLVER_KEY` | – | Its API key |
| `HAUL_CAPTCHA_SOLVER_URL` | `http://solver:8000` | Its address; needed for `custom` |

### What happens

1. The download says *Captcha being solved automatically*, without a banner.
2. Haul asks the service every 5 seconds, for at most 2 minutes.
3. With an answer the download goes on. For Turnstile and reCaptcha from 2Captcha, CapSolver and
   Anti-Captcha, Haul also takes over the browser identity (User-Agent) they were solved with.
4. Without one, the captcha comes to you in the banner.

Two brakes keep it cheap and quick:

- **Cost brake**: after two tries of the service for the same link, its next captcha comes to you. A
  successful plugin call or an hour without a captcha for the link starts the count again. With
  2Captcha a wrong image answer is reported and refunded.
- **Pause**: a wrong key, no balance or a blocked IP pause the service for 30 minutes, an unreachable
  one for 5, or until you save the settings or press **Try again**. The settings show the reason, the
  counts of solved and failed captchas, the last failure and the balance (**Check balance**).

### Self-hosted services

There is no preset. One with the same `createTask` API works as *Other service with the same API* with
its address. In reports in [#97](https://github.com/firsttris/haul/issues/97), OhMyCaptcha solved none
of the Turnstiles of ddownload and Rapidgator (2Captcha did); an earlier OhMyCaptcha setup now counts
as "other service".

### Not yet verified

Hosters may bind a token to the IP address or browser that solved it. It is not tested with a real key
whether DepositFiles' Turnstile, Keep2Share's image captcha and others accept answers solved
elsewhere. If a hoster keeps rejecting them, untick that kind; the cost brake limits the loss to two
answers per link.

## In your browser

reCaptcha, hCaptcha and Turnstile only work on the hoster's own page. You solve them there, and Haul
takes the answer.

### The browser extension (first choice)

[Haul's browser extension](browser-extension.md) (Chrome, Edge, Brave, Firefox) needs no userscript
manager and no *Allow user scripts*, where the userscript's setup most often fails.

1. [Install](browser-extension.md#install) and [set it up](browser-extension.md#set-up) with Haul's
   address. *Solve Haul's captchas on the hoster's page* is on by default.
2. **Settings → Captchas** then says the extension is installed in this browser.
3. A waiting captcha shows as a banner at the top of Haul and in the tab title. Turn on the browser
   notification there to be told while Haul is in the background.
4. **Solve** opens the hoster page, which shows only the captcha. The answer goes to Haul, the
   download continues, and you can close the tab.

The answer goes only to the Haul address set in the extension, never to one the page or link names. If
you open Haul under another name (`http://192.168.1.5:8080` instead of `http://haul.local:8080`), the
captcha page says where it goes; that works if both names reach the same Haul.

### The userscript (without the extension)

> [!WARNING]
> Chrome, Edge, Brave and other Chromium browsers run userscripts only after you allow it: in the
> userscript manager's details (`chrome://extensions` → *Details*) turn on **Allow user scripts**.
> Before Chrome 138, turn on **Developer mode** at the top right of `chrome://extensions` instead.
> Otherwise **Solve** opens the full hoster page and Haul gets no answer. Firefox needs nothing.

1. Install [Tampermonkey](https://www.tampermonkey.net/) or [Violentmonkey](https://violentmonkey.github.io/).
2. In Haul, open **Settings → Captchas** and install `haul-captcha.user.js` from there.
3. and 4. as with the extension.

With both installed, the extension shows the captcha; if it is not set up, the userscript takes over.
Update a userscript older than version 2 from **Settings → Captchas**.

To be told on your phone, use [Notifications](notifications.md) or a
[script](scripts.md#example-captchas-on-your-phone).

A captcha waits 10 minutes; without an answer Haul tries again 30 minutes later. **Cancel** in the
banner fails the download at once; resuming asks again.

### Haul did not take the answer

The captcha page says why (extension, and userscript from version 4):

- **Already solved** (green): answered before, for example in another tab. Nothing to do.
- **Expired or cancelled**: its 10 minutes ran out or the download was paused. Press **Solve** again on
  the next one.
- **Did not accept the answer**: Haul does not know the captcha: it came from another Haul server, or
  Haul was restarted since.

Haul's log has a line `captcha answer not taken` with the reason.

### The captcha does not appear

If the captcha's script does not load or shows nothing within 15 seconds, the page says so (extension,
and userscript from version 3). Usually an ad blocker, privacy extension or DNS filter (Pi-hole,
AdGuard) blocks `challenges.cloudflare.com` (Turnstile), `www.google.com` (reCaptcha) or
`js.hcaptcha.com` (hCaptcha). Allow it for the hoster's page and press **Solve** again.

## Security

The extension and the userscript act only when Haul opens a page with a task in the `#…` part of the
URL, which is never sent to the hoster. The task has a one-time secret, so the answer reaches only the
download that asked.

Login captchas work the same way (ddownload's Turnstile), so you need no `xfss` cookie there.

## For plugin authors

```ts
const token = await ctx.captcha.solve({ kind: 'turnstile', siteKey, pageUrl });
const text = await ctx.captcha.solve({ kind: 'image', imageUrl, pageUrl });
const positions = await ctx.captcha.solve({ kind: 'grid', imageUrl: example, imageUrls: pictures, columns: 4, pageUrl });
```

`kind` is `recaptcha`, `hcaptcha`, `turnstile`, `image` or `grid`. A `grid` shows an example and up
to 36 pictures, loaded with the plugin's cookies; the answer is the clicked 1-based positions,
`"1,3,6"`. The XFileSharing base solves captchas in its forms itself. See [Plugins](plugins.md).
