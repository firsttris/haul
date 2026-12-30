---
description: >-
  Write a hoster plugin for Haul in TypeScript: definition, helpers, errors, XFileSharing sites, tests and debugging.
---

# Plugins

A plugin does one thing: **link in, direct URL plus headers out**. Everything that touches the file's
bytes (segments, resume, speed limit, checksums) is done by the Rust core. Plugins are TypeScript,
bundled to JavaScript and run in QuickJS inside the server, without Node, `fetch` or timers.
To have an AI agent write, test and repair one, see [Plugins with Claude Code](plugins-with-claude.md).

- [A minimal plugin](#a-minimal-plugin)
- [The plugin definition](#the-plugin-definition)
- [The context](#the-context)
- [Helpers](#helpers)
- [Errors](#errors)
- [Multihosters](#multihosters)
- [XFileSharing sites](#xfilesharing-sites)
- [Messages in two languages](#messages-in-two-languages)
- [Building and installing](#building-and-installing)
- [Testing](#testing)
- [Testing on real hosters](#testing-on-real-hosters)
- [Debugging a hoster](#debugging-a-hoster)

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
| `id`, `name`, `version` | `id` must be unique; a file in `/config/plugins` with the same `id` replaces the built-in plugin |
| `matches` | URL patterns; the first plugin with a matching pattern handles a link |
| `folders` | the links of `matches` that `crawl` expands. Without it every link goes through `crawl`, one after the other, before it can start |
| `domains` | the hoster's domains, shown in the plugin list |
| `accountRequired` | without an account, links of this hoster are not even tried |
| `serial` | run calls without an account one at a time too, for hosters that rate-limit guests |
| `crawlWithAccount` | `crawl` gets the account, e.g. to list private folders |
| `multihoster` | a debrid service: its accounts download links of other hosters (see below) |
| `account` | the account form: `userLabel`, `secretLabel`, `help`, and `secretMultiline` for a text area (exported cookies) |

| Function | Returns |
|---|---|
| `resolve(link, ctx)` (required) | `url`, and optionally `headers`, `cookies`, `name`, `size`, `maxConnections`, `ranges: false` (the server refuses Range requests: one connection, no resume), `hash`, and `decrypt: { cipher: 'aes-128-ctr', key, iv }` for files the hoster stores encrypted |
| `check(link, ctx)` | `online`, and optionally `name`, `size`, `hash`; runs when links are added and on **Check** |
| `checkMany(links, ctx)` | for a hoster that answers for many links in one request, beside `check`: one result per link in their order, `null` where the hoster said nothing. Gets 2 to 100 links, a single one goes to `check`. An error counts for all of them, as "unknown"; a `HosterLimitError` makes the rest wait. See `plugins/1fichier` |
| `crawl(link, ctx)` | `{ packageName?, files: [{ url, name?, size?, hash?, path? }] }` for a folder link (see `plugins/gofile`); runs in the background after a link is added. `path` is the file's subfolder below the crawled folder (`CD1/Extras`): it lands there inside the package folder, and its archives are extracted there |
| `checkAccount(ctx)` | `valid`, and optionally `premium`, `trafficLeft` (bytes), `validUntil` (ms), `message`; shown under **Accounts & plugins**. Multihosters also return `hosts`, the domains the account downloads from |

A `hash` is `{ type: 'md5' | 'sha1' | 'sha256' | 'mega', value }`. The one from `resolve` wins over the
one from `crawl` or `check`.

## The context

| | |
|---|---|
| `ctx.http.get/post/request` | HTTP with one cookie jar per account; the login survives between calls and restarts. Options: `headers`, `followRedirects`, `form`, `json`, `body`, `timeoutMs`, `page` (read the answer as a page even if its headers say it is a file). |
| `ctx.cookies.get/set` | the jar directly |
| `ctx.account.get()` | `{ id, user, secret }` or `null` |
| `ctx.freeFallback` | `false` with the setting *Disable free downloads*: an account that cannot download right now must not fall back to a guest download, throw its limit or refusal instead |
| `ctx.password.get({ wrong? })` | the download password; asks the user if none is stored. `wrong: true` forgets the rejected one and asks again. `withPassword(ctx, name, attempt)` gives up to three attempts. |
| `ctx.password.saved()`, `forget()` | the stored password without asking, or `null`; forget a rejected one without asking |
| `ctx.captcha.solve(...)` | see [Captchas](captchas.md) |
| `ctx.wait(seconds)` | a countdown; up to 10 minutes per call do not count against its time limit |
| `ctx.hash.sha256(text)` | hex SHA-256, computed in Rust (QuickJS has no crypto) |
| `ctx.crypto.aesDecrypt({ mode, key, iv?, data })` | AES-128 ECB or CBC without padding, hex in and out |
| `ctx.crypto.run(op, args)` | heavier crypto in Rust, async: `pbkdf2Sha512`, `aesEncrypt`, `modPow`, `megaPrepareKey`, `megaUserHashV1`, `megaHashcash` |
| `ctx.pluginId` | the plugin's own id |
| `ctx.log` | `info`, `warn`, `error`, `debug` |

## Helpers

`@haul/plugin-sdk` also exports small helpers, because QuickJS has no DOM, `URL`, `atob` or crypto:

| Helper | |
|---|---|
| `match(text, ...patterns)` | first capture group of the first matching pattern, HTML entities decoded and trimmed |
| `parseForms(html)` | every `<form>` with its inputs, selects and text areas |
| `hosterLink(link)` | for a multihoster: the link as its hoster writes it, without what a plugin of Haul added (the file key in links from a MEGA folder). Send this one to the service |
| `md5Hash(value)` | a `hash` if the API's `value` is an MD5, else `undefined` |
| `query(params)` | `a=1&b=2`, encoded, for an address |
| `decodeHtml(s)`, `resolveUrl(base, href)` | HTML entities; relative links |
| `parseSize(text)` | `"1.5 GB"`, `"700,2 MB"` to bytes |
| `base64Decode(s)`, `sha1Hex(text)` | Base64 (also URL-safe) to text; hex SHA-1 |
| `cookiesFrom(res)` | the cookies a response set |
| `findCaptcha(html)`, `recaptchaKeyInCode(html)`, `CAPTCHA_FIELD` | find a reCaptcha, hCaptcha or Turnstile widget and its site key; the form field for the token |
| `isCloudflareChallenge(res)`, `checkCloudflare(res, hoster)` | Cloudflare's browser check left on a page (no [Cloudflare solver](cloudflare.md) set up, or it failed); `checkCloudflare` throws a temporary error that says how to set one up. With a solver, GET requests pass the check in the core and the plugin gets the page. |
| `checkAnswered(res, hoster)` | for `check`, after the hoster's own "file not found": throws "offline" for 404 and 410 (not for a 404 during an outage, `outage404(res)`), and a temporary error when the page says nothing about the file (Cloudflare's check, 429, any other error status). A link reported as `online` or offline is not asked about again. |
| `withPassword(ctx, name, attempt)`, `WRONG_PASSWORD` | up to three password attempts; `attempt` returns `WRONG_PASSWORD` when the hoster rejects one |
| `memo.get(ctx, site, key)`, `memo.set(ctx, site, key, value, maxAgeSeconds?)` | small values kept between calls, stored in the account's cookie jar |
| `spaceRequests(ctx, site, ms)` | keeps at least `ms` between requests to a site, also across calls |
| `parseCookieExport(text)`, `importCookies(ctx, cookies, domain)` | read cookies exported from a browser (JSON, `cookies.txt` or a `Cookie:` line) into the jar |
| `bilingual(de, en)`, `pickLang(message, lang)` | messages in two languages, see below |

## Errors

| Error | Meaning |
|---|---|
| `OfflineError` | file gone; no retry |
| `TemporaryError(message, seconds?)` | try again later; with seconds, exactly then and not counted as a failure |
| `HosterLimitError(message, seconds)` | the whole hoster is limited (IP limit, free slots); all its downloads wait |
| `AccountError` | the account is wrong or expired; during a download Haul then runs `checkAccount` again and drops the account if that fails too |
| `PluginError('fatal', message)` | give up |

A request that gets no answer (no connection, broken off, the Cloudflare solver failed) throws a temporary
error by itself; do not catch it for that. Any other JavaScript error counts as fatal.

## Multihosters

A plugin with `multihoster: true` has no links of its own (`matches: []`). Its `checkAccount` lists
the domains the account can download from in `hosts`; Haul stores them and checks the account again
every 12 hours. Its `resolve` then gets links of those hosters, when the user has no premium account
of the hoster itself, and returns the direct URL as any plugin does. A `TemporaryError` with seconds
pauses this account for the hoster and lets Haul try other routes. With *Disable free downloads* on,
a covered link waits if no paid route succeeds. See `plugins/debrid-link` and `plugins/mega-debrid`.

## XFileSharing sites

Many hosters run XFileSharing Pro. `createXfsPlugin` from `@haul/plugin-sdk/xfs` handles them: login, premium and free downloads (forms, countdown, captchas), errors and
waits. ddownload is a few lines of configuration. Where a site differs, `freeHooks` (forms, countdown,
direct link) and `headers` adapt it; see `plugins/datanodes` for a site with its own quirks.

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
| `checkErrors`, `headers`, `freeHooks` | site-specific errors, extra headers, a different free flow: forms, countdown, direct link and `captcha` for a captcha of the site's own (see `plugins/filejoker`) |

`@haul/plugin-sdk/xfs` also exports the pieces on their own: `parseWait`, `countdown`,
`captchaImage`, `plainTextCaptcha`, `parseDate` and `isApiAccount`.

Turbobit and Hitfile are one system too: `createTurbobitPlugin` from `@haul/plugin-sdk/turbobit`.

## Messages in two languages

Plugins write their messages in German and English; whoever uses the UI in Chinese sees the English one:

```ts
throw new OfflineError({ de: 'Datei gelöscht', en: 'File deleted' });
```

A plain string is used for both. Where a message has to be one string, `bilingual(de, en)` packs both.
Texts for the account form (`account.userLabel`, `secretLabel`, `help`) take a string or `{ de, en }`.

## Building and installing

```bash
bun run build:plugins     # → plugins/dist/<name>.js
```

Put your own or updated plugins into `/config/plugins/` and click **Reload** under
**Accounts & plugins**. A plugin there replaces the built-in one with the same `id` and is shown as
"Custom file". If the built-in one is newer, the UI warns you, so you get updates again after deleting your
copy.

## Running plugins outside Haul

`GET /api/plugins/export` returns what a client needs to resolve links while the server is off or out of
reach. The session or API token is enough, like for the other routes:

| Field | Content |
| --- | --- |
| `format` | Version of the contract on this page. A client refuses a number it does not know. |
| `userAgent` | The User-Agent the plugins' requests go out with |
| `prelude` | `prelude.js`, evaluated before the plugin |
| `plugins` | `id`, `name`, `version`, `matches`, `folders`, `domains`, `account` (the sign-in form), flags such as `hasCheck`, `hasCheckMany` or `multihoster`, and the `code` |

It contains no logins. `GET /api/accounts` says which accounts exist. A client
that wants to use one asks for the login itself and checks it with `checkAccount`. Proxy profiles are not
part of the export either: the client uses its own IP address.

Plugins from `/config/plugins` go out as they are. Do not write a key or password into the code of one,
everybody with an API token can read it there.

For each call the client starts a fresh JavaScript context, sets the functions below, evaluates `prelude`
and the plugin's `code`, and calls `__haul_invoke(method, args, env)`. All three are strings: the name
(`resolve`, `check`, `checkMany`, `crawl`, `checkAccount`), the arguments as a JSON array (for `checkMany` one argument, the list; it is optional, `check` answers for the same links), and
`{"pluginId": "…", "account": {"id": 1, "user": "…", "secret": "…"}, "freeFallback": true}` with `account` being `null` without one; `id`
is a number of the client's own that stays the same for the account. `freeFallback` is optional: `false` turns off
the guest fallback of an account that cannot download right now, like the setting *Disable free downloads* in Haul
(see `ctx.freeFallback` under [The context](#the-context)); left out it is `true`. It returns a promise of `{"ok": true, "value": …}` or `{"ok": false, "kind", "message", "wait"?, "scope"?}`
(see [Errors](#errors)).

Objects go in and out as JSON text. Functions marked with * return a promise. Those that can fail return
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

`__host_http` and the cookie functions share one cookie store per plugin and account, which is kept from call to
call. When a change here keeps older clients
from running the plugins, `format` counts up; a test reminds of it when `prelude.js` changes.

## Testing

Plugins are tested without a server, with the fake context from `@haul/plugin-sdk/testing`.
`fakeCtx(routes, account?)` answers each `'METHOD url'` with a fixed response or a handler function:

```ts
const ctx = fakeCtx({ 'GET https://example.com/f/abc': { body: page } });
expect(await plugin.resolve(link, ctx)).toMatchObject({ url: cdn });
```

See the tests next to every plugin, for example `plugins/ddownload/test`.

## Testing on real hosters

The tests above show that a plugin understands the pages it was written for, not that the hoster
still sends them. `haul probe` tries the plugins on the real hosters, the way a download runs:
for each case it crawls the link (folders), checks it, resolves it and downloads the file, and
compares names, sizes and checksums with what you know about the file.

Use test files of your own, a few MB of random data, uploaded to every hoster; a folder with two of
them for hosters with folders. The links stay private; what to expect of each file does not:

- **The links** are secrets, one per case: `PROBE_GOFILE_FOLDER` is the case `gofile-folder`
  (lower case, `_` as `-`). The value is the link, or the whole case as JSON when it needs more,
  e.g. `{"url": "…", "account": {"user": "…", "secret": "…"}}`.
- **The expectations** are in
  [`.github/hoster-probe.json`](https://github.com/firsttris/haul/blob/main/.github/hoster-probe.json),
  case name → fields below. The entry `*` holds what every case expects unless it says otherwise
  (`null` drops a field): with the same test file on every hoster, a new hoster needs only its
  secret. Without any expectations, the probe still sees whether the plugin gets to the file and
  whether what it reports fits the download.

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
| `name`, `size` | the file's name and size in bytes; every name and size the plugin reports must match (sizes read off a page within 5 %, they are rounded) |
| `md5`, `sha256` | checksum of the downloaded file |
| `files` | folder links: how many files `crawl` must find; `name` picks the file to download, else the first |
| `password` | of a protected file or folder |
| `account` | `{ "user", "secret" }` like in the UI; without one, a plugin that needs an account is only checked |
| `maxBytes` | download at most this much (default 64 MiB); a larger file is checked up to there |

Locally, with the links in a JSON file of their own (`{"PROBE_DDOWNLOAD": "https://…"}`, keep
it out of the repository), or with a cases file that has `url`s itself:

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
| `blocked` | the hoster turns away the probe's network (data centre IP, Cloudflare check); the plugin recognised it, the case cannot be tried from there |
| `unavailable` | the hoster was busy, limited or unreachable |
| `account` | the account was rejected or is out of traffic |
| `offline` | the hoster says the test file is gone: upload it again (or the plugin misreads the page) |
| `broken` | the plugin failed or returned something wrong |

The exit code is 1 if a case is `broken`, `offline` or `account`. `probe-out/` gets `report.json`,
`summary.md` and, for failed cases, the pages the hoster sent (as in
[Debugging a hoster](#debugging-a-hoster)) and the debug log. The console and the report name cases,
never links: URLs in messages are cut down to their host. Case names are public (summary, issue
titles); the log and the pages do contain links.

The [Hoster probe workflow](https://github.com/firsttris/haul/blob/main/.github/workflows/hoster-probe.yml)
runs only when started by hand (**Actions → Hoster probe → Run workflow**): hosters delete the test
files too often for a nightly run or a check on every pull request. It hands the probe the `PROBE_*`
secrets and no others; with `HAUL_PROBE_ZIP_PASSWORD` set it keeps the log and pages as an encrypted
`probe-pages` artifact. A run opens an issue (label `hoster-probe`) when a case breaks, comments when
what is wrong changes, and closes it when the case works again. The issue says since when the case
fails and when it last worked. A hoster that is only `unavailable` gets an issue after three runs in
a row.

## Debugging a hoster

Hosters change their pages. With `RUST_LOG=haul=debug`, Haul keeps the pages a plugin received and
saves them next to the download in the tmp folder when it fails:

- `<id>.plugin-<n>.html`: the last pages of a failed plugin call, each starting with
  `<!-- METHOD status URL -->`;
- `<id>.page.html`: the page a direct link returned instead of the file.

The log says which files were written. Compare them with what your browser gets (developer tools,
Network tab, *Copy as cURL*) and adapt the plugin; a plugin in `/config/plugins/` needs no new image.
