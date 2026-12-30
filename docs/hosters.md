---
description: >-
  The file hosters Haul supports, with and without an account, and how to add accounts, passwords and deal with waits and limits.
---

# Hosters

Every hoster is a plugin. Direct HTTP(S) links work without a plugin.

- [Supported hosters](#supported-hosters)
- [Accounts](#accounts)
- [Multihosters](#multihosters)
- [Hoster notes](#hoster-notes)
- [Password-protected files](#password-protected-files)
- [Checksums](#checksums)
- [Waits and limits](#waits-and-limits)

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

The plugins also recognise the other domains of these hosters:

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

Folder links are resolved into their files when you add them, with sub-folders; the package gets the
folder's name. This happens in the background, so adding, even by Click'n'Load, never waits for it.

## Accounts

Add accounts under **Accounts & plugins**. Each plugin says there what it expects:

| Hoster | User | Password field |
|---|---|---|
| ddownload, ClicknUpload, Datanodes, FileQ, Filekeeper, Katfile, MdiaLoad, RapidRAR | user name | password, or the `xfss` cookie as `xfss=…` |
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

Passwords are stored encrypted with `APP_SECRET`. The page shows the account type, expiry date and
remaining traffic where the hoster tells them. With several accounts for a hoster, Haul takes the
one with the most traffic left; accounts the hoster rejected are skipped. An account with a traffic
limit is checked again when a link uses it and the last check is over 30 minutes old, others after
12 hours. One without traffic left is left out until the next check: a multihoster takes the link,
else it waits, unless free downloads are allowed and the hoster's plugin can load it as a guest.
These checks never ask for a captcha. If the hoster rejects an account during a download, Haul
checks the account again; when the login fails there too, it is marked invalid and the next try
takes another account. **Check** brings it back once it works again.

**XFileSharing sites with a login captcha** (ddownload's login has Turnstile): solve it in the
browser with the [userscript](captchas.md), or log in once in your browser and enter its `xfss` cookie
as the password: `xfss=…`.

**Google Drive** accounts are added with the cookies of a browser that is logged in to
drive.google.com: export them with an extension such as
Cookie-Editor (JSON, `cookies.txt` or a `Cookie: …` line) and paste them into the password field. An
optional line `User-Agent: …` makes Haul use the same browser identity.

## Multihosters

A multihoster (debrid service) downloads links of many hosters through one account. Haul supports
**Real-Debrid**, **AllDebrid**, **Debrid-Link**, **LinkSnappy** and **Mega-Debrid**. Add your account
under **Accounts & plugins** to see the hosters it downloads from. Haul asks the service for that
list when the account is checked, and again every 12 hours. AllDebrid also downloads from video sites such as
YouTube or Vimeo, always in the best quality it offers; while it prepares a video, Haul waits up to
3 minutes and otherwise tries again later.

Which way a link takes:

1. A premium account of the hoster itself comes first.
2. Otherwise, or when that account fails, a multihoster account that lists the hoster. Several of
   them are asked one after the other, in the order under **Accounts & plugins → Multihoster order**
   (move an account with its arrows). Until you set an order, the one with the most traffic left
   comes first; an account added after that joins at the end.
3. Otherwise the hoster's plugin without premium: free, or with a free account. Hosters that need an
   account wait for one.

Links of hosters Haul has no plugin for go through the multihoster too, when it lists them. If the
multihoster cannot take a link right now (daily limit for that hoster, hoster down at the service),
the link goes on to the next step, and that hoster is left out at that multihoster for the time the
service names. A download without premium then says why in its status. To keep such links premium
only, switch on **Settings → Downloads → Disable free downloads**: a link a premium account or
multihoster covers waits for the limit that one named instead of loading for free, and an account
that cannot download right now keeps its refusal (for example RapidGator's guest fallback instead of
a captcha). A multihoster that refuses a link without naming a time is not waited for; the refusal
stands. Links neither a premium account nor a multihoster covers still load free.

When Mega-Debrid cannot generate a download URL or rejects the IP address, Haul skips that
Mega-Debrid account for the hoster for one minute. With **Disable free downloads** on, the
link waits if no other paid route succeeds. If the IP address needs approval, approve the public
IP address of the Haul server or the package's proxy in your Mega-Debrid account.

Debrid services are meant for downloads from your own internet connection, which is where Haul runs
on a home server. Some refuse requests from servers in data centres or from VPNs; Haul then shows the
service's error at the download.

## Hoster notes

- **Google Drive**: public files and folders (with sub-folders, kept as folders in the package
  folder, and shortcuts), confirmation of large files, quota and rate limits with waits. Google documents are exported: in the format the title
  names (`Report.pdf`), otherwise like Drive's own download as Word, Excel or PowerPoint, otherwise
  PDF/ODF/text, as a last resort as ZIP.
- **Keep2Share**: free downloads only, one at a time and with one connection at the free speed
  (about 50 KB/s). Haul asks the API for the link; depending on load and on what your IP downloaded
  recently it answers at once, after a countdown, or after an image captcha you type in the banner
  at the top. When the free limit is reached (it lasts about an hour) all Keep2Share downloads
  wait. Files that are premium only or private fail with a message saying so. Folder links and
  premium accounts are not supported yet. The sister sites FileBoom, TezFiles and Publish2 work the
  same way.
- **BuzzHeavier**: the whole site is behind Cloudflare's browser check, so it needs a
  [Cloudflare solver](cloudflare.md). The link check works with one. The download failed
  with FlareSolverr (tested 2026-12-24), Byparr is not tested: Haul then says so, and you download the
  file in the browser.
- **MultiUp**: a MultiUp link is one file at several hosters. Haul adds a link for every mirror that
  is not known to be dead and whose hoster it supports, so the link grabber shows the same file more
  than once: keep one mirror and remove the others. Quasarr does that by itself.
- **MdiaLoad**: file pages look the same for dead links, so Haul asks the site's link checker.
- **MEGA**: the file arrives encrypted and is decrypted while it is saved (AES-CTR per segment, also
  when a download resumes). If the key is missing from the link, Haul asks for it like for a password.
  When the free transfer quota is used up, all MEGA downloads wait the time MEGA names.
- **Mediafire**: name and size come from the API when a link is added.
- **MegaUp**: its download page is always behind Cloudflare's browser check; Haul passes it with a
  [Cloudflare solver](cloudflare.md) and waits with a hint without one. The file itself comes from a
  server of its own (`megadl.…`) without the check, with several connections.
- **RapidGator**: without an account one file at a time, with a countdown and a Turnstile you solve
  in the browser ([userscript](captchas.md)); daily and hourly limits and the delay between downloads
  are waited out. A free download cannot be resumed (RapidGator refuses it): when it breaks off, it
  starts over. A premium account downloads through RapidGator's API, without countdown or captcha,
  and with the file's MD5.
- **Turbobit** and **Hitfile**: downloads need Turbo access. If the login asks for a captcha, solve it in the browser
  ([userscript](captchas.md)) or turn it off on the site in the account's settings ("Use a captcha
  to protect my account").
- **1fichier**: waits between downloads and for free slots are waited out without counting as failed
  attempts.
- **Gofile without account**: Haul keeps its requests few and respects the guest rate limit; when it
  is reached, all Gofile downloads wait.
- **DepositFiles**: free downloads only, one file at a time and one connection, after a short
  countdown and a Turnstile you solve in the browser ([userscript](captchas.md)). The download link
  is tied to your IP address. A reached limit for free downloads is waited out by all DepositFiles
  downloads. Folder links are not supported yet.
- **FileJoker**: free downloads show a captcha of pictures. Haul asks in the banner at the top: click every picture
  that matches the example (colour does not matter) and press OK, then Haul waits out the countdown (two
  minutes) and downloads. One connection, one free download at a time. Premium accounts are not tested.
- **ddownload**: free downloads without an account, or web login with a premium account. ddownload
  has turned off downloads through its API, so API keys no longer work. It is tested against
  recorded pages, not yet against a real premium account.

## Password-protected files

A download password can be given when adding links (**Password** in the link grabber; folders pass it
on to their files). If it is missing or wrong, Haul asks in the banner at the top, the same place as
for captchas. The password is stored with the download and never sent back to the UI. After three
wrong passwords the download fails; **Cancel** ends it at once; unanswered, Haul asks again after 30
minutes.

The same password is also tried first when the archive is extracted, since it is usually the same.
The API takes `password`, or `downloadPassword` and `passwords` separately.

Supported for 1fichier, Gofile, Mediafire and the XFileSharing hosters (Send, ddownload, ClicknUpload,
Datanodes, FileQ, Filekeeper, FreeDlink, Katfile, MdiaLoad, RapidRAR).

## Checksums

Where the hoster publishes a checksum, Haul verifies the file after the download: Google Drive (SHA-256/MD5), Gofile (MD5), Mediafire (MD5, SHA-1 or SHA-256), RapidGator (MD5, with a premium account), Filer.net (MD5), Turbobit and Hitfile (MD5), NitroFlare (MD5), Alfafile (MD5, with a premium account), BuzzHeavier (SHA-256, SHA-1 or MD5), Send (SHA-256) and MEGA (the
MAC in the key). A match shows "verified" next to the file. A mismatch downloads the file once
more and then reports "checksum wrong". One check runs at a time; checks can be turned off under
**Settings → Verify the checksum** (on by default).

## Waits and limits

- A wait the hoster asks for (free limit, countdown) is waited out and does not count as a failed
  attempt.
- A limit for the whole hoster (IP limit, free slots taken) makes all its downloads wait, instead of
  each one running into it.
- Free downloads use one connection per file where hosters refuse more. Premium downloads use up to
  **Settings → Connections per file**.
- Other errors are retried with a growing pause, up to **Settings → Retries**.

Missing a hoster? Plugins are small TypeScript files, see [Plugins](plugins.md).
