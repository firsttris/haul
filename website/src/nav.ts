import type { Nav } from "@speicherstadt/docs";

/**
 * The sidebar: file without .md, then its English and German name, also the title of a page without its own `title:`.
 * A new page in docs/ is added here.
 */
export const nav: Nav = [
  ["index", "Home", "Start"],
  ["overview", "Overview", "Übersicht"],
  {
    label: ["For users", "Benutzen"],
    items: [
      ["installation", "Installation", "Installation"],
      ["nas", "Haul on a NAS", "Haul auf dem NAS"],
      ["hosters", "Hosters", "Hoster"],
      ["captchas", "Captchas", "Captchas"],
      ["cloudflare", "Cloudflare check", "Cloudflare-Prüfung"],
      ["proxies", "Proxies", "Proxys"],
      ["extraction", "Extraction", "Entpacken"],
      ["notifications", "Notifications", "Benachrichtigungen"],
      ["scripts", "Scripts", "Skripte"],
      ["videos", "Videos", "Videos"],
      ["browser-extension", "Browser extension", "Browser-Erweiterung"],
      ["extension-privacy", "Privacy of the extension", "Datenschutz der Erweiterung"],
      ["click-n-load", "Click'n'Load", "Click'n'Load"],
      ["shortcut", "iPhone, iPad and Mac", "iPhone, iPad und Mac"],
      ["api", "API for programs", "API für Programme"],
    ],
  },
  {
    label: ["For developers", "Entwickeln"],
    items: [
      ["architecture", "Architecture", "Architektur"],
      ["plugins", "Plugins", "Plugins"],
      ["plugins-with-claude", "Plugins with Claude Code", "Plugins mit Claude Code"],
      ["development", "Development", "Entwicklung"],
      ["contributing", "Contributing", "Mitwirken"],
    ],
  },
];
