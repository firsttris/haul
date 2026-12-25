---
title: Haul on a NAS (Synology, Unraid, TrueNAS)
description: >-
  Install Haul on a Synology, Unraid or TrueNAS from a template, in the browser: which file to paste,
  the one folder to check, and where to find the setup code.
---

# Haul on a NAS

For each system there is a template with the published image. You check one folder; there is no key to
make and no password to think up beforehand.

- [Synology](#synology) (Container Manager)
- [Unraid](#unraid)
- [TrueNAS](#truenas)
- [The setup code](#the-setup-code): where it is, also in Portainer

After the installation, open `http://<address of your NAS>:8080`. Haul asks for the **setup code**, a user
name and a password.

## The setup code

Haul writes the code into its log. It proves that you own the server: nobody else in your network can
create the login before you.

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

- **Several codes in the log?** Every start makes a new one. Only the newest counts.
- **No code in the log?** Then the login exists already, or the log is cut off: restart the container and
  look again.
- **"Too many attempts"?** After 5 wrong codes Haul waits a minute.

## Synology

Needs DSM 7.2 or newer with the package **Container Manager**.

1. **File Station:** create the folder `haul` in the shared folder `docker`. For the finished downloads you
   need a folder that exists; the template takes the shared folder `downloads` on volume 1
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

Haul is not in the Community Applications yet; one command fetches the template. In Unraid's **terminal**
(icon at the top right):

```bash
wget -O /boot/config/plugins/dockerMan/templates-user/my-haul.xml https://raw.githubusercontent.com/firsttris/haul/main/docker/unraid/haul.xml
```

1. **Docker › Add Container**, choose `haul` under **Template**.
2. Check the folder for the finished downloads, then **Apply**. Unraid creates the folders.
3. Get the [setup code](#the-setup-code), then click the `haul` icon and **WebUI**.

Haul runs as `nobody:users` (99:100), like most containers on Unraid, and lets the group `users` write
(`umask 002` under **Post Arguments**), so you can move and delete the files over the network. A folder that already belongs to someone else gives `Permission denied` in the log; hand it
over in the terminal with `chown -R 99:100 <folder>`.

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

- **Port 8080 is taken:** change the left number in `"8080:8080"` (Unraid: **Web UI**), and use it in the
  browser.
- **Backup:** settings and accounts fit in [one encrypted file](installation.md#backup). The config folder holds the database *and* the key for the stored account passwords (`secret`).
  Back it up as a whole, and keep the copy private. How to keep the key apart:
  [`APP_SECRET`](installation.md#environment-variables).
- **Files belong to root** on Synology and TrueNAS. To have Haul write as your own user, see
  [Without root in the container](installation.md#without-root-in-the-container).
- **Click'n'Load** from your computer to the NAS: the [browser extension](browser-extension.md) or
  [haul-cnl](click-n-load.md). The templates do not open port 9666, which has no login.
- **From the internet:** put a [reverse proxy](installation.md#behind-a-reverse-proxy) with HTTPS in front, or
  use a VPN. Do not forward port 8080 in your router.
- **Hosters behind Cloudflare's browser check** need a [solver](cloudflare.md) in a second container.
