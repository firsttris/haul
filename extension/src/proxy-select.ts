import type { ProxyProfile } from './api';
import { t } from './i18n';

/**
 * Fills a proxy `<select>`: Direct, one entry per profile and, when `withDefault`, Haul's own
 * default first (value `''`). Hidden while Haul has no profile. Returns the chosen proxy: its
 * id, `0` for direct, `null` for Haul's default.
 */
export function fillProxySelect(select: HTMLSelectElement, profiles: ProxyProfile[], chosen: number | null, withDefault: boolean) {
  select.replaceChildren();
  const add = (value: string, text: string) => select.append(new Option(text, value));
  if (withDefault) add('', t('proxyDefault'));
  add('0', t('proxyDirect'));
  for (const p of profiles) add(String(p.id), p.name);
  select.value = chosen === null ? (withDefault ? '' : '0') : String(chosen);
  if (select.value !== (chosen === null ? '' : String(chosen))) select.value = withDefault ? '' : '0';
  select.closest<HTMLElement>('.proxy-field')!.hidden = profiles.length === 0;
}

export const chosenProxy = (select: HTMLSelectElement): number | null => (select.value === '' ? null : Number(select.value));
