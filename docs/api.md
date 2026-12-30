# API for programs

Scripts and other programs can add downloads to Haul and follow them. Everything is under `/api` on
Haul's address and speaks JSON. This page explains what most programs need; the table of all routes is
in [Development](development.md#api).

[Quasarr](https://github.com/rix1337/Quasarr) officially supports Haul as a download manager from version 9
on, with Haul 0.1.24 or newer. It uses this API to pass on what Radarr, Sonarr, Lidarr and Magazarr request.

## Token

Create one under **Settings → Integration → API tokens**, one per program, so that you can take a single
one back. It is shown once. Send it with every request:

```bash
curl http://server.local:8080/api/stats -H "Authorization: Bearer <TOKEN>"
```

Without a valid one the answer is `401`. A token may do what the web interface does, except for what would
outlast it: it cannot change the password, make or remove tokens, save or restore a backup, or change where
downloads, messages and captchas are sent (proxies, notifications, captcha solving service, Cloudflare
solver, and the download folder in the desktop mode). That answers `403`.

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
| `packageId` | add the links to this existing package instead of making a new one. Links of a file already there (same name and size, another hoster) become its mirrors and load when the main link is limited or fails. Haul checks them in the background |
| `start` | `true` downloads at once; without it the package waits in the **link grabber** |
| `packageName`, `targetDir` | the name, and the folder inside the download folder; otherwise Haul takes them from the files |
| `password` | for protected files and for the archive. Apart from each other: `downloadPassword`, and `passwords` with one archive password per line |
| `proxy` | the id of a [proxy profile](proxies.md#api); `0` is direct |
| `autoExtract`, `deleteArchives`, `removeArchiveDownloads`, `askArchivePassword` | `true` or `false` for this package alone, instead of the setting |
| `source`, `category`, `externalId` | see below |

With `packageId`, `packageName`, `targetDir`, `password` and the package settings are left alone. New
links follow the package: they stay in the link grabber when it is there, and start when it has already
started. Such new links wait for the check that groups mirrors before they load, so a mirror cannot
load next to its main link. `start` is ignored with `packageId`. Links the package already has are left out.

### Packages of a program

A program that adds packages on its own says so, and the user can then look at them apart from the
links added by hand:

| Field | |
|---|---|
| `source` | the program's name in lower case, always the same: `quasarr`. Without it the package counts as added by hand, as do Haul's own `manual`, `cnl`, `extension` and `clipboard` |
| `category` | optional, up to 64 characters: how the program sorts its packages, such as `movies` or `tv` |
| `externalId` | optional, up to 200 characters: the program's own id for the package |

They are set when the package is added and stay. **Downloads** offers a filter by program and category as
soon as there is something to tell apart.

Haul does not act on them: a category changes neither the folder nor the settings, and an `externalId` may
occur more than once. When only some files of a package are started, they move to a new package with the
same three values, so `id` stays the way to address one package. Versions before these fields ignore them
when a package is added and leave them out of the list.

## Follow a package

`GET /api/packages/7` answers with one package, wherever it is, and `404` once it is gone. The lists:

| Request | |
|---|---|
| `GET /api/packages` | everything under **Downloads** |
| `GET /api/packages?view=collector` | everything in the link grabber |
| `…?source=myscript` | of these only the packages of one program |
| `…?source=myscript&externalId=42` | of these only the ones with its own id |

Ask for your own packages instead of all of them: the full list can be large. A single package and these
filters came with 0.2.2; an older one answers `GET /api/packages/7` with `405` and ignores
the filters.

Read `status` instead of working it out from the downloads:

| `status` | |
|---|---|
| `collected`, `crawling` | in the link grabber; a folder link is being expanded |
| `queued`, `downloading`, `paused` | at least one file still has to load. A failed file does not count while others go on |
| `extracting` | all files are there, the extraction runs, waits for its turn or is about to |
| `finished` | downloaded and, with automatic extraction on, extracted |
| `failed` | nothing runs any more: a file failed or was offline, or the extraction failed (`extract`, `extractError`) |

`extractWaiting` is `true` while an extraction of the package has not begun or only waits for its turn,
because others are extracted first. `status` is `extracting` then too, or `downloading` if an archive is extracted before the
other files are there. Versions after 0.2.8 have it.

`folder` is the package folder on the server, `speed` is in bytes per second. `eta` is the seconds until
all files are loaded, without failed and offline ones; it is `null` while nothing loads or a size is
unknown. `downloads` has the single files, with their own `status`, `size`, `bytesDone` and `error`. An
`error` can be a message for the UI, as [below](#errors). `mirrors` of a download are the other links
of the same file on other hosters (`url`, `pluginId`, `online`, `id`); they are not in `downloads` as
files of their own. `url` and `pluginId` of the download are the link that last resolved, so after a
mirror took over they name that hoster.

A finished package stays until somebody removes it: the user, the program, or Haul itself if the settings
say **Remove finished packages from the list after (days)** or **Remove the downloads from the list after
successful extraction**. A package that is gone is therefore not one that failed.

| Request | |
|---|---|
| `POST /api/packages/7/start` | from the link grabber to **Downloads** |
| `POST /api/packages/7/pause`, `…/resume` | `resume` also tries failed files again |
| `POST /api/packages/7/extract` | extract, or extract again |
| `DELETE /api/packages/7` | off the list; finished files stay on disk |

Send them without a body and without a `Content-Type`. They answer without a body too, and also when the id
does not exist: whether a package is there tells `GET`.

## Errors

An answer of `400` and above has a body such as

```json
{ "code": "server_links_noneValid", "message": "no valid links found", "error": "…" }
```

- `code` is for the program to act on: the key of the message, or `null` if there is none.
- `message` is the text in English, for a log or a user.
- `error` is for Haul's own web interface, which shows it in the user's language. Do not parse it.

`400` is a request Haul refuses, `401` a missing or removed token, `403` something a token may not do, `404`
an unknown id or route. A request Haul cannot read has the code `server_api_invalidRequest` and the reason
in `message`. The Click'n'Load routes (`/api/cnl/…`) answer with the plain text web pages expect.

`code` and `message` came with 0.2.2; before, there was only `error`.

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

- `changed`: something is different, read it again. Topics are `downloads` (packages too), `accounts`,
  `plugins`, `settings`, `files`, `captchas` and `scripts`.
  `downloads` can have `view`: `queue` or `collector` (the link grabber), if surely only that list changed.
- `progress`: about once a second while files load; `id` is the one of the download, not of the package.
  `extract` has the running extractions with `packageId` and `percent`.
- Ignore other types: there may be more later.

Lines that start with `:` only keep the connection open. It ends when Haul stops or the token is removed.
Connect again then, and read the state once: nothing that happened in between is sent later. For a program
that looks every minute, `GET /api/packages?source=…` is enough.

To be told instead of asking, use a [script](scripts.md): Haul starts it when a package is finished.
