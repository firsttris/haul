import type { PluginList } from '../api';

type Plugin = PluginList['plugins'][number];

/** The plugins whose name, id or one of whose domains contains the text; a pasted link finds its hoster,
 *  also by the patterns: some take hosts that are not in the list of domains. */
export function searchPlugins(plugins: Plugin[], text: string): Plugin[] {
  const q = text.trim().toLowerCase();
  if (!q) return plugins;
  const host = /^https?:\/\/(?:www\.)?([^/?#:]+)/.exec(q)?.[1];
  return plugins.filter((p) => {
    const domains = p.domains ?? [];
    if (host) return domains.some((d) => host === d || host.endsWith(`.${d}`)) || p.matches.some((re) => new RegExp(re.source, re.flags).test(text.trim()));
    return [p.name, p.id, ...domains].some((t) => t.toLowerCase().includes(q));
  });
}
