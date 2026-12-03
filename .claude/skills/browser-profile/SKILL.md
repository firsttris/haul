---
name: browser-profile
description: Start the browser profile for developing hoster plugins (Brave, Chrome, Chromium, Edge, Vivaldi; native, Flatpak or macOS) with remote debugging on 127.0.0.1, so the Playwright MCP `haul-browser` can use it. For the hoster-plugin skill, before logging in to a hoster, uploading the test file or anything behind a captcha. Users of Haul do not need it.
---

# Browser profile for plugin development

Only for developing plugins. Haul itself never uses a browser for downloads.

The agent works in a profile **of its own**, never in the user's everyday profile (Chrome no
longer allows remote debugging of that one anyway). The profile stays: the user logs in to the
hosters there once, and the agent uses that session from then on.

## Starting

```sh
scripts/browser-profile.sh status                          # running already?
scripts/browser-profile.sh start                           # first one found: Brave, Chrome, Chromium, Edge, Vivaldi
scripts/browser-profile.sh detect                          # which browsers are there?
scripts/browser-profile.sh start --browser chrome --port 9226 --name work
scripts/browser-profile.sh desktop --browser brave         # launcher in the app menu (Linux)
```

Defaults: name `haul`, port **9225** (9222 is often taken by other tools). Profile folder:

| Installation | Folder |
| --- | --- |
| native (Linux) | `~/.config/haul/profiles/<browser>-<name>` |
| Flatpak | `~/.var/app/<app ID>/config/<vendor folder>/Haul-<name>` (the sandbox only writes there) |
| macOS | `~/Library/Application Support/Haul/profiles/<browser>-<name>` |

The debugging port listens on 127.0.0.1 only. If the same profile already runs without the port,
the browser does not open it: close the profile's windows and start again.

## The two browsers in `.mcp.json`

| Server | Browser | For |
|---|---|---|
| `haul-headless` | headless, isolated, no cookies | the guest flow: file page, free download, countdown, offline and folder pages. It sees roughly what Haul sees. Needs no setup. |
| `haul-browser` | this profile, over CDP on port 9225 | login, account page, uploading the test file, anything behind a captcha |

Claude Code asks once whether to use the servers from `.mcp.json`. `haul-browser` only connects
while the profile runs: start it first, then `/mcp` reconnects. Another port: change
`--cdp-endpoint` locally, do not commit it.

## Logging in

Start the profile, then ask the user to log in to the hoster in the window "Haul browser" (2FA
included) and to solve captchas there. Check that it worked with a look at the account page via
`haul-browser`. Never ask for passwords in the chat and never type them yourself.

Without MCP: `chromium.connectOverCDP("http://127.0.0.1:9225")` from `playwright`;
`browser.close()` only disconnects, the browser keeps running.
