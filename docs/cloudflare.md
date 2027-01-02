---
description: >-
  Get downloads from hosters behind Cloudflare's browser check: run Byparr or FlareSolverr next to Haul and enter its address.
---

# Cloudflare check

Some hosters show Cloudflare's browser check ("Just a moment…") instead of the page. A **Cloudflare
solver** passes it for Haul: [Byparr](https://github.com/ThePhaseless/Byparr) or
[FlareSolverr](https://github.com/FlareSolverr/FlareSolverr), a browser in its own container next to
Haul, as Sonarr, Radarr and Prowlarr use it.

## Which hosters need it

- **MegaUp**: always, on its download page (`download.megaup.net`).
- **BuzzHeavier**: always. With a solver the link check works; the download fails with FlareSolverr, Byparr is not
  tested ([Hosters](hosters.md#hoster-notes)).
- Others (XFileSharing sites such as Send or ddownload, Keep2Share, KrakenFiles) when Cloudflare turns
  its check on for them.

Without a solver such a download waits and names the Cloudflare check as the reason. Everything else works
as before. Some hosters forbid automated access in their terms: check them before you set one up.

## Setting it up

The [Docker Compose file](installation.md#docker-compose) and the
[Quadlet units](installation.md#podman-quadlet) already have Byparr. With an older setup, add:

```yaml
services:
  haul:
    environment:
      - HAUL_CF_SOLVER=http://byparr:8191
  byparr:
    image: ghcr.io/thephaseless/byparr:latest
    container_name: byparr
    restart: unless-stopped
```

FlareSolverr works too (`ghcr.io/flaresolverr/flaresolverr`, also port 8191). Against MegaUp
(2026-11-30) Byparr took 6 seconds, FlareSolverr 11.

You can also enter or change the address under **Settings → Network → Cloudflare check**; it takes
precedence over `HAUL_CF_SOLVER`. **Test** shows whether the solver answers. Only the web interface
can set it, not an API token, because the solver gets the hosters' cookies.

> [!WARNING]
> Do not publish the solver's port; only Haul needs it. It must reach the internet through the same
> connection as Haul, because Cloudflare binds its clearance to the IP address.

## What it does

When a hoster answers with the check, the solver loads the page and Haul goes on as if there had been
none. Later requests to that site, the download included, use the solver's cookies and browser identity
(User-Agent). A pass usually takes 5–20 seconds and holds for a while.

## What it does not do

It solves no captchas (RapidGator, the ddownload login): you or a solving service do, see
[Captchas](captchas.md).
