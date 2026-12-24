---
title: Documentation
description: >-
  Every part of Haul's documentation: installation, hosters and accounts, captchas, extraction, the
  browser extension, Click'n'Load, plugins and development.
---

# Documentation

The [home page](index.md) shows Haul in pictures. Here is the way in, per area; every page is also in the
navigation and in the search.

## Run it

<div class="grid cards" markdown>

- :material-server-outline:{ .lg .middle } **[Installation](installation.md)**

    ---

    Docker Compose, Podman Quadlet or the bare binary; volumes, environment variables, updates and a reverse
    proxy in front.

    [Docker Compose](installation.md#docker-compose) · [First start](installation.md#first-start) · [Updating](installation.md#updating)

- :material-nas:{ .lg .middle } **[Haul on a NAS](nas.md)**

    ---

    Templates for Synology, Unraid and TrueNAS, installed in the browser, and where the setup code is.

    [Synology](nas.md#synology) · [Unraid](nas.md#unraid) · [TrueNAS](nas.md#truenas)

- :material-cloud-download-outline:{ .lg .middle } **[Hosters](hosters.md)**

    ---

    Which hosters work with and without an account, how to add accounts, passwords, checksums, waits and
    limits.

    [Supported hosters](hosters.md#supported-hosters) · [Accounts](hosters.md#accounts) · [Hoster notes](hosters.md#hoster-notes)

</div>

## Every day

<div class="grid cards" markdown>

- :material-puzzle-check-outline:{ .lg .middle } **[Captchas](captchas.md)**

    ---

    Simple captchas solved by Haul, image captchas typed in the banner, reCaptcha, hCaptcha and Turnstile in
    your own browser through Haul's extension or a userscript, or by an optional solving service.

    [Extension or userscript](captchas.md#in-your-browser) · [Cloudflare check](cloudflare.md)

- :material-archive-arrow-down-outline:{ .lg .middle } **[Extraction](extraction.md)**

    ---

    RAR, 7z and ZIP after the download, a password list that learns, incomplete sets left alone, and the
    Done view.

    [Archive passwords](extraction.md#archive-passwords) · [The Done view](extraction.md#the-done-view)

- :material-script-text-play-outline:{ .lg .middle } **[Scripts](scripts.md)**

    ---

    Your own executable files started when a download or a package ends: move into a media library, rename,
    notify. They are only switched on in the UI, never written there.

    [Events](scripts.md#events) · [What a script gets](scripts.md#what-a-script-gets)

- :material-puzzle-outline:{ .lg .middle } **[Browser extension](browser-extension.md)**

    ---

    Click'n'Load from link sites and *Send to Haul* in the right-click menu, for Chrome and Firefox.

    [Install](browser-extension.md#install) · [Set up](browser-extension.md#set-up)

- :material-link-variant:{ .lg .middle } **[Click'n'Load](click-n-load.md)**

    ---

    How links from link sites reach your server, and `haul-cnl` for the desktop when you do not want the
    extension.

    [Send links from iPhone, iPad and Mac](shortcut.md)

</div>

## Build on it

<div class="grid cards" markdown>

- :material-language-typescript:{ .lg .middle } **[Plugins](plugins.md)**

    ---

    A hoster plugin in TypeScript: definition, context, helpers, errors, XFileSharing sites, tests on
    recorded pages and on the real hoster.

    [A minimal plugin](plugins.md#a-minimal-plugin) · [Debugging a hoster](plugins.md#debugging-a-hoster)

- :material-robot-outline:{ .lg .middle } **[Plugins with Claude Code](plugins-with-claude.md)**

    ---

    Name a hoster, and an agent writes the plugin and its tests, proves it on the real hoster and repairs it
    when the hoster changes.

- :material-sitemap-outline:{ .lg .middle } **[Architecture](architecture.md)**

    ---

    Components, the life of a download, plugins in QuickJS, segments, retries, data and security.

- :material-hammer-wrench:{ .lg .middle } **[Development](development.md)**

    ---

    Building from source, the checks, the REST API and how releases are made.

    [API](development.md#api) · [Releases](development.md#releases)

</div>
