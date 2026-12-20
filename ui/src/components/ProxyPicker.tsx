import { useQuery } from '@tanstack/react-query';
import { api, type ProxyProfile } from '../api';
import * as m from '../paraglide/messages';
import { useSettings } from './Layout';
import { Select } from './Select';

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
      <Select
        id={id}
        value={shown}
        onChange={onChange}
        options={[
          { value: 0, label: m.proxy_direct() },
          ...proxies.map((p) => ({ value: p.id, label: p.name })),
          ...(missing ? [{ value: shown, label: m.proxy_deleted() }] : []),
        ]}
      />
    </div>
  );
}

/** The profile of a package as text, for its header: nothing while it goes out directly. */
export function useProxyName(proxyId: number | null): string | null {
  const { data: proxies } = useProxies();
  if (proxyId === null) return null;
  return proxies?.find((p) => p.id === proxyId)?.name ?? m.proxy_deleted();
}
