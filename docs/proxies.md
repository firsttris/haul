---
description: >-
  Send the downloads of a package through an HTTP or SOCKS5 proxy, for example a VPN container per exit country.
---

# Proxies

Send a package's downloads through an **HTTP or SOCKS5 proxy**, typically a VPN container per exit country
([Gluetun](https://github.com/qdm12/gluetun) has one): one Haul and one queue, several exit addresses.
This also helps with free hosters, whose limits are per IP.

## Setting it up

1. Run the proxies next to Haul, one container per exit. With Gluetun, switch its proxy on and open the
   port for the other containers (`HTTPPROXY=on`, `FIREWALL_INPUT_PORTS=8888`):

    ```yaml
    services:
      gluetun-fr:
        image: qmcgaw/gluetun
        cap_add: [NET_ADMIN]
        devices: ["/dev/net/tun:/dev/net/tun"]
        environment:
          VPN_SERVICE_PROVIDER: nordvpn   # or any other provider Gluetun knows
          VPN_TYPE: openvpn
          OPENVPN_USER: ${OPENVPN_USER}
          OPENVPN_PASSWORD: ${OPENVPN_PASSWORD}
          SERVER_COUNTRIES: France
          HTTPPROXY: "on"
          FIREWALL_INPUT_PORTS: "8888"
      gluetun-it:
        # the same, with SERVER_COUNTRIES: Italy
      haul:
        image: tristanteu/haul:latest
        # no network_mode: Haul reaches the proxies by name
    ```

2. **Settings → Network → Proxies → Add proxy**: a name (`vpn-fr`), the address (`http://gluetun-fr:8888`)
   and, if needed, user and password. The password is stored encrypted; a login inside the address
   (`http://user:password@host:port`) moves into these two fields.
   For SOCKS5 the address starts with `socks5://`; the proxy then also looks up the hosters' names.
3. Optional: choose a **default** for new packages. Without one, they go out directly.

## Choosing a proxy

The proxy belongs to a **package** and stays with it through retries, resumes and restarts; **Direct** is
always a choice. You pick it here:

| Links added by | Proxy |
|---|---|
| Link grabber | the **Proxy** field; change it later on a package there |
| [Browser extension](browser-extension.md) | **Proxy for sent links** in its settings (**Haul's default**, **Direct** or a profile), and per send in the popup; context menu and Click'n'Load buttons use the settings |
| Other Click'n'Load senders (a site posting to port 9666, `haul-cnl`) | always the default |
| API | the `proxy` field, see below |

The queue shows `via vpn-fr`.

### API

`POST /api/links` with an API token (Settings → Integration → API tokens) or a session:

```bash
curl -X POST http://server.local:8080/api/links \
  -H "Authorization: Bearer <TOKEN>" -H "Content-Type: application/json" \
  -d '{"links": "https://example.org/file.iso", "proxy": 2}'
```

- `proxy`: id of a profile, `0` for direct, left out for the **default**. An unknown id is refused.
- `GET /api/proxies` lists the ids: `[{"id": 2, "name": "vpn-fr", "url": "…", "username": null, "hasPassword": false}]`.
  The password is never returned and must be sent again when `url` changes to another server.
- `PATCH /api/packages/{id}` with `{"proxy": 1}` changes a package later, `{"proxy": 0}` makes it direct.
- The extension's Click'n'Load form (`/api/cnl/flash/add`) takes the same `proxy` field.
- An API token can use profiles, but not create, change or delete them or set the default: only the web
  interface can.

## What goes through the proxy

The online check, everything a hoster plugin requests, redirects and the transfer. Some hosters tie a login
or the final link to the asking address, so Haul keeps an account's hoster session **per proxy**: the same
account through two proxies logs in twice.

> [!WARNING]
> Using one hoster account through several exit addresses can look like account sharing to the hoster.

## When the proxy is down

An unreachable proxy never turns a download into a direct one, and does not fail it: it shows
*Proxy vpn-fr is unreachable*, retries after 30 seconds without using up an attempt, and other proxies go
on. If you remove a proxy that packages still use, their downloads stop with an error until you give them
another one.

## What it does not do

- **Videos (yt-dlp)** and the **Cloudflare solver** ([Byparr](cloudflare.md)) cannot use a proxy yet:
  such a download stops with an error instead of going out directly. For a video link choose **Direct**.
- Account checks (and multihosters' hoster lists) go out directly.
- So do Haul's own requests: the version check, [notifications](notifications.md), and the optional external
  IP check (*Restart hoster-limited downloads after IP change*), which only restarts direct packages, not
  proxied ones.
