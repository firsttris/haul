<div align="center">

<img src="ui/public/favicon.svg" alt="Haul logo" width="72">

<h1>Haul: your downloads, on your server.</h1>

**A self-hosted download manager for file hosters: a headless JDownloader and pyLoad alternative for
Docker, your home server or NAS.**

Paste links or send them with Click'n'Load. Your server downloads, extracts and sorts them, your
browser shows it live. One Rust binary, a web UI and hoster plugins in TypeScript that an AI agent
can write for you.

[![CI](https://github.com/firsttris/haul/actions/workflows/ci.yml/badge.svg)](https://github.com/firsttris/haul/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/firsttris/haul?logo=github&label=release)](https://github.com/firsttris/haul/releases/latest)
[![Docker Pulls](https://img.shields.io/docker/pulls/tristanteu/haul?logo=docker&logoColor=white)](https://hub.docker.com/r/tristanteu/haul)
[![Image Size](https://img.shields.io/docker/image-size/tristanteu/haul/latest?logo=docker&logoColor=white&label=image)](https://hub.docker.com/r/tristanteu/haul)
[![Platforms](https://img.shields.io/badge/platform-amd64%20%7C%20arm64-lightgrey)](https://hub.docker.com/r/tristanteu/haul/tags)
[![Rust](https://img.shields.io/badge/built%20with-Rust-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Docs](https://img.shields.io/badge/docs-firsttris.github.io%2Fhaul-f0a43a?logo=materialformkdocs&logoColor=white)](https://firsttris.github.io/haul/)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue)](LICENSE)

[Why?](#-why-haul) •
[Features](#-features) •
[Hosters](#-supported-hosters) •
[Quick start](#-quick-start) •
[FAQ](#-faq) •
[Documentation](https://firsttris.github.io/haul/) •
[Contributing](#-contributing)

<img src="docs/screenshot.png" alt="Haul web UI: download queue with four packages, five downloads running under a 60 MB/s limit" width="900">

</div>

## 💡 Why Haul?

**Your downloads belong on the machine that stores them, not on the laptop that has to stay awake.**

JDownloader has the best hoster support there is, but it is a Java desktop app; on a server it runs
behind VNC or a cloud remote. pyLoad is made for servers, but many of its hoster plugins have fallen
behind. Haul is one small container built for a home server:

- **Headless from the start**: one Rust binary with an embedded web UI, no desktop, no VNC, no account
  in someone's cloud.
- **Light**: a Debian slim image with `7z` and `unrar`, SQLite, nothing else to run.
- **Hoster plugins you can fix yourself**: small TypeScript files, loaded from `/config/plugins` with
  one click, and a debug mode that saves exactly the pages a hoster sent.
- **…or let an AI agent write them**: the repository comes with a [Claude Code](https://code.claude.com/docs)
  skill. Name a hoster, and the agent writes the plugin and its tests, tries it on the real hoster
  and fixes it when the hoster changes its pages.

It runs wherever Docker or Podman runs: a Linux server, a NAS like Synology or Unraid, or an arm64
board like the Raspberry Pi. Without Docker it installs as a single binary with a systemd service.

## ✨ Features

Briefly per area; the details are on the linked page of the [documentation](https://firsttris.github.io/haul/).

| Area | What Haul does |
|---|---|
| ⬇️ [Downloads](https://firsttris.github.io/haul/architecture.html) | Parallel queue, segmented downloads over range requests, resume after restarts, retries with backoff, a global bandwidth limit, live progress over Server-Sent Events |
| 🗂️ [Hosters](https://firsttris.github.io/haul/hosters.html) | Premium accounts, free downloads with countdowns and waits, folder links resolved into their files, hoster-wide limits respected, [checksums](https://firsttris.github.io/haul/hosters.html#checksums) verified (MD5, SHA-1, SHA-256, MEGA MAC), [password-protected files](https://firsttris.github.io/haul/hosters.html#password-protected-files) |
| 🧩 [Captchas](https://firsttris.github.io/haul/captchas.html) · [Cloudflare](https://firsttris.github.io/haul/cloudflare.html) | Simple captchas solved by Haul, image captchas typed in the banner, reCaptcha, hCaptcha and Turnstile in your own browser through a userscript; Cloudflare's browser check with Byparr or FlareSolverr |
| 🔗 Link grabber | Online check, package name, target folder and password before you start; single files picked with checkboxes |
| 🧭 [Browser extension](https://firsttris.github.io/haul/browser-extension.html) · [Click'n'Load](https://firsttris.github.io/haul/click-n-load.html) | Chrome and Firefox: Click'n'Load 1 and 2 without anything running on your desktop, and *Send to Haul* in the right-click menu |
| 📦 [Extraction](https://firsttris.github.io/haul/extraction.html) | RAR, 7z and ZIP with progress, a password list that learns, incomplete multi-part sets left alone until they are complete; the Done view shows the download folder as it is on disk, with extract, move and delete |
| 🧪 [Plugins](https://firsttris.github.io/haul/plugins.html) | Small TypeScript files run in QuickJS inside the server, your own loaded from `/config/plugins` with one click, a debug mode that saves exactly the pages a hoster sent |

The UI is in English, German and Simplified Chinese, including every message from the server;
plugin messages without a Chinese text appear in English. The browser extension speaks all three.

## 🗂️ Supported hosters

| Hoster | Free | Account | Folders |
|---|:---:|:---:|:---:|
| **1fichier** | ✅ | API key | ✅ |
| **Datanodes** | ✅ | ✅ | |
| **ddownload** | | ✅ premium | |
| **FileQ** | ✅ | ✅ | |
| **Filekeeper** | ✅ | ✅ | |
| **Gofile** | ✅ | API token | ✅ |
| **Google Drive** (incl. Docs export) | ✅ | browser cookies | ✅ |
| **MEGA** | ✅ | ✅ | ✅ |
| **Mediafire** | ✅ | ✅ | ✅ |
| **MegaUp** | ✅ ([Cloudflare solver](https://firsttris.github.io/haul/cloudflare.html)) | | |
| **RapidGator** (rg.to) | ✅ | ✅ premium | |
| **Send** (send.now, send.cm, tusfiles, userscloud) | ✅ | ✅ premium, API key | ✅ |

Plus every direct HTTP(S) link. Details per hoster: [Hosters](https://firsttris.github.io/haul/hosters.html) in the documentation.

### 🤖 Missing a hoster? Let an agent write the plugin

Start [Claude Code](https://code.claude.com/docs) in a checkout of Haul and say which hoster you
need. The skill in [`.claude/skills/hoster-plugin`](.claude/skills/hoster-plugin/SKILL.md) tells
the agent how plugins are made here:

```text
> Write a plugin for example-hoster.com: free downloads and premium accounts, with folder links.
```

1. It starts from the closest existing plugin and reads the hoster's pages, also in a browser
   ([Playwright MCP](https://github.com/microsoft/playwright-mcp)) that it starts with a profile of
   its own. You log in to the hoster there once.
2. It writes the plugin with tests against those pages.
3. It tries the plugin on the real hoster with `haul probe`: check, resolve, download, compare
   name, size and checksum, and fixes it until the download works.
4. When a hoster changes its pages later, it repairs the plugin from the pages Haul saved.

You give it a test file and an account where one is needed, and solve the captchas. Drop the
built plugin into `/config/plugins`, or open a pull request so everyone gets it. How it works,
what it needs and what it may do: [Plugins with Claude Code](https://firsttris.github.io/haul/plugins-with-claude.html).

## 🐳 Quick start

```bash
mkdir haul && cd haul
curl -O https://raw.githubusercontent.com/firsttris/haul/main/docker/docker-compose.yml
# set APP_SECRET (openssl rand -hex 32) and your download folders, then
docker compose up -d
```

Open **http://localhost:8080**, create your login and add your hoster accounts under
*Accounts & plugins*.

<details>
<summary><b>docker run</b></summary>

```bash
docker run -d --name haul --restart unless-stopped \
  -p 8080:8080 -p 127.0.0.1:9666:9666 \
  -v ./config:/config \
  -v ./downloads/tmp:/downloads/tmp \
  -v ./downloads/done:/downloads/done \
  -e APP_SECRET="$(openssl rand -hex 32)" \
  tristanteu/haul:latest
```

</details>

<details>
<summary><b>Podman Quadlet</b></summary>

```bash
mkdir -p ~/.config/containers/systemd ~/haul/config ~/haul/downloads/{tmp,done}
curl -o ~/.config/containers/systemd/haul.container https://raw.githubusercontent.com/firsttris/haul/main/docker/haul.container
curl -o ~/.config/containers/systemd/haul.network https://raw.githubusercontent.com/firsttris/haul/main/docker/haul.network
# set APP_SECRET in haul.container, then
systemctl --user daemon-reload && systemctl --user start haul
```

</details>

<details>
<summary><b>Without Docker (systemd)</b></summary>

```bash
curl -fsSL https://raw.githubusercontent.com/firsttris/haul/main/scripts/install.sh | sudo sh
```

One binary with the UI and plugins built in, run as a systemd service; the script also installs 7-Zip
and unrar. Details: [Without Docker](https://firsttris.github.io/haul/installation.html#without-docker).

</details>

| Volume | Content |
|---|---|
| `/config` | database and your own plugins |
| `/downloads/tmp` | downloads in progress |
| `/downloads/done` | finished downloads, one folder per package |

Everything else, from environment variables to a reverse proxy setup, is in the
[installation guide](https://firsttris.github.io/haul/installation.html).

## ⚖️ Haul and the alternatives

| | What it is | Where Haul differs |
|---|---|---|
| JDownloader | Java desktop app with the widest hoster support | Haul is built headless: no desktop, no VNC, no cloud remote. Its plugins are based in part on JDownloader's and name the version they follow |
| pyLoad | Python download manager with a web UI, made for servers | Same idea, but one small binary, and plugins in TypeScript that an agent writes and repairs against the real hoster |
| A debrid service | Downloads through someone else's premium accounts, for a fee | Haul uses your own accounts and free downloads, on your own server |

## ❓ FAQ

<details>
<summary><b>My hoster is missing or a plugin broke. What now?</b></summary>

Open an [issue](https://github.com/firsttris/haul/issues/new), or let an agent do it: start Claude Code
in a checkout and name the hoster ([above](#-missing-a-hoster-let-an-agent-write-the-plugin)). Until a
fix is released, drop the built plugin into `/config/plugins` and click **Reload** under
*Accounts & plugins*.

</details>

<details>
<summary><b>Does it run on my NAS or Raspberry Pi?</b></summary>

Wherever Docker or Podman runs, on amd64 and arm64: a Linux server, Synology, Unraid, a Raspberry Pi.
Without Docker it installs as a single binary with a systemd service
([Installation](https://firsttris.github.io/haul/installation.html)).

</details>

<details>
<summary><b>What about captchas?</b></summary>

Simple ones Haul solves itself; image captchas you type in the banner. reCaptcha, hCaptcha and
Turnstile you solve in your own browser, a userscript hands the answer to Haul
([Captchas](https://firsttris.github.io/haul/captchas.html)). Hosters behind Cloudflare's "Just a moment…" work with an optional
solver ([Cloudflare check](https://firsttris.github.io/haul/cloudflare.html)).

</details>

<details>
<summary><b>How do links get from my browser to the server?</b></summary>

Paste them in the UI, or install the [browser extension](https://firsttris.github.io/haul/browser-extension.html): it takes
Click'n'Load from link sites and adds *Send to Haul* to the right-click menu, with nothing running
on your desktop.

</details>

<details>
<summary><b>Is it legal?</b></summary>

Haul is a download manager, like a browser's. Use it only for files you are allowed to download, and
within the terms of the hosters you use. It is not affiliated with any file hoster, JDownloader or
pyLoad.

</details>

## 📚 Documentation

The full documentation, with search, is at **[firsttris.github.io/haul](https://firsttris.github.io/haul/)**.

| | |
|---|---|
| [Installation](https://firsttris.github.io/haul/installation.html) | Compose, Quadlet, volumes, environment variables, updates, reverse proxy |
| [Hosters](https://firsttris.github.io/haul/hosters.html) | accounts, passwords, checksums, waits and limits |
| [Captchas](https://firsttris.github.io/haul/captchas.html) | the userscript for reCaptcha, hCaptcha and Turnstile |
| [Cloudflare check](https://firsttris.github.io/haul/cloudflare.html) | Byparr or FlareSolverr for hosters behind Cloudflare's "Just a moment…" |
| [Extraction](https://firsttris.github.io/haul/extraction.html) | archives, passwords, incomplete sets, the Done view |
| [Browser extension](https://firsttris.github.io/haul/browser-extension.html) | Click'n'Load and *Send to Haul* in Chrome and Firefox |
| [Click'n'Load](https://firsttris.github.io/haul/click-n-load.html) | how links from link sites reach the server, `haul-cnl` |
| [Architecture](https://firsttris.github.io/haul/architecture.html) | how the server, queue, plugins and downloads fit together |
| [Plugins](https://firsttris.github.io/haul/plugins.html) | writing and debugging hoster plugins |
| [Plugins with Claude Code](https://firsttris.github.io/haul/plugins-with-claude.html) | letting an AI agent write, test and repair a hoster plugin |
| [Development](https://firsttris.github.io/haul/development.html) | building, checks, architecture, API, releases |

## 🛠️ Development

Requires Rust (stable) and [Bun](https://bun.sh/) 1.4 (the version in `packageManager` of package.json).

```bash
git clone https://github.com/firsttris/haul
cd haul
bun install
bun run dev    # server on :8080, UI with hot reload on :5173, login admin / adminadmin
```

**Stack**: Rust with tokio, axum, reqwest and SQLite · hoster plugins in TypeScript, run in QuickJS
inside the server · React (rendered by TanStack Redact), TanStack Router, Query and Table, embedded in the binary.
More in [Architecture](https://firsttris.github.io/haul/architecture.html) and the [development guide](https://firsttris.github.io/haul/development.html).

## 🤝 Contributing

A hoster changed its pages or one is missing? Issues and pull requests are welcome, plugins most of
all: see [writing plugins](https://firsttris.github.io/haul/plugins.html), or let Claude Code write
one with the skill in the repository ([Plugins with Claude Code](https://firsttris.github.io/haul/plugins-with-claude.html)).
Please run `cargo test`, `cargo clippy`, `bun run test`, `bun run typecheck` and `bun run lint` before
opening a pull request ([Checks]({D}/development.html#checks)).

---

<div align="center">

⭐ Like Haul? A [star on GitHub](https://github.com/firsttris/haul) helps others find it.<br>
🐛 [Report a bug](https://github.com/firsttris/haul/issues/new) · 💡 [Request a feature](https://github.com/firsttris/haul/issues/new)

<sub>License: <a href="LICENSE">AGPL-3.0</a> · © Tristan Teufel and contributors<br>
The hoster plugins are based in part on JDownloader's GPL code and stay under <a href="plugins/LICENSE">GPL-3.0-or-later</a>.<br>
Changed versions you pass on or run for others must offer their source code under the AGPL; a commercial license without these obligations is available via <a href="https://teufel-it.de">teufel-it.de</a>.<br>
Haul is not affiliated with any file hoster, JDownloader or pyLoad. Use it only for files you
are allowed to download, and within the terms of the hosters you use.</sub>

</div>
