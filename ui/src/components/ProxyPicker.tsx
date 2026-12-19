import { useQuery } from '@tanstack/react-query';
import { api, type ProxyProfile } from '../api';
import * as m from '../paraglide/messages';
import { useSettings } from './Layout';

export function useProxies() {
  return useQuery({ queryKey: ['proxies'], queryFn: () => api<ProxyProfile[]>('/proxies') });
}

/** Which proxy profile a package goes out through. Shown as soon as one profile exists, because
 * even then the choice is proxy or direct.
 * `value` null: the default profile of the settings applies. `onChange(0)` is direct. */
export function ProxyPicker({ id, value, onChange }: { id: string; value: number | null; onChange: (proxy: number) => void }) {
  const { data: proxies } = useProxies();
  const { data: settings } = useSettings();
  if (!proxies || proxies.length === 0) return null;
  const shown = value ?? settings?.defaultProxy ?? 0;
  // A deleted profile: still shown, so the package does not look direct.
  const missing = shown !== 0 && !proxies.some((p) => p.id === shown);
  return (
    <div className="field">
      <label htmlFor={id}>{m.proxy_pickerLabel()}</label>
      <select id={id} className="select" value={shown} onChange={(e) => onChange(Number(e.target.value))}>
        <option value={0}>{m.proxy_direct()}</option>
        {proxies.map((p) => (
          <option key={p.id} value={p.id}>
            {p.name}
          </option>
        ))}
        {missing && <option value={shown}>{m.proxy_deleted()}</option>}
      </select>
    </div>
  );
}

/** The profile of a package as text, for its header: nothing while it goes out directly. */
export function useProxyName(proxyId: number | null): string | null {
  const { data: proxies } = useProxies();
  if (proxyId === null) return null;
  return proxies?.find((p) => p.id === proxyId)?.name ?? m.proxy_deleted();
}
