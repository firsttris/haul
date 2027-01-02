---
description: >-
  How Haul is put together: one Rust process with the web UI, the download queue and hoster plugins in an embedded JavaScript engine.
---

# Architecture

One Rust process serves the web UI, runs the download queue and executes the hoster plugins in an
embedded JavaScript engine.

## Overview

```mermaid
flowchart LR
  B[Browser<br>web UI] -- HTTP, SSE --> A[axum<br>/api]
  X[Browser extension] -- links, CNL --> A
  C[haul-cnl<br>on the desktop] -- API token --> A
  P[Web page] -- Click'n'Load :9666 --> L[CNL listener]
  A --> E[Engine<br>queue and scheduler]
  L --> E
  E --> Q[Plugin host<br>QuickJS]
  Q -- login, pages --> H[(File hoster)]
  E --> W[Workers<br>reqwest, range segments]
  W -- bytes --> H
  W --> T[/downloads/tmp/]
  T --> D[/downloads/done/]
  D --> Z[Extraction<br>unrar, 7z]
  E --> S[(SQLite<br>/config/haul.db)]
```

A hoster's plugin logs in, solves what the hoster asks for and returns only the direct URL. The engine
loads the bytes in parallel range segments, saves each segment's progress in SQLite, moves the file into
the package folder and extracts finished packages. The UI follows every step live.

## Components

