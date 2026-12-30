---
description: >-
  Install Haul with Docker Compose, Podman Quadlet, docker run or without Docker: volumes, environment variables, updates and reverse proxy.
---

# Installation

Haul ships as one container image: [`tristanteu/haul`](https://hub.docker.com/r/tristanteu/haul) for
`linux/amd64` and `linux/arm64`. It contains the server, the web UI, the built-in hoster plugins and the
extractors (`7z`, `unrar`). Without Docker, an install script sets up the same server as a systemd
service. On your own Linux PC, without a server, Haul also runs as an [AppImage](#desktop-appimage) in
its own window.

On a **Synology, Unraid or TrueNAS** there is a template to paste: [Haul on a NAS](nas.md).

- [Docker Compose](#docker-compose)
- [Podman Quadlet](#podman-quadlet)
- [docker run](#docker-run)
- [Without Docker](#without-docker)
- [Desktop (AppImage)](#desktop-appimage)
- [First start](#first-start)
- [Volumes](#volumes)
- [Environment variables](#environment-variables)
- [Updating](#updating)
- [Behind a reverse proxy](#behind-a-reverse-proxy)

## Docker Compose

```bash
mkdir haul && cd haul
curl -O https://raw.githubusercontent.com/firsttris/haul/main/docker/docker-compose.yml
# set your download folders in it, then
docker compose up -d
```

The file in [`docker/docker-compose.yml`](https://github.com/firsttris/haul/blob/main/docker/docker-compose.yml):

```yaml
services:
  haul:
    image: tristanteu/haul:latest
    container_name: haul
    restart: unless-stopped
    ports:
      - "8080:8080"
      - "127.0.0.1:9666:9666"   # Click'n'Load, only on the host's loopback
    volumes:
      - ./config:/config
      - ./downloads/tmp:/downloads/tmp
      - ./downloads/done:/downloads/done
    environment:
      - APP_SECRET=${APP_SECRET:-}   # empty: Haul makes its own
      - HAUL_CF_SOLVER=http://byparr:8191

  # Cloudflare solver, see Cloudflare check
  byparr:
    image: ghcr.io/thephaseless/byparr:latest
    container_name: byparr
    restart: unless-stopped
```

`byparr` passes Cloudflare's browser check for hosters behind it (MegaUp); it starts and restarts
with Haul. It needs a few hundred MB of memory; without it, delete the service and the
`HAUL_CF_SOLVER` line. See [Cloudflare check](cloudflare.md).

Point the two download volumes wherever your disks are, for example `/mnt/cache/downloads:/downloads/tmp`
and `/mnt/disk1/downloads:/downloads/done`.

### Without root in the container

By default Haul runs as root inside the container. It does not need that: with `user:`, it runs as your
own user, and new files belong to you. Get your numbers with `id -u` and `id -g`, then add to the `haul` service:

```yaml
    user: "1000:1000"
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
```

The folders behind the volumes must belong to that user, or Haul stops with `Permission denied`.
For an existing installation, stop Haul and hand them over once:

```bash
docker compose down
sudo chown -R 1000:1000 config downloads
docker compose up -d
```

If your downloads are elsewhere, use those paths. With `docker run`, the options are
`--user 1000:1000 --cap-drop ALL --security-opt no-new-privileges`.

## Podman Quadlet

For Podman with systemd, [`docker/`](https://github.com/firsttris/haul/tree/main/docker) has a Quadlet unit and network:

```bash
mkdir -p ~/.config/containers/systemd ~/haul/config ~/haul/downloads/{tmp,done}
cp docker/haul.container docker/haul.network docker/byparr.container ~/.config/containers/systemd/
# adjust the Volume= lines
systemctl --user daemon-reload
systemctl --user start haul byparr
```

`byparr.container` is the [Cloudflare solver](cloudflare.md); without it, leave out the file and the
`HAUL_CF_SOLVER` line in `haul.container`.

For a start at boot without a login, install the files into `/etc/containers/systemd/` and use
`systemctl` without `--user` (or run `loginctl enable-linger $USER` for the user unit).

Started with `systemctl --user`, Podman is rootless: root in the container is only your own user on
the host, and new files belong to you. Leave out `User=` in the unit then. From `/etc/containers/systemd/`
the container runs as the real root.

The unit sets `AutoUpdate=registry`, so `podman auto-update` pulls new releases.
Logs: `journalctl --user -u haul` or `podman logs haul`.

## docker run

```bash
docker run -d --name haul --restart unless-stopped --stop-timeout 30 \
  -p 8080:8080 -p 127.0.0.1:9666:9666 \
  -v ./config:/config \
  -v ./downloads/tmp:/downloads/tmp \
  -v ./downloads/done:/downloads/done \
  tristanteu/haul:latest
```

## Without Docker

On a Linux machine with systemd (x86_64 or arm64):

```bash
curl -fsSL https://raw.githubusercontent.com/firsttris/haul/main/scripts/install.sh | sudo sh
```

The script downloads the release binary, which has the web UI and the hoster plugins built in and
needs no libraries, checks its SHA-256 and sets up:

| Path | Content |
|---|---|
| `/usr/local/bin/haul` | the server |
| `/etc/haul/haul.env` | the [environment variables](#environment-variables), with a generated `APP_SECRET`; written on the first install only |
| `/etc/systemd/system/haul.service` | runs Haul as the system user `haul` and starts it at boot |
| `/var/lib/haul` | database and your own plugins (`plugins/`) |
| `/var/lib/haul/downloads/tmp`, `…/done` | downloads in progress and finished downloads |

It also installs 7-Zip and unrar with the package manager (apt, dnf, pacman, zypper or apk). unrar is
not in every distribution's default sources (Debian: `non-free`, Ubuntu: `multiverse`, Fedora: RPM
Fusion); without it 7-Zip extracts RAR too. If no extractor could be installed, the downloads page
says so, and archives are extracted after you install one and click **Extract again**.

It installs ffmpeg as well, for [videos](videos.md); yt-dlp itself Haul downloads to
`/var/lib/haul/bin` on its first start. For YouTube, yt-dlp also needs [Deno](https://deno.com) on the
`PATH`; this puts it at `/usr/local/bin/deno`:

```bash
curl -fsSL https://deno.land/install.sh | sudo DENO_INSTALL=/usr/local sh -s -- -y
```

Options for the first install, before `sh`: `HAUL_DOWNLOADS=/mnt/disk1/downloads` puts the
downloads there, `HAUL_PORT=8090` changes the port, `HAUL_NO_EXTRACTORS=1` leaves the packages alone, `HAUL_NO_FFMPEG=1` skips ffmpeg,
`HAUL_VERSION=1.2.3` picks a release. For example:

```bash
curl -fsSL https://raw.githubusercontent.com/firsttris/haul/main/scripts/install.sh | sudo HAUL_DOWNLOADS=/mnt/disk1/downloads sh
```

The script ends with an error and Haul's last messages if Haul does not answer after the start. An
update keeps the last version that worked as `/usr/local/bin/haul.old` and says how to go back to it if
the new one does not start.

Later changes go to `/etc/haul/haul.env`, then `sudo systemctl restart haul`. Folders outside
`/var/lib/haul` must be writable by the user `haul` (`sudo chown -R haul:haul /mnt/disk1/downloads`).
Click'n'Load listens on `127.0.0.1:9666` of that machine; a browser there reaches it directly.

Logs: `journalctl -u haul -f`. To remove Haul:

```bash
sudo systemctl disable --now haul
sudo rm -f /usr/local/bin/haul /usr/local/bin/haul.old /etc/systemd/system/haul.service
# with your settings, database and downloads:
sudo rm -r /etc/haul /var/lib/haul && sudo userdel haul
```

## Desktop (AppImage)

For your own Linux PC, the way you would use JDownloader: one file, a double-click, its own window.
The server ways above stay the main way to run Haul; the AppImage is the same program in a desktop
mode (`haul desktop`).

1. Download `haul-x86_64.AppImage` (or `haul-aarch64.AppImage`) from the
   [latest release](https://github.com/firsttris/haul/releases/latest).
2. Make it executable (file properties, or `chmod +x haul-x86_64.AppImage`) and start it.

Haul then opens in a window of its own: an installed Chrome, Chromium, Edge, Brave or Vivaldi (also
as Flatpak or Snap) in app mode, without address bar and tabs; without one, a tab in your default
browser. `HAUL_BROWSER=/path/to/chrome` picks the browser. There is nothing to set up:

| | Desktop | Server |
|---|---|---|
| Data (database, plugins, the key for stored passwords) | `~/.local/share/haul` (`$XDG_DATA_HOME/haul`) | `/config` |
| Finished downloads | `~/Downloads/Haul` (your download folder, `xdg-user-dir DOWNLOAD`); changed under **Settings → Downloads → Storage** | `/downloads/done` |
| Downloads in progress | `~/.local/share/haul/tmp` | `/downloads/tmp` |
| Address | `http://127.0.0.1:8080`, only on this computer; if the port is taken, the next free one | `0.0.0.0:8080` |
| Login | none: the window logs in by itself | created on the first visit, with the [setup code](#first-start) from the log |
| `APP_SECRET` | made on the first start, in `~/.local/share/haul/secret` | the same, in `/config/secret`, or your own |
| Extractors | 7-Zip and unrar inside the AppImage (unrar on x86_64 only, 7-Zip extracts RAR too) | in the image |
| Copied links | taken from the clipboard into the link grabber | none: a server has no clipboard |

- **Closing the window** leaves Haul running, and your downloads with it. Starting the AppImage again
  opens the window of the running Haul. To quit, use **Settings → General → Quit Haul**.
- **Download folder**: **Settings → Downloads → Storage** moves it for everything that finishes from
  then on; files already downloaded stay where they are. The choice is kept in
  `~/.local/share/haul/desktop.json`. `HAUL_DONE_DIR` still wins and locks the field.
- **Start at login**: **Settings → General**, off by default. It adds `~/.config/autostart/haul.desktop`,
  which starts Haul without a window.
- **Port**: `haul-x86_64.AppImage --port 9000` starts from another port; `--hidden` starts without
  a window.
- **No login, but closed to others**: Haul listens on 127.0.0.1 only. The window gets a token in its
  address (`#desktop=…`, never sent over the network) that only your user can read
  (`~/.local/share/haul/instance.json`); every route of the API still needs the session it opens.
  Another browser on this computer sees a note to open Haul from the app menu instead.
- **Copied links**: copy a hoster link anywhere, in the browser, a chat or a text file, and it
  lands in the link grabber, as with JDownloader. A short note at the bottom right says how many.
  Several links in one copy are all taken. Only links a [hoster plugin](hosters.md) handles are
  taken. Haul skips a link it already has (in the link grabber, the queue or among the finished
  downloads) and the same copy twice in a row. It also skips what was copied before Haul started.
  Any other text, a password for instance, is ignored, never stored and never logged. Copies that
  a password manager marks as secret are not even read. Links to video sites are not taken this way:
  telling them apart would mean sending every copied link to yt-dlp. Paste those in the link
  grabber. **Settings → General → Watch the clipboard for links** turns it off; on by default.
  Where it works:

  | Desktop | How |
  |---|---|
  | X11 (any desktop) | XFixes events: Haul is told about each copy, nothing polls |
  | Wayland with *data-control*: KDE Plasma, Sway, Hyprland, COSMIC, Wayfire, … | `ext-data-control` or `wlr-data-control` events |
  | GNOME on Wayland | through Xwayland, which GNOME hands every copy to |
  | Wayland without data-control and without Xwayland | not possible; the setting says so |

- **Click'n'Load** listens on `127.0.0.1:9666` as on a server; link sites and the
  [browser extension](browser-extension.md) reach it directly. With that and the clipboard, the
  extension is optional on the desktop. For *Send to Haul* in the extension, create the API token
  under **Settings** and enter `http://127.0.0.1:8080` as Haul's address.
- **Updates**: AppImageUpdate and launchers such as Gear Lever update it from the GitHub release
  (zsync); or download the new file and replace the old one.
- The `HAUL_*` [environment variables](#environment-variables) still apply, e.g.
  `HAUL_DONE_DIR=/mnt/data/downloads`. Videos need ffmpeg on your system, as on the
  [install without Docker](#without-docker).

To remove it: delete the AppImage, `~/.local/share/haul` and, if you turned on the start at login,
`~/.config/autostart/haul.desktop`.

## First start

Open `http://<server>:8080`. On the first visit Haul asks you to create the login, with a **setup code**
from its log, so that nobody else who reaches the port can do it before you:

| Installation | Command |
|---|---|
| Docker Compose | `docker compose logs haul` |
| docker run | `docker logs haul` |
| Podman | `podman logs haul` |
| Without Docker | `sudo journalctl -u haul`; the install script shows the code as well |
| Synology, Unraid, TrueNAS, Portainer | in the web interface, see [Haul on a NAS](nas.md#the-setup-code) |

It stands out in a frame:

```text
============================================================

   Haul setup code:   K7QM-2XRD-94TB
   Einrichtungscode:  K7QM-2XRD-94TB
```

Every start without a login makes a new code, so take the last one; once the login exists there is none.
`RUST_LOG=error` hides it.

To create the login without the UI and the code, set `HAUL_USER` and `HAUL_PASSWORD` for the first start.

After 5 failed sign-ins (or wrong setup codes) within 10 minutes the login is locked for a minute, for everyone. Browsers that
are signed in stay so. Changing the password signs every browser out.

Then:

1. **Accounts & Plugins**: add your hoster accounts, see [Hosters](hosters.md).
2. **Settings → Captchas**: install the userscript if you use hosters with reCaptcha, hCaptcha or
   Turnstile, see [Captchas](captchas.md).
3. **Settings → Integration → Click'n'Load from the desktop**: create an API token if you want to send [Click'n'Load](click-n-load.md) links from your desktop.

## Volumes

| Path | Content |
|---|---|
| `/config` | SQLite database `haul.db`, the key `secret` (without `APP_SECRET`), your own plugins in `plugins/` and your [scripts](scripts.md) in `scripts/` |
| `/downloads/tmp` | Downloads in progress (`<id>.part`). Fast disk or cache drive recommended. |
| `/downloads/done` | Finished files, one folder per package. Archives are extracted here. |

`tmp` and `done` may be on different disks; Haul moves finished files across.

## Environment variables

| Variable | Default | Purpose |
|---|---|---|
| `APP_SECRET` | made on the first start, in `/config/secret` | Key that encrypts stored account passwords. Do not change or lose it: without it they cannot be read, so back up `/config` as a whole. Set your own (`openssl rand -hex 32`) to keep the key apart from the database, best before the first start; the variable wins over the file. An installation that was made with `APP_SECRET` does not start without it. A new one refuses the old placeholder `change-me`; one that already uses it starts with a warning: set a random value, then enter the passwords of accounts, proxies and captcha services again |
| `HAUL_USER`, `HAUL_PASSWORD` | – | Create the web login on the first start |
| `HAUL_CONFIG_DIR` | `/config` | Database and own plugins |
| `HAUL_TMP_DIR` | `/downloads/tmp` | Downloads in progress |
| `HAUL_DONE_DIR` | `/downloads/done` | Finished downloads |
| `HAUL_LISTEN` | `0.0.0.0:8080` | Web UI and API; in the [desktop mode](#desktop-appimage) only its port counts, Haul stays on 127.0.0.1 |
| `HAUL_CNL_LISTEN` | `0.0.0.0:9666` in the image, else `127.0.0.1:9666` | Click'n'Load; `off` turns it off. Publish it only on `127.0.0.1`. |
| `HAUL_COOKIE_SECURE` | `false` | Marks the session cookie `Secure` when Haul itself runs HTTP behind a TLS reverse proxy that does not set `X-Forwarded-Proto: https` |
| `HAUL_AUTH_PROXY_HEADER` | – | [Single sign-on at the reverse proxy](#single-sign-on-at-the-proxy): the header with the user it logged in, e.g. `X-Auth-User` |
| `HAUL_AUTH_TRUSTED_PROXIES` | – (required with the header) | The proxy's addresses or networks, separated by commas, e.g. `172.18.0.10`; the header only counts from there. Everyone there can log in, see the link above |
| `HAUL_BUILTIN_PLUGINS` | `/app/plugins` in the image, else unset | Folder with the plugins that come with Haul; unset means the ones built into the binary |
| `HAUL_USER_AGENT` | a desktop browser for hosters, `Haul/<version>` for links without a plugin | User-Agent sent with every request to either |
| `HAUL_CF_SOLVER` | – | [Cloudflare solver](cloudflare.md) (Byparr or FlareSolverr), e.g. `http://byparr:8191`; the address under **Settings** takes precedence |
| `HAUL_CAPTCHA_SOLVER` | – | [Captcha solving service](captchas.md#a-solving-service): `2captcha`, `capsolver`, `anticaptcha` or `custom`; a service chosen under **Settings** takes precedence |
| `HAUL_CAPTCHA_SOLVER_KEY` | – | Its API key |
| `HAUL_CAPTCHA_SOLVER_URL` | the service's own | Its address, needed for `custom`, e.g. `http://solver:8000` |
| `HAUL_7Z`, `HAUL_UNRAR` | next to Haul's program (the AppImage), else found on `PATH` | Extractors: `7zz`, `7z` or `7za`, and `unrar` |
| `HAUL_YTDLP` | – | A fixed yt-dlp for [videos](videos.md), used as it is and never updated; unset: Haul's own copy in `<config>/bin` |
| `HAUL_YTDLP_BUNDLED` | `/app/bin/yt-dlp` in the image, else unset | yt-dlp copied to `<config>/bin` on the first start |
| `HAUL_YTDLP_RELEASE` | yt-dlp's latest GitHub release | Where yt-dlp is downloaded from when there is none; `off`: never |
| `HAUL_FFMPEG` | found on `PATH` | ffmpeg for videos |
| `HAUL_BROWSER` | an installed Chromium browser | [Desktop](#desktop-appimage): the browser that shows the window in app mode |
| `RUST_LOG` | `info,sqlx=warn` | Log level. `haul=debug` also saves the hoster pages of failed downloads, see [Debugging a hoster](plugins.md#debugging-a-hoster). |

## Settings in the UI

Everything else is under **Settings** in the web UI and stored in the database.

| Setting | Default | Range |
|---|---|---|
| Parallel downloads | 3 | 1–20; one that waits for a captcha does not count |
| Connections per file | 4 | 1–16, hosters may allow fewer |
| Bandwidth limit (KiB/s) | 0, no limit | over all downloads |
| Slow limit (KiB/s) | 1024 | from 1; for the switch in **Downloads** and the times below, never more than the bandwidth limit |
| Download slowly every day at these times | off, 08:00 to 22:00 | in the time zone of the browser that set them |
| Retries | 5 | 0–50 |
| Remove finished packages from the list after (days) | 0, never | counted from the last download or extraction, looked at once an hour; only packages with every file there and no extraction waiting, running or failed. The files and the statistics stay |
| Extract finished packages automatically | on | |
| Extract each archive as soon as its parts are there | off | instead of all at the end of the package |
| Delete archives after successful extraction | off | |
| Remove the downloads from the list after successful extraction | off | |
| Ask for the archive password when none fits | on | |
| Verify the checksum after the download | on | |

The same page holds the [archive password list](extraction.md), the [captcha userscript](captchas.md),
the [Cloudflare solver](cloudflare.md), the [proxies](proxies.md) for packages, the [notifications](notifications.md) on your phone, the [scripts](scripts.md) that run after a download, the API token for [Click'n'Load](click-n-load.md), the folders
and extractors Haul found, and:

- **Language**: German, English or Simplified Chinese for this browser, including messages from the server and the
  hosters. It is also switchable at the bottom of the sidebar.
- **Login**: change your password, or log out. In the [desktop mode](#desktop-appimage) the
  section **Desktop** takes its place: start at login, watch the clipboard for links, and quit Haul.

## Backup

**Settings → General → Backup** downloads the settings, accounts, proxies, archive passwords, the
captcha service and the notifications as one encrypted file. It asks for your Haul password, and the
file opens later only with that same password, also after you changed it in Haul. Behind single
sign-on and in the desktop mode you choose a password for the file.

**Restore a backup** on the same page puts it back, also on another server with another
`APP_SECRET`. Settings, the captcha service and the notifications are replaced; accounts, proxies and
archive passwords are added or updated, never deleted.

Not in the file: the downloads and their list, Haul's login and API tokens, and your own plugins and scripts.
To keep those too, back up `/config` as a whole. An API token cannot fetch or restore a backup.

## Health check

`GET /api/health` answers `{"status":"ok"}` without a login. The image uses it as its Docker
`HEALTHCHECK`, on the port of `HAUL_LISTEN`, and you can point an uptime monitor at it.

## Updating

```bash
docker compose pull && docker compose up -d
```

With Podman: `podman auto-update`, or `systemctl --user restart haul` after `podman pull`.
Without Docker: run the [install script](#without-docker) again; it keeps `/etc/haul/haul.env`.
Downloads in progress resume after the restart.

Haul looks at the project's releases on GitHub once a day and shows a newer version in the sidebar,
with a link to what is new. It installs nothing by itself and sends nothing but the request with its
own version in the `User-Agent`. **Settings → General** switches it off.

### Going back to an older version

An older version cannot open a database that a newer one has changed. So before an update changes it, Haul
copies it next to the original as `haul.db.before-<new version>` and keeps the last of these copies; the
log names it. With too little space for that it updates without a copy and says so in the log. Not every version changes the database: without a new copy the older version just starts.

1. Stop Haul.
2. In the config folder, delete `haul.db`, `haul.db-wal` and `haul.db-shm`, and rename the copy to `haul.db`.
3. Start the older version, for example with the tag `1.2.3` instead of `latest`.

What you added or changed since the update is missing then; the downloaded files are untouched.

Tags: `latest` is the latest release, `1.2.3` and `1.2` pin a version.

## Behind a reverse proxy

Haul is a single HTTP service on port 8080. The live progress uses Server-Sent Events on
`/api/events`, so the proxy must not buffer that path. With nginx:

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;   # marks the session cookie Secure
    proxy_buffering off;          # live progress (SSE)
    proxy_read_timeout 1h;
}
```

Caddy and Traefik need no extra settings for SSE.

### Single sign-on at the proxy

If the proxy already logs you in (Authelia, Authentik, oauth2-proxy, Traefik with an OIDC middleware, …),
Haul can take over that login instead of asking for its own. The proxy names the user in a header;
tell Haul which one, and where the proxy is:

```yaml
    environment:
      - HAUL_AUTH_PROXY_HEADER=X-Auth-User
      - HAUL_AUTH_TRUSTED_PROXIES=172.18.0.10   # the proxy's own address
```

Everyone the proxy lets through uses the same Haul, with all rights: restrict there who may. No login
in Haul is needed then; the setup code in the log only matters to someone who opens Haul without the
proxy. Logging out and the password are the proxy's business, so the UI shows neither.

- **`HAUL_AUTH_TRUSTED_PROXIES`** is the address Haul sees the proxy connect from, usually in the network
  both containers share. Give the proxy a fixed one there (`ipv4_address` in Compose, `IP=` in a
  Quadlet) and enter only that. Without it Haul does not start.
- **Not the whole network, and no published port:** everything at a trusted address can log in by setting
  the header. A container network such as `172.18.0.0/16` also holds its gateway (`172.18.0.1`), and
  connections to a published port can arrive from there. If you trust a network all the same,
  remove `8080:8080` from `ports:`, so that only the proxy reaches Haul.
- **The proxy must set the header itself** and drop one the browser sends, on every route to Haul, also on
  those without single sign-on. Haul refuses a request that carries the header twice.
- **The browser extension, `haul-cnl` and other programs** cannot log in at the proxy. Let `/api/` through
  without single sign-on for requests with an `Authorization: Bearer` header; Haul checks their API
  token. Captchas solved in the browser are sent to `/api/captcha/solve` without a token (each has a
  one-time secret), so let that path through too. The header must be dropped on both.
- Requests that change something are only accepted from Haul's own pages: another website must not use
  your login at the proxy. For this Haul needs the original `Host` or `X-Forwarded-Host` if it is
  opened over plain HTTP.
- Haul's own login keeps working next to it, for example on port 8080 if you publish it.

If Haul still asks for a login, the header does not arrive, or it comes from another address than you set.
