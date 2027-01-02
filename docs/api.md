---
description: >-
  How scripts and other programs add downloads to Haul and follow them over its JSON API: login token, the most used routes and the states of a download.
---

# API for programs

Scripts and other programs can add downloads to Haul and follow them. Everything is under `/api` on Haul's
address and speaks JSON. All routes are listed in [Development](development.md#api).

[Quasarr](https://github.com/rix1337/Quasarr) (9 or newer, with Haul 0.1.24 or newer) supports Haul
as a download manager and uses this API.

## Token

Create one under **Settings → Integration → API tokens**, one per program, so you can remove a single one.
It is shown once. Send it with every request:

```bash
curl http://server.local:8080/api/stats -H "Authorization: Bearer <TOKEN>"
```

Without a valid one the answer is `401`. A token may do what the web interface does, but gets `403` for
what would outlast it:

- changing the password, making or removing tokens, saving or restoring a backup;
- changing where downloads, messages and captchas are sent: proxies, external IP change checks, notifications,
  captcha solving service, Cloudflare solver, and in the desktop mode the download folder.

## Add links

```bash
curl http://server.local:8080/api/links -H "Authorization: Bearer <TOKEN>" \
  -H "Content-Type: application/json" \
  -d '{"links": "https://example.org/a.rar\nhttps://example.org/b.rar", "packageName": "Holiday",
       "start": true, "source": "myscript", "externalId": "42"}'
```

One call makes one package and answers with its id: `{"packageId": 7}`. Only `links` is needed:

| Field | |
|---|---|
| `links` | text with one link per line |
| `start` | `true` downloads at once; without it the package waits in the **link grabber** |
| `packageName`, `targetDir` | the name, and the folder inside the download folder; otherwise taken from the files |
| `password` | for protected files and for the archive. Separately: `downloadPassword`, and `passwords` with one archive password per line |
| `packageId` | add to this existing package, see below |
| `proxy` | the id of a [proxy profile](proxies.md#api); `0` is direct |
| `autoExtract`, `deleteArchives`, `removeArchiveDownloads`, `askArchivePassword` | `true` or `false` for this package alone, instead of the setting |
| `source`, `category`, `externalId` | see [Packages of a program](#packages-of-a-program) |

With `packageId`:

- `packageName`, `targetDir`, the package settings and `start` are ignored.
- `password` counts for the new links, not for the package's archives.
- Links the package already has are left out.
- Links of a file already there (same name and size, another hoster) become its mirrors: they load when the
  main link is limited or fails. Haul checks for this in the background, before new links load.
- New links stay in the link grabber if the package is there, and start if it has already started.

### Packages of a program

With these fields the user can look at a program's packages apart from those added by hand:

| Field | |
|---|---|
| `source` | the program's name in lower case, always the same: `quasarr`. Without it, or with Haul's own `manual`, `cnl`, `extension` or `clipboard`, the package counts as added by hand |
| `category` | optional, up to 64 characters: how the program sorts its packages, such as `movies` or `tv` |
| `externalId` | optional, up to 200 characters: the program's own id for the package |

They are set when the package is added and stay. **Downloads** offers a filter by program and category once
there is something to tell apart.

Haul does not act on them: a category changes neither folder nor settings, and an `externalId` may occur more
than once. When only some files of a package are started, they move to a new package with the same three
values, so `id` is what addresses one package. Versions before these fields ignore them.

## Follow a package

`GET /api/packages/7` answers with one package, wherever it is, and `404` once it is gone. The lists:

| Request | |
|---|---|
| `GET /api/packages` | everything under **Downloads** |
| `GET /api/packages?view=collector` | everything in the link grabber |
| `…?source=myscript` | of these only the packages of one program |
| `…?source=myscript&externalId=42` | of these only the ones with its own id |

Ask for your own packages: the full list can be large. A single package and these filters came with 0.2.2; an
older Haul answers `GET /api/packages/7` with `405` and ignores the filters.

Read `status` instead of working it out from the downloads:

| `status` | |
|---|---|
| `collected` | in the link grabber |
| `crawling` | a folder link is being expanded, in the link grabber or, if added with `start`, under **Downloads** |
| `queued`, `downloading`, `paused` | at least one file still has to load. A failed file does not count while others go on |
| `extracting` | all files are there, the extraction runs or is about to |
| `finished` | downloaded and, with automatic extraction on, extracted |
| `failed` | nothing runs any more: a file failed or was offline, or the extraction failed (`extract`, `extractError`) |

Other fields of a package:

- `extractWaiting` (after 0.2.8): `true` while an extraction of the package has not begun or waits for its turn.
  `status` does not tell: it is `extracting`, that of files still to load, or `finished` or `failed` when an
  archive is extracted again from **Done**.
- `folder`: the package folder on the server; `speed`: bytes per second.
- `eta`: seconds until all files are loaded, without failed and offline ones; `null` while nothing loads or a
  size is unknown.
- `downloads`: the single files, with their own `status`, `size`, `bytesDone` and `error`. An `error` can be a
  message for the UI, as [below](#errors).
- `newName` of a download (after 0.2.8): what the file will be called if the user renamed it, `null` otherwise.
  `name` is the hoster's until the file is finished, then the one on the disk.
- `mirrors` of a download: the same file on other hosters (`url`, `pluginId`, `online`, `id`), not listed as
  files of their own. The download's `url` and `pluginId` are the link that last resolved.

A finished package stays until the user or the program removes it, or Haul does because of **Remove finished
packages from the list after (days)** or **Remove the downloads from the list after successful extraction**.
So a package that is gone has not necessarily failed.

| Request | |
|---|---|
| `POST /api/packages/7/start` | from the link grabber to **Downloads** |
| `POST /api/packages/7/pause`, `…/resume` | `resume` also tries failed files again |
| `POST /api/packages/7/extract` | extract, or extract again |
| `DELETE /api/packages/7` | off the list; finished files stay on disk |

Send them without a body and without a `Content-Type`. They answer without a body, even when the id does not
exist: use `GET` to see whether a package is there.

`PATCH /api/downloads/12` with `{"name": "Holiday"}` renames a file that is not finished, `{"name": null}` gives it
the hoster's name again (after 0.2.8). The ending stays and is not part of `name`. The answer is `400` for a finished
file, an archive or a name taken in the folder, and `404` for an unknown id.

## Errors

An answer of `400` and above has a body such as

```json
{ "code": "server_links_noneValid", "message": "no valid links found", "error": "…" }
```

- `code` is for the program to act on: the key of the message, or `null` if there is none.
- `message` is the text in English, for a log or a user.
- `error` is for Haul's web interface, which shows it in the user's language. Do not parse it.

| Status | |
|---|---|
| `400` | a request Haul refuses, also an unknown `packageId` or `proxy` when adding links |
| `401` | a missing or removed token |
| `403` | something a token may not do |
| `404` | an unknown id or route |
| `415` | a JSON body without `Content-Type: application/json` |
| `422` | a field is missing or has the wrong type |

A request Haul cannot read has the code `server_api_invalidRequest` and the reason in `message`. The
Click'n'Load routes (`/api/cnl/…`) answer with the plain text web pages expect. `code` and `message` came with
0.2.2; before, there was only `error`.

## Live events

`GET /api/events` stays open and reports changes as
[Server-Sent Events](https://developer.mozilla.org/docs/Web/API/Server-sent_events):

```bash
curl -N http://server.local:8080/api/events -H "Authorization: Bearer <TOKEN>"
```

```text
data: {"type":"changed","topic":"downloads"}

data: {"type":"progress","items":[{"id":12,"bytesDone":1048576,"size":4194304,"speed":524288}],"totalSpeed":524288,"extract":[]}
```

- `changed`: read that topic again. Topics are `downloads` (packages too), `accounts`, `plugins`, `settings`,
  `files`, `captchas` and `scripts`. `downloads` can have `view`, `queue` or `collector` (the link grabber), if
  only that list changed.
- `progress`: about once a second while files load; `id` is the download's, not the package's. `extract` has
  the running extractions with `packageId` and `percent`.
- Ignore other types: there may be more later.

Lines starting with `:` only keep the connection open. It ends when Haul stops or the token is removed: connect
again and read the state once, as nothing is sent later. A program that looks every minute only needs
`GET /api/packages?source=…`.

To be told instead of asking, use a [script](scripts.md): Haul starts it when a package is finished.
