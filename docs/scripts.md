---
description: >-
  Start your own script when a download or a package ends: move files into a media library, rename them or send a message.
---

# Scripts

When a download or package ends, Haul can start a script of yours: move files into a media library,
rename them, tell a chat or media server. For phone messages you need no script, see
[Notifications](notifications.md).

## Setting it up

1. Put an executable file into the scripts folder: `/config/scripts` in the image; on a
   [server without Docker](installation.md#without-docker) and in the
   [desktop mode](installation.md#desktop-appimage) the folder `scripts` next to the database.
   **Settings → Integration → Scripts** shows the path.

    ```bash
    cp my-script.sh /config/scripts/
    chmod +x /config/scripts/my-script.sh
    ```

2. In **Settings → Integration → Scripts**, tick its events and switch it on (new scripts are off).

A file that is not executable is listed with a hint and cannot be switched on. Hidden files and folders
are ignored.

> [!WARNING]
> The web interface never creates or edits scripts and takes no command line, so its users cannot run
> commands on your host. Whoever can write to `/config` already owns the instance, as with
> [custom plugins](plugins.md).

### Languages

**Any language works** if the file starts with a shebang line (`#!/bin/sh`,
`#!/usr/bin/env python3`, …) and its interpreter is there.

- Without Docker and in desktop mode, a script sees the programs of the host.
- The Docker image has `sh`, `bash`, the usual Debian tools, `curl`, Perl, `7z`, `unrar`, `ffmpeg` and
  `deno` (JavaScript and TypeScript), but **no Python and no Node**.
- For more, build your own image (`FROM tristanteu/haul:latest`, then `apt-get install`).
- Mount the folders a script writes to, such as your media library, into the container.

## Events

| Event | When |
|---|---|
| `queue.started` | A download starts while nothing was loading, waiting or paused before |
| `package.started` | The first file of a package starts |
| `download.started` | Haul takes a file: resolving its link, then loading it. Again after a retry, a wait or a resume |
| `download.finished` | A file is complete, its checksum was checked (if the hoster published one) and it was moved into the package folder |
| `download.failed` | A download failed for good: the retries are used up, the file is offline or it needs you. A retry or a wait is no event |
| `captcha.waiting` | A captcha waits for you: the [solving service](captchas.md#a-solving-service) could not help, or none is set up. Not for passwords Haul asks for |
| `extract.started` | The extraction of a package starts, once per package also if its archives are extracted while the rest still loads |
| `extract.failed` | Extracting a package failed |
| `package.finished` | All files of a package are done, **after** the extraction if it runs. For most uses this is the one |
| `queue.finished` | Nothing is loading, waiting or paused, and no extraction runs. The one for "shut the machine down" or "scan the library once" |
| `hoster.limit` | A hoster limit was reached (e.g., daily download limit on a free account) |

**`package.finished`**

- With *Extract finished packages automatically* off, it comes when the last file is done.
- Not after a failed extraction (that is `extract.failed`), nor when you extract by hand later.
- A file added and finished later brings it again.
- It waits for an archive part still downloading in another package of the same folder.
- It also comes when the extraction takes the package off the list.

**Queue and other events**

- `package.started` is the first `download.started` of the package: once per package, again when a
  finished package gets more files.
- `queue.*` belong to no package. **Paused downloads keep the queue open**, so pausing everything does
  not shut your machine down; failed and finished ones do not.
- **Deleting the last open download** sends no `queue.finished`, unless an extraction runs or a file is
  just being completed.
- After a restart of Haul, `package.started` and `queue.started` can come again.
- `captcha.waiting` comes for every captcha, also after a rejected answer. It can belong to a link in
  the link grabber or to an account's login. Haul waits 10 minutes for the answer.

## What a script gets

Haul starts the file directly, without a shell, with the **done folder** as its working directory.

The event arrives as **JSON on stdin**:

```json
{
  "version": 1,
  "event": "download.finished",
  "time": "2026-12-19T18:20:31Z",
  "package": { "id": 12, "name": "Holidays 2026", "folder": "/downloads/done/Holidays 2026" },
  "file": {
    "id": 57,
    "name": "beach.mp4",
    "path": "/downloads/done/Holidays 2026/beach.mp4",
    "size": 734003200,
    "hoster": "rapidgator",
    "url": "https://rapidgator.net/file/abc123/beach.mp4.html"
  }
}
```

<<<<<<< HEAD
- `package` is there for every event but `queue.started` and `queue.finished`, which belong to none, and a
  `captcha.waiting` for an account's login.
- `file` is there for `download.*` events, and for `captcha.waiting` when it has a `package`; `hoster` is
  the id of the hoster plugin (`null` for a plain link). For `download.failed`, `path` is where the file would have gone.
- `error` is there for `download.failed`, `extract.failed` and `hoster.limit`: the reason, as the message key with its
  details (`server_download_afterAttempts {attempts: 5}`), the same text Haul writes to its log (for `hoster.limit`, `"Hoster limit reached: <hoster> (<reason>)"`).
- `captcha` is there for `captcha.waiting` only: `{ "kind": "turnstile", "host": "rapidgator.net", "hoster":
  "rapidgator", "expires": "2026-12-19T18:30:31Z" }`. `kind` is `recaptcha`, `hcaptcha`, `turnstile`, `image`
  or `grid`; `expires` is when Haul stops waiting.
- `test` is `true` when the run comes from the **Test** button (see below).
- `version` grows only when a field changes its meaning; new fields can be added without it, so ignore
  what you do not know.
=======
- `package`: every event except `queue.*` and a login's `captcha.waiting`.
- `file`: `download.*`, and `captcha.waiting` with a `package`. `hoster` is the plugin's id (`null` for
  a plain link). For `download.failed`, `path` is where the file would have gone.
- `error` (`download.failed`, `extract.failed`): message key and details, as in Haul's log
  (`server_download_afterAttempts {attempts: 5}`).
- `captcha` (`captcha.waiting` only): `{ "kind": "turnstile", "host": "rapidgator.net", "hoster":
  "rapidgator", "expires": "2026-12-19T18:30:31Z" }`. `kind` is `recaptcha`, `hcaptcha`, `turnstile`,
  `image` or `grid`; `expires` is when Haul stops waiting.
- `test`: `true` for a run from the **Test** button.
- `version` grows only when a field changes its meaning, so ignore fields you do not know.
>>>>>>> main

There are no passwords or account data in it.

For shell scripts that do not want to parse JSON, the same arrives as environment variables:

| Variable | Content |
|---|---|
| `HAUL_VERSION`, `HAUL_EVENT`, `HAUL_TIME` | version, event and time as in the JSON |
| `HAUL_PACKAGE_ID`, `HAUL_PACKAGE_NAME`, `HAUL_PACKAGE_FOLDER` | the package (not for `queue.*` and a login's captcha) |
| `HAUL_PATH` | the file for `download.*` and `captcha.waiting`, else the package folder (not where there is no package) |
| `HAUL_FILE_ID`, `HAUL_FILE_NAME`, `HAUL_FILE_SIZE`, `HAUL_HOSTER`, `HAUL_URL` | the file (`download.*` and `captcha.waiting`; for a captcha, `HAUL_HOSTER` is always there and is the plugin that asks) |
| `HAUL_CAPTCHA_KIND`, `HAUL_CAPTCHA_HOST`, `HAUL_CAPTCHA_EXPIRES` | the captcha (`captcha.waiting` only) |
| `HAUL_ERROR` | the reason (`download.failed`, `extract.failed`, `hoster.limit`) |

Of Haul's own environment, only `PATH`, `HOME`, `USER`, `LANG`, `LC_ALL`, `TZ` and `TMPDIR` are passed
on, so `APP_SECRET` and Haul's settings stay with Haul.

## How scripts run

- In the **background**: they never hold up the queue or change a download's state.
- In the **order of the events**: the scripts of one event (at most **two at a time**) finish before
  the next event's start. A slow script delays those behind it, at most for the time limit.
- **Time limit**: 5 minutes by default (**Settings → Integration → Scripts**, 1 second to 24 hours).
  Then the script **and everything it started** (its process group) is killed.
- **After a restart**, waiting `download.finished`, `download.failed`, `extract.failed` and
  `package.finished` still run. Running scripts are not started again, other events are dropped. If Haul
  is killed (`kill -9`, power cut) right when a download or extraction ends, that event can be lost.
- stdin is closed after the JSON; you need not read it. A background process holding the output open
  does not delay the run.
- Exit code, duration and the last 200 lines of stdout and stderr are recorded.

## The last runs and Test

**Settings → Integration → Scripts** shows each script's last ten runs: time, event, result (success,
exit code, time limit, could not be started), duration and output. A failed run is also in Haul's log.

**Test** runs the script once with a made-up event (the first it listens to, else `package.finished`),
also while it is off. Its JSON has `"test": true`; the package *Sample package* does not exist on disk.

## Example: move into a media library

`/config/scripts/to-library.sh`, for `package.finished`: series (`S01E02` in the name) and films go to
separate folders. Mount the library into the container (`- /mnt/media:/media`).

```sh
#!/bin/sh
# Moves a finished package into the media library.
set -eu

[ -d "$HAUL_PACKAGE_FOLDER" ] || exit 0

case "$HAUL_PACKAGE_NAME" in
  *[Ss][0-9][0-9]*[Ee][0-9][0-9]*) target=/media/series ;;
  *)                                target=/media/movies ;;
esac

mkdir -p "$target"
mv "$HAUL_PACKAGE_FOLDER" "$target/"
echo "moved $HAUL_PACKAGE_NAME to $target"
```

## Example: call a webhook

`/config/scripts/notify.sh`, for `package.finished` and `download.failed`:

```sh
#!/bin/sh
# Posts the event as it is to a webhook (n8n, Home Assistant, ...).
exec curl --silent --show-error --fail --max-time 30 \
  --header 'Content-Type: application/json' \
  --data-binary @- \
  "https://hooks.example.org/haul"
```

`--data-binary @-` sends the JSON from stdin unchanged. For a plain notification:

```sh
#!/bin/sh
curl --silent --fail --max-time 30 \
  --header "Title: Haul: $HAUL_PACKAGE_NAME" \
  --data "$HAUL_EVENT" \
  "https://ntfy.example.org/haul"
```

## Example: captchas on your phone

`/config/scripts/captcha.sh`, for `captcha.waiting`: a push through [ntfy](https://ntfy.sh) that opens
Haul when you tap it. Put in your topic and Haul's address as your phone reaches it.

```sh
#!/bin/sh
curl --silent --show-error --fail --max-time 30 \
  --header "Title: Haul: captcha for $HAUL_CAPTCHA_HOST" \
  --header "Click: http://server.local:8080" \
  --data "${HAUL_FILE_NAME:-Account login} ($HAUL_CAPTCHA_KIND)" \
  "https://ntfy.example.org/haul"
```

Image and picture captchas you answer in Haul's banner, on the phone too. reCaptcha, hCaptcha and
Turnstile need the [extension or userscript](captchas.md#in-your-browser) in that browser.

## Example: Python

`/config/scripts/log.py` with `#!/usr/bin/env python3` (the host or your own image):

```python
#!/usr/bin/env python3
import json, sys

event = json.load(sys.stdin)
file = event.get("file")
print(event["event"], event["package"]["name"], file["name"] if file else "")
```

The same in JavaScript, for the `deno` of the image:

```js
#!/usr/bin/env -S deno run --allow-env
const event = JSON.parse(await new Response(Deno.stdin.readable).text());
console.log(event.event, event.package.name, Deno.env.get("HAUL_PATH"));
```

## What it does not do

A script is told what happened; it does not decide. There are no vetoes, renaming before saving, hooks
Haul waits for, link grabber events or a built-in webhook target.