| Part | Where | Choice |
|---|---|---|
| HTTP server and API | `crates/haul/src/api.rs`, `auth.rs` | Rust, tokio, axum, gzip and brotli |
| Queue and scheduler | `engine/scheduler.rs`, the engine's other tasks next to it | fills free slots every 2 seconds or when woken |
| Download workers | `engine/worker.rs`, `transfer.rs`, `take_over.rs`, `segments.rs` | reqwest, a cookie jar per account, range segments |
| Plugin host | `plugins/` | TypeScript bundled with esbuild, run in rquickjs |
| Captchas and questions | `captcha.rs`, `solver/` | answered in the UI, by the userscript (token captchas) or an optional solving service |
| Extraction | `engine/extract.rs`, `extract/` | `unrar` for RAR, `7z` for the rest and as fallback |
| yt-dlp | `ytdlp/` | finds, installs and updates yt-dlp for [video sites](videos.md) |
| Checksums and decryption | `engine/hash.rs`, `engine/crypt.rs` | MD5, SHA-1, SHA-256, MEGA MAC; AES-CTR for MEGA |
| Notifications | `notify/` | ntfy or a Telegram bot |
| Scripts | `scripts/` | your executables in `/config/scripts` |
| Done view | `files.rs` | browse, move, delete inside the done folder only |
| Database | `db.rs`, `crates/haul/migrations/` | SQLite via sqlx, migrated at start, after a copy if an older version made it |
| Live updates | `events.rs` | Server-Sent Events on `/api/events` |
| New version | `release.rs` | asks GitHub once a day, shown in the sidebar |
| External IP check | `engine/ip_watch.rs` | optional check while a hoster limit waits; restarts direct downloads on IP change |
| Click'n'Load | `cnl.rs`, `crates/haul-cnl` | listener on `:9666`, forwarder for the desktop |
| Desktop mode | `desktop/` | `haul desktop` for the [AppImage](installation.md#desktop-appimage) |
| Web UI | `ui/` | Vite, React (rendered by TanStack Redact), TanStack Router, Query and Table, embedded with rust-embed |
| Plugin SDK | `packages/plugin-sdk` | types, helpers, XFileSharing base, test context |
| Browser extension | `extension/` | Chrome, Edge and Firefox: Click'n'Load, *Send to Haul*, captchas on the hoster's page |

Paths without a prefix are in `crates/haul/src/`.

At start the server reads its [environment variables](installation.md#environment-variables), creates
the folders, opens the database, loads the plugins, creates the first user if configured, and starts the
API, the Click'n'Load listener and the scheduler.

On `SIGTERM`, Ctrl+C or **Quit Haul** (desktop mode) it stops the workers and live events, gives other
requests 3 seconds and each worker up to 10 seconds to save its progress, then closes the database.
`haul.db` alone is complete then.

## The life of a download

Every download has one status. Packages group downloads and own the target folder and passwords.

```mermaid
stateDiagram-v2
  [*] --> collected: link grabber
  [*] --> queued: added with start
  [*] --> crawling: folder link
  crawling --> collected: expanded into files
  collected --> queued: start
  queued --> resolving: free slot
  resolving --> downloading: direct URL
  downloading --> finished
  resolving --> queued: retry or wait
  downloading --> queued: retry or wait
  resolving --> failed
  downloading --> failed
  queued --> paused
  downloading --> paused
  paused --> queued: resume
  failed --> queued: resume
```

1. **Added**: `POST /api/links`, the browser extension or Click'n'Load create a package. Links stay in
   the link grabber (`collected`) unless added with *start*; Click'n'Load links always stay there.
2. **Online check**: plugins with `check` report name, size, checksum and whether the file is online.
   Packages that start at once are checked too, while they load. With `checkMany`, up to 100 links go into
   one request. A limited hoster's other links wait (up to 30 minutes, three times in a row at most); the
   rest stays unknown. Then [mirrors](#mirrors) are grouped.
3. **Queued**: the scheduler starts downloads in package order (as added or moved in the UI), up to
   *Parallel downloads*, skipping those whose `retry_at` is in the future. A `serial` hoster gets one at
   a time per proxy profile while resolving; a hoster with `maxFreeDownloads` (or a learned parallel-slot
   limit in `engine/transfer_hold.rs`) keeps further free downloads queued until an active free transfer
   ends instead of polling it (with an optional timed probe such as RapidGator's 10 hours). Downloads
   waiting for a captcha or password give their slot away (`engine/slot.rs`).
4. **Resolving**: the worker calls `resolve` with an enabled account of the hoster, if any. The plugin
   returns the direct URL and optionally headers, file name, checksum, decryption key and connection
   limit. A limited or failing link hands over to its [mirrors](#mirrors).
5. **Downloading**: the worker checks that the file fits on the disks (if not, it retries every minute,
   `engine/room.rs`), plans the segments and streams them into `<tmp>/<id>.part`.
6. **Finished**: the checksum is verified if there is one, the file moves to `<done>/<package folder>/`
   under a free name, and the package is extracted once all its downloads are done. To another disk the
   file is copied; a pause ends the copy, and resuming starts it again. A name the user gave the file
   meanwhile (`engine/rename.rs`) counts from here on; until then it is kept apart from the hoster's, which
   tells mirrors and archive parts.

After a restart, resolving and downloading entries go back to the queue and continue from the saved
progress. A download with all its bytes does not ask its hoster again. Files of downloads you were
deleting when Haul was killed are removed now (`deleted_parts`).

## Folder links

A plugin with `crawl` expands a folder link into its files when it is added; until then it is
`crawling` and is not downloaded. Each file becomes its own download, with the folder's password and the
listed checksum. Interrupted crawls start again, and your changes meanwhile (such as a new package name)
are kept.

## Hoster plugins

A plugin is a TypeScript file that `scripts/build-plugins.ts` bundles into `plugins/dist/<name>.js`.
Built-in ones sit in `/app/plugins` in the image, or are embedded in the binary without
`HAUL_BUILTIN_PLUGINS`. Yours go to `/config/plugins` and win over a built-in one with the same `id`.

A plugin declares its `id`, the URL patterns it `matches`, its account form and up to five functions:

| Function | Called | Returns |
|---|---|---|
| `check(link, ctx)` | online check | name, size, checksum, online or offline |
| `checkMany(links, ctx)` | online check of up to 100 links at once | one result per link |
| `crawl(link, ctx)` | when a folder link is added | the files and a folder name |
| `resolve(link, ctx)` | before every download attempt | direct URL, headers, name, checksum, decryption key |
| `checkAccount(ctx)` | when an account is added or checked | premium, traffic left, valid until |

Every call runs in a fresh QuickJS runtime, so a plugin keeps no state and a broken call cannot affect
the next one. Limits per call:

| Limit | Value |
|---|---|
| Time, not counting captchas waiting for you and up to 10 minutes of countdowns | 5 minutes |
| Memory | 64 MiB |
| Stack | 1 MiB |

Plugins have no network or file access. They reach the hoster through `ctx.http`, which Rust carries out
with the account's cookie jar; the session is saved with the account, so logins survive. Heavy crypto
runs in Rust (`ctx.crypto`). With `RUST_LOG=haul=debug`, see
[Debugging a hoster](plugins.md#debugging-a-hoster).

## Multihosters

A multihoster plugin (`multihoster: true`, e.g. Debrid-Link) has no URL patterns. Its `checkAccount`
names the domains it serves, stored in `accounts.hosts`. `engine/resolve.rs` tries, in this order:

1. the hoster plugin with a premium account (unknown premium counts as premium),
2. the multihoster accounts covering the link's host or one of the plugin's `domains`, in your order
   (`accounts.priority`, `PUT /api/accounts/order`), then the unordered ones, most traffic left first,
3. the hoster plugin without premium, or the plain link if no plugin knows it.

- A failing multihoster hands the link on. A `TemporaryError` with seconds leaves that hoster out at
  that account until then; its limits never become hoster-wide waits.
- If step 3 takes a link a multihoster lists, `downloads.free_reason` keeps its message for the UI.
- With `disableFreeDownloads`, such a link waits for the time the multihoster named instead of loading
  free, and a refusal without one stands. `ctx.freeFallback` is `false` then, so an account that cannot
  download keeps its refusal (RapidGator's 423). Links nothing paid covers still load free.

## Mirrors

One file on several hosters can be added with several links. After the online check, links of a package
with the same name, size and folder (and checksum, if both have one) on **different** hosters are
grouped. The first stays the download; the others go to `download_mirrors` and do not count on their own.

- All links are tried for a premium account or multihoster first, then as free downloads, each in the
  order main link, mirrors.
- The link that resolves becomes the download's link; the partial file is resumed if the mirror supports
  ranges and has the same size.
- A hoster limit holds only for that hoster's links. A link that resolves but does not load the file is
  left out (`engine/mirror/tries.rs`).
- With *Disable free downloads*, the whole file waits while an account or multihoster covers one of its
  links.
- A link with its own download password is no mirror.

Mirrors are found by the online check: paste the links into the link grabber, or add them to a package
with `POST /api/links` and `packageId`. New links of a started package are held until the check
(`downloads.hold`). A check cut short by a stop is not repeated: its held links start ungrouped.

## Captchas and passwords

reCaptcha, hCaptcha and Turnstile tokens only work on the hoster's own domain. When a plugin calls
`ctx.captcha.solve(...)`, the call waits and the UI shows a banner. *Solve* opens the hoster's page with
the challenge in the URL fragment; the [browser extension](captchas.md#in-your-browser) or userscript
shows the widget and sends the token back together with the task's one-time secret.

A configured [solving service](captchas.md#a-solving-service) gets the captcha first; what it cannot
solve comes to you, and its time also extends the call's limit.

Image captchas are loaded with the plugin's cookies and answered in the banner. Download passwords
(`ctx.password.get()`) and unknown archive passwords are asked the same way. An unanswered question
times out.

## Segmented downloads

With range support and a known size, a file is split into segments of at least 4 MiB, as many as
*Connections per file* allows (capped by the plugin). All write into the same `.part` file.

- Progress is saved every 10 seconds and at a pause or stop, after syncing the file to disk. A crash or
  power cut loses what was loaded since the last save (on a slow disk also the sync time); so does a
  pause or stop if the disk takes over 15 seconds. The file never gets a hole.
- A finished connection takes over half of the largest remaining segment, if at least 8 MiB of it are left
  (`engine/take_over.rs`), at most as many times per attempt as there are connections.
- A failed segment is retried up to 3 times; the count starts over after at least 1 MiB arrived, and so
  do the download's attempts when it gets further than before.
- A refused extra connection (429 or 503) waits while others load. A link without a plugin refused while
  another loads from the same host is queued for 15 seconds, without using an attempt.
- All downloads share the *Bandwidth limit*, or the *Slow limit* at the times in the settings or when
  switched by hand (`engine/speed.rs`). A loading video keeps the limit it started with.

MEGA files are AES-128-CTR encrypted; CTR decrypts at any offset, so every segment decrypts its own
bytes, also after a resume.

## Proxies

A package can leave through a **proxy profile**, a named HTTP or SOCKS5 proxy (Settings → Network → Proxies,
password encrypted). It is stored with the package, so retries, resumes and restarts keep the route.
`POST /api/links` takes `proxy` (`0` = direct, left out = the default), `PATCH /api/packages/{id}`
changes it.

- The clients (`build_clients` in `plugins/mod.rs`) never connect directly, so a dead proxy fails the
  request instead of leaking your IP.
- Cookies are saved per account and profile (`account_sessions`), as hosters often tie a login to the IP.
- An unreachable proxy is a wait of 30 s, not a failure, and uses no attempt. Downloads of a deleted
  profile fail with "the proxy of this package was removed".
- Videos (yt-dlp) and the Cloudflare solver refuse to run with a profile. Account checks and multihoster
  host lists stay direct.

## Errors, retries and waits

| Outcome | Example | What happens |
|---|---|---|
| Retry | network error, server busy | queued with backoff from 10 s doubling to 10 min, until *Retries* is used up by attempts that got nowhere |
| Wait | free limit, countdown, proxy unreachable | queued until the named time, uses no attempt |
| Hoster wait | IP blocked by the hoster | like Wait, for all downloads of that hoster; with *Restart hoster-limited downloads after IP change* on (`engine/ip_watch.rs`), direct downloads start again once the external IP changes |
| Waiting for hoster | another free download is running | queued cleanly until the active transfer ends, no retries or errors |
| Offline | file deleted | failed, marked offline |
| Fail | wrong password, account needed | failed, needs you |

The error text stays with the download.

## After the download

- **Checksum**: verified before the move if the hoster published one and *Verify the checksum* is on,
  one file at a time.
- **Extraction** (*Extract finished packages automatically*): see [Extraction](extraction.md). RAR goes
  to `unrar`, the rest and the fallback to `7z` (`HAUL_UNRAR` and `HAUL_7Z` point to other binaries).
  A restart does not lose a pending extraction. *Extract each archive as soon as its parts are there* is
  `engine/early.rs`; all extractions go through `engine/extract/queue.rs`, one or two at once (`extractAtOnce`).
- **Scripts**: see [Scripts](#scripts).
- **Done view**: the done folder as on disk. Paths from the browser that would leave it, also through
  symlinks, are refused.

## Scripts

[Scripts](scripts.md) are executable files in `/config/scripts`. For security, the files are the only
source of a command: nothing in the UI creates or edits one, the database only stores which are on and for
which events, and the API picks a script by name from the folder, never by joining a path. They run without
a shell and with a cleaned environment (no `APP_SECRET`); limits and variables are in [Scripts](scripts.md).

<details>
<summary>Where the events come from</summary>

Events come from where state is saved, not from `events.rs` (that is for the UI). `engine/` calls are
documented in `scripts/hooks.rs`.

| Event | Where |
|---|---|
| `download.started` (with `package.started`, `queue.started`) | `execute` in `engine/worker.rs` |
| `download.finished` | `finish_file` in `engine/worker.rs` |
| `download.failed` | `record_failure` in `engine/worker.rs` (not on retry or wait) |
| `captcha.waiting` | `request_answer` in `captcha.rs`, when the solving service has no answer |
| `extract.started`, `extract.failed` | `extract_sets` in `engine/extract.rs`, `extract_early` in `engine/early.rs` |
| `hoster.limit` | `check_hoster_limits` in `engine/limit.rs` |
| `package.finished` | `complete_package` in `engine/extract.rs` |
| `queue.finished` | `check_queue_end` in `scripts/hooks.rs` |

`Scripts::dispatch` returns at once. One task handles events in order (`scripts/waiting.rs`); file and
package results are saved in `script_events` to survive a restart.

</details>

## Live updates

The UI keeps one Server-Sent Events connection to `/api/events` ([format](api.md#live-events)):

- `changed` with a topic: the UI refetches that list with TanStack Query, one fetch at a time, and
  everything after a lost connection or missed events. For `downloads`, `view` (`queue`, `collector`) lets
  only the page showing that list fetch; menu counts come from `/api/stats`.
- `progress`, about once a second: bytes and speed per download, total speed, extraction progress.

## Data and security

Everything lives in `/config/haul.db`:

| Table | Content |
|---|---|
| `packages` | name, target folder, passwords, link grabber or queue, extraction state |
| `downloads` | URL, plugin, name, the user's own name, status, size, progress, error, attempts, next try, checksum, password |
| `download_mirrors` | other links of a download's file |
| `segments` | byte ranges and how far each got |
| `deleted_parts` | deleted downloads whose temporary files are not gone yet |
| `accounts` | hoster accounts, secrets encrypted, premium state, traffic, session |
| `account_sessions` | sessions through a proxy profile |
| `proxies` | proxy profiles, passwords encrypted |
| `finished_days` | files and bytes finished per day |
| `settings` | settings and the archive password list |
| `scripts`, `script_runs`, `script_events` | enabled scripts, last runs, waiting events |
| `sessions` | hashes of login sessions |
| `api_tokens` | hashes of API tokens |

- **Account secrets** are encrypted with a key from `APP_SECRET`, or one made on first start and kept in
  `/config/secret` (0600). The database alone reveals no passwords or API keys; a copy of all of `/config`
  with that file does. A database in use never gets a new key: Haul stops instead.
- **Backup**: the stored logins are encrypted with an Argon2 key from a password you type. Only a UI login
  gets it, never an API token; wrong passwords count towards the login lock.
- **Logins** are checked against an Argon2 hash. A session ends 30 days after its last use; only its hash
  is stored.
- **API tokens** are shown once (one for the browser extension and `haul-cnl`, one per program under
  **Settings → Integration → API tokens**), stored as hashes and sent as `Authorization: Bearer <token>`.
  They cannot change what would outlast them (`auth/confirm.rs`): the password, tokens, the backup, proxy
  profiles and the default one, external IP change checks, the Cloudflare solver, the captcha service,
  notifications and the desktop download folder. Live events end with their token or session.
- **First login**: `HAUL_USER`/`HAUL_PASSWORD`, or in the UI with a one-time code that only the log shows.
  It is new at every start until a user exists; wrong codes count towards the login lock.
- **Forward auth** (off by default): a proxy in `HAUL_AUTH_TRUSTED_PROXIES` names the user in the header
  `HAUL_AUTH_PROXY_HEADER`. Only the TCP peer counts, never `X-Forwarded-For`. Each request is checked, and
  writes must come from Haul's own pages (`Sec-Fetch-Site`, else `Origin`).
- **Desktop mode** has no user: it listens on 127.0.0.1 only, with a token per run in `instance.json`
  (0600) that `POST /api/auth/desktop` trades for a session cookie. On a server that route answers 404; in
  desktop mode `/api/auth/setup` refuses.
- **Export**: `GET /api/plugins/export` gives a client the plugin code, `prelude.js` and the user agent,
  no accounts or logins ([contract](plugins.md#running-plugins-outside-haul)).

## Click'n'Load

Click'n'Load buttons POST to `127.0.0.1:9666` on the browser's machine. Haul answers there itself on the same
machine; for a server, the [browser extension](browser-extension.md) or [`haul-cnl`](click-n-load.md)
forwards to `/api/cnl/flash/*`. CNL2 payloads are decrypted in a QuickJS runtime without host functions.
The links always land in the link grabber, never directly in the queue.

## Texts and languages

The server sends a message key with its inputs; the UI renders it from `ui/messages/{de,en,zh}.json`,
so stored errors follow the language you pick later. See [Development](development.md#texts).

## Build and image

`docker/Dockerfile` builds in four steps (its comments explain the caching):

1. **web** (Bun): plugins and UI.
2. **server** (Rust, after `chef` and `planner`): `haul` with the UI embedded.
3. **video**: yt-dlp and Deno, SHA-256 checked.
4. **runtime** (Debian slim): `7z`, `unrar`, ffmpeg, curl, yt-dlp, Deno, the binary and the plugins.

The release builds `linux/amd64` and `linux/arm64` images, static musl binaries for
[`scripts/install.sh`](installation.md#without-docker) and AppImages for the desktop. See
[Releases](development.md#releases).
