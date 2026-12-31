# Scripts

After a download or a package ends, Haul can start a script of yours: move the files into a media
library, rename them, tell a chat or a media server. A script is an executable file in a folder; the
web interface only switches it on and chooses its events. For messages to your phone you need no
script: see [Notifications](notifications.md).

- [Setting it up](#setting-it-up)
- [Events](#events)
- [What a script gets](#what-a-script-gets)
- [How scripts run](#how-scripts-run)
- [The last runs and Test](#the-last-runs-and-test)
- [Example: move into a media library](#example-move-into-a-media-library)
- [Example: call a webhook](#example-call-a-webhook)
- [Example: Python](#example-python)
- [What it does not do](#what-it-does-not-do)

## Setting it up

1. Put an executable file into the scripts folder: `/config/scripts` in the image, and the folder
   `scripts` next to the database on a [server without Docker](installation.md#without-docker) or in the
   [desktop mode](installation.md#desktop-appimage) (the path is shown under **Settings → Integration → Scripts**).
   It can be a shell script, Python, or anything else that is in the container or on the host:

    ```bash
    cp my-script.sh /config/scripts/
    chmod +x /config/scripts/my-script.sh
    ```

2. **Settings → Integration → Scripts**: the file is listed. Tick the events it should listen to and switch it on.
   A new script is off and listens to nothing.

The settings never create or edit a script and never take a command line: whoever reaches the web
interface can not run commands on your host through it. Writing to `/config` already means owning the
instance, and that is where the trust ends, like for [custom plugins](plugins.md).

A file without the execute bit is listed with a hint and can not be switched on. Hidden files and
folders are not scripts.

Haul starts the file itself, so **any language works** as long as the file begins with a shebang line
(`#!/bin/sh`, `#!/usr/bin/env python3`, `#!/usr/bin/env node`, ...) and its interpreter is there. Shell,
Shell, Python, Node and Perl are tried in Haul's tests; the same event arrives in all of them.

What is there depends on where Haul runs. On a server without Docker and in the desktop mode a script sees
the programs of the host. In the Docker image there are `sh` and `bash`, the usual Debian tools (`mv`,
`cp`, `find`, ...), `curl`, Perl, `7z`, `unrar`, `ffmpeg` and `deno` (it runs JavaScript and TypeScript, for
instance `#!/usr/bin/env -S deno run --allow-read --allow-env`), but **no Python and no Node**. For more,
build your own image on top of Haul's (`FROM tristanteu/haul:latest`, then `apt-get install`), and mount the
folders a script writes to, such as your media library, into the container.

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
| `queue.finished` | Nothing is loading, waiting for its turn or paused any more, and no extraction runs. The one for "shut the machine down" or "scan the library once" |
| `hoster.limit` | A hoster limit was reached (e.g., daily download limit on a free account) |

Details:

- `package.finished`: with *Extract finished packages automatically* off it comes as soon as the last file is
  done. It does not come when the extraction failed (that is `extract.failed`), and extracting again by hand
  later does not send it either. It comes once for the files that finished: a file added to the package and
  finished later brings it again. A package whose archive waits for a part that is still downloading in
  another package of the same folder does not send it before that is extracted.
  It also comes when the extraction takes the downloads, and with them the package, off the list.
- `package.started` comes once per package while Haul runs (and again after a restart, or when the package
  was finished and gets more files). It is the first `download.started` of the package.
- `captcha.waiting` comes for every captcha, so again when the hoster rejects an answer and asks anew. Haul
  waits 10 minutes for the answer. The captcha can also belong to a link in the link grabber, or to the login of
  an account.
- `queue.started` and `queue.finished` belong to no package. **Paused downloads keep the queue open**:
  pausing everything is not the end, so a script that shuts the machine down does not run because of it.
  Failed and finished downloads do not. **Deleting the last open download** is not the end either: no
  `queue.finished` comes, unless an extraction still runs or a file is just being completed. A new start after an end is a new `queue.started`.
- Haul keeps what it needs for `package.started` and the queue in memory, not in the database.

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

There are no passwords and no account data in it.

For shell scripts that do not want to parse JSON, the same arrives as environment variables:

| Variable | Content |
|---|---|
| `HAUL_VERSION`, `HAUL_EVENT`, `HAUL_TIME` | version, event and time as in the JSON |
| `HAUL_PACKAGE_ID`, `HAUL_PACKAGE_NAME`, `HAUL_PACKAGE_FOLDER` | the package (not for `queue.*` and a login's captcha) |
| `HAUL_PATH` | the file for `download.*` and `captcha.waiting`, else the package folder (not where there is no package) |
| `HAUL_FILE_ID`, `HAUL_FILE_NAME`, `HAUL_FILE_SIZE`, `HAUL_HOSTER`, `HAUL_URL` | the file (`download.*` and `captcha.waiting`; for a captcha, `HAUL_HOSTER` is always there and is the plugin that asks) |
| `HAUL_CAPTCHA_KIND`, `HAUL_CAPTCHA_HOST`, `HAUL_CAPTCHA_EXPIRES` | the captcha (`captcha.waiting` only) |
| `HAUL_ERROR` | the reason (`download.failed`, `extract.failed`, `hoster.limit`) |

The rest of the environment is Haul's own, **cleaned**: only `PATH`, `HOME`, `USER`, `LANG`, `LC_ALL`, `TZ`
and `TMPDIR` are passed on, so `APP_SECRET` and the other settings of Haul stay with Haul.

## How scripts run

- In the **background**: a script never holds up the queue, and a failing one never changes the state of a
  download.
- In the **order the events happened**: `queue.started`, then `package.started`, then `download.started`,
  and at the end `download.finished`, `package.finished`, `queue.finished`. The scripts of one event
  (at most **two at a time**) are done before the next event's scripts start, so a script sees the events
  of a package one after the other, never overlapping. The consequence: a slow script holds up the
  scripts of the events behind it, for at most the time limit.
- **Across a restart**: `download.finished`, `download.failed`, `extract.failed` and `package.finished` that
  still wait when Haul stops run after the next start. A script that was already running is not started
  again. The other events are not kept: they describe a moment that has passed, and a script that turns
  the machine off on `queue.finished` would do so right after the start.
  If Haul is killed (`kill -9`, a power cut, a container that gets no time to stop) in the moment between
  the end of a download or extraction and the note of its event, that event does not come.
- With a **time limit**, 5 minutes by default (**Settings → Integration → Scripts**, 1 second to 24 hours). When it is
  over, the script **and everything it started** (its whole process group) is killed.
- stdin is closed after the JSON; a script that never reads it is fine. Output after the end of the
  script is not waited for: a background process that keeps the pipes open does not hold the run up (it
  keeps running, unless it was killed by the time limit).
- The exit code, the time it took and the last 200 lines of stdout and stderr are recorded.

## The last runs and Test

**Settings → Integration → Scripts** shows for each script its last ten runs: when, for which event, how it ended
(success, exit code, stopped at the time limit, could not be started), how long it took and what it
printed. A run that failed is also in Haul's log, and nothing else happens.

**Test** runs the script once with a made-up event (the first one it listens to, or
`package.finished`), also while it is off, so you can try it before you switch it on. Its JSON has
`"test": true`, the package is called *Sample package* and nothing of it exists on disk. The run is
marked as a test in the list.

## Example: move into a media library

`/config/scripts/to-library.sh`, switched on for `package.finished`: packages named like a film land in
the film folder, the rest in the others folder. Mount the library into the container (`- /mnt/media:/media`).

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

`/config/scripts/notify.sh`, switched on for `package.finished` and `download.failed`. `curl` is in the
Docker image and on most hosts.

```sh
#!/bin/sh
# Posts the event as it is to a webhook (n8n, Home Assistant, ...).
exec curl --silent --show-error --fail --max-time 30 \
  --header 'Content-Type: application/json' \
  --data-binary @- \
  "https://hooks.example.org/haul"
```

`--data-binary @-` sends the JSON from stdin untouched. For a plain notification:

```sh
#!/bin/sh
curl --silent --fail --max-time 30 \
  --header "Title: Haul: $HAUL_PACKAGE_NAME" \
  --data "$HAUL_EVENT" \
  "https://ntfy.example.org/haul"
```

## Example: captchas on your phone

`/config/scripts/captcha.sh`, switched on for `captcha.waiting`: a push message through
[ntfy](https://ntfy.sh) that opens Haul when you tap it. Put in your own topic and Haul's address as your phone
reaches it.

```sh
#!/bin/sh
curl --silent --show-error --fail --max-time 30 \
  --header "Title: Haul: captcha for $HAUL_CAPTCHA_HOST" \
  --header "Click: http://server.local:8080" \
  --data "${HAUL_FILE_NAME:-Account login} ($HAUL_CAPTCHA_KIND)" \
  "https://ntfy.example.org/haul"
```

You answer image and picture captchas right in Haul's banner, on the phone as well. reCaptcha, hCaptcha and
Turnstile need the extension or the userscript in that browser, see
[Captchas](captchas.md#in-your-browser).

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

Scripts that change what Haul does (veto a download, rename before saving, hooks Haul waits for), events
for link grabbing, and a built-in webhook target are not part of it. A script is told what
happened; it does not decide.
