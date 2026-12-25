# Docker / Podman

Published image: [`tristanteu/haul`](https://hub.docker.com/r/tristanteu/haul) (`linux/amd64`,
`linux/arm64`). See [Installation](../docs/installation.md) for usage and configuration.

| File | Purpose |
|---|---|
| `Dockerfile` | Multi-stage build: UI and plugins (Bun), server binary (Rust), Debian slim runtime with `7z`, `unrar`, ffmpeg, yt-dlp and Deno |
| `docker-compose.yml` | Compose setup with the published image, or `--build` to build from source |
| `haul.container` | Podman Quadlet unit |
| `haul.network` | Podman Quadlet network |
| `synology/compose.yml`, `truenas/compose.yml`, `unraid/haul.xml` | Templates for [NAS systems](../docs/nas.md) |
| `byparr.container` | Podman Quadlet unit for Byparr, the optional [Cloudflare solver](../docs/cloudflare.md) |

## Build from source

From the repository root:

```bash
docker build -f docker/Dockerfile -t haul .
```

## Podman Quadlet

```bash
mkdir -p ~/.config/containers/systemd ~/haul/config ~/haul/downloads/{tmp,done}
cp docker/haul.container docker/haul.network docker/byparr.container ~/.config/containers/systemd/
# adjust the Volume= lines
systemctl --user daemon-reload
systemctl --user start haul byparr
```

For a start at boot, install into `/etc/containers/systemd/` and use `systemctl` without `--user`, or
keep the user unit and run `loginctl enable-linger $USER`.

The unit sets `AutoUpdate=registry`, so `podman auto-update` pulls new releases.
Logs: `journalctl --user -u haul` or `podman logs haul`.
