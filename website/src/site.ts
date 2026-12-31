/** What the website says about itself, for astro.config.ts, the content collection, the footer and the check. */
export const SITE = 'https://firsttris.github.io/haul';
export const REPO = 'https://github.com/firsttris/haul';
export const IMAGE = 'https://hub.docker.com/r/tristanteu/haul';

export const LANGUAGES = { en: 'English', de: 'Deutsch' };

export const DESCRIPTION =
  "Haul, the self-hosted download manager for direct links, videos, cloud storage and file hosters: one Rust binary with an embedded web UI, hoster plugins in TypeScript, Click'n'Load, auto-extract.";

/** https://schema.org/SoftwareApplication on the start page: Haul as a free application */
const application = (lang: string, description: string) => {
  const home = `${SITE}/${lang === 'en' ? '' : `${lang}/`}`;
  return {
    '@context': 'https://schema.org',
    '@type': 'SoftwareApplication',
    name: 'Haul',
    url: home,
    description,
    applicationCategory: 'UtilitiesApplication',
    operatingSystem: 'Linux, Docker, Podman',
    inLanguage: lang,
    isAccessibleForFree: true,
    license: 'https://www.gnu.org/licenses/agpl-3.0.html',
    screenshot: `${SITE}/screenshot.png`,
    downloadUrl: IMAGE,
    installUrl: `${SITE}/installation.html`,
    offers: { '@type': 'Offer', price: '0', priceCurrency: 'EUR' },
    sameAs: [REPO],
  };
};

export const structuredData = {
  en: application('en', DESCRIPTION),
  de: application(
    'de',
    "Haul, der selbst gehostete Download-Manager für Direktlinks, Videos, Cloud-Speicher und Filehoster: ein Rust-Binary mit eingebauter Weboberfläche, Hoster-Plugins in TypeScript, Click'n'Load, automatisches Entpacken.",
  ),
};
