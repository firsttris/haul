---
description: >-
  Send the downloads of a package through an HTTP proxy, for example a VPN container per exit country.
---

# Proxies

Haul can send the downloads of a package through an **HTTP proxy**. The typical use is a VPN
container per exit country ([Gluetun](https://github.com/qdm12/gluetun) has an HTTP proxy), so
one Haul and one queue serve several exit addresses. It also helps with free hosters, whose
limits are per IP.

- [Setting it up](#setting-it-up)
- [Choosing a proxy](#choosing-a-proxy)
- [What goes through the proxy](#what-goes-through-the-proxy)
- [When the proxy is down](#when-the-proxy-is-down)
- [What it does not do](#what-it-does-not-do)

## Setting it up

1. Run the proxies next to Haul. With Gluetun, switch its proxy on and open the port for the
   other containers (`HTTPPROXY=on`, `FIREWALL_INPUT_PORTS=8888`), one container per exit:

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

2. **Settings → Network → Proxies → Add proxy**: a name (`vpn-fr`) and the address
   (`http://gluetun-fr:8888`), a user and password if the proxy wants a login. The password is
   stored encrypted, like account passwords; a login inside the address
   (`http://user:password@host:port`) moves into these two fields.
3. Optional: choose a **default** for new packages. Without one, packages go out directly.

## Choosing a proxy

The proxy belongs to a **package**: pick it when you add links (link grabber), change it on a
package in the link grabber later. **Direct** is always a choice. The choice is stored with the
package, so retries, resumes and restarts keep the route.

Where a package comes from decides how the proxy is chosen:

- **Link grabber**: the *Proxy* field of the form.
- **[Browser extension](browser-extension.md)**: *Proxy for sent links* in its settings
  (*Haul's default*, *Direct* or a profile), and a choice per send in the popup. The context menu
  and Click'n'Load buttons use the setting from the options page.
- **Click'n'Load from other senders** (a site posting to port 9666, `haul-cnl`): no choice is
  possible, the default applies. These requests carry no proxy.
- **API**: the `proxy` field, see below.

### API

`POST /api/links` with an API token (Settings → Integration → API tokens) or a session:

```bash
curl -X POST http://server.local:8080/api/links \
  -H "Authorization: Bearer <TOKEN>" -H "Content-Type: application/json" \
  -d '{"links": "https://example.org/file.iso", "proxy": 2}'
```

`proxy` is the id of a profile. `0` is direct, a field that is left out takes the **default** of
the settings, an id that does not exist is refused with an error. The ids come from
`GET /api/proxies` (`[{"id": 2, "name": "vpn-fr", "url": "…", "username": null, "hasPassword": false}]`;
the password is never returned, and has to be sent again when `url` changes to another server). `PATCH /api/packages/{id}` with `{"proxy": 1}` changes the proxy
of a package later, `{"proxy": 0}` makes it direct. The Click'n'Load form of the extension
(`/api/cnl/flash/add`) takes the same id as the `proxy` field.

An API token can use the profiles, but not create, change or delete them, nor change the default: that works
only in the web interface.

The package shows `via vpn-fr` in the queue.

## What goes through the proxy

The online check, everything a hoster plugin requests, redirects and the transfer itself. Some
hosters tie a login or the final link to the address that asked for it, so Haul keeps the hoster
sessions of an account **per proxy**: the same account through two proxies logs in twice.

!!! warning
    Using one account of a hoster through several exit addresses can look like account sharing
    to the hoster.

## When the proxy is down

A proxy that cannot be reached does not fail the download and never turns it into a direct one:
it shows *Proxy vpn-fr is unreachable* and tries again after 30 seconds, without using up an
attempt, while downloads through other proxies go on. If you remove a proxy that packages still
use, their downloads stop with an error until you give the packages another one.

## What it does not do

- **Videos (yt-dlp)** and the **Cloudflare solver** ([Byparr](cloudflare.md)) do not use the
  proxy yet: such a download stops with an error instead of going out directly. For a video link
  choose **Direct**.
- Account checks (and the hoster lists of multihosters) go out directly.
- What Haul asks on its own behalf goes out directly too: whether there is a new version, and
  [notifications](notifications.md).
- Only HTTP proxies (`http://` or `https://` address). SOCKS5 is not supported yet.
