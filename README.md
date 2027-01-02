<div align="center">

<h1>Haul</h1>

**The self-hosted download manager for your server: direct links, videos, cloud storage and file hosters.**

<img src="docs/screenshot.png" alt="Haul web UI: download queue with five packages, five downloads running under a 60 MB/s limit" width="900">

An alternative to JDownloader and pyLoad: in Docker on your home server or NAS, or as an AppImage on your Linux
desktop. It downloads, extracts and sorts, and shows it live. Open source, one small binary, and hoster plugins that
an AI agent writes and repairs.

![Status: Beta](https://img.shields.io/badge/Status-Beta-orange)
[![CI](https://github.com/firsttris/haul/actions/workflows/ci.yml/badge.svg)](https://github.com/firsttris/haul/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/firsttris/haul?logo=github&label=release)](https://github.com/firsttris/haul/releases/latest)
[![License: AGPL-3.0](https://img.shields.io/badge/License-AGPL--3.0-blue)](LICENSE)
[![Docs](https://img.shields.io/badge/Docs-firsttris.github.io%2Fhaul-4f46e5?logo=astro&logoColor=white)](https://firsttris.github.io/haul/)
[![Docker Pulls](https://img.shields.io/docker/pulls/tristanteu/haul?logo=docker&logoColor=white)](https://hub.docker.com/r/tristanteu/haul)

[Why?](#why-haul) •
[Features](#features) •
[Hosters](#supported-hosters) •
[Quick start](#quick-start) •
[Writing plugins](#writing-plugins) •
[FAQ](#faq) •
[Documentation](https://firsttris.github.io/haul/) •
[Development](#development)

🎬 **Sibling project: [namarr](https://github.com/firsttris/namarr)**, the self-hosted renamer that names what Haul downloads for Plex, Jellyfin, Emby and Kodi

</div>

> [!WARNING]
> **Beta:** Haul is young. Hosters change their pages, and then a plugin breaks; Haul saves the pages the hoster
> sent, and an agent repairs the plugin from them. Read the [release notes](https://github.com/firsttris/haul/releases)
> before you update.

## Why Haul?

**A download manager built for the server, with hoster plugins you can fix yourself.**

**For whom?** Everyone who downloads large files regularly, from cloud storage, video sites or file hosters, and
has a server, a NAS or a Raspberry Pi running anyway, or just a Linux PC, with or without premium accounts.

- **Made for the server**: one Rust binary with the web UI built in, no VNC, no account in someone's cloud; on
  your Linux PC the same Haul runs as an [AppImage](#on-your-desktop-appimage) in its own window
- **Light**: a Debian slim image with `7z` and `unrar`, SQLite, nothing else to run, on amd64 and arm64
- **Plugins you can fix**: small TypeScript files, your own loaded from `/config/plugins` with one click
- **…or let an agent fix them**: name a hoster, and the agent writes the plugin and its tests, tries it on the real
  hoster and repairs it when the hoster changes its pages, see [Writing plugins](#writing-plugins)
- **Fair to the hosters**: Haul waits the countdowns and, as it is set up by default, keeps to the limits of free downloads

## Features

Briefly per area; the details are on the linked page of the [documentation](https://firsttris.github.io/haul/).

| Area | What Haul does |
|---|---|
| ⬇️ [Downloads](https://firsttris.github.io/haul/architecture.html) | Parallel queue, segmented downloads over range requests, resume after restarts, retries with backoff, a global bandwidth limit, live progress; several packages moved or removed at once, files renamed while they load |
| 🗂️ [Hosters](https://firsttris.github.io/haul/hosters.html) | Premium accounts, free downloads with countdowns and waits, folder links resolved into their files, hoster-wide limits respected, checksums verified (MD5, SHA-1, SHA-256, MEGA MAC) |
| 🧩 [Captchas](https://firsttris.github.io/haul/captchas.html) · [Cloudflare](https://firsttris.github.io/haul/cloudflare.html) | Simple captchas solved by Haul, image captchas typed in the banner, reCaptcha, hCaptcha and Turnstile in your own browser through Haul's extension (or a userscript), or all of them by an optional solving service (2Captcha, CapSolver, Anti-Captcha); Cloudflare's browser check with Byparr or FlareSolverr |
| 🔗 Link grabber | Online check, package name, target folder and password before you start; single files picked with checkboxes, to start or remove them; on the desktop, copied hoster links land there by themselves |
| 🧭 [Browser extension](https://firsttris.github.io/haul/browser-extension.html) | [Chrome Web Store](https://chromewebstore.google.com/detail/haul/cflalbdekjhngkhmlncpbknggmlfnhmj) (Chrome, Brave, Vivaldi), [Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/haul/eegnpapbdnhfikpohjdoghilmgokiehm) and [Firefox Add-ons](https://addons.mozilla.org/en-US/firefox/addon/haul-download-manager/): Click'n'Load 1 and 2 without anything running on your desktop, and *Send to Haul* in the right-click menu |
| 🎬 [Videos](https://firsttris.github.io/haul/videos.html) | YouTube, Vimeo and the other sites yt-dlp supports, in the quality you choose, with SponsorBlock; yt-dlp kept current by Haul |
| 📦 [Extraction](https://firsttris.github.io/haul/extraction.html) | RAR, 7z and ZIP with progress, a password list that learns, incomplete multi-part sets left alone until they are complete |
| 📜 [Scripts](https://firsttris.github.io/haul/scripts.html) | Your own executable files in `/config/scripts`, started in the background when a file or a package ends (after extraction), with the event as JSON; switched on in the UI, never written there |
| 🔔 [Notifications](https://firsttris.github.io/haul/notifications.html) | A message on your phone through ntfy or Telegram when a package is finished, something failed or a captcha waits |
| 🌐 [Proxies](https://firsttris.github.io/haul/proxies.html) | A package's downloads through an HTTP or SOCKS5 proxy, such as a VPN container |
| 📁 Done view | The download folder as it is on disk, with extract, move and delete |

Also: [password-protected files and folders](https://firsttris.github.io/haul/hosters.html#password-protected-files),
a [Click'n'Load forwarder](https://firsttris.github.io/haul/click-n-load.html) for the desktop,
*Send to Haul* in the share sheet of [iPhone, iPad and Mac](https://firsttris.github.io/haul/shortcut.html) with an Apple Shortcut,
a [REST API](https://firsttris.github.io/haul/api.html), a debug mode that saves exactly the pages a
hoster sent ([Debugging a hoster](https://firsttris.github.io/haul/plugins.html#debugging-a-hoster)), and an interface
in English, German and Simplified Chinese, including every message from the server; plugin messages without a
Chinese text appear in English. The browser extension speaks all three.

**Works with [namarr](https://github.com/firsttris/namarr):** the sibling project names films, series and music for Plex,
Jellyfin, Emby and Kodi.

**Works with [Quasarr](https://github.com/rix1337/Quasarr):** a separate program you run yourself, for content you may download.
Quasarr 9 or newer supports Haul (0.1.24 or newer) as a download manager, also for Radarr, Sonarr, Lidarr and Magazarr.

## Supported hosters

1fichier · AkiraBox · Alfafile · BuzzHeavier · ClicknUpload · Datanodes · ddownload · DepositFiles · FileJoker ·
FileQ · Filekeeper · Filer.net · FreeDlink · Gofile · Google Drive · Hitfile · IronFiles · Katfile ·
Keep2Share (with FileBoom, TezFiles and Publish2) · KrakenFiles · MdiaLoad · MEGA · Mediafire · MegaUp · MultiUp ·
NitroFlare · RapidGator · RapidRAR · Send (send.now, send.cm, tusfiles, userscloud) · Turbobit,
and the multihosters Real-Debrid, AllDebrid, Debrid-Link, LinkSnappy and Mega-Debrid with your account there.

Plus every direct HTTP(S) link. What works without an account, with one and for folders, and each hoster's domains:
[Hosters](https://firsttris.github.io/haul/hosters.html).
Missing one? [Let an agent write the plugin](#writing-plugins) or [ask for it](https://github.com/firsttris/haul/issues/new).

## How it works

```mermaid
flowchart LR
  Links["🔗 Links<br/>pasted, Click'n'Load, extension"] --> Haul["📥 Haul<br/>on your server"]
  Haul -->|"plugin per hoster"| Hoster["🌐 File hoster"]
  Hoster -->|"file"| Haul
  Haul --> Done["📁 /downloads/done<br/>extracted, one folder per package"]
  You(["👤 you"]) -.->|"captchas, in your browser"| Haul
  Agent(["🤖 your agent"]) -.->|"writes and repairs"| Plugin["🧩 Plugin"]
  Plugin -.-> Haul
```

1. You add **links**: pasted in the UI, from a website's Click'n'Load button, or with *Send to Haul* in the browser.
2. The **plugin** of the hoster turns each link into a direct download, with your account or as a free download.
   Everything that touches the file's bytes (segments, resume, speed limit, checksums) is Haul's own Rust core.
3. Finished packages are **extracted** and land in `/downloads/done`, one folder each.

## Haul and the alternatives

| | What it is | Where Haul differs |
|---|---|---|
| JDownloader | Java desktop app with the widest hoster support | Built for the server: no VNC, no cloud remote, and as an AppImage on the desktop as well. Haul's plugins are based in part on JDownloader's and name the version they follow |
| pyLoad | Python download manager with a web UI, made for servers | Same idea, but one small binary, and plugins in TypeScript that an agent writes and repairs against the real hoster |
| A debrid service | Downloads through someone else's premium accounts, for a fee | Haul is the download manager on your own server; it can use a debrid account ([Real-Debrid, AllDebrid, Debrid-Link, LinkSnappy, Mega-Debrid](https://firsttris.github.io/haul/hosters.html#multihosters)) next to your own accounts and free downloads |

## Quick start

Haul runs as one container (`tristanteu/haul`, amd64 and arm64) with SQLite inside; `7z` and `unrar` come with the
image. You need Docker or Podman on a Linux server, a NAS like Synology or Unraid, or a Raspberry Pi.

Pick the way that suits your server, or take the [AppImage](#on-your-desktop-appimage) on your Linux desktop:

- **By an agent:** give Claude Code or another coding agent this repository and SSH access to your server and say:
  "Set up Haul on my server, following the [installation guide](https://firsttris.github.io/haul/installation.html)."
- **Docker Compose:**

  ```bash
  mkdir haul && cd haul
  curl -O https://raw.githubusercontent.com/firsttris/haul/main/docker/docker-compose.yml
  # set your download folders in it, then
  docker compose up -d
  ```

- **Synology, Unraid or TrueNAS:** a template to paste, under [Haul on a NAS](https://firsttris.github.io/haul/nas.html).
- **Podman Quadlet:** unit files and start under [Podman Quadlet](https://firsttris.github.io/haul/installation.html#podman-quadlet).
- **docker run:** one command, under [docker run](https://firsttris.github.io/haul/installation.html#docker-run).
- **Without Docker:** one binary as a systemd service, with 7-Zip and unrar:
  `curl -fsSL https://raw.githubusercontent.com/firsttris/haul/main/scripts/install.sh | sudo sh`
  ([Without Docker](https://firsttris.github.io/haul/installation.html#without-docker)).

Then open **http://localhost:8080**, create your login with the setup code from the log (`docker logs haul`) and add your hoster accounts under *Accounts & plugins*.

| Volume | Content |
|---|---|
| `/config` | database and your own plugins |
| `/downloads/tmp` | downloads in progress |
| `/downloads/done` | finished downloads, one folder per package |

Environment variables, updates and a reverse proxy: [Installation](https://firsttris.github.io/haul/installation.html).

### On your desktop (AppImage)

No server? Haul also runs on your Linux PC, like JDownloader: download `haul-x86_64.AppImage` (or
`haul-aarch64.AppImage`) from the [latest release](https://github.com/firsttris/haul/releases/latest), make it
executable and double-click it. It opens in its own window, keeps its data in `~/.local/share/haul` and puts the
downloads in `~/Downloads/Haul` (another folder under *Settings → Downloads*); there is no login to create, and 7-Zip and unrar come with it. Hoster links you
copy land in the link grabber, as with JDownloader, so the browser extension is optional there. Closing the window
leaves Haul running; quit it under *Settings → General*. Details:
[Desktop (AppImage)](https://firsttris.github.io/haul/installation.html#desktop-appimage).

> [!IMPORTANT]
> A key encrypts the stored account passwords: Haul makes it on the first start and keeps it in `/config/secret`, or
> you set your own as `APP_SECRET`. Back up `/config`; without the key, the saved accounts cannot be read.

## Writing plugins

**Plugins are written by an AI agent, but run by Haul.** The agent studies the hoster once, writes the plugin with
tests and proves it on the real hoster. Then the plugin runs without any AI, inside Haul's QuickJS sandbox.

| Kind | When | Template |
|---|---|---|
| **XFileSharing site** (`createXfsPlugin`) | URLs like `/<12 chars>/name`, forms `op=download1/download2` | [`plugins/ddownload`](plugins/ddownload/), with quirks [`plugins/datanodes`](plugins/datanodes/) |
| **JSON API** | Guest tokens, API keys, folders | [`plugins/gofile`](plugins/gofile/), [`plugins/1fichier`](plugins/1fichier/) |
| **Plain pages** | A download button on the page | [`plugins/mediafire`](plugins/mediafire/) |

### In the repository, with an agent

The repository comes with skills for Claude Code and other agents. They are in `.agents/skills/`; `.claude/skills` links there:

| Skill | What for |
|---|---|
| [`hoster-plugin`](.agents/skills/hoster-plugin/SKILL.md) | Writes a new plugin or repairs a broken one: picks the closest existing plugin, reads JDownloader's and pyLoad's plugin for the hoster, writes plugin and tests, proves it with `haul probe` on the real hoster, updates the docs |
| [`browser-profile`](.agents/skills/browser-profile/SKILL.md) | Starts a **developer browser profile** (Brave, Chrome, Chromium, Edge, Vivaldi; native, Flatpak or macOS) with debugging port 9225 for the Playwright MCP from [`.mcp.json`](.mcp.json). You log in to the hoster there yourself, once |
| [`design-review`](.agents/skills/design-review/SKILL.md) | Reviews the UI's design: a whole area, or a pull request that changes the look |
| [`contribution-check`](.agents/skills/contribution-check/SKILL.md), [`tdd-review`](.agents/skills/tdd-review/SKILL.md), [`security-check`](.agents/skills/security-check/SKILL.md) | Check a pull request: wanted, built from the sources and simple; free of bugs and of holes, each proven by a failing test |
| [`docs-review`](.agents/skills/docs-review/SKILL.md) | Checks changed docs: true, short, inviting, in one place |
| [`narrow-down-bug`](.agents/skills/narrow-down-bug/SKILL.md) | Finds the cause of a bug that is not obvious |
| [`release`](.agents/skills/release/SKILL.md) | Publishes a new version, for the maintainer |

This is how it goes:

1. Start Claude Code in a checkout and say: **"Write a plugin for example-hoster.com: free downloads and premium
   accounts, with folder links."**
2. The agent starts from the closest plugin and looks at the hoster: as a guest in a headless browser, and for login,
   uploads and captchas in the developer profile it starts itself. There you log in and solve captchas; it never
   sees your password.
3. It writes `plugins/<name>/` with tests against trimmed copies of the hoster's pages.
4. It runs `haul probe`: check, resolve, download the shared test file, compare name, size and MD5, and fixes the
   plugin until the download works.
5. Pull request with the plugin – done. The [hoster probe workflow](https://firsttris.github.io/haul/plugins.html#testing-on-real-hosters)
   tries it on the real hoster again.

**Repairing** works the same: "Gofile fails with 'file not found' for links that work in the browser." The agent
reads the pages Haul saved, replays the flow, fixes the plugin and raises its version. What it needs from you and
what it may do: [Plugins with Claude Code](https://firsttris.github.io/haul/plugins-with-claude.html).

### By hand

1. Create `plugins/<name>/` after one of the templates; the API is in [Plugins](https://firsttris.github.io/haul/plugins.html),
   the SDK in [`packages/plugin-sdk`](packages/plugin-sdk/).
2. `bun run build:plugins`, then copy `plugins/dist/<name>.js` to `/config/plugins/` and click **Reload** under
   *Accounts & plugins*.
3. Test with `bun run test` and on the real hoster with `haul probe`, then open a pull request.

**Rules:** only `@haul/plugin-sdk` may be imported · throw the SDK's errors so the queue does the right thing ·
every message in German and English · no accounts, cookies or private links in the repository · captchas go
through `ctx.captcha.solve` or the SDK's XFileSharing base, never around them.

## FAQ

<details>
<summary><b>My hoster is missing or a plugin broke. What now?</b></summary>

Open an [issue](https://github.com/firsttris/haul/issues/new), or let an agent do it ([Writing plugins](#writing-plugins)).
Until a fix is released, drop the built plugin into `/config/plugins` and click **Reload** under *Accounts & plugins*.
</details>

<details>
<summary><b>Does it run on my NAS or Raspberry Pi?</b></summary>

Wherever Docker or Podman runs, on amd64 and arm64: a Linux server, Synology, Unraid, a Raspberry Pi. Without Docker
it installs as a single binary with a systemd service ([Installation](https://firsttris.github.io/haul/installation.html)).
</details>

<details>
<summary><b>What about captchas?</b></summary>

Simple ones Haul solves itself; image captchas you type in the banner. reCaptcha, hCaptcha and Turnstile you solve in
your own browser, and Haul's browser extension (or a userscript) hands the answer to Haul ([Captchas](https://firsttris.github.io/haul/captchas.html)).
Or set up a solving service (2Captcha, CapSolver, Anti-Captcha), which gets them first.
Hosters behind Cloudflare's "Just a moment…" work with an optional solver
([Cloudflare check](https://firsttris.github.io/haul/cloudflare.html)).
</details>

<details>
<summary><b>How do links get from my browser to the server?</b></summary>

Paste them in the UI, or install the [browser extension](https://firsttris.github.io/haul/browser-extension.html)
(from the [Chrome Web Store](https://chromewebstore.google.com/detail/haul/cflalbdekjhngkhmlncpbknggmlfnhmj), [Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/haul/eegnpapbdnhfikpohjdoghilmgokiehm) or
[Firefox Add-ons](https://addons.mozilla.org/en-US/firefox/addon/haul-download-manager/)): it
takes the links of Click'n'Load buttons and adds *Send to Haul* to the right-click menu, with nothing running on your desktop.
</details>

<details>
<summary><b>Is it legal?</b></summary>

Haul is a download manager, like the one in your browser: it fetches files you could also open in the browser, waits
the countdowns and, by default, keeps to the limits the hosters set. What you download with it, and how, is up to you:

- **Only download what you are allowed to.** Copyright law applies to Haul as it applies to your browser; in many
  countries, Germany among them, downloading a copy that was obviously uploaded or made unlawfully is itself unlawful.
- **The hosters' terms are yours to keep.** Accounts, debrid services, captcha solving services and Cloudflare
  solvers are optional, and some hosters forbid them, or automated downloads at all, in their terms. Breaking them
  can cost you your account there.
- **Videos:** Haul uses [yt-dlp](https://github.com/yt-dlp/yt-dlp), which Haul downloads from yt-dlp's releases.
  Video sites such as YouTube allow downloads only in some cases, and courts have judged tools like it
  differently; check what applies where you live.

Haul contains and provides no files and no links. It is not affiliated with any file hoster, video site, debrid or
captcha service, JDownloader, pyLoad or Quasarr. It comes without
any warranty ([AGPL-3.0](LICENSE), sections 15 and 16). This is not legal advice.
</details>

<details>
<summary><b>Is Haul developed with AI?</b></summary>

Yes, largely with coding agents, but not unchecked: every change brings tests, plugins are proven on the real hoster
with `haul probe`, CI runs tests, Clippy and Biome, and a person merges. The skills the agents follow are in the
repository, see [Writing plugins](#writing-plugins).
</details>

## Documentation

Everything in detail, with search: **https://firsttris.github.io/haul/**. To get started
[Installation](https://firsttris.github.io/haul/installation.html) and [Hosters](https://firsttris.github.io/haul/hosters.html),
for links from the browser the [browser extension](https://firsttris.github.io/haul/browser-extension.html) and
[Click'n'Load](https://firsttris.github.io/haul/click-n-load.html), for your own plugins
[Plugins](https://firsttris.github.io/haul/plugins.html) and [Plugins with Claude Code](https://firsttris.github.io/haul/plugins-with-claude.html),
and how it all fits together in [Architecture](https://firsttris.github.io/haul/architecture.html).

## Development

[![Rust](https://img.shields.io/badge/Rust-tokio%20%7C%20axum-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![SQLite](https://img.shields.io/badge/SQLite-sqlx-003b57?logo=sqlite&logoColor=white)](https://github.com/launchbadge/sqlx)
[![TypeScript](https://img.shields.io/badge/TypeScript-QuickJS-3178c6?logo=typescript&logoColor=white)](https://www.typescriptlang.org)
[![Bun](https://img.shields.io/badge/Bun-000000?logo=bun&logoColor=white)](https://bun.sh)
[![React](https://img.shields.io/badge/React-149eca?logo=react&logoColor=white)](https://react.dev)
[![TanStack](https://img.shields.io/badge/TanStack-Router%20%7C%20Query%20%7C%20Table-ff4154?logo=reactquery&logoColor=white)](https://tanstack.com)
[![Vite](https://img.shields.io/badge/Vite-646cff?logo=vite&logoColor=white)](https://vite.dev)

Requirements: Rust (stable) and Bun in the version from `packageManager` in `package.json`.

```bash
bun install
bun run dev                          # server on :8080, UI with hot reload on :5173, login admin / adminadmin
bun run test && bun run lint         # plus cargo test, cargo clippy, cargo fmt --check
scripts/browser-profile.sh start     # developer browser profile on port 9225 for the agent
```

How it works inside is in [Architecture](https://firsttris.github.io/haul/architecture.html), everything else in
[Development](https://firsttris.github.io/haul/development.html).

| Part | Content |
|---|---|
| `crates/haul` | Server: API, download engine, plugin host (QuickJS), Click'n'Load, extraction, `haul probe` |
| `crates/haul-cnl` | Click'n'Load forwarder for the desktop |
| `packages/plugin-sdk` | Types, helpers, XFileSharing base and test context for plugins |
| `plugins` | One folder per hoster, with tests |
| `ui` | Web UI in React, in English, German and Simplified Chinese (`messages/`), embedded in the binary |
| `extension` | Browser extension for Chrome, Edge and Firefox |
| `.agents/skills` | Skills for [agents](#in-the-repository-with-an-agent) |

Rules for agents in [`AGENTS.md`](AGENTS.md), which `CLAUDE.md` includes.

## Contributing

Bugs and ideas are welcome as an [issue](https://github.com/firsttris/haul/issues/new). The most helpful contribution
is a **plugin** for a hoster you use, or a fix for one that broke: skill `hoster-plugin` or [by hand](#by-hand).
What belongs in a pull request and which checks it needs is in
[Contributing](https://firsttris.github.io/haul/contributing.html).

---

<div align="center">

⭐ **Like Haul?** A [star on GitHub](https://github.com/firsttris/haul) helps others find it.

[Report a bug](https://github.com/firsttris/haul/issues/new) &nbsp;·&nbsp; [Request a hoster](https://github.com/firsttris/haul/issues/new) &nbsp;·&nbsp; [Documentation](https://firsttris.github.io/haul/)

<sub>License: <a href="LICENSE">AGPL-3.0</a> · © Tristan Teufel and contributors<br>
The hoster plugins are based in part on JDownloader's GPL code and stay under <a href="plugins/LICENSE">GPL-3.0-or-later</a>.<br>
Changed versions you pass on or run for others must offer their source code under the AGPL.<br>
Haul is not affiliated with any file hoster, video site, debrid or captcha service, JDownloader, pyLoad or Quasarr. Use it only for files you are allowed to download, and within the terms of the hosters you use.</sub>

</div>
