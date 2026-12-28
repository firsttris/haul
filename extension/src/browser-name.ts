/** How the token of this browser is named in Haul, e.g. `Brave, Linux`. */

interface NavigatorLike {
  userAgent: string;
  userAgentData?: { brands: { brand: string }[] };
  /** Only Brave has it; its user agent is Chrome's. */
  brave?: unknown;
}

/** Brands a browser gives itself next to `Chromium`. */
const BRANDS: [string, string][] = [
  ['Brave', 'Brave'],
  ['Microsoft Edge', 'Edge'],
  ['Vivaldi', 'Vivaldi'],
  ['Opera', 'Opera'],
  ['Google Chrome', 'Chrome'],
];

const SYSTEMS: [RegExp, string][] = [
  [/Android/, 'Android'],
  [/Windows/, 'Windows'],
  [/Mac OS X/, 'macOS'],
  [/CrOS/, 'ChromeOS'],
  [/Linux|BSD/, 'Linux'],
];

function browser(nav: NavigatorLike): string {
  if (nav.brave) return 'Brave';
  const brands = nav.userAgentData?.brands.map((b) => b.brand) ?? [];
  const known = BRANDS.find(([brand]) => brands.includes(brand));
  if (known) return known[1];
  if (/Firefox\//.test(nav.userAgent)) return 'Firefox';
  return 'Chromium';
}

export function browserName(nav: NavigatorLike): string {
  const system = SYSTEMS.find(([pattern]) => pattern.test(nav.userAgent));
  return system ? `${browser(nav)}, ${system[1]}` : browser(nav);
}
