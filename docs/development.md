# Development

- [Setup](#setup)
- [Checks](#checks)
- [Architecture](#architecture)
- [Repository layout](#repository-layout)
- [API](#api)
- [Releases](#releases)

## Setup

Requirements: Rust (stable), [Bun](https://bun.sh/) (the version in `packageManager` of package.json), and for extraction `7zip` and `unrar`
(Debian/Ubuntu: `sudo apt install 7zip unrar`, unrar is in `non-free`/`multiverse`).

```bash
git clone https://github.com/firsttris/haul
cd haul
bun install
bun run dev
```

`bun run dev` creates `.env` from [`.env.example`](https://github.com/firsttris/haul/blob/main/.env.example) on the first run, builds the plugins
and starts the server (`:8080`) and the UI with hot reload (`:5173`). Open http://localhost:5173 and log
in with `admin` / `adminadmin`. Data goes to `./.data`.
The first part is [`scripts/dev-prepare.ts`](https://github.com/firsttris/haul/blob/main/scripts/dev-prepare.ts); then
`bun run --parallel dev:server dev:ui` runs `cargo run -p haul` and `bun run --cwd ui dev` side by
side, each line prefixed with its script's name, and stops the other when one of them exits with an
error. Ctrl+C, Ctrl+Z and closing the terminal reach both, as the terminal signals the whole
foreground process group; `fg` resumes them after Ctrl+Z.
`--parallel` pipes both scripts' output for the prefix and gives them no input, so in a terminal
`dev` sets `FORCE_COLOR` and `CARGO_TERM_COLOR` to keep their colours; Vite's keyboard shortcuts
(`h`, `r`, `o`, `q`) need a terminal on its input and are there only with `bun run dev:ui` on its own.
A signal sent to the `bun run dev` process alone (`kill <pid>`, an IDE's stop without a terminal)
stops it but leaves both servers running: send the signal to its process group instead
(`kill -- -$(ps -o pgid= -p <pid>)`) or run the IDE's configuration in a terminal.

The server reads `.env` itself, so `cargo run -p haul` works on its own too. Variables set in the
environment take precedence. As long as no UI is built into the binary, `HAUL_DEV_UI`
(`http://localhost:5173` in `.env.example`) makes `:8080` redirect to the Vite dev server.

## Checks

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
bun run test       # bun run dev's prepare step, SDK helpers and hoster plugins against a fake context
bun run typecheck
bun run lint       # Biome (lint, format, imports, function length), then file size, import rings, texts in the code, `let`, then Knip
```

`bun run lint` runs [Biome](https://biomejs.dev/) (`biome.jsonc`: linter, formatter and sorted
imports; `bun run format` fixes what it can), the rule checks of
[`@firsttris/checks`](https://github.com/firsttris/workflows#checks), set up in `checks.json`, and
[Knip](https://knip.dev/) (`knip.json`):

| Check | Fails when |
|---|---|
| `checks file-size` | a TypeScript or Rust source file has more than 400 lines |
| `checks cycles` | modules import each other in a ring: a plugin, a package, the extension, a folder of `ui/src` |
| `checks i18n` | a text a person reads stands in the UI's code instead of `ui/messages`, or a message is unused or lacks a language |
| `checks let` | a `let` outside tests: extract a function that returns the value, or `const` with expressions, map/filter/reduce; a loop with a cursor that reads clearer takes `// let: <reason>` on the line above |
| `knip` | a file nobody imports, an export nobody uses, a dependency no code needs |
| Biome `noExcessiveLinesPerFunction` | a function outside tests has more than 80 lines |

What was there before the checks is listed in `.checks/` (`large-files.txt`, `texts.txt`,
`let.txt`): those files may still grow, but are split in a pull request of their own, and a file's
count of `let` may only go down. `bun checks file-size --clean` (or `let --clean`) drops the ones
that are fixed. The functions that were longer than 80 lines before the check carry
`// biome-ignore lint/complexity/noExcessiveLinesPerFunction` until they are split; Biome reports
the comment once it is no longer needed. A new entry point (an extension script, a script a
workflow runs) goes into `knip.json`'s `entry`. On a pull request the CI prints `bun checks pr` as
hints that never fail: a function new or grown past 80 lines, code without docs, a fix without a test.

In Rust the same limit is clippy's `too_many_lines` (`clippy.toml`, `[workspace.lints]` in
`Cargo.toml`), and there it fails. Tests are exempt; the functions that were longer before the
check carry `#[expect(clippy::too_many_lines)]` until they are split, and clippy reports the
attribute once it is no longer needed.

CI runs all of them on every pull request, and weekly on main. It builds the image only when the
image's own files change (`docker/`, `Cargo.lock`, the package manifests), by hand and on the
weekly run, then starts it and every program in it; the image's build cooks the Rust dependencies in a layer of their own with
cargo-chef, so a code change compiles only the workspace crates. Its build cache lives in the
registry (`ghcr.io/firsttris/haul-buildcache:linux-amd64`) and is shared with the release's amd64
build, so either reuses what the other compiled.

The documentation in `docs/` is published to https://firsttris.github.io/haul/ by
[`docs.yml`](https://github.com/firsttris/haul/blob/main/.github/workflows/docs.yml) on every push to
`main` that touches it. To preview it locally:

```bash
pip install -r requirements-docs.txt
zensical serve      # http://localhost:8000
```

### Screenshots

The pictures in the README and on the documentation's home page (`docs/screenshot*.png`: queue,
queue on a phone, link grabber, Done view, accounts) and the repository's social media image
(`docs/social-preview.png`, 1280 × 640, uploaded under *Settings → Social preview*, rendered
from `scripts/social-preview/social-preview.html`) come from `bun run screenshots`. It starts a
fresh haul with its own data directory (`scripts/screenshots/serve.ts`) whose `HTTP_PROXY`
points at a stand-in for the internet: the linked files are served there with their real sizes,
each at its own speed, so progress, speed and ETA are real. No hoster accounts and no internet
are needed. It needs `bun run build`, `bun run build:extension`, `cargo build --release -p haul` and 7-Zip; unrar keeps the
"unrar is missing" note out of the picture.
Playwright's test runner runs on Bun (`bun --bun playwright test`), so Node is not needed;
the root `package.json` is `"type": "module"`, since under Bun a CommonJS spec reaches Bun's
parser with its TypeScript types still in it and fails to load.

```bash
bun run screenshots
```

The same run makes the pictures of the browser extension's store listings
(`extension/store/images`, `scripts/screenshots/store.spec.ts`): the built extension
(`bun run build:extension`) runs in Chromium against that haul; its popup, its settings and the
link grabber with the links it sent are placed into the templates in `scripts/store-images` at the
sizes the stores ask for (screenshots 1280 × 800, promo tiles 440 × 280 and 1400 × 560, Edge's
logo 300 × 300). They are uploaded to the stores by hand.

After a change to the look, run **Actions → Update screenshots → Run workflow**: it takes them
in the official Playwright image and commits the ones that changed.

## Architecture

How the server, the queue, the plugins and the downloads fit together is described in
[Architecture](architecture.md). In short:

| Part | Choice |
|---|---|
| Backend | Rust, tokio, axum |
| HTTP client | reqwest with a cookie jar per account |
| Database | SQLite via sqlx, migrations in `crates/haul/migrations` |
| Live updates | Server-Sent Events (`/api/events`) |
| Plugins | TypeScript bundled with esbuild, run with rquickjs inside the server |
| Frontend | Vite, React with the TanStack Redact runtime (imports stay `react`, the Vite plugin swaps them), TanStack Router, Query and Table; embedded in the binary with rust-embed |

### Texts

All texts of the UI and the server live in `ui/messages/{de,en,zh}.json`
([Paraglide JS](https://inlang.com/m/gerre34r/library-inlang-paraglideJs)); keys follow
`area_group_name` (`settings_title`, `server_extract_noSpace`). `bun run --filter @haul/ui i18n` compiles
them to `ui/src/paraglide` (dev, build, typecheck and test do that on their own). Components call them
directly: `m.settings_title()`, `m.done_confirmDeleteOne({ name, dir: String(dir) })`; a key chosen at
runtime goes through `pickMsg(msgGroup.disks, id)`. Placeholders are `{name}`, a literal brace is `\{`.

The server does not render texts: `crate::msg!("server_files_notFoundAt", path = rel)` sends the key
and its inputs, and the UI renders them with `localize()` in the viewer's language, also for errors
stored long ago. Logs show messages as `key {inputs}` (`i18n::plain`). Plugins still write both texts
side by side (`bilingual()` from the plugin SDK), and the browser extension keeps its own `_locales`.

`ui/src/i18n.test.ts` checks that all languages have the same keys and placeholders, that every
message is used (UI and server) and every used key exists; `cargo test` checks the server's keys too.

## Repository layout

```
crates/haul          server: API, engine, plugin host, Click'n'Load, extraction
crates/haul-cnl      Click'n'Load forwarder for the desktop
packages/plugin-sdk  types, helpers, XFileSharing base, test context for plugins
plugins/*            hoster plugins, one folder each, with tests
ui                   web UI
extension            browser extension for Chrome and Firefox (bun run build:extension)
docker               Dockerfile, Compose file and Podman Quadlet units
packaging/appimage   desktop file, AppStream metadata, icon and AppRun of the AppImage
docs                 this documentation (mkdocs.yml, requirements-docs.txt)
scripts              dev-prepare.ts (bun run dev), build-plugins.ts, screenshots/ (bun run screenshots)
.github/workflows    CI, extension, docs, screenshots, bump and release
```

## API

All endpoints are under `/api` and speak JSON. Authentication with the session cookie (web UI) or
`Authorization: Bearer <API token>`, created under **Settings → Integration → API tokens**, one per program.

[Quasarr](https://github.com/rix1337/Quasarr) officially supports Haul as a download manager from version 9 on, with
Haul 0.1.24 or newer. It uses this API to pass on what Radarr, Sonarr, Lidarr and Magazarr request.

| Method | Path | |
|---|---|---|
| `POST` | `/links` | `{ links, packageName?, targetDir?, password?, start? }`; `links` is text with one link per line; `start` defaults to `false` (link grabber); `password` is the download and first archive password, or separately `downloadPassword?`, `passwords?`; also `source?`, `category?`, `externalId?` (see below), `sourcePage?`; `autoExtract?`, `deleteArchives?`, `removeArchiveDownloads?`, `askArchivePassword?` replace the setting of the same name for this package alone. Answers `{ packageId }`. |
| `GET` | `/packages?view=queue\|collector` | packages with their downloads; per package also `status`, `folder`, `speed` and `eta`, see below |
| `PATCH` / `DELETE` | `/packages/{id}` | `{ name?, targetDir?, passwords?, proxy? }`; with a new folder the finished files move along, unless something of the package is already extracted or a file of that name is there (`400`) / delete |
| `POST` | `/packages/{id}/start\|pause\|resume\|check\|extract` | `start` takes `{ downloadIds }` to start only those; the rest stays in the link grabber |
| `POST` | `/packages/{id}/move` | `{ to: "first" \| "up" \| "down" }`: its place in the queue |
| `POST` | `/speed` | `{ slow }`: download slowly or not from now on, until the times in the settings change it |
| `POST` / `DELETE` | `/downloads/{id}/pause\|resume`, `/downloads/{id}` | |
| `POST` | `/downloads/pause-all\|resume-all\|clear-finished` | `clear-finished` takes `{ downloadIds }` to clear only the finished ones of those |
| `GET` | `/events` | SSE: `changed` (`topic`, for `downloads` also `view` if only that list changed) and `progress`; the stream ends when its token is removed or its session is over |
| `GET` | `/stats?utcOffset=60` | slots, queue, links per list (`queueLinks` unfinished, `collectorLinks`), disk space, premium traffic; `utcOffset` (minutes ahead of UTC, 0 without it) decides which day counts as today |
| `GET` / `POST` | `/accounts` | list / add |
| `PATCH` / `DELETE` | `/accounts/{id}` | change / delete |
| `POST` | `/accounts/{id}/check` | log in and refresh premium state and traffic |
| `GET` | `/files`, `/files/folders` | the done folder; every folder in it as move targets |
| `POST` | `/files/delete\|delete-archives\|extract\|move\|mkdir` | Done view actions, paths relative to the done folder |
| `GET` / `POST` | `/plugins`, `/plugins/reload` | |
| `GET` | `/plugins/export` | The plugins' code for clients that run them themselves, see [plugins.md](plugins.md#running-plugins-outside-haul) |
| `GET` / `PUT` | `/settings` | `PUT` takes the settings to change; the ones left out stay as they are. An API token can change neither `defaultProxy` nor the address in `cloudflareSolver` |
| `GET` / `PUT` | `/settings/archive-passwords` | the archive password list |
| `GET` / `PUT` | `/settings/notifications` | ntfy and Telegram; `POST` `/settings/notifications/test` sends a test message. `PUT` not with an API token |
| `GET` / `PUT` | `/settings/captcha-solver` | the solving service; `POST` `…/balance` asks for the balance, `POST` `…/resume` ends its pause. `PUT` not with an API token |
| `POST` | `/settings/cloudflare-test` | `{ address }`: whether a Cloudflare solver answers there |
| `GET` / `POST` | `/proxies` | proxy profiles: list / add `{ name, url, username?, password? }`, see [proxies.md](proxies.md#api); `POST` not with an API token |
| `PATCH` / `DELETE` | `/proxies/{id}` | change / delete; not with an API token |
| `GET` | `/scripts` | the scripts in `/config/scripts` with their last runs |
| `PUT` / `POST` | `/scripts/{name}`, `/scripts/{name}/test` | `{ enabled, events }`; a run with a made-up event |
| `GET` / `POST` | `/ytdlp`, `/ytdlp/update` | yt-dlp's version; update it now |
| `POST` | `/backup`, `/backup/restore` | save and restore the [backup](installation.md#backup); only from the web interface, not with an API token |
| `PUT` | `/desktop/autostart` | desktop mode: `{ enabled }`, start at login on or off; 404 on a server |
| `PUT` | `/desktop/clipboard` | desktop mode: `{ enabled }`, take copied hoster links into the link grabber; 404 on a server |
| `POST` | `/desktop/quit` | desktop mode: quit Haul; 404 on a server |
| `PUT` | `/desktop/download-folder` | desktop mode: `{ path }` (null: the default), the folder finished downloads go to from now on; refused while `HAUL_DONE_DIR` is set or an extraction runs; not with an API token; 404 on a server |
| `POST` | `/desktop/open-folder` | desktop mode: show the download folder in the file manager (`xdg-open`); 404 on a server |
| `GET` / `POST` | `/tokens` | API tokens of programs: `{ name }` creates one and answers `{ id, token }`, shown once. Creating and removing works only with the login of the web interface, not with an API token |
| `DELETE` | `/tokens/{id}` | remove one |
| `POST` | `/settings/api-token` | a new token for the browser extension and `haul-cnl`, shown once; replaces their old one. Not with an API token |
| `POST` | `/auth/password` | change the login password; only from the web interface, not with an API token |
| `GET` | `/captchas` | captchas and questions waiting for the user |
| `POST` | `/captchas/{id}/cancel` | cancel one |
| `POST` | `/cnl/flash/add\|addcrypted2` | Click'n'Load through `haul-cnl` |

An error answers with `{ error, code, message }`: `code` is for a program to act on (the message key, such
as `server_api_notFound`, or `null`), `message` is the text in English, and `error` is for the UI, which
renders it in the viewer's language. A request Haul cannot read has the code `server_api_invalidRequest`
and the reason in `message`. Click'n'Load (`/cnl/…`) keeps the plain text web pages expect.

A program that follows its packages reads the package's `status` instead of working it out from the
downloads:

| `status` | |
|---|---|
| `collected`, `crawling` | in the link grabber; a folder link is being expanded |
| `queued`, `downloading`, `paused` | at least one file still has to load. A failed file does not count while others go on |
| `extracting` | all files are there, the extraction runs or is about to |
| `finished` | downloaded and, with automatic extraction on, extracted |
| `failed` | nothing runs any more: a file failed or was offline, or the extraction failed (`extract`, `extractError`) |

`folder` is the package folder on the server, `speed` is in bytes per second. `eta` is the seconds until
all files are loaded, without failed and offline ones; it is `null` while nothing loads or a size is
unknown.

### Packages of a program

A program that adds packages on its own says so, and the user can then look at them apart from the
links added by hand:

| Field | |
|---|---|
| `source` | the program's name in lower case, always the same: `quasarr`. Without it the package counts as added by hand, as do Haul's own `manual`, `cnl`, `extension` and `clipboard` |
| `category` | optional, up to 64 characters: how the program sorts its packages, such as `movies` or `tv` |
| `externalId` | optional, up to 200 characters: the program's own id for the package |

`GET /packages` returns all three, `null` for a `category` or `externalId` that was not given. They are set
when the package is added and stay. **Downloads** offers a filter by program and category as soon as there
is something to tell apart.

Haul does not act on them: a category changes neither the folder nor the settings, and an `externalId` may
occur more than once. When only some files of a package are started, they move to a new package with the
same three values, so `id` stays the way to address one package. Versions before these fields ignore them
when a package is added and leave them out of the list.

Without login:

| Method | Path | |
|---|---|---|
| `GET` | `/health` | `{"status":"ok"}`, used by the Docker health check |
| `GET` | `/auth/state` | whether a user exists, and whether the session or the reverse proxy's login is valid |
| `POST` | `/auth/setup\|login\|logout` | create the first user (with the setup `code` from the log), log in, log out |
| `POST` | `/auth/desktop` | desktop mode: `{ token }` from the window's address opens a session; 404 on a server |
| `POST` | `/captcha/solve` | the userscript sends a solved captcha; the challenge's one-time secret is the proof |
| `GET` | `/captcha/haul-captcha.user.js` | the userscript |

The Click'n'Load port `9666` serves `/jdcheck.js`, `/crossdomain.xml`, `/flash`, `/flash/add` and
`/flash/addcrypted2` without login, as link sites expect.

## Releases

A version is a tag that matches `version` in `Cargo.toml` (`[workspace.package]`). The simplest way:
*Actions → Bump version → Run workflow* with patch, minor or major
([`bump.yml`](https://github.com/firsttris/haul/blob/main/.github/workflows/bump.yml), the shared
[`bump-version`](https://github.com/firsttris/workflows#bump-version)). It raises the version in
`Cargo.toml` and `Cargo.lock`, commits it as `Release vX.Y.Z`, tags it and starts the release. By hand:
raise the version there, commit, then

```bash
git tag v0.2.0 && git push origin v0.2.0
```

The tag push starts the *Release* workflow (CI and extension here, the rest from the shared
[`docker-release.yml`](https://github.com/firsttris/workflows) in `firsttris/workflows`):

1. the full CI (skipped when `main`'s CI already passed for the same code, as after *Bump version*),
   the browser extension build and the static binaries `haul-linux-x86_64` and `haul-linux-aarch64`
   (musl, UI and plugins embedded) for [`scripts/install.sh`](installation.md#without-docker),
2. the tag must match the version in `Cargo.toml`,
3. the image is built for `linux/amd64` and `linux/arm64`, each on its own native runner (Rust under
   QEMU takes too long), and published to Docker Hub as `tristanteu/haul` with the tags `X.Y.Z`,
   `X.Y` and `latest`; the README becomes the Docker Hub description; each platform keeps its build
   cache in `ghcr.io/firsttris/haul-buildcache`, so a release reuses the layers of the one before,
4. only then the GitHub release with generated notes and the extension ZIPs for Chrome and Firefox;
   the binaries (`.tar.gz` with a `.sha256`) and the AppImages are added to it right after.

The AppImages (`haul-x86_64.AppImage`, `haul-aarch64.AppImage`, each with `.zsync` for updates and a
`.sha256`) are built on Ubuntu 22.04, where the [AppImage catalog](https://github.com/AppImage/appimage.github.io)
tests them, from the static binaries and [`packaging/appimage/`](https://github.com/firsttris/haul/tree/main/packaging/appimage):
`AppRun` starts `haul desktop`, and `usr/bin` holds the static `7zz` from 7-zip.org and, on x86_64,
`unrar` from rarlab.com (RARLAB offers no Linux build for ARM). appimagetool, its runtime, 7-Zip and
unrar have fixed versions with SHA-256 in `release.yml`; renew them by hand. The job checks the
desktop file (`desktop-file-validate`) and the metadata (`appstreamcli validate-tree --no-net`, as the
catalog does); both are named after the AppStream id `io.github.firsttris.haul`, else validate-tree warns. To try
the desktop mode from the checkout: `cargo run -p haul -- desktop`.

### Browser extension stores

After the GitHub release, a release that changed `extension/` since the release before uploads the
extension with the shared
[`browser-extension-stores.yml`](https://github.com/firsttris/workflows#browser-extension-stores):
to the **Chrome Web Store** as a draft, which is submitted for review in the developer dashboard,
to **Mozilla Add-ons** with a source archive of the tagged commit for the review, and to
**Microsoft Edge Add-ons** with the Chrome build. Mozilla and Microsoft publish after their review.
A release that left the extension alone uploads nothing, since the stores review every version.

The repository variable `EXTENSION_STORES` names the stores a release uploads to, e.g.
`chrome firefox edge`; without it none. A store joins it once its listing exists: the first
version is submitted by hand in the store's dashboard, with the texts in
[`extension/store/`](https://github.com/firsttris/haul/tree/main/extension/store) and the
[privacy policy](extension-privacy.md), which gives the ids for the secrets below.

| Store | Secrets | Where to get them |
|---|---|---|
| Chrome Web Store | `CHROME_EXTENSION_ID`, `CHROME_CLIENT_ID`, `CHROME_CLIENT_SECRET`, `CHROME_REFRESH_TOKEN` | [chrome-webstore-upload-keys](https://github.com/fregante/chrome-webstore-upload-keys); the extension id is in the dashboard after the first upload |
| Mozilla Add-ons | `AMO_JWT_ISSUER`, `AMO_JWT_SECRET` | [API keys](https://addons.mozilla.org/developers/addon/api/key/) |
| Microsoft Edge Add-ons | `EDGE_PRODUCT_ID`, `EDGE_CLIENT_ID`, `EDGE_API_KEY` | [Publish API](https://partner.microsoft.com/dashboard/microsoftedge/publishapi) |

To publish an existing version again, e.g. to a store that joined later or rejected an upload, run
*Extension stores* on its tag and tick the stores:

```bash
gh workflow run extension-stores.yml --ref v0.2.0 -f chrome=false -f edge=false
```

### Without a tag

Started by hand on `main` (Actions → *Release* → Run workflow), the workflow runs the same checks and
publishes the image as `edge`, the binaries and AppImages stay as workflow artifacts; nothing is released.
On another branch it builds only (checks, binaries, AppImages), without the image. The repository needs the secret `DOCKER_PAT`, a
Docker Hub access token with write access.
