---
description: >-
  Get downloads from hosters behind Cloudflare's browser check: run Byparr or FlareSolverr next to Haul and enter its address.
---

# Cloudflare check

Some hosters sit behind Cloudflare's browser check: instead of the page comes "Just a moment…",
and a browser passes after a few seconds on its own. Haul's plain HTTP requests do not. A
**Cloudflare solver** passes it for Haul: [Byparr](https://github.com/ThePhaseless/Byparr) or
[FlareSolverr](https://github.com/FlareSolverr/FlareSolverr), a browser in a container of its own
next to Haul. Sonarr, Radarr and Prowlarr use them the same way.

- [Which hosters need it](#which-hosters-need-it)
- [Setting it up](#setting-it-up)
- [What it does](#what-it-does)
- [What it does not do](#what-it-does-not-do)

## Which hosters need it

- **MegaUp**: its download page (`download.megaup.net`) is always behind the check.
- **BuzzHeavier**: every page is behind the check. The link check works with a solver; the
  download fails with FlareSolverr, Byparr is not tested ([Hosters](hosters.md#hoster-notes)).
- Sites of the XFileSharing family (Send, ddownload, …) when Cloudflare turns its check on for them.

Without a solver, such a download waits and says so: "Cloudflare check. A Cloudflare solver
(Byparr or FlareSolverr, Settings) passes it automatically." Everything else works as before.

## Setting it up

The [Docker Compose file](installation.md#docker-compose) and the
[Quadlet units](installation.md#podman-quadlet) already have Byparr: a service `byparr` (or
`byparr.container`) and `HAUL_CF_SOLVER=http://byparr:8191` for Haul. With an older setup, add both:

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

FlareSolverr works the same way (`ghcr.io/flaresolverr/flaresolverr`, also port 8191). In a test
against MegaUp (2026-11-30) both passed; Byparr took 6 seconds, FlareSolverr 11.

Under **Settings → Network → Cloudflare check** the address can also be entered or changed; it takes
precedence over `HAUL_CF_SOLVER`. Only the web interface can set it, not a program with an API token:
the solver gets the hosters' cookies. **Test** shows whether the solver answers. The solver must reach
the internet through the same connection as Haul: Cloudflare binds its clearance to the IP address.
Do not publish its port; only Haul needs to reach it.

## What it does

When a hoster answers a page request with Cloudflare's check (403 or 503, `cf-mitigated: challenge`
or "Just a moment…"), Haul asks the solver for that page. The solver loads it in its browser, waits
until the check passes and returns the page, its cookies (`cf_clearance`) and its browser's
User-Agent. The plugin gets the page as if there had been no check. The cookies go into the
plugin's cookie jar, and from then on every request to that site, the download included, goes out
with the solver's User-Agent, because Cloudflare accepts the clearance only together with it.
A pass usually takes 5–20 seconds and holds for a while, so most requests do not need the solver.

## What it does not do

The solver passes the automatic check. A Turnstile, reCaptcha or image captcha that a person has to
solve (RapidGator, the ddownload login) stays with the [captcha userscript](captchas.md).
