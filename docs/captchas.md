# Captchas

Haul handles four kinds of captchas.

| Kind | Who solves it |
|---|---|
| Simple text captchas of XFileSharing sites | Haul reads them itself |
| Image captchas (XFileSharing `/captchas/…`, Keep2Share) | A [solving service](#a-solving-service), if you set one up; else you type the text in Haul's banner, no browser extension needed |
| Picture captchas (FileJoker) | You click the matching pictures in Haul's banner, no browser extension needed |
| reCaptcha, Cloudflare Turnstile | A [solving service](#a-solving-service), if you set one up; else you, [in your browser](#in-your-browser) with Haul's extension or the userscript |
| hCaptcha | OhMyCaptcha or another [service](#a-solving-service) that has it; else you, [in your browser](#in-your-browser) |

Whenever a service cannot help, the captcha comes to you as before: nothing about the manual way
changes when you add a service.

Cloudflare's automatic browser check ("Just a moment…") is not a captcha you solve: a
[Cloudflare solver](cloudflare.md) passes it.

## A solving service

Optional. Haul can hand captchas to a service before it asks you, so downloads keep running while
nobody is at the screen (issue [#97](https://github.com/firsttris/haul/issues/97)). All the services
below speak the same `createTask` / `getTaskResult` API; Haul has one client with a preset per
service.

| Service | Costs | Turnstile | reCaptcha (also Enterprise) | hCaptcha | Image captchas |
|---|---|---|---|---|---|
| [2Captcha](https://2captcha.com) | per captcha | ✅ | ✅ | – | ✅ |
| [CapSolver](https://www.capsolver.com) | per captcha | ✅ | ✅ | – | ✅ |
| [Anti-Captcha](https://anti-captcha.com) | per captcha | ✅ | ✅ | – | ✅ |
| [OhMyCaptcha](https://github.com/shenhao-stu/ohmycaptcha), self-hosted | your hardware | ✅ | ✅ | ✅ | – |
| Other service with the same API (CapMonster Cloud, YesCaptcha, …) | depends | ✅ | ✅ | ✅ | ✅ |

The ticks are what each service's API documentation lists (checked 2026-12-18); the task types
differ per service (CapSolver says `AntiTurnstileTaskProxyLess`, the others
`TurnstileTaskProxyless`), the preset takes care of that. For "other service" Haul uses the common
names (`TurnstileTaskProxyless`, `RecaptchaV2TaskProxyless`, `RecaptchaV2EnterpriseTaskProxyless`,
`HCaptchaTaskProxyless`, `ImageToTextTask`); untick the kinds your service does not have. Picture
captchas (FileJoker) always come to you.

### Setting it up

Under **Settings → Captchas → Captcha solving service** choose the service, enter its API key and
tick the captcha kinds it should get. The paid services need no address; for OhMyCaptcha or another
service enter where it runs, for example `http://ohmycaptcha:8000`. The key is stored encrypted, like
account passwords, and never shown again; leave the field empty to keep it.

Or set it through the environment, used while no service is chosen in the settings:

| Variable | Example | Purpose |
|---|---|---|
| `HAUL_CAPTCHA_SOLVER` | `2captcha` | The service: `2captcha`, `capsolver`, `anticaptcha`, `ohmycaptcha` or `custom` |
| `HAUL_CAPTCHA_SOLVER_KEY` | – | Its API key (OhMyCaptcha: its `CLIENT_KEY`) |
| `HAUL_CAPTCHA_SOLVER_URL` | `http://ohmycaptcha:8000` | Its address; needed for `ohmycaptcha` and `custom` |

From the environment, every kind the service has goes to it.

### What happens

1. A plugin meets a captcha. If a service is set up for that kind, Haul sends it there; the download
   says *Captcha being solved automatically*, and no banner appears.
2. Haul asks for the result every 5 seconds, for at most 2 minutes.
3. With an answer, the download goes on. Turnstile and reCaptcha answers from 2Captcha, CapSolver and
   Anti-Captcha carry the browser identity (User-Agent) they were solved with; the plugin's later
   requests to that site go out with it, as the services ask.
4. Without one (the service cannot solve it, takes too long), the captcha comes to you in the banner
   as before.

Two brakes keep it cheap and quick:

- **Cost brake**: a wrong answer to an image captcha makes the hoster ask again, and every round
  costs. After two answers from the service for the same link, the next captcha for that link comes to
  you. A plugin call that succeeds starts the count again; so does an hour without a captcha for that
  link. With 2Captcha, Haul also reports a wrong image answer (when the same link asks again), which
  gives the money back.
- **Pause**: a wrong key, no balance, a blocked IP or a service that does not answer pauses the
  service: 30 minutes for the account problems, 5 minutes when it is not reachable, or until you
  save the settings or press **Try again**. Meanwhile every captcha comes straight to you. The
  settings show the reason, how many captchas were solved and failed, the last failure, and the
  balance (**Check balance**).

### OhMyCaptcha

[OhMyCaptcha](https://github.com/shenhao-stu/ohmycaptcha) solves Turnstile, reCaptcha and hCaptcha in
a browser of its own (Playwright) and image tasks with an AI model. Be aware of what it needs:

- Its author recommends an **NVIDIA GPU with 8 GB of VRAM** for the local model
  (Qwen3.5-2B through SGLang or vLLM, [Local model](https://shenhao-stu.github.io/ohmycaptcha/deployment/local-model/)).
- **reCaptcha v2** goes through the audio challenge, which needs an extra **cloud model**
  (`CLOUD_BASE_URL`, `CLOUD_API_KEY`, `CLOUD_MODEL`, any OpenAI-compatible API).
- Its `ImageToTextTask` answers a structured description, not the plain text a hoster wants, so image
  captchas stay with you even with OhMyCaptcha. Its balance is a fixed number, so Haul does not show it.
- Its issue tracker had open reports about hCaptcha and about reCaptcha v2 timeouts when this was
  written (December 2026). Expect some captchas to fall back to you.

Its documentation shows no ready-made image; the repository has a `Dockerfile.render`. A Compose
service built from it (not tested with Haul):

```yaml
services:
  haul:
    environment:
      - HAUL_CAPTCHA_SOLVER=ohmycaptcha
      - HAUL_CAPTCHA_SOLVER_URL=http://ohmycaptcha:8000
      - HAUL_CAPTCHA_SOLVER_KEY=choose-a-key
  ohmycaptcha:
    build:
      context: https://github.com/shenhao-stu/ohmycaptcha.git
      dockerfile: Dockerfile.render
    container_name: ohmycaptcha
    restart: unless-stopped
    environment:
      - CLIENT_KEY=choose-a-key
      # Image tasks: your local model server; reCaptcha v2 audio: a cloud model.
      - LOCAL_BASE_URL=http://sglang:30000/v1
      - CLOUD_BASE_URL=https://your-openai-compatible-endpoint/v1
      - CLOUD_API_KEY=your-api-key
```

Like Byparr, it should reach the internet through the same connection as Haul, and its port need not
be published.

### Not yet verified

Hosters may bind a token to the IP address or browser that solved it. Whether DepositFiles' Turnstile,
Keep2Share's image captcha and the others accept answers solved elsewhere has not been tested with a
real key yet; the client is tested against the documented answers of each service only. If a hoster
keeps rejecting the service's answers, untick that kind: the cost brake limits the loss to two
answers per link.

## In your browser

reCaptcha, hCaptcha and Turnstile only work on the hoster's own page. Haul lets you solve them in your
browser on that page and takes the answer. Two ways, the same result:

### The browser extension (first choice)

[Haul's browser extension](browser-extension.md) for Chrome, Edge, Brave and Firefox does it without a
userscript manager and without *Allow user scripts*, which is where the userscript's setup most often
goes wrong:

1. [Install the extension](browser-extension.md#install) and [set it up](browser-extension.md#set-up)
   with Haul's address. *Solve Haul's captchas on the hoster's page* is on by default.
2. **Settings → Captchas** in Haul then says that the extension is installed in this browser.
3. When a captcha is waiting, a banner appears at the top of Haul, and in the tab title. Turn on the
   browser notification in the same settings to be told when Haul is in the background.
4. **Solve** opens the hoster page. The extension shows only the captcha there and sends the answer to
   Haul. The download continues by itself; you can close the tab.

The answer always goes to the Haul address set up in the extension, never to an address the page or the
link names. If you open Haul under another name (`http://192.168.1.5:8080` instead of
`http://haul.local:8080`), the captcha page says where the answer goes; it still arrives as long as both
names reach the same Haul.

### The userscript (without the extension)

1. Install [Tampermonkey](https://www.tampermonkey.net/) or [Violentmonkey](https://violentmonkey.github.io/).

   **Chrome, Edge, Brave and other Chromium browsers** run userscripts only after you allow it:
   open the extension's details (`chrome://extensions` → *Details*) and turn on
   **Allow user scripts**. In older versions (before Chrome 138) there is no such switch; turn on
   **Developer mode** at the top right of `chrome://extensions` instead. Without it the userscript
   is installed but never runs: **Solve** opens the full hoster page, and Haul gets no answer.
   Firefox needs nothing of this.
2. In Haul, open **Settings → Captchas** and install the userscript `haul-captcha.user.js` from there.
3. and 4. as with the extension.

With both installed, the extension shows the captcha and the userscript stands back (it waits up to
0.3 seconds for the extension's mark on the page). If the extension is not set up, the userscript takes
over. Version 2 of the userscript knows this; update an older one from **Settings → Captchas**.

To be told on your phone, let a [script](scripts.md#example-captchas-on-your-phone) listen to
`captcha.waiting`.

A captcha waits 10 minutes for you. Without an answer, Haul tries again 30 minutes later. **Cancel**
in the banner fails the download at once; resuming it asks again.

## Security

The extension and the userscript only act when Haul opens a page with a task in the `#…` part of the
URL. That part is never sent to the hoster. The task carries a one-time secret, so the answer only
reaches the download that asked for it.

The same mechanism solves captchas on login pages, for example ddownload's Turnstile, so you do not need
to enter the `xfss` cookie there.

## For plugin authors

```ts
const token = await ctx.captcha.solve({ kind: 'turnstile', siteKey, pageUrl });
const text = await ctx.captcha.solve({ kind: 'image', imageUrl, pageUrl });
const positions = await ctx.captcha.solve({ kind: 'grid', imageUrl: example, imageUrls: pictures, columns: 4, pageUrl });
```

`kind` is `recaptcha`, `hcaptcha`, `turnstile`, `image` or `grid`. A `grid` shows an example and
up to 36 pictures, which the core loads with the plugin's cookies; the answer is the 1-based positions the
user clicked, `"1,3,6"`. The XFileSharing base finds and solves
captchas in its forms by itself. See [Plugins](plugins.md).
