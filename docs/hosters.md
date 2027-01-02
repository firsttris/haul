---
description: >-
  The file hosters Haul supports, with and without an account, and how to add accounts, passwords and deal with waits and limits.
---

# Hosters

Add links, and accounts if you have them. Direct HTTP(S) links work too. Missing a hoster? Write a
[plugin](plugins.md).

> [!NOTE]
> Download only what you are allowed to, and keep to the hoster's terms: some forbid automated downloads, debrid
> or captcha services.

## Supported hosters

| Hoster | Without account | With account | Folders |
|---|:---:|---|:---:|
| 1fichier | ✅ waits between downloads | API key, no waits | ✅ |
| AkiraBox | ✅ Turnstile in the browser, download not tested | – | ✅ |
| Alfafile | ✅ countdown, captcha in the browser, not tested | premium login (e-mail and password), not tested | ✅ |
| AllDebrid ([multihoster](#multihosters)) | – | API key: the hosters AllDebrid supports | – |
| BuzzHeavier | link check only, with a [Cloudflare solver](cloudflare.md); the download fails with FlareSolverr | – | ✅ |
| ClicknUpload | ✅ countdown, captcha, download not tested | premium login (or `xfss` cookie), not tested | – |
| Datanodes | ✅ Turnstile in the browser | account login | – |
| Debrid-Link ([multihoster](#multihosters)) | – | API key: the hosters Debrid-Link supports | – |
| ddownload | ✅ | premium login (or `xfss` cookie) | – |
| DepositFiles | ✅ countdown, Turnstile in the browser | – | – |
| FileJoker | ✅ picture captcha: you click the matching pictures in Haul, 2-minute countdown | login, not tested | – |
| FileQ | ✅ text captcha | premium login | – |
| Filekeeper | ✅ reCaptcha in the browser | premium login | – |
| Filer.net | – | premium login (e-mail and password), download not tested | – |
| FreeDlink (freedl.ink, frdl.my) | ✅ hCaptcha in the browser, countdown, download not tested | `xfss` cookie, not tested | – |
| Gofile | ✅ guest token | API token | ✅ |
| Google Drive | ✅ public files | browser cookies: private files, fewer quota problems | ✅ |
| Hitfile | – | Turbo access (e-mail and password), download not tested | – |
| IronFiles | – | premium login, not tested | – |
| Katfile | ✅ countdown, captcha, download not tested | premium login (or `xfss` cookie), not tested | – |
| Keep2Share, FileBoom, TezFiles, Publish2 | ✅ image captcha when asked, countdown | – | – |
| KrakenFiles | ✅ Turnstile in the browser, download not tested | premium login (e-mail and password), not tested | – |
| LinkSnappy ([multihoster](#multihosters)) | – | Elite account: the hosters LinkSnappy supports, download not tested | – |
| MdiaLoad | ✅ countdown, Turnstile in the browser, download after it not tested | premium login (or `xfss` cookie), not tested | – |
| MEGA | ✅ free transfer quota | Pro account (no 2FA yet) | ✅ |
| Mega-Debrid ([multihoster](#multihosters)) | – | premium login: the hosters Mega-Debrid supports | – |
| Mediafire | ✅ | e-mail and password | ✅ |
| MegaUp | ✅ countdown, [Cloudflare solver](cloudflare.md) | – | – |
| MultiUp ([mirrors](#hoster-notes)) | ✅ becomes the links of its hosters | – | ✅ projects |
| NitroFlare | ✅ countdown, captcha, download not tested | premium login (e-mail and password), not tested | ✅ |
| RapidGator | ✅ countdown, Turnstile in the browser | premium login (e-mail and password) | – |
| RapidRAR | ✅ countdown, captcha, download not tested | premium login (or `xfss` cookie), not tested | – |
| Real-Debrid ([multihoster](#multihosters)) | – | API token: the hosters Real-Debrid supports | – |
| Send (send.now, send.cm, tusfiles, userscloud) | ✅ countdown, text captcha | premium login or API key | ✅ |
| Turbobit | – | Turbo access (e-mail and password), download not tested | – |

<details><summary>Other domains these hosters' links can have</summary>

| Hoster | Domains |
|---|---|
| 1fichier | 1fichier.com, alterupload.com, cjoint.net, desfichiers.com, desfichiers.net, dfichiers.com, dl4free.com, megadl.fr, mesfichiers.org, piecejointe.net, pjointe.com, tenvoi.com |
| AkiraBox | akirabox.to, akirabox.com |
| BuzzHeavier | bzzhr.co, buzzheavier.com, bzzhr.to |
| ClicknUpload | clicknupload and clickndownload with their changing endings (.click, .to, .cc, .co, .org, …) |
| ddownload | ddownload.com, ddl.to, ddl.ch |
| DepositFiles | depositfiles.com, depositfiles.org, dfiles.com, dfiles.eu, dfiles.ru |
| FreeDlink | freedl.ink, frdl.my, frdl.io, frdl.is, frdl.to, frdl.hk |
| Google Drive | drive.google.com, docs.google.com |
| Hitfile | hitfile.net, hil.to, hif.to, htfl.net, hitf.to, hitf.cc |
| Katfile | katfile.com, katfile.co, katfile.biz, katfile.space, katfile.ws, katfile.vip, katfile.online, katfile.cloud |
| Keep2Share | k2s.cc, keep2share.cc, k2share.cc, keep2s.cc, fileboom.me, fboom.me, tezfiles.com, publish2.me |
| MdiaLoad | down.mdiaload.com |
| MEGA | mega.nz, mega.co.nz |
| Mediafire | mediafire.com, mfi.re |
| Mega-Debrid | mega-debrid.eu |
| MultiUp | multiup.io, multiup.eu, multiup.org, goflix.sbs |
| NitroFlare | nitroflare.com, nitroflare.net, nitro.download |
| RapidGator | rapidgator.net, rg.to, rapidgator.asia |
| RapidRAR | rapidrar.com, rapidrar.cloud |
| Send | send.now, send.cm, sendit.cloud, tusfiles.com, tusfiles.net, userscloud.com, usersfiles.com, usercdn.com |
| Turbobit | turbobit.net, turbo.to, turb.to, turb.cc, trbt.cc, turbobit.cc, turbobit.pw |

</details>

Folder links become their files, sub-folders included, in a package with the folder's name. This runs
in the background, so adding (also by Click'n'Load) never waits.

## Accounts

Add them under **Accounts & plugins**. Passwords are stored encrypted with `APP_SECRET`.

| Hoster | User | Password field |
|---|---|---|
| ddownload, ClicknUpload, Datanodes, FileJoker, FileQ, Filekeeper, Katfile, MdiaLoad, RapidRAR | user name | password, or the `xfss` cookie as `xfss=…` |
| FreeDlink | – | the `xfss` cookie of frdl.my as `xfss=…` |
| IronFiles | user name | password |
| Send | user name, or empty | password, `xfss=…`, or the API key with an empty user |
| 1fichier | – | API key from the 1fichier settings |
| Debrid-Link (multihoster) | any name | API key from debrid-link.com/webapp/apikey |
| Real-Debrid (multihoster) | any name | private API token from real-debrid.com/apitoken |
| AllDebrid (multihoster) | any name | API key from alldebrid.com/apikeys |
| LinkSnappy (multihoster) | user name | password |
| Mega-Debrid (multihoster) | user name | password |
| Gofile | – | API token from your profile |
| Mediafire | e-mail | password |
| Alfafile, Filer.net, Hitfile, KrakenFiles, NitroFlare, RapidGator, Turbobit | e-mail | password |
| MEGA | e-mail | password (accounts with two-factor login are not supported yet) |
| Google Drive | – | cookies from the browser, see below |

**Login with a captcha** (ddownload has Turnstile): solve it with the
[extension or userscript](captchas.md#in-your-browser), or enter the `xfss` cookie of your logged-in
browser as the password: `xfss=…`.

**Google Drive**: export the cookies of a browser logged in to drive.google.com, for example with
Cookie-Editor (JSON, `cookies.txt` or a `Cookie: …` line), and paste them into the password field. An
optional line `User-Agent: …` makes Haul use the same browser identity.

### What Haul does with your accounts

- The page shows type, expiry date and remaining traffic, where the hoster tells them.
- With several accounts for a hoster, the one with the most traffic left is taken.
- An account without traffic left is skipped until its next check. A multihoster takes the link;
  without one it waits, or loads as a guest if free downloads are allowed and the plugin can.
- Accounts with a traffic limit are checked again when a link uses them and the last check is over
  30 minutes old, others after 12 hours. Checks never ask for a captcha.
- A rejected account is checked again; if its login fails too, it is marked invalid and the next one is
  taken. **Check** brings it back once it works.

## Multihosters

One account at a debrid service downloads from many hosters: **Real-Debrid**, **AllDebrid**,
**Debrid-Link**, **LinkSnappy** or **Mega-Debrid**. Add it under **Accounts & plugins** to see its
hosters (updated every 12 hours).

Which way a link takes:

1. A premium account of the hoster itself.
2. Otherwise, or when that fails, a multihoster that lists the hoster. Several are tried in the order
   under **Accounts & plugins → Multihoster order** (arrows). Until you set one, the most traffic left
   comes first; accounts added later join at the end.
3. Otherwise the hoster's plugin without premium: free or with a free account. Hosters that need an
   account wait for one.

Hosters without a Haul plugin work too, if a multihoster lists them.

> [!NOTE]
> Debrid services are meant for your own internet connection, such as a home server's. Some refuse
> data centre servers and VPNs; the download then shows their error.

### When a multihoster cannot take a link

If it cannot right now (daily limit, hoster down there), the link goes on to the next step, and that
hoster is skipped at that multihoster for the time it names. A download without premium says why in
its status.

To stay premium only, switch on **Settings → Downloads → Disable free downloads**:

- A link that a premium account or multihoster covers waits for the limit it named.
- An account that cannot download keeps its refusal (for example RapidGator's guest fallback instead
  of a captcha). So does a multihoster that names no time: it is not waited for.
- Links that neither covers still load free.

**Mega-Debrid**: when it cannot generate a download URL or rejects the IP address, the account is
skipped for that hoster for one minute. If the IP needs approval, approve the public IP of the Haul
server (or of the package's proxy) in your Mega-Debrid account.

**AllDebrid** also downloads from video sites such as YouTube or Vimeo, always in the best quality.
While it prepares a video, Haul waits up to 3 minutes, else tries again later.

## Hoster notes

- **Google Drive**: public files and folders (sub-folders and shortcuts kept), large files, waits on
  quota and rate limits. Google documents are exported in the format the title names (`Report.pdf`),
  else as Word, Excel or PowerPoint, else PDF/ODF/text, else ZIP.
- **Keep2Share** (also FileBoom, TezFiles, Publish2): free only, one file and one connection, about
  50 KB/s. The link comes at once, after a countdown, or after an image captcha you type in the banner
  at the top. A reached free limit (about an hour) makes all Keep2Share downloads wait. Premium-only
  and private files fail with a message. No folder links or premium accounts yet.
- **BuzzHeavier**: behind Cloudflare, needs a [Cloudflare solver](cloudflare.md). The link check
  works; the download failed with FlareSolverr (tested 2026-12-24), Byparr is not tested. Haul then
  says so: download the file in your browser.
- **MultiUp**: one file at several hosters. Haul adds every mirror that is not known dead and that it
  supports. In the link grabber, those with the same name and size become
  [one download](#the-same-file-at-several-hosters) after the online check. If the hosters report different
  sizes, the file shows more than once: keep one.
- **MdiaLoad**: dead links look like live ones, so Haul asks the site's link checker.
- **MEGA**: decrypted while it is saved, also after a resume. If the link has no key, Haul asks for it
  like a password. A used-up free quota makes all MEGA downloads wait as long as MEGA says.
- **MegaUp**: needs a [Cloudflare solver](cloudflare.md), else waits with a hint. The file itself
  comes without the check, with several connections.
- **RapidGator** free: one file at a time, countdown and a Turnstile you solve
  ([extension or userscript](captchas.md#in-your-browser)). Further free downloads wait for the active
  one instead of retrying every 15 minutes; on very long downloads one second file is tried after
  10 hours (and every hour after that if RapidGator still refuses). Daily, hourly and between-download
  limits are waited out. A broken free download starts over (RapidGator refuses resuming). Premium uses
  the API: no countdown or captcha, with MD5.
- **Turbobit**, **Hitfile**: downloads need Turbo access. If the login asks for a captcha, solve it
  ([extension or userscript](captchas.md#in-your-browser)) or switch off "Use a captcha to protect my
  account" in the site's account settings.
- **1fichier**: waits and full free slots do not count as failed attempts.
- **Gofile** without account: Haul sends few requests; at the guest rate limit all Gofile downloads
  wait.
- **DepositFiles**: free only, one file and one connection, after a countdown and a Turnstile
  ([extension or userscript](captchas.md#in-your-browser)). The link is tied to your IP. A reached
  limit makes all DepositFiles downloads wait. No folder links yet.
- **FileJoker** free: in the banner, click every picture that matches the example (colour does not
  matter), press OK, then wait two minutes. One file and one connection. Premium is not tested.
- **ddownload**: free without account, or web login with premium. API keys no longer work (ddownload
  turned off API downloads). Premium is tested against recorded pages, not a real account.

## Password-protected files

Enter the password when adding links (**Password** in the link grabber; folders pass it to their files). If it
is missing or wrong, Haul asks in the banner at the top:

- after three wrong passwords the download fails;
- **Cancel** ends it at once;
- unanswered, Haul asks again after 30 minutes.

It is stored with the download, never sent back to the UI, and tried first for extracting the archive.
The API takes `password`, or `downloadPassword` and `passwords` separately.

Works with 1fichier, Filer.net, Gofile, Mediafire, the XFileSharing hosters (Send, ddownload,
ClicknUpload, Datanodes, FileJoker, FileQ, Filekeeper, FreeDlink, Katfile, MdiaLoad, RapidRAR) and
through AllDebrid and LinkSnappy.
Real-Debrid and Mega-Debrid get the password entered with the links, but never ask for one.

## Checksums

Where the hoster publishes one, Haul verifies the finished file:

| Checksum | Hosters |
|---|---|
| SHA-256 or MD5 | Google Drive |
| MD5, SHA-1 or SHA-256 | Mediafire, BuzzHeavier |
| SHA-256 | Send |
| MD5 | Gofile, Keep2Share, Filer.net, Turbobit, Hitfile, NitroFlare, RapidGator and Alfafile (these two with premium) |
| MAC in the key | MEGA |

A match shows "verified" next to the file. A mismatch loads the file once more, then reports
"checksum wrong". One check runs at a time. Turn them off under **Settings → Downloads → Verify the checksum after the
download**
(on by default).

## The same file at several hosters

Paste the links of all hosters together, or add them later with **Add links …** in the package's menu. After the
online check, links in a package with the same name and size at different hosters become one download, the others
its mirrors. Haul tries premium accounts and multihosters for all of them first, then the free downloads in order.
When one is limited or fails, the next takes over. Hosters that show only a rounded size may not match; then the
links stay separate.

## Waits and limits

- Waits the hoster asks for (free limit, countdown) do not count as failed attempts.
- A limit for the whole hoster (IP limit, free slots taken) makes all its downloads wait.
- Free downloads use one connection where the hoster refuses more, premium up to
  **Settings → Downloads → Connections per file**.
- Other errors are retried with growing pauses, up to **Settings → Downloads → Retries**.
