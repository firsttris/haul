---
title: Haul on a NAS (Synology, Unraid, TrueNAS)
description: >-
  Install Haul on a Synology, Unraid or TrueNAS from a template, in the browser: which file to paste,
  the one folder to check, and where to find the setup code.
---

# Haul on a NAS

Paste a template, check one folder, and open `http://<address of your NAS>:8080`: no key to make, no
password to think up beforehand. Haul asks for the [setup code](#the-setup-code), a user name and a
password. Pick your system: [Synology](#synology) (Container Manager), [Unraid](#unraid) or
[TrueNAS](#truenas).

## The setup code

Haul writes it into its log. It proves you own the server, so nobody else in your network can create the
login first. It is also the way in Portainer.

| System | Where the log is |
|---|---|
| Synology | **Container Manager › Container › `haul` › Details › Log** |
| Unraid | **Docker**, click the `haul` icon, **Logs** |
| TrueNAS | **Apps › haul**, under **Workloads** the icon **View Logs** |
| Portainer | **Containers › `haul` › Logs** |

Look for the frame:

```text
============================================================

   Haul setup code:   K7QM-2XRD-94TB
   Einrichtungscode:  K7QM-2XRD-94TB

   Type it into the setup page in your browser.
   New at every start until there is a login.

============================================================
```

- **Several codes?** Every start makes a new one; only the newest counts.
- **No code?** The login exists already, or the log is cut off: restart the container and look again.
- **"Too many attempts"?** After 5 wrong codes Haul waits a minute.

## Synology

Needs DSM 7.2 or newer with the package **Container Manager**.

1. **File Station:** create the folder `haul` in the shared folder `docker`. The finished downloads need a
   folder that exists; the template takes the shared folder `downloads` on volume 1
   (**Control Panel › Shared Folder › Create**).
2. **Container Manager › Project › Create:** project name `haul`, path `/docker/haul`, source **Create
   docker-compose.yml**.
3. Paste the content of
   [`docker/synology/compose.yml`](https://raw.githubusercontent.com/firsttris/haul/main/docker/synology/compose.yml).
   Are your downloads somewhere else? Change `/volume1/downloads` in the line under `<-`.
4. Skip the web portal settings and finish. The first start downloads the image, which takes a few minutes.
5. Get the [setup code](#the-setup-code) and open `http://<address of your NAS>:8080`.

If the project fails with *Bind mount failed*, the folder for the downloads does not exist: DSM does not
create it.

**Update:** **Container Manager › Image**, update `tristanteu/haul`; or stop the project and build it again.

## Unraid

Haul is not in Community Applications yet. Fetch the template in Unraid's **terminal** (icon at the top
right):

```bash
wget -O /boot/config/plugins/dockerMan/templates-user/my-haul.xml https://raw.githubusercontent.com/firsttris/haul/main/docker/unraid/haul.xml
```

1. **Docker › Add Container**, choose `haul` under **Template**.
2. Check the folder for the finished downloads, then **Apply**. Unraid creates the folders.
3. Get the [setup code](#the-setup-code), then click the `haul` icon and **WebUI**.

Haul runs as `nobody:users` (99:100) and lets the group `users` write (`umask 002` under **Post
Arguments**), so you can move and delete files over the network. A folder that belongs to someone else
gives `Permission denied` in the log; hand it over with `chown -R 99:100 <folder>`.

**Update:** **Docker › Check for Updates**, then **apply update**.

## TrueNAS

Needs TrueNAS SCALE 24.10 or newer; older versions run apps with Kubernetes.

1. **Datasets:** note the path of your dataset for the finished downloads, for example `/mnt/tank/downloads`.
2. **Apps › Discover Apps**, the menu **⋮** next to **Custom App**, **Install via YAML**. Name: `haul`.
3. Paste the content of
   [`docker/truenas/compose.yml`](https://raw.githubusercontent.com/firsttris/haul/main/docker/truenas/compose.yml)
   and put your path into the line under `<-`, then save.
4. Get the [setup code](#the-setup-code) and open `http://<address of your NAS>:8080`.

The database and the downloads in progress are in the volume `config` on the pool of your apps.

**Update:** **Apps › haul**, pull the images again and restart the app.

## Good to know

- **Port 8080 is taken:** change the left number in `"8080:8080"` (Unraid: **Web UI**) and use it in the
  browser.
- **Backup:** settings and accounts fit in [one encrypted file](installation.md#backup). The config folder
  holds the database *and* the key for stored passwords (`secret`): back it up as a whole and keep the copy
  private. To keep the key apart, see [`APP_SECRET`](installation.md#app_secret).
- **Files belong to root** on Synology and TrueNAS. For your own user, see
  [Without root in the container](installation.md#without-root-in-the-container).
- **Click'n'Load** from your computer: the [browser extension](browser-extension.md) or
  [haul-cnl](click-n-load.md). The templates do not open port 9666, which has no login.
- **From the internet:** use a [reverse proxy](installation.md#behind-a-reverse-proxy) with HTTPS or a VPN.
  Do not forward port 8080 in your router.
- **Hosters behind Cloudflare's browser check** need a [solver](cloudflare.md#setting-it-up) in a second container. In
  Unraid, enter its address under **Cloudflare solver** in the template's advanced settings.
