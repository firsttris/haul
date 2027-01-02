---
title: Self-hosted download manager for direct links, videos, cloud storage and file hosters
description: >-
  Haul downloads direct links, videos, cloud storage and file hosters on your own server, NAS
  or Raspberry Pi. Premium accounts and free downloads, Click'n'Load, auto-extract, hoster plugins an agent writes. A tour in pictures.
image: social-preview.png
hide:
  - navigation
  - toc
---

<!-- The page to pass on: what Haul does, in pictures. Running it and the details are on the linked
     pages; the pictures come from bun run screenshots (development.md). -->

<div class="showcase-hero" markdown>

# Haul

<p class="showcase-claim">The self-hosted download manager for direct links, videos, cloud storage and file
hosters. Your server downloads, extracts and sorts, and your browser shows it live. A headless alternative to JDownloader and pyLoad.</p>

[Install](installation.md){ .md-button .md-button--primary } [All features](overview.md){ .md-button }

<p class="showcase-hinweis" markdown><strong>Beta:</strong> hosters change their pages, and then a plugin breaks. Read the [release notes](https://github.com/firsttris/haul/releases) before you update.</p>

</div>

<div class="showcase-shot showcase-shot--hero" markdown>
![Haul's download queue: five packages, five downloads running under a 60 MB/s limit, two waiting](screenshot.png){ .showcase-wide width="1440" height="860" }
![The download queue on a phone: packages with progress, speed and time left](screenshot-mobile.png){ .showcase-narrow width="390" height="844" loading="lazy" }
</div>

<div class="showcase-feature" markdown>
<div markdown>
<span class="showcase-kicker">Link grabber</span>

## Check the links before you start

Paste a whole list, or let it arrive over Click'n'Load or the browser extension. Haul checks every link,
shows name and size, and you set package name, target folder and password before anything downloads.
Single files are picked with checkboxes, to start or remove them.

[Browser extension](browser-extension.md) · [Click'n'Load](click-n-load.md)
</div>
<div class="showcase-shot" markdown>
![Link grabber with a package of checked links, each with name, size and status](screenshot-collector.png){ width="1440" height="860" loading="lazy" }
</div>
</div>

<div class="showcase-feature showcase-feature--flip" markdown>
<div markdown>
<span class="showcase-kicker">Downloads</span>

## Runs while you are away

A parallel queue with segmented downloads over range requests, resume after a restart, retries with backoff
and one bandwidth limit for everything. Waits and countdowns of free downloads are kept, limits of the
hoster respected, checksums verified.

[How a download runs](architecture.md)
</div>
<div class="showcase-phone" markdown>
![The download queue on a phone: packages with progress, speed and time left](screenshot-mobile.png){ width="390" height="844" loading="lazy" }
</div>
</div>

<div class="showcase-feature" markdown>
<div markdown>
<span class="showcase-kicker">Extraction</span>

## Extracted, one folder per package

RAR, 7z and ZIP are unpacked as soon as a package is complete, with a password list that learns. Multi-part
sets wait until every part is there. The Done view shows the download folder as it is on disk, with
extract, move and delete.

[Extraction](extraction.md)
</div>
<div class="showcase-shot" markdown>
![Done view: the download folder with an extracted photo archive and a finished video](screenshot-done.png){ width="1440" height="860" loading="lazy" }
</div>
</div>

<div class="showcase-feature showcase-feature--flip" markdown>
<div markdown>
<span class="showcase-kicker">Hosters</span>

## Your accounts, or free

1fichier, Datanodes, ddownload, DepositFiles, FileJoker, FileQ, Filekeeper, Gofile, Google Drive, Keep2Share, MEGA,
Mediafire, MegaUp, RapidGator and Send, plus every direct link. Premium accounts where you have them, free downloads where you do not,
folder links resolved into their files.

[Supported hosters](hosters.md#supported-hosters)
</div>
<div class="showcase-shot" markdown>
![Accounts and plugins: the installed hoster plugins and the accounts added to them](screenshot-accounts.png){ width="1440" height="860" loading="lazy" }
</div>
</div>

<div class="showcase-center" markdown>

<span class="showcase-kicker">When a hoster asks</span>

## Captchas and checks, in your browser

</div>

<div class="showcase-cards" markdown>
<div markdown>
**🧩 Simple captchas**

The text captchas of XFileSharing sites are read by Haul itself, image captchas typed in a banner.
[Captchas](captchas.md)
</div>
<div markdown>
**🖱️ reCaptcha, hCaptcha, Turnstile**

Solved in your own browser through Haul's extension or a userscript, or by an optional solving service; the download continues on the server.
[Extension or userscript](captchas.md#in-your-browser)
</div>
<div markdown>
**☁️ Cloudflare**

Some hosters show a browser check first. An optional solver next to Haul answers it, where the hoster's terms
allow it.
[Cloudflare check](cloudflare.md)
</div>
<div markdown>
**🔐 Passwords**

Password-protected files and folders, one password per package for download and archive.
[Password-protected files](hosters.md#password-protected-files)
</div>
</div>

<div class="showcase-center" markdown>

<span class="showcase-kicker">Plugins</span>

## A hoster is missing? An agent writes it.

<p class="showcase-claim">Every hoster is a small plugin in TypeScript. Name the hoster, and a coding agent
writes the plugin with its tests and proves it on the real hoster.</p>

</div>

<div class="showcase-cards" markdown>
<div markdown>
**🔎 Studies the hoster**

As a guest in a headless browser, with your login in a browser profile you control, and from the plugins of
JDownloader and pyLoad.
</div>
<div markdown>
**🧪 Writes and proves**

The plugin and tests against trimmed copies of the hoster's pages, then `haul probe` on the real hoster.
</div>
<div markdown>
**🛠️ Repairs**

When a plugin breaks, Haul saves the pages the hoster sent, and the agent repairs the plugin from them.
[Debugging a hoster](plugins.md#debugging-a-hoster)
</div>
<div markdown>
**📦 Runs without AI**

The finished plugin runs in Haul's QuickJS sandbox; your own load from `/config/plugins` with one click.
[Plugins with Claude Code](plugins-with-claude.md)
</div>
</div>

<div class="showcase-center" markdown>

## Why Haul?

<p class="showcase-claim">A download manager built for the server, with hoster plugins you can fix yourself.</p>

</div>

<div class="showcase-cards showcase-cards--six" markdown>
<div markdown>
**🖥️ Made for the server**

One Rust binary with the web UI built in. No VNC, no account in someone's cloud. On your own PC, the
same Haul runs as an [AppImage](installation.md#desktop-appimage) in its own window.
</div>
<div markdown>
**🪶 Light**

A Debian slim image with `7z` and `unrar` and SQLite inside, on amd64 and arm64, a Raspberry Pi included.
</div>
<div markdown>
**🔑 Your own accounts**

No debrid service in between: Haul uses your premium accounts and free downloads, on your server.
</div>
<div markdown>
**🔧 Plugins you can fix**

Small TypeScript files instead of a plugin system that only its authors understand.
[Plugins](plugins.md)
</div>
<div markdown>
**🌍 Three languages**

English, German and Simplified Chinese, every message from the server included, and the extension too.
</div>
<div markdown>
**🔌 Open to scripts**

A REST API, your own [scripts](scripts.md) after a download, [messages](notifications.md) through ntfy or
Telegram, and open source under AGPL-3.0.
[API for programs](api.md)
</div>
</div>

<div class="showcase-center" markdown>

## What you need

</div>

<div class="showcase-cards" markdown>
<div markdown>
**🏠 A server you have**

A home server, a NAS like Synology or Unraid, a VPS or a Raspberry Pi, with Docker or Podman.
</div>
<div markdown>
**🐳 One container**

`tristanteu/haul` with Docker Compose, a Podman Quadlet or `docker run`; the binary also runs without Docker.
[Installation](installation.md)
</div>
<div markdown>
**🤖 Or let an agent set it up**

Give Claude Code or another coding agent the repository and SSH access to your server.
[Installation](installation.md)
</div>
</div>

<div class="showcase-hero" markdown>

## Your downloads. <span class="showcase-accent">Your server.</span>

<p class="showcase-claim">For everyone who downloads large files regularly and has a server running anyway.</p>

[Install](installation.md){ .md-button .md-button--primary } [Write a plugin](plugins-with-claude.md){ .md-button } [Source code on GitHub](https://github.com/firsttris/haul){ .md-button }

</div>
