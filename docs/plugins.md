---
description: >-
  Write a hoster plugin for Haul in TypeScript: definition, helpers, errors, XFileSharing sites, tests and debugging.
---

# Plugins

A plugin does one thing: **link in, direct URL plus headers out**. The Rust core does everything with the
file's bytes (segments, resume, speed limit, checksums). Plugins are TypeScript, bundled to JavaScript and
run in QuickJS inside the server, without Node, `fetch` or timers. An AI agent can write, test and repair
one: [Plugins with Claude Code](plugins-with-claude.md).

## A minimal plugin

```ts
import { definePlugin, OfflineError } from '@haul/plugin-sdk';

export default definePlugin({
  id: 'example',
  name: 'Example',
  version: 1,
  matches: [/https?:\/\/example\.com\/f\/(\w+)/i],
  accountRequired: false,

  async check(link, ctx) {
    const res = await ctx.http.get(link);
    return { online: res.status !== 404 };
  },

  async resolve(link, ctx) {
    const res = await ctx.http.get(link, { followRedirects: false });
    if (res.status === 404) throw new OfflineError();
    return { url: res.header('location')!, headers: { Referer: link } };
  },
});
```

## The plugin definition

| Field | |
|---|---|
| `id`, `name`, `version` | `id` must be unique; see [Building and installing](#building-and-installing) |
| `matches` | URL patterns; the first plugin that matches handles the link. Haul runs these and `folders` with Rust's regex engine: no lookahead, lookbehind or backreferences (the plugin would not load, though its tests pass), and only the flags `i`, `s` and `m` |
| `folders` | which `matches` links `crawl` expands. Without it every link goes through `crawl`, one by one, before it can start |
| `domains` | the hoster's domains, for the plugin list |
| `accountRequired` | without an account, links are not even tried |
| `serial` | run calls without an account one at a time too (hosters that rate-limit guests) |
| `maxFreeDownloads` | maximum simultaneous free transfers per exit IP / proxy profile (unset = unlimited) |
| `freeParallelAfterSecs` | optional elapsed seconds before one queued free download probes in parallel while active (e.g. RapidGator 10 h, Keep2Share 2 h) |
| `crawlWithAccount` | `crawl` gets the account, e.g. to list private folders |
| `multihoster` | a debrid service, see [Multihosters](#multihosters) |
| `account` | the account form: `userLabel`, `secretLabel`, `help`, and `secretMultiline` for a text area (exported cookies) |

| Function | Returns |
|---|---|
| `resolve(link, ctx)` (required) | `url`, optionally `headers`, `cookies`, `name`, `size`, `maxConnections`, `ranges: false` (no Range requests: one connection, no resume), `free` (explicitly mark free vs non-free, e.g. guest fallbacks or hotlinks), `hash`, `decrypt: { cipher: 'aes-128-ctr', key, iv }` (stored encrypted) |
| `check(link, ctx)` | `online`, optionally `name`, `size`, `hash`; runs when links are added and on **Check** |
| `checkMany(links, ctx)` | optional beside `check`, if the hoster answers for many links at once: one result per link in order, `null` where it said nothing. Gets 2 to 100 links (one goes to `check`). An error makes all "unknown"; a `HosterLimitError` makes the rest wait. See `plugins/1fichier` |
| `crawl(link, ctx)` | `{ packageName?, files: [{ url, name?, size?, hash?, path? }] }` for a folder link, run after the link is added (see `plugins/gofile`). `path` is the subfolder below the crawled folder (`CD1/Extras`); the file lands there in the package folder and is extracted there |
| `checkAccount(ctx)` | `valid`, optionally `premium`, `trafficLeft` (bytes), `validUntil` (ms), `message`, shown under **Accounts & plugins**; multihosters also `hosts` |

A `hash` is `{ type: 'md5' | 'sha1' | 'sha256' | 'mega', value }`. The one from `resolve` wins over the
one from `crawl` or `check`.

## The context

| | |
|---|---|
| `ctx.http.get/post/request` | one cookie jar per account, kept across calls and restarts. Options: `headers`, `followRedirects`, `form`, `json`, `body`, `timeoutMs`, `page` (read as a page even if the headers say file) |
| `ctx.cookies.get/set` | the jar directly |
| `ctx.account.get()` | `{ id, user, secret }` or `null` |
| `ctx.freeFallback` | `false` with *Disable free downloads*: an account that cannot download now must throw its limit or refusal, not fall back to a guest download |
| `ctx.password.get({ wrong? })` | the download password; asks the user if none is stored. `wrong: true` forgets the rejected one and asks again. See `withPassword` |
| `ctx.password.saved()`, `forget()` | the stored password or `null`; drop a rejected one (neither asks) |
| `ctx.captcha.solve(...)` | see [Captchas](captchas.md) |
| `ctx.wait(seconds)` | countdown; up to 10 minutes per call do not count against the time limit |
| `ctx.hash.sha256(text)` | hex SHA-256 |
| `ctx.crypto.aesDecrypt({ mode, key, iv?, data })` | AES-128 ECB or CBC without padding, hex in and out |
| `ctx.crypto.run(op, args)` | heavier, async: `pbkdf2Sha512`, `aesEncrypt`, `modPow`, `megaPrepareKey`, `megaUserHashV1`, `megaHashcash` |
| `ctx.pluginId` | the plugin's own id |
| `ctx.log` | `info`, `warn`, `error`, `debug` |

## Helpers

QuickJS has no DOM, `URL`, `atob` or crypto, so `@haul/plugin-sdk` exports helpers:

| Helper | |
|---|---|
| `match(text, ...patterns)` | first group of the first matching pattern, entities decoded, trimmed |
| `parseForms(html)` | every `<form>` with its fields |
| `hosterLink(link)` | for a multihoster: send this to the service, the link without what Haul added (the file key in MEGA folder links) |
| `md5Hash(value)` | a `hash` if the API's `value` is an MD5, else `undefined` |
| `query(params)` | encoded `a=1&b=2` |
| `decodeHtml(s)`, `resolveUrl(base, href)` | HTML entities; relative links |
| `parseSize(text)` | `"1.5 GB"`, `"700,2 MB"` to bytes |
| `base64Decode(s)`, `sha1Hex(text)` | Base64 (also URL-safe) to text; hex SHA-1 |
| `cookiesFrom(res)` | the cookies a response set |
| `findCaptcha(html)`, `recaptchaKeyInCode(html)`, `CAPTCHA_FIELD` | reCaptcha, hCaptcha or Turnstile widget and site key; the token's form field |
| `isCloudflareChallenge(res)`, `checkCloudflare(res, hoster)` | Cloudflare's browser check is still there (no [Cloudflare solver](cloudflare.md), it failed, or not a GET: the solver handles only those). `checkCloudflare` throws a temporary error saying how to set one up |
| `checkAnswered(res, hoster)` | in `check`, after the hoster's "file not found": "offline" for 404/410 (not an outage, `outage404(res)`), else a temporary or hoster-limit error if the page says nothing about the file (Cloudflare, 429, other error status); a link reported `online` or offline is not asked about again |
| `withPassword(ctx, name, attempt)`, `WRONG_PASSWORD` | three password attempts; `attempt` returns `WRONG_PASSWORD` if rejected |
| `memo.get(ctx, site, key)`, `memo.set(ctx, site, key, value, maxAgeSeconds?)` | small values kept between calls (in the cookie jar) |
| `spaceRequests(ctx, site, ms)` | at least `ms` between requests to a site, across calls |
| `parseCookieExport(text)`, `importCookies(ctx, cookies, domain)` | browser cookie exports (JSON, `cookies.txt`, `Cookie:` line) into the jar |
| `bilingual(de, en)`, `pickLang(message, lang)` | messages in two languages, see below |

## Errors

| Error | Meaning |
|---|---|
| `OfflineError` | file gone; no retry |
| `TemporaryError(message, seconds?)` | try again later; with seconds, exactly then and not counted as a failure |
| `HosterLimitError(message, seconds, { parallel? })` | the whole hoster is limited (IP limit, free slots); with `parallel: true`, queued free downloads wait on the active transfer of that hoster instead of polling when one is running |
| `AccountError` | the account is wrong or expired; during a download Haul then runs `checkAccount` again and drops the account if that fails too |
| `PluginError('fatal', message)` | give up |

A request without an answer (no connection, broken off, Cloudflare solver failed) throws a temporary error
by itself; do not catch it for that. Any other JavaScript error counts as fatal.

## Multihosters

A plugin with `multihoster: true` has no links of its own (`matches: []`):

- `checkAccount` lists the domains the account can download from in `hosts`; Haul stores them and checks
  again every 12 hours.
- `resolve` gets links of those hosters, when the user has no premium account of the hoster itself, and
  returns the direct URL.
- A `TemporaryError` with seconds pauses this account for the hoster; Haul tries other routes. With
  *Disable free downloads* on, a covered link waits if no paid route succeeds.

See `plugins/debrid-link` and `plugins/mega-debrid`.

## XFileSharing sites

Many hosters run XFileSharing Pro. `createXfsPlugin` from `@haul/plugin-sdk/xfs` handles login, premium
and free downloads (forms, countdown, captchas), errors and waits: ddownload is a few lines of
configuration. Where a site differs, `freeHooks` and `headers` adapt it (`plugins/datanodes`).

The most used options of `XfsConfig`:

| Option | |
|---|---|
| `domains`, `fileIdLength` | main domain first; length of the file id in URLs (default 12) |
| `free`, `freeMaxConnections` | free downloads without an account; their connections per file (default 1) |
| `apiBase`, `userApiKeys` | the site's JSON API, and whether accounts may be an API key instead of a login |
| `maxConnections`, `downloadHosts` | connection limit; extra CDN hosts that serve the files |
| `offlinePatterns`, `namePatterns`, `scriptNamePattern`, `sizePatterns`, `sha256Pattern`, `directLinkPatterns` | where the site differs from the XFS defaults |
| `premiumPattern`, `validUntilPatterns`, `trafficLeft` | read the account page |
| `premiumCaptcha` | the premium download can ask for a captcha too |
| `checkErrors`, `headers`, `freeHooks` | site errors, extra headers, another free flow: forms, countdown, direct link, or `captcha` for the site's own (`plugins/filejoker`) |

`@haul/plugin-sdk/xfs` also exports the pieces on their own: `parseWait`, `countdown`,
`captchaImage`, `plainTextCaptcha`, `parseDate` and `isApiAccount`.

For Turbobit and Hitfile use `createTurbobitPlugin` from `@haul/plugin-sdk/turbobit`.

## Messages in two languages

Write messages in German and English (Chinese users see the English one):

```ts
throw new OfflineError({ de: 'Datei gelöscht', en: 'File deleted' });
```

A plain string is used for both. If one string is needed, `bilingual(de, en)` packs both. The account form
texts (`account.userLabel`, `secretLabel`, `help`) take a string or `{ de, en }`.

## Building and installing

```bash
bun run build:plugins     # → plugins/dist/<name>.js
```

Put your own or updated plugins into `/config/plugins/` and click **Reload** under **Accounts & plugins**.
They replace the built-in one with the same `id` and show as "Custom file". If the built-in one is newer,
the UI warns you: delete your copy to get updates again.

## Running plugins outside Haul

`GET /api/plugins/export` gives a client what it needs to resolve links while the server is off or
unreachable. The session or API token is enough.

| Field | Content |
| --- | --- |
| `format` | Version of the contract on this page. A client refuses a number it does not know. |
| `userAgent` | The User-Agent the plugins' requests go out with |
| `prelude` | `prelude.js`, evaluated before the plugin |
| `plugins` | `id`, `name`, `version`, `matches`, `folders`, `domains`, `account` (the sign-in form), flags such as `hasCheck`, `hasCheckMany` or `multihoster`, and the `code` |

It contains no logins and no proxy profiles: `GET /api/accounts` lists the accounts, the client asks for a
login itself (and checks it with `checkAccount`) and uses its own IP address.

> [!WARNING]
> Plugins from `/config/plugins` go out as they are. Do not write a key or password into their code:
> everyone with an API token can read it.

<details>
<summary>The contract: how a client runs a plugin</summary>

For each call, start a fresh JavaScript context, set the functions below, evaluate `prelude` and the
plugin's `code`, and call `__haul_invoke(method, args, env)`. All three are strings:

- `method`: `resolve`, `check`, `checkMany`, `crawl` or `checkAccount`.
- `args`: a JSON array. For `checkMany` it is one argument, the list; it is optional, `check` answers for
  the same links.
- `env`: `{"pluginId": "…", "account": {"id": 1, "user": "…", "secret": "…"}, "freeFallback": true}`.
  `account` is `null` without one; `id` is a number of your own that stays the same for the account.
  `freeFallback` is optional, default `true`; `false` acts like *Disable free downloads* (see
  [The context](#the-context)).

It returns a promise of `{"ok": true, "value": …}` or `{"ok": false, "kind", "message", "wait"?, "scope"?, "parallel"?}`
(see [Errors](#errors)).

Objects go in and out as JSON text. Functions marked * return a promise; those that can fail return
`{"error": "…"}` instead of throwing.

| Function | Takes | Returns |
| --- | --- | --- |
| `__host_http`* | `method`, `url`, `headers`, `followRedirects`, `timeoutMs`, `page`, and one of `body`, `form`, `json` | `status`, `url`, `headers` (lower-case names; several `set-cookie` joined with a line break, others with `, `), `body`, `file` (a download, body not read); with an error `temporary: true` when no answer came and a later try can work |
| `__host_captcha`* | `kind`, `siteKey`, `pageUrl`, `enterprise`, `imageUrl`, `imageUrls`, `columns`, `headers` | `token`, or an error: `cancelled`, `timeout` or a text for the user |
| `__host_password`* | `get`, `wrong`, `forget` or `saved` as plain text | `password` for `get` and `wrong`, or an error: `cancelled`, `timeout` or `unavailable` (nobody to ask). `saved` never asks: no `password` or `null` if there is none. `forget`: `{}` |
| `__host_sleep`* | Milliseconds. In Haul a call may take 5 minutes; up to 10 minutes of sleep do not count, nor does the time for a captcha or password | Nothing |
| `__host_crypto`* | Name of the operation and its arguments, see `plugins/crypto.rs` | `data` |
| `__host_aes` | `mode` (`ecb`, `cbc`), `key`, `iv` (`cbc`, zeros if left out), `data` as hex | `data` as hex, decrypted with AES-128, padding left in |
| `__host_sha256` | Text | Hex |
| `__host_cookies` | Address | The `Cookie` header for it as plain text |
| `__host_set_cookie` | Address and a `Set-Cookie` value | Nothing |
| `__host_log` | Level and text | Nothing |

`__host_http` and the cookie functions share one cookie store per plugin and account, kept between calls.
When a change keeps older clients from running the plugins, `format` counts up (a test reminds of it when
`prelude.js` changes).

</details>

## Testing

Tests need no server: `fakeCtx(routes, account?)` from `@haul/plugin-sdk/testing` answers each
`'METHOD url'` with a fixed response or a handler function:

```ts
const ctx = fakeCtx({ 'GET https://example.com/f/abc': { body: page } });
expect(await plugin.resolve(link, ctx)).toMatchObject({ url: cdn });
```

Every plugin has tests next to it, for example `plugins/ddownload/test`.

## Testing on real hosters

The tests above cannot tell that a hoster changed its pages. `haul probe` tries the real hosters the way a
download runs (crawl, check, resolve, download) and compares names, sizes and checksums.

Upload test files of your own (a few MB of random data) to every hoster, and a folder with two of them
where the hoster has folders. The links stay private; what to expect of each file does not:

- **Links** are secrets, one per case: `PROBE_GOFILE_FOLDER` is the case `gofile-folder` (lower case, `_` as
  `-`). The value is the link, or the whole case as JSON if it needs more, e.g.
  `{"url": "…", "account": {"user": "…", "secret": "…"}}`.
- **Expectations** are in [`.github/hoster-probe.json`](https://github.com/firsttris/haul/blob/main/.github/hoster-probe.json):
  case name → the fields below. The entry `*` holds what every case expects unless it says otherwise
  (`null` drops a field), so with the same file everywhere a new hoster needs only its secret. Without
  any, the probe still checks that the plugin reaches the file and reports what matches the download.

```json
{
  "*": { "name": "haul-probe.bin", "size": 1048576, "md5": "…" },
  "gofile-folder": { "files": 2 },
  "ddownload": { "name": "other.tar.gz", "size": null, "md5": null }
}
```

| Field | |
|---|---|
| `url` | the link, as a user would add it |
| `name`, `size` | name and size in bytes; all the plugin reports must match (sizes read off a page within 5 %) |
| `md5`, `sha256` | checksum of the downloaded file |
| `files` | folder links: how many files `crawl` must find; `name` picks the file to download, else the first |
| `password` | of a protected file or folder |
| `account` | `{ "user", "secret" }` as in the UI; without one, a plugin that needs it is only checked |
| `maxBytes` | download at most this much (default 64 MiB); a larger file is checked up to there |

Locally, put the links in a JSON file of their own (`{"PROBE_DDOWNLOAD": "https://…"}`, keep it out of
the repository) or `url`s into a cases file:

```bash
bun run build:plugins && cargo build -p haul
./target/debug/haul probe --secrets links.json .github/hoster-probe.json
./target/debug/haul probe --secrets links.json --only ddownload .github/hoster-probe.json
```

Each case ends with one status:

| Status | Meaning |
|---|---|
| `ok` | checked, resolved and downloaded as expected |
| `checked` | only the online check ran: the plugin needs an account and the case has none |
| `captcha` | the plugin got as far as a captcha, which needs a person |
| `blocked` | the hoster turns away the probe's network (data centre IP, Cloudflare check); cannot be tried from there |
| `unavailable` | the hoster was busy, limited or unreachable |
| `account` | the account was rejected or is out of traffic |
| `offline` | the hoster says the test file is gone: upload it again (or the plugin misreads the page) |
| `broken` | the plugin failed or returned something wrong |

The exit code is 1 if a case is `broken`, `offline` or `account`. `probe-out/` gets `report.json`,
`summary.md` and, for failed cases, the debug log and the hoster's pages (as in
[Debugging a hoster](#debugging-a-hoster)).

> [!WARNING]
> Console and report name only cases, and cut URLs to their host; case names are public (summary, issue
> titles). The log and the pages do contain your links.

The [Hoster probe workflow](https://github.com/firsttris/haul/blob/main/.github/workflows/hoster-probe.yml)
runs only by hand (**Actions → Hoster probe → Run workflow**), as hosters delete test files too often for a
schedule:

- It gets the `PROBE_*` secrets and no others. With `HAUL_PROBE_ZIP_PASSWORD` set it keeps log and pages as
  an encrypted `probe-pages` artifact.
- It opens an issue (label `hoster-probe`) when a case breaks, comments when the problem changes and closes
  it when the case works. The issue says since when it fails and when it last worked.
- A hoster that is only `unavailable` gets an issue after three runs in a row.

## Debugging a hoster

Hosters change their pages. With `RUST_LOG=haul=debug`, a failed download leaves the pages the plugin got
in the tmp folder:

- `<id>.plugin-<n>.html`: the last pages of a failed plugin call, each starting with
  `<!-- METHOD status URL -->`;
- `<id>.page.html`: the page a direct link returned instead of the file.

The log names the files. Compare them with what your browser gets (developer tools, Network tab, *Copy as
cURL*) and adapt the plugin; in `/config/plugins/` it needs no new image.
