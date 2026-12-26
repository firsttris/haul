import type { Download } from '../api';
import * as m from '../paraglide/messages';

/** How many other links of the same file Haul keeps for a download. */
export function MirrorBadge({ d }: { d: Download }) {
  const mirrors = d.mirrors ?? [];
  if (mirrors.length === 0) return null;
  const hosters = [...new Set(mirrors.map((x) => x.pluginId ?? 'http'))].join(', ');
  const title = m.mirrors_title({ hosters });
  return (
    <span className="mirror-badge" title={title}>
      {m.mirrors_count({ n: mirrors.length })}
    </span>
  );
}
