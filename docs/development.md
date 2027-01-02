---
description: >-
  Build Haul from source, run the checks, find your way around the repository, use the REST API and publish a release.
---

# Development

## Setup

You need Rust (stable), [Bun](https://bun.sh/) (the version in `packageManager` of package.json) and, for
extraction, `7zip` and `unrar` (Debian/Ubuntu: `sudo apt install 7zip unrar`; unrar is in
`non-free`/`multiverse`).

```bash
git clone https://github.com/firsttris/haul
cd haul
bun install
bun run dev
```

Open http://localhost:5173 and log in with `admin` / `adminadmin`. Data goes to `./.data`.

On the first run, `bun run dev` creates `.env` from
[`.env.example`](https://github.com/firsttris/haul/blob/main/.env.example), builds the plugins
([`scripts/dev-prepare.ts`](https://github.com/firsttris/haul/blob/main/scripts/dev-prepare.ts)) and starts
the server (`:8080`) and the UI with hot reload (`:5173`). `cargo run -p haul` reads `.env` on its own too;
variables set in the environment take precedence. While no UI is built into the binary, `HAUL_DEV_UI` makes
`:8080` redirect to the Vite dev server.

<details>
<summary>Stopping it, and Vite's shortcuts</summary>

- Ctrl+C, Ctrl+Z (`fg` resumes) and closing the terminal reach both servers. If one exits with an error,
  the other stops.
- `kill <pid>` or an IDE's stop without a terminal leaves both servers running. Signal the process group
  (`kill -- -$(ps -o pgid= -p <pid>)`) or run the IDE's configuration in a terminal.
- Vite's keyboard shortcuts (`h`, `r`, `o`, `q`) work only with `bun run dev:ui` on its own.

</details>

## Checks

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
bun run test       # scripts, UI, SDK, plugins (fake context), extension
bun run typecheck
bun run lint       # Biome, then `checks` (see below), then Knip
```

`bun run format` fixes what [Biome](https://biomejs.dev/) (`biome.jsonc`) can. The other rules come from
[`@firsttris/checks`](https://github.com/firsttris/workflows#checks) (`checks.json`) and
[Knip](https://knip.dev/) (`knip.json`):

| Check | Fails when |
|---|---|
| `checks file-size` | a TypeScript or Rust source file has more than 400 lines |
| `checks cycles` | modules import each other in a ring: a plugin, a package, the extension, a folder of `ui/src` |
| `checks i18n` | a text a person reads is in the UI's code instead of `ui/messages`, or a message is unused or lacks a language |
| `checks let` | a `let` outside tests. Use a function that returns the value, `const` or map/filter/reduce; a clearer loop cursor takes `// let: <reason>` on the line above |
| `knip` | an unused file, export or dependency. New entry points (extension or workflow scripts) go into `entry` in `knip.json` |
| Biome `noExcessiveLinesPerFunction` | a function outside tests has more than 80 lines |
| clippy `too_many_lines` | the same for Rust (`clippy.toml`, `[workspace.lints]` in `Cargo.toml`) |

Exceptions from before the checks:

- `.checks/` (`large-files.txt`, `texts.txt`, `let.txt`): those files may still grow but are split in a
  pull request of their own; a file's `let` count may only go down.
  `bun checks file-size --clean` (or `let --clean`) drops fixed entries.
- Long functions carry `// biome-ignore lint/complexity/noExcessiveLinesPerFunction` or
  `#[expect(clippy::too_many_lines)]` until split; the tools report it once it is no longer needed.

On a pull request, CI also prints `bun checks pr` hints that never fail.

CI runs on pull requests (not drafts), on pushes to `main` and weekly, but not for changes to documentation
alone. It builds and starts the Docker image only when the image's own files change, by hand and weekly.

[`docs.yml`](https://github.com/firsttris/haul/blob/main/.github/workflows/docs.yml) publishes `docs/` to
https://firsttris.github.io/haul/ on every push to `main` that touches it. To preview:

```bash
cd website
bun install
bun run dev         # http://localhost:4321/haul/
```

### Screenshots

After a change to the look, run **Actions → Update screenshots → Run workflow**: it takes them in the
official Playwright image and commits the changed ones. Locally:

```bash
bun run screenshots
```

It needs `bun run build`, `bun run build:extension`, `cargo build --release -p haul` and 7-Zip; with unrar
the "unrar is missing" note stays out of the picture. No hoster accounts or internet are needed
(`scripts/screenshots/serve.ts`).

It writes:

- the pictures of the README and the docs home page (`docs/screenshot*.png`);
- the social preview `docs/social-preview.png` (1280 × 640, upload under *Settings → Social preview*), from
  `scripts/social-preview/social-preview.html`;
- the extension's store pictures in `extension/store/images`, from the templates in `scripts/store-images`
  (screenshots 1280 × 800, promo tiles 440 × 280 and 1400 × 560, Edge logo 300 × 300), uploaded by hand.

Playwright runs on Bun, so Node is not needed; keep `"type": "module"` in the root `package.json`, or the
specs fail to load.

## Architecture

See [Architecture](architecture.md) for how server, queue, plugins and downloads fit together.

| Part | Choice |
|---|---|
| Backend | Rust, tokio, axum |
| HTTP client | reqwest with a cookie jar per account |
| Database | SQLite via sqlx, migrations in `crates/haul/migrations` |
| Live updates | Server-Sent Events (`/api/events`) |
| Plugins | TypeScript bundled with esbuild, run with rquickjs inside the server |
| Frontend | Vite, React with the TanStack Redact runtime (imports stay `react`, the Vite plugin swaps them), TanStack Router, Query and Table; embedded with rust-embed |

### Texts

UI and server texts live in `ui/messages/{de,en,zh}.json`
([Paraglide JS](https://inlang.com/m/gerre34r/library-inlang-paraglideJs)), keys as `area_group_name`
(`settings_title`, `server_extract_noSpace`). Placeholders are `{name}`, a literal brace is `\{`.

- **Components** call `m.settings_title()` or `m.done_confirmDeleteOne({ name, dir: String(dir) })`; a key
  chosen at runtime goes through `pickMsg(msgGroup.disks, id)`.
- **Server**: it renders no texts. `crate::msg!("server_files_notFoundAt", path = rel)` sends key and
  inputs, and the UI renders them with `localize()`, also for old stored errors. Logs show `key {inputs}`.
- **Plugins** write both texts side by side (`bilingual()`); the extension keeps its own `_locales`.

`bun run --filter @haul/ui i18n` compiles to `ui/src/paraglide` (dev, build, typecheck and test do that
themselves). `ui/src/i18n.test.ts` checks that all languages have the same keys and placeholders, and that
every message is used and every used key exists; `cargo test` checks the server's keys too.

## Repository layout

```
crates/haul          server: API, engine, plugin host, Click'n'Load, extraction
crates/haul-cnl      Click'n'Load forwarder for the desktop
packages/plugin-sdk  types, helpers, XFileSharing base, test context for plugins
plugins/*            hoster plugins, one folder each, with tests
ui                   web UI
extension            browser extension for Chrome, Edge and Firefox (bun run build:extension)
docker               Dockerfile, Compose file and Podman Quadlet units
packaging/appimage   desktop file, AppStream metadata, icon and AppRun of the AppImage
docs                 this documentation
website              builds docs/ into the website (Astro Starlight, @speicherstadt/docs)
scripts              dev-prepare.ts (bun run dev), build-plugins.ts, screenshots/ (bun run screenshots)
.github/workflows    CI, extension, docs, screenshots, bump and release
```

## API

All endpoints are under `/api` and speak JSON. Authenticate with the session cookie (web UI) or
`Authorization: Bearer <API token>`, created under **Settings → Integration → API tokens**, one per program.
Tokens, package status and errors are explained in [API for programs](api.md).

| Method | Path | |
|---|---|---|
| `POST` | `/links` | `{ links, … }`, answers `{ packageId }`; fields in [Add links](api.md#add-links), plus `sourcePage?`; see also [packages of a program](api.md#packages-of-a-program) |
| `GET` | `/packages?view=queue\|collector` | packages with their downloads ([fields](api.md#follow-a-package)); `source`, `externalId` filter a program's packages |
| `GET` | `/packages/{id}` | one package, queue or link grabber |
| `PATCH` / `DELETE` | `/packages/{id}` | `{ name?, targetDir?, passwords?, proxy? }` / delete. A new folder moves finished files along, unless something is already extracted or a file of that name is there (`400`) |
| `POST` | `/packages/{id}/start\|pause\|resume\|check\|extract` | `start` takes `{ downloadIds }` to start only those |
| `POST` | `/packages/{id}/move` | `{ to: "first" \| "up" \| "down" }`: place in the queue |
| `POST` | `/packages/move` | `{ ids, to }`: several at once, keeping their order among themselves; ids not in the queue are ignored |
| `POST` | `/speed` | `{ slow }`: slow or not, until the times in the settings change it |
| `POST` / `DELETE` | `/downloads/{id}/pause\|resume`, `/downloads/{id}` | |
| `PATCH` | `/downloads/{id}` | `{ name }` renames a file that is not finished, `null` gives it the hoster's name again |
| `POST` | `/downloads/pause-all\|resume-all\|clear-finished` | `clear-finished` takes `{ downloadIds }` to clear only those; without it, all |
| `GET` | `/events` | SSE, see [Live events](api.md#live-events) |
| `GET` | `/stats?utcOffset=60` | slots, queue, links per list (`queueLinks` unfinished, `collectorLinks`), disk space, premium traffic; `utcOffset` (minutes ahead of UTC, default 0) decides what is today |
| `GET` / `POST` | `/accounts` | list / add |
| `PATCH` / `DELETE` | `/accounts/{id}` | change / delete |
| `POST` | `/accounts/{id}/check` | log in, refresh premium state and traffic |
| `PUT` | `/accounts/order` | `{ ids }`: order in which multihoster accounts are asked |
| `GET` | `/files`, `/files/folders` | done folder; all its folders as move targets |
| `POST` | `/files/delete\|delete-archives\|extract\|move\|mkdir` | Done view actions, paths relative to the done folder |
| `GET` / `POST` | `/plugins`, `/plugins/reload` | |
| `GET` | `/plugins/export` | [plugin code for other clients](plugins.md#running-plugins-outside-haul) |
| `GET` / `PUT` | `/settings` | `PUT` changes only what you send. A token cannot change `defaultProxy`, `restartOnIpChange`, `ipChangeFamily` or the address in `cloudflareSolver` |
| `GET` / `PUT` | `/settings/archive-passwords` | archive password list |
| `GET` / `PUT` | `/settings/notifications` | ntfy and Telegram; `POST` `…/test` sends a test. `PUT` not with a token |
| `GET` / `PUT` | `/settings/captcha-solver` | solving service; `POST` `…/balance`, `POST` `…/resume` (end its pause). `PUT` not with a token |
| `POST` | `/settings/cloudflare-test` | `{ address }`: whether a Cloudflare solver answers there |
| `GET` / `POST` | `/proxies` | list / add `{ name, url, username?, password? }` ([proxies](proxies.md#api)); `POST` not with a token |
| `PATCH` / `DELETE` | `/proxies/{id}` | change / delete; not with a token |
| `GET` | `/scripts` | scripts in `/config/scripts` with their last runs |
| `PUT` / `POST` | `/scripts/{name}`, `/scripts/{name}/test` | `{ enabled, events }`; run with a made-up event |
| `GET` / `POST` | `/ytdlp`, `/ytdlp/update` | yt-dlp's version; update now |
| `POST` | `/backup`, `/backup/restore` | [backup](installation.md#backup); web interface only, not with a token |
| `GET` / `POST` | `/tokens` | `{ name }` creates an API token, answers `{ id, token }`, shown once. Creating and removing needs the web login, not a token |
| `DELETE` | `/tokens/{id}` | remove one |
| `POST` | `/settings/api-token` | new token for the browser extension and `haul-cnl`, shown once, replaces the old one. Not with a token |
| `POST` | `/auth/password` | change the login password; web interface only, not with a token |
| `GET` | `/captchas` | waiting captchas and questions |
| `POST` | `/captchas/{id}/cancel` | cancel one |
| `POST` | `/cnl/flash/add\|addcrypted2` | Click'n'Load through `haul-cnl` |

Desktop mode only (404 on a server):

| Method | Path | |
|---|---|---|
| `PUT` | `/desktop/autostart` | `{ enabled }`: start at login |
| `PUT` | `/desktop/clipboard` | `{ enabled }`: copied hoster links go to the link grabber |
| `POST` | `/desktop/quit` | quit Haul |
| `PUT` | `/desktop/download-folder` | `{ path }` (`null`: default) for finished downloads; refused while `HAUL_DONE_DIR` is set or an extraction runs; not with a token |
| `POST` | `/desktop/open-folder` | show the download folder (`xdg-open`) |

Without login:

| Method | Path | |
|---|---|---|
| `GET` | `/health` | `{"status":"ok"}`, for the Docker health check |
| `GET` | `/auth/state` | whether a user exists, and whether the session or reverse proxy login is valid |
| `POST` | `/auth/setup\|login\|logout` | create the first user (with the setup `code` from the log), log in, log out |
| `POST` | `/auth/desktop` | desktop mode: `{ token }` from the window's address opens a session; 404 on a server |
| `POST` | `/captcha/solve` | the userscript sends a solved captcha; the one-time secret is the proof. 403 `reason`: `solved`, `expired`, `invalid` or `unknown` |
| `GET` | `/captcha/haul-captcha.user.js` | the userscript |

The Click'n'Load port `9666` serves `/jdcheck.js`, `/crossdomain.xml`, `/flash`, `/flash/add` and
`/flash/addcrypted2` without login, as Click'n'Load buttons expect.

## Releases

A version is a tag that matches `version` in `Cargo.toml` (`[workspace.package]`). Run *Actions → Bump
version → Run workflow* with patch, minor or major
([`bump.yml`](https://github.com/firsttris/haul/blob/main/.github/workflows/bump.yml), the shared
[`bump-version`](https://github.com/firsttris/workflows#bump-version)): it raises the version in
`Cargo.toml` and `Cargo.lock`, commits `Release vX.Y.Z`, tags it and starts the release. By hand: raise the
version, commit, then

```bash
git tag v0.2.0 && git push origin v0.2.0
```

The tag starts the *Release* workflow (`release.yml`, image and GitHub release through the shared
[`docker-release.yml`](https://github.com/firsttris/workflows)):

1. Full CI (skipped if `main`'s CI passed for the same code), the extension build and the static musl
   binaries `haul-linux-x86_64` and `haul-linux-aarch64` for
   [`scripts/install.sh`](installation.md#without-docker).
2. The tag must match the version in `Cargo.toml`.
3. The image for `linux/amd64` and `linux/arm64` goes to Docker Hub as `tristanteu/haul` with `X.Y.Z`,
   `X.Y` and `latest`; the README becomes its description.
4. The GitHub release with generated notes and the extension ZIPs; then the binaries (`.tar.gz` with
   `.sha256`) and the AppImages join it.

The AppImages (`haul-x86_64.AppImage`, `haul-aarch64.AppImage`, each with `.zsync` and `.sha256`) come from
the static binaries and [`packaging/appimage/`](https://github.com/firsttris/haul/tree/main/packaging/appimage),
on Ubuntu 22.04, where the [AppImage catalog](https://github.com/AppImage/appimage.github.io) tests them.
appimagetool, its runtime, 7-Zip and unrar (x86_64 only) are pinned with SHA-256 in `release.yml`: renew
them by hand. To try the desktop mode from the checkout: `cargo run -p haul -- desktop`.

### Browser extension stores

A release that changed `extension/` uploads it to the stores, after the GitHub release, through
[`browser-extension-stores.yml`](https://github.com/firsttris/workflows#browser-extension-stores):

- **Chrome Web Store**: as a draft; submit it for review in the developer dashboard.
- **Mozilla Add-ons**: with a source archive of the tagged commit; published after review.
- **Microsoft Edge Add-ons**: the Chrome build; published after review.

The repository variable `EXTENSION_STORES` names the stores to upload to, e.g. `chrome firefox edge`;
without it none. Add a store once its listing exists: submit the first version by hand in its dashboard,
with the texts in [`extension/store/`](https://github.com/firsttris/haul/tree/main/extension/store) and the
[privacy policy](extension-privacy.md). That gives the ids for the secrets:

| Store | Secrets | Where to get them |
|---|---|---|
| Chrome Web Store | `CHROME_EXTENSION_ID`, `CHROME_CLIENT_ID`, `CHROME_CLIENT_SECRET`, `CHROME_REFRESH_TOKEN` | [chrome-webstore-upload-keys](https://github.com/fregante/chrome-webstore-upload-keys); the extension id is in the dashboard after the first upload |
| Mozilla Add-ons | `AMO_JWT_ISSUER`, `AMO_JWT_SECRET` | [API keys](https://addons.mozilla.org/developers/addon/api/key/) |
| Microsoft Edge Add-ons | `EDGE_PRODUCT_ID`, `EDGE_CLIENT_ID`, `EDGE_API_KEY` | [Publish API](https://partner.microsoft.com/dashboard/microsoftedge/publishapi) |

To publish an existing version again (a store that joined later or rejected an upload), run
*Extension stores* on its tag and tick the stores:

```bash
gh workflow run extension-stores.yml --ref v0.2.0 -f chrome=false -f edge=false
```

### Without a tag

*Actions → Release → Run workflow* on `main` runs the same checks and publishes the image as `edge`;
binaries and AppImages stay workflow artifacts, nothing is released. On another branch it only builds
(checks, binaries, AppImages), without the image. The repository needs the secret `DOCKER_PAT`, a Docker
Hub access token with write access.
