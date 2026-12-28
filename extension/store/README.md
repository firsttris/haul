# Store listings

What the Chrome Web Store, Mozilla Add-ons and Microsoft Edge Add-ons ask for when the extension is
submitted. The uploads themselves are automated, see
[Browser extension stores](../../docs/development.md#browser-extension-stores).

- `description.en.txt`, `description.de.txt`: the long description of the listing. The name and the
  short description come from `_locales`.
- Privacy policy: <https://firsttris.github.io/haul/extension-privacy.html>
- Homepage: <https://firsttris.github.io/haul/browser-extension.html>, support: the issues on GitHub.
- Category: Productivity (Chrome: Workflow & Planning or Tools).
- `images/`: four screenshots (1280 × 800), the small and the large promo tile (440 × 280,
  1400 × 560) and Edge's store logo (300 × 300), made by `bun run screenshots`, see
  [Screenshots](../../docs/development.md#screenshots).

## Single purpose (Chrome)

Sends download links from the browser to the user's own Haul download server: from the right-click
menu, the popup, Click'n'Load buttons on web pages, and the answers of captchas Haul asks for.

## Permission justifications (Chrome, Edge)

- **Host permission / content scripts on all sites**: Click'n'Load buttons are on any link site and
  post the links to `127.0.0.1:9666`; the content script takes over exactly these requests and
  passes them to the user's Haul server. Captchas are on any hoster's page; the content script acts
  only when Haul opened the page with a task in the URL fragment. These sites are not known in
  advance, so `activeTab` or a fixed list cannot do it. The address of the Haul server is an
  optional host permission, asked for when the user saves it or confirms it in the extension after *Connect extension* in Haul.
- **contextMenus**: the entries *Send link to Haul*, *Send links in selection to Haul* and *Send
  page to Haul*.
- **storage**: the Haul server's address, the API token and three switches.
- **Remote code**: none. All scripts are in the package.
- **Data use**: no user data is collected or sent to the developer. Links go to the server the user
  set up.

## Notes for the reviewer (Mozilla, and the test instructions of the other stores)

The extension needs a Haul server. One for testing:

```bash
docker run --rm -p 8080:8080 -e APP_SECRET="$(openssl rand -hex 32)" tristanteu/haul
```

Then open `http://localhost:8080`, create a login, create an API token under *Settings → Click'n'Load from the
desktop*, and enter `http://localhost:8080` and the token in the extension's settings. Or click *Connect extension* under *Settings → Integration* and confirm on the page the extension opens.

To build the packages from the source archive (the whole repository; the extension is in
`extension/`), with [Bun](https://bun.sh) in the version of `packageManager` in `package.json`:

```bash
bun install --frozen-lockfile
bun run build:extension
```

This writes `extension/dist/chrome` and `extension/dist/firefox`. The scripts are bundled with
`Bun.build`, not minified.
