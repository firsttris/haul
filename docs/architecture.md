# Architecture

How Haul is put together: one Rust process that serves the web UI, runs the download queue and
executes the hoster plugins in an embedded JavaScript engine.

- [Overview](#overview)
- [Components](#components)
- [The life of a download](#the-life-of-a-download)
- [Folder links](#folder-links)
- [Hoster plugins](#hoster-plugins)
- [Captchas and passwords](#captchas-and-passwords)
- [Segmented downloads](#segmented-downloads)
- [Errors, retries and waits](#errors-retries-and-waits)
- [After the download](#after-the-download)
- [Scripts](#scripts)
- [Live updates](#live-updates)
- [Data and security](#data-and-security)
- [Click'n'Load](#clicknload)
- [Texts and languages](#texts-and-languages)
- [Build and image](#build-and-image)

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

The queue hands every link to the plugin of its hoster. The plugin logs in, solves what the hoster
asks for and returns only the direct URL of the file. The engine loads the bytes itself, in parallel
range segments, keeps the progress of each segment in SQLite and moves the finished file into the
package folder. A finished package is extracted, and the UI follows every step live.

## Components

| Part | Where | Choice |
|---|---|---|
| HTTP server and API | `crates/haul/src/api.rs`, `auth.rs` | Rust, tokio, axum, gzip and brotli for the UI and JSON |
| Queue and scheduler | `crates/haul/src/engine/scheduler.rs`; the other tasks of the engine have a file each next to it | one task that fills free slots every 2 seconds or when woken |
| Download workers | `crates/haul/src/engine/worker.rs`, `transfer.rs`, `take_over.rs`, `segments.rs` | reqwest with a cookie jar per account, range segments |
| Plugin host | `crates/haul/src/plugins/` | TypeScript bundled with esbuild, run in rquickjs |
| Captchas and questions | `crates/haul/src/captcha.rs`, `solver/` | challenges the UI answers, the userscript for token captchas, an optional solving service first |
| Extraction | `crates/haul/src/engine/extract.rs`, `extract/` | `unrar` for RAR, `7z` for everything else and as fallback |
| yt-dlp | `crates/haul/src/ytdlp/` | finds, installs and updates yt-dlp for [video sites](videos.md) |
| Checksums and decryption | `engine/hash.rs`, `engine/crypt.rs` | MD5, SHA-1, SHA-256, MEGA MAC; AES-CTR for MEGA |
| Notifications | `crates/haul/src/notify/` | messages through ntfy or a Telegram bot, from the same events as the scripts', what happens within 15 seconds as one |
| Scripts | `crates/haul/src/scripts/` | executable files in `/config/scripts`, started in the background on download and package events, runs kept in SQLite |
| Done view | `crates/haul/src/files.rs` | browse, move, delete inside the done folder only |
| Database | `crates/haul/src/db.rs`, `migrations/` | SQLite via sqlx, migrations run at start (`db/upgrade.rs`), after a copy of the database if an older version made it |
| Live updates | `crates/haul/src/events.rs` | Server-Sent Events on `/api/events` |
| New version | `crates/haul/src/release.rs` | asks GitHub once a day for the latest release, shown in the sidebar |
| Click'n'Load | `crates/haul/src/cnl.rs`, `crates/haul-cnl` | listener on `:9666`, forwarder for the desktop |
| Desktop mode | `crates/haul/src/desktop/` | `haul desktop` for the [AppImage](installation.md#desktop-appimage): XDG folders, the download folder from the settings (`desktop/folder.rs`, `desktop.json`), 127.0.0.1, one instance, the window, copied links (`desktop/clipboard/`: X11 XFixes or Wayland data-control events, no polling) |
| Web UI | `ui/` | Vite, React (rendered by TanStack Redact), TanStack Router, Query and Table, embedded with rust-embed |
| Plugin SDK | `packages/plugin-sdk` | types, helpers, XFileSharing base, test context |
| Browser extension | `extension/` | Chrome and Firefox, Click'n'Load, *Send to Haul* and captchas on the hoster's page |

At start the server reads its [environment variables](installation.md#environment-variables),
creates the folders, opens the database, loads the plugins, creates the first user if there is none,
and starts the API, the Click'n'Load listener and the scheduler. On `SIGTERM` or Ctrl+C (in the
desktop mode also **Quit Haul**) it tells the workers to stop and ends the live events of the open pages,
gives other open requests 3 seconds, and waits up to 10 seconds for each worker to save its
progress. Last it closes the database, so `haul.db` alone is complete then.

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
   the link grabber (`collected`) unless they were added with *start*. Click'n'Load links always stay
   there.
2. **Online check**: plugins with a `check` function report name, size, checksum and whether the file
   is online, before anything is downloaded. Where the plugin has a `checkMany`, up to 100 links go into one
   request; these are also asked about when a package starts at once. When a hoster says it is limited, its
   other links wait for that long (up to 30 minutes, three times in a row at most) instead of being asked
   about; the rest stays unknown. After the check, links of one package with the same name and size on
   different hosters are grouped as mirrors ([Mirrors](#mirrors)).
3. **Queued**: the scheduler starts downloads in package order (as added, or as moved in the UI), as many as
   the setting *Parallel downloads* allows, and skips those whose `retry_at` lies in the future. A hoster that serves one link at a
   time (`serial`) gets one at a time per proxy profile. A download that waits for a person (captcha, password)
   gives its slot away until the answer comes, and so do those waiting behind it for the same account, which get one back in turn
   (`engine/slot.rs`).
4. **Resolving**: the worker calls the plugin's `resolve` with an account of that hoster, if one is
   enabled. The plugin returns the direct URL, and optionally headers, a file name, a checksum, a key to
   decrypt the file and a connection limit. A limited or failing link hands over to its mirrors
   ([Mirrors](#mirrors)).
5. **Downloading**: the worker asks for the file (that answer is its first connection too), looks whether the file fits on the disks (`engine/room.rs`; if not, it
   waits and looks again every minute without resolving the link; meanwhile, others that do not fit by the size in
   the list wait too, apart from a few a minute, as that size can be wrong), plans the segments and streams them into
   `<tmp>/<id>.part`.
6. **Finished**: the checksum is verified if there is one, the file moves to `<done>/<package folder>/` under a free
   name, and the package is extracted once all its downloads are done. If the folder is on another disk, the
   file is copied; a pause ends the copy, and resuming starts it again.

When the server starts, everything that was resolving or downloading goes back to the queue, and the
saved segment progress lets it continue where it stopped. A download whose bytes are all there does not
ask its hoster again: only step 6 is left, also when moving the file failed. If Haul was killed
while it deleted downloads, their files are removed now; a list of them (`deleted_parts`) is kept until they are gone.

## Folder links

A plugin with a `crawl` function expands a folder link into its files when the link is added. Until
then the link has the status `crawling`, and the downloader leaves it alone. Each file found becomes
its own download, with the folder's password and the checksum the hoster lists. Crawls that were
running when the server stopped start again. Changes the user made meanwhile, like a new package
name, are kept.

## Hoster plugins

A plugin is a TypeScript file that `scripts/build-plugins.ts` bundles into one script per hoster
(`plugins/dist/<name>.js`). The built-in plugins sit in `/app/plugins` in the image; without
`HAUL_BUILTIN_PLUGINS` they come from the binary, which embeds `plugins/dist` like the UI. Your own go to
`/config/plugins` and win over a built-in one with the same id.

A plugin declares its `id`, the URL patterns it `matches`, its account form and up to four functions:

| Function | Called | Returns |
|---|---|---|
| `check(link, ctx)` | online check | name, size, checksum, online or offline |
| `crawl(link, ctx)` | when a folder link is added | the files and a folder name |
| `resolve(link, ctx)` | before every download attempt | direct URL, headers, name, checksum, decryption key |
| `checkAccount(ctx)` | when an account is added or checked | premium, traffic left, valid until |

The plugin host runs every call in a fresh QuickJS runtime, so a plugin keeps no state between calls
and a broken call cannot affect the next one. Limits per call:

| Limit | Value |
|---|---|
| Time per call, without the time a captcha waits for you and up to 10 minutes of countdowns | 5 minutes |
| Memory | 64 MiB |
| Stack | 1 MiB |

Plugins have no network or file access of their own. They reach the hoster through `ctx.http`, which
the Rust side carries out with the account's cookie jar. Logins therefore survive between calls,
and the session is saved with the account. Heavy crypto runs in Rust through `ctx.crypto`. With
`RUST_LOG=haul=debug` the pages a failed call received are saved next to the download, see
[Debugging a hoster](plugins.md#debugging-a-hoster).

## Multihosters

A multihoster plugin (`multihoster: true`, e.g. Debrid-Link) has no URL patterns of its own. Its
`checkAccount` names the domains the account serves; they are stored with the account
(`accounts.hosts`). Before a download, `engine/resolve.rs` picks the way:

1. the hoster plugin with a premium account of the hoster (premium unknown counts as premium),
2. the multihoster accounts whose list covers the link's host or one of the hoster plugin's
   `domains`, in the user's order (`accounts.priority`, `PUT /api/accounts/order`), then, for those
   without a place in it, most traffic left first,
3. the hoster plugin without premium, or the link itself when no plugin knows it.

A multihoster that fails hands the link on; a wait it names (`TemporaryError` with seconds) leaves
that hoster out at that account until then. Its limits never become hoster-wide waits. When step 3
takes a link that a multihoster lists, `downloads.free_reason` keeps the multihoster's message for the
UI. With the setting `disableFreeDownloads` such a link does not load free: it waits for the time the
multihoster named, and a refusal without one stands. Links no premium account and no multihoster
cover still load free; in the plugin `ctx.freeFallback` is `false` then, so an account that cannot
download right now keeps its refusal instead of falling back to a guest download (RapidGator's 423).

## Mirrors

A file that is available on several hosters can be added with several links. After the online check,
links of one package that have the same name, size and folder (and the same checksum, if both have
one) are mirrors of each other, provided they come from different hosters. The first link stays the
download; the others go to `download_mirrors` and are no downloads of their own, so counts, the list
and the extraction see the file once (JD's mirror detection). Links of the same hoster are never
grouped.

`resolve.rs` tries every link of a file for its premium account and its multihosters first, in the
order main link, mirrors. Only when none has such a route come the free downloads, again in that
order. So a mirror on a hoster with an account or in a multihoster beats a free download of the main
link, and a limited main link hands over to a working mirror right away. When no link resolves, the
download keeps the soonest wait, or else a retry, a refusal or offline. The link that resolves
becomes the download's link (`downloads.url`, `plugin_id`), and the old one takes its place among the
mirrors, so retries and the hoster column follow the hoster that works. A partial file in `<tmp>`
stays, and a mirror that supports range requests and has the same size resumes it.

A limit of a hoster holds for the links of that hoster only: a download with a mirror elsewhere does not wait
for it. A link that resolves but does not load the file (its server lost it, or all attempts failed) is left out,
and the download goes on with the next one (`engine/mirror/tries.rs`).

With *Disable free downloads* the whole file waits while an account or multihoster covers one of its links: no
other link loads it for free then, also not after the covered link has failed. A link with a download password
of its own is no mirror.

Mirrors are found by the online check: pasting the links into the link grabber, or adding them to an
existing package with `POST /api/links` and `packageId`. Links added to a started package are held
(`downloads.hold`) until their check has grouped them, so they cannot load next to their main link;
then the check releases them. A main link that had failed or waited for its hoster's limit tries
again at once when it gets a mirror. A check cut short by a stop is not run again: its held links
start ungrouped.

## Captchas and passwords

reCaptcha, hCaptcha and Turnstile tokens only work on the hoster's own domain. A plugin that meets one
calls `ctx.captcha.solve(...)`, and the call waits while the UI shows the captcha in a banner.
*Solve* opens the hoster's page with the challenge in the URL fragment. The
[browser extension](captchas.md#in-your-browser) (`extension/src/captcha-page.ts`) or, without it, the
userscript replaces that page with the captcha widget and sends the token back, signed with the
challenge's one-time secret.

Before a captcha waits for you, `Captchas::request` offers it to a
[solving service](captchas.md#a-solving-service) if one is set up for its kind (`crates/haul/src/solver/`:
one `createTask` / `getTaskResult` client with a preset per service, a cost brake per plugin and link,
and a pause when the service has no balance, refuses the key or does not answer). Whatever it cannot
solve comes to you; the plugin call's time limit grows by the service's time as well as yours.

Image captchas are loaded with the plugin's cookies and shown in the banner, where you type the
answer. Download passwords (`ctx.password.get()`) and archive passwords that none of the known ones
fit are asked the same way. A question waits a limited time and then counts as unanswered.

## Segmented downloads

If the server supports range requests and the size is known, the file is split into segments of at
least 4 MiB. Their number is the setting *Connections per file*, capped by the plugin's limit for
that hoster. Each segment writes at its own offset into the same `.part` file. Every 10
seconds and at a pause or stop, the file is synced to the disk and then the progress is saved in the
`segments` table, in that order. A crash or a power cut loses what was loaded since the last save: those
seconds, and on a slow disk also the time it takes to sync. The same goes for a pause or stop if the
disk takes more than 15 seconds, as Haul does not wait longer. It never leaves a hole in the file. A finished file, too, is on the disk before the database says so.

A connection that is done with its segment takes over the second half of the one with the most left, if
that is at least 8 MiB (`engine/take_over.rs`). It asks the server first and splits the segment only
once bytes of that half are there. If the server refuses, breaks off or is slower than the running
connection, the download goes on as before and does not ask again. Per attempt there are at most as many
take-overs as connections, since some links stand only so many requests. An answer with another
range than asked for is never written.

A segment that fails is retried up to 3 times on its own, and the count starts over whenever a connection
brought at least 1 MiB; the attempts of the download do the same when it gets further than before. If the hoster refuses extra connections
(429 or 503) while another segment is loading, the refused one waits and asks again later, so the
download continues with fewer connections. A link without a plugin that is refused while another
download loads from the same host goes back to the queue for 15 seconds, without using up an
attempt. All downloads share one *Bandwidth limit*, or the *Slow limit* while they run slowly:
every day at the times in the settings, or switched by hand until those times would change it
(`engine/speed.rs`). A video that is loading keeps the limit it started with.

MEGA stores files encrypted with AES-128-CTR. CTR can decrypt at any offset, so every segment
decrypts its own bytes, also after a resume.

## Proxies

A package can leave through a **proxy profile**: a name and the address of an HTTP proxy
(`proxies` table, Settings → Network → Proxies; the password is encrypted like account secrets). The id is
stored with the package (`packages.proxy_id`, empty = direct), so retries, resumes and restarts keep
the route. `POST /api/links` takes `proxy` (`0` = direct, left out = the default profile of the
settings), `PATCH /api/packages/{id}` changes it.

One place builds the HTTP clients, `build_clients` in `plugins/mod.rs`, and it gets the profile:

- The clients of a plugin session, and the ones for links without a plugin, are built with
  `reqwest::Proxy::all(...)`. A client with a fixed proxy never connects directly, so a dead proxy
  fails the request instead of leaking the IP. This covers the link check, `ctx.http`, redirects
  and the transfer in `engine/worker.rs`.
- The profile is part of the session key (`plugin:account:profile`), and the cookies of an account
  are saved per profile (`account_sessions`; the direct session stays in `accounts.session`):
  hosters often tie a login to the IP.
- An unreachable proxy is a **Wait** of 30 s (`proxy <name> unreachable`), not a failure, and it
  does not use up an attempt. Deleting a profile does not turn its packages into direct ones: their
  downloads fail with "the proxy of this package was removed".
- Components that do not go through the profile refuse to run with one: videos (yt-dlp) and the
  Cloudflare solver. Account checks and the multihoster host lists are account-level and stay
  direct.

## Errors, retries and waits

A failed attempt ends in one of these outcomes:

| Outcome | Example | What happens |
|---|---|---|
| Retry | network error, server busy | back to the queue with backoff from 10 s doubling up to 10 min, until the setting *Retries* is used up by attempts that got nowhere |
| Wait | free download limit, countdown, proxy unreachable | queued until the time the hoster named, without using up an attempt |
| Hoster wait | IP blocked by the hoster | like Wait, for every download from that hoster |
| Offline | file deleted | failed, marked offline |
| Fail | wrong password, account needed | failed, needs you |

The error text stays with the download, so the UI shows why it waits or failed.

## After the download

- **Checksum**: if the hoster published one and *Verify the checksum* is on, the file is verified
  before it moves. One
  check runs at a time, the others wait, because several would only compete for the disk.
- **Extraction**: with *Extract finished packages automatically* on, a package is extracted once all
  its downloads are done. RAR goes to `unrar` first, everything else and the fallback to `7z`
  (`HAUL_UNRAR` and `HAUL_7Z` point to other binaries). Haul tries no password, then the package's
  passwords, the archive's name and the archive password list, and only then asks you. A password
  that works moves to the top of the list. Multi-part sets wait until all parts are there. See
  [Extraction](extraction.md). The package is marked `pending` in the same step that saves its last
  file, so a restart in between does not lose the extraction. With *Extract each archive as soon as its
  parts are there* on, `engine/early.rs` looks after every file for complete sets and extracts them
  before that; it marks their downloads (`downloads.extracted`), so the extraction at the end leaves
  them out. All extractions go through `engine/extract/queue.rs`: a folder for one of them at a time, a
  turn per archive, and a token that ends the extractor's process group.
- **Scripts**: executable files of `/config/scripts` that listen to the end of a file or a package,
  see [Scripts](#scripts).
- **Done view**: shows the done folder as it is on disk. Every path from the browser is resolved
  relative to the done folder and refused if it would leave it, also through symlinks.

## Scripts

[Scripts](scripts.md) are executable files in `/config/scripts` (`scripts_dir()` in `config.rs`).
The files are the only source of a command: the database (`scripts`, `script_runs`) holds only whether a
file is on and for which events, and the API (`crates/haul/src/scripts/api.rs`) picks a script by comparing
its name with the files in the folder, never by joining it to a path. Nothing in the UI creates or edits one.

The events come from where the state is saved, not from `events.rs` (those are for the UI):

| Event | Where |
|---|---|
| `download.started` (with `package.started`, `queue.started`) | `execute` in `engine/worker.rs`, once the download is claimed from the queue (`started_script_events`) |
| `download.finished` | `finish_file` in `engine/worker.rs`, after the file is moved and the row saved |
| `download.failed` | `record_failure` in `engine/worker.rs`, when the outcome is `failed` (not a retry or a wait) |
| `captcha.waiting` | `request_answer` in `captcha.rs`, when the solving service has no answer; the engine sets the callback (`on_waiting`) and finds the file by its link (`captcha_script_event`) |
| `extract.started`, `extract.failed` | `extract_sets` in `engine/extract.rs`, after the claim (or `extract_early` in `engine/early.rs`, with the first archive), and after the error is stored on the package |
| `package.finished` | `complete_package` in `engine/extract.rs`: after `extract_sets` returned (`Extraction::Nothing` or `Done`, not `Busy`, which also stands for one that was stopped), or at once with automatic extraction off |
| `queue.finished` | `check_queue_end`, called where a worker ends, a package's completion ends and an extraction ends: no worker, no package being completed, no extraction and no download queued, loading or paused |

The memory for these is `scripts::hooks::State` (not the database): whether the queue is busy, how many
finished downloads are still being completed (counted before their task starts, so the end of the last
worker does not look like the end of the queue while the extraction is still to come), and the packages
that told `package.started`.

`package.finished` is claimed in `packages.finished_notified`, the finish time of the package's newest
file: two downloads that end together tell it once, and a file that finishes later tells it again.

`Scripts::dispatch` returns at once: it puts the event into a queue (an unbounded channel) that one task
(`sequence` in `scripts/waiting.rs`) empties in order. Events about a finished or failed file or package are
also saved in `script_events` until their scripts start, so they survive a restart. For an event it reads the
enabled scripts that listen to it and waits until all of them are done before it takes the next event, so
scripts see `queue.started` before `package.started` and so on, however slow one of them is (up to the time
limit). `Scripts::run` starts the scripts of one event when one of two slots is free (a semaphore, shared with
the *Test* button): no shell, the done folder as working directory, a cleared environment (only `PATH`,
`HOME`, `USER`, `LANG`, `LC_ALL`, `TZ`, `TMPDIR` and the `HAUL_*` variables), the JSON on stdin, its own
process group. At the time limit (`scriptTimeoutSecs`, 5 minutes) the group gets `SIGKILL`. The last 200 lines
of both streams, the exit code and the duration are stored in `script_runs` (the last ten per script). A
failing script is logged and shown, and never changes a download.

## Live updates

The UI keeps one Server-Sent Events connection to `/api/events` with two kinds of events:

- `changed` with a topic (`downloads`, `accounts`, `plugins`, `settings`, `files`, `captchas`, `scripts`): the UI
  refetches that list with TanStack Query, one fetch at a time: a change during a fetch leads to one more after it.
  A client that was too slow and missed events is told all topics, and the UI refetches everything after
  the connection was lost.
  `downloads` comes with `view` (`queue` or `collector`) if only that list of `/api/packages` changed. Only the
  page that shows a list fetches it; the counts in the menu come from `/api/stats`.
- `progress`, about once a second: bytes and speed of every running download, the total speed, and
  the extraction progress of each package.

## Data and security

Everything lives in `/config/haul.db`:

| Table | Content |
|---|---|
| `packages` | name, target folder, passwords, link grabber or queue, extraction state |
| `downloads` | URL, plugin, status, size, progress, error, attempts, next try, checksum, password |
| `download_mirrors` | other links of a download's file: URL, plugin, online state |
| `segments` | byte ranges of a download and how far each got |
| `deleted_parts` | deleted downloads whose files in the temporary folder are not gone yet |
| `accounts` | hoster accounts, secrets encrypted, premium state, traffic, saved session |
| `account_sessions` | the session of an account through a proxy profile; the direct one is in `accounts` |
| `proxies` | proxy profiles, passwords encrypted |
| `finished_days` | files and bytes finished per day, for the statistics |
| `settings` | key-value settings and the archive password list |
| `scripts`, `script_runs`, `script_events` | which scripts are on and for which events; their last runs; the events that still wait |
| `sessions` | hashes of login sessions |
| `api_tokens` | hashes of the programs' API tokens |

- **Account secrets** are encrypted with a key derived from `APP_SECRET`, or from the one Haul makes on
  the first start and keeps in `/config/secret` (0600, `app_secret.rs`). The database alone does not
  reveal passwords or API keys, a copy of the whole `/config` with that file does. A database in use
  never gets a new key: Haul stops instead, as it could not read the accounts.
- **The backup** (`backup.rs`) holds the stored logins, encrypted with a key made by Argon2 from the
  password the user types. Only a person logged in to the UI gets it, never an API token
  (`auth/confirm.rs`). Wrong passwords count towards the login's lock.
- **Logins** are checked against an Argon2 hash. A session ends 30 days after its last use (it is
  renewed once less than half of that is left), and only its hash is stored.
- **API tokens** can be taken back, so what outlasts them is up to a person (`auth/confirm.rs`): the
  password, other tokens, the backup, proxy profiles and the default one, the Cloudflare solver, the
  captcha solving service, the notifications and the download folder of the desktop mode. The live events
  end with the token or session they were opened with (`auth/live.rs`).
- **The first login** is created with `HAUL_USER`/`HAUL_PASSWORD`, or in the UI with a one-time code
  that only the log shows (`auth/setup.rs`). The code is kept in memory, new at every start until
  there is a user; wrong ones count towards the login lock.
- **Forward auth** (`auth/forward.rs`, off by default): a reverse proxy in
  `HAUL_AUTH_TRUSTED_PROXIES` names the user it logged in, in the header `HAUL_AUTH_PROXY_HEADER`.
  Only the TCP peer counts, never `X-Forwarded-For`. No session is made: each request is checked.
  Writing requests must come from Haul's own pages (`Sec-Fetch-Site`, else `Origin`), since the
  proxy's cookie may not be `SameSite`.
- **Desktop mode** (`haul desktop`, the AppImage) has no user: it listens on 127.0.0.1 only and
  makes a token per run, kept in `instance.json` (0600) next to the database and handed to the
  window in the address fragment. `POST /api/auth/desktop` trades it for the same session cookie
  a login gives; every other route keeps asking for that session. On a server the route answers
  404, and in the desktop mode `/api/auth/setup` refuses.
- **API tokens** are shown once: one for the browser extension and `haul-cnl`, and one per program under
  **Settings → Integration → API tokens**. Only their hash is stored. They are sent
  as `Authorization: Bearer <token>`, and then decide alone: a removed one is refused also from a
  browser that is logged in to Haul or the proxy. An `Authorization` header that is no token of Haul's
  is left to whoever set it.
- **Connect extension** (`pairing.rs`, `extension/src/connect*.ts`): a person gets a one-time code
  (five minutes, single use, hashed in memory, ending with their session; wrong ones lock nothing, as
  256 random bits are not guessed). Haul's page hands it to the extension's content script after a real click; the extension
  asks on its own page, with the origin the browser names for the sender, and only then exchanges the code for an API
  token of its own, listed with the others. A website that pretends to be Haul only gets the question
  asked with its own address.
- **Export** (`export.rs`): `GET /api/plugins/export` hands a client what it needs to resolve links by
  itself: the plugins' code, `prelude.js` and the user agent
  ([contract](plugins.md#running-plugins-outside-haul)). It contains no accounts and no
  logins. `format` counts up when a client has to change.

## Click'n'Load

Link sites POST to `127.0.0.1:9666` on the machine that runs the browser. Haul answers there itself
when it runs on the same machine. On a server, the [browser extension](browser-extension.md) or
[`haul-cnl`](click-n-load.md) take the request on the desktop and send it to `/api/cnl/flash/*`. CNL2
payloads are decrypted in their own QuickJS runtime without any host functions. The links always land
in the link grabber, never directly in the queue.

## Texts and languages

The server does not render texts. It sends a message key with its inputs, and the UI renders it in
the viewer's language from `ui/messages/{de,en,zh}.json`. A stored error therefore shows in whatever
language you pick later. Details for contributors are in [Development](development.md#texts).

## Build and image

`docker/Dockerfile` builds in four steps:

1. **web** (Bun, `oven/bun`): builds the plugins and the UI.
2. **server** (Rust, after `chef` and `planner`, which keep the compiled dependencies in a layer of their
   own): builds the `haul` binary with the UI embedded.
3. **video**: downloads yt-dlp and Deno and checks their SHA-256.
4. **runtime** (Debian slim): `7z`, `unrar`, ffmpeg and curl, then yt-dlp and Deno, and last what every
   release changes, the binary and the plugins in `/app/plugins`.

The release builds the image for `linux/amd64` and `linux/arm64`, each on its own native runner,
and static binaries (musl) with the UI and the plugins embedded for
[`scripts/install.sh`](installation.md#without-docker), which also go into the AppImages for the
desktop (`packaging/appimage/`), with 7-Zip and unrar. See
[Releases](development.md#releases).
