import type { Download, Package } from '../api';
import { bytes, clockIn, duration, percent } from '../format';
import { localize } from '../i18n';
import { type LiveProgress, useLive } from '../live';
import * as m from '../paraglide/messages';
import { packageEta } from './eta';
import { IconArchive, IconChevron, IconFolder, IconPause, IconPlay, IconTrash } from './icons';
import { Menu, type MenuItem } from './Menu';
import { originLabel } from './origin';
import { useProxyName } from './ProxyPicker';
import { isActive } from './status';

/** Name, hoster, size, progress, speed, ETA, status, actions: what a row across the table spans */
export const COLUMNS = 8;

export function progressOf(d: Download, live: Map<number, LiveProgress>) {
  const l = live.get(d.id);
  const done = l?.bytesDone ?? d.bytesDone;
  const size = l?.size ?? d.size;
  return { done, size, speed: l?.speed ?? 0 };
}

/** The moves in the queue that change something. */
function queueMoves(place: { first: boolean; last: boolean } | undefined, move: (to: 'first' | 'up' | 'down') => void): MenuItem[] {
  return [
    { label: m.pkg_moveFirst(), onPick: () => move('first'), disabled: place?.first },
    { label: m.pkg_moveUp(), onPick: () => move('up'), disabled: !place || place.first },
    { label: m.pkg_moveDown(), onPick: () => move('down'), disabled: !place || place.last },
  ];
}

export function PackageRow({
  pkg,
  rowIndex,
  live,
  place,
  open,
  onToggle,
  onAction,
  onEdit,
  onAddLinks,
  onDelete,
}: {
  pkg: Package;
  /** Its place in the whole table, for screen readers. */
  rowIndex: number;
  live: Map<number, LiveProgress>;
  /** Where it is in the queue; none while only a part of the queue is shown. */
  place?: { first: boolean; last: boolean };
  open: boolean;
  onToggle: () => void;
  onAction: (path: string, body?: unknown) => void;
  onEdit: () => void;
  onAddLinks: () => void;
  onDelete: () => void;
}) {
  const total = pkg.downloads.reduce((n, d) => n + (progressOf(d, live).size ?? 0), 0);
  const done = pkg.downloads.reduce((n, d) => n + (d.status === 'finished' ? (d.size ?? 0) : progressOf(d, live).done), 0);
  const running = pkg.downloads.some((d) => isActive(d) || d.status === 'queued');
  const resumable = pkg.downloads.some((d) => d.status === 'paused' || d.status === 'failed');
  const extractPercent = useLive().extract.get(pkg.id);
  const proxyName = useProxyName(pkg.proxyId);
  const from = originLabel(pkg);
  const eta = packageEta(pkg.downloads, live);
  // An archive can be extracted while the rest still loads; the package is not `running` then.
  const extracting = pkg.extract === 'running' || extractPercent !== undefined;
  const failed = pkg.extract === 'failed' && !extracting;
  const extract = extracting
    ? extractPercent !== undefined
      ? m.pkg_extractingPct({ pct: extractPercent })
      : m.pkg_extracting()
    : pkg.extract === 'done'
      ? m.pkg_extracted()
      : pkg.extract === 'failed'
        ? m.pkg_extractFailed()
        : null;
  const n = pkg.downloads.length;
  return (
    <>
      <div className="pkg-row" role="row" aria-rowindex={rowIndex}>
        <div className="pkg-cell" role="cell" aria-colspan={COLUMNS}>
          <button type="button" className="icon-btn toggle" aria-expanded={open} aria-label={m.pkg_toggle({ name: pkg.name })} onClick={onToggle}>
            <IconChevron size={14} strokeWidth={2.5} open={open} />
          </button>
          <IconFolder size={16} style={{ color: 'var(--accent)' }} />
          <div className="name" title={pkg.name}>
            {pkg.name}
          </div>
          <div className="meta">
            {from && `${from} · `}
            {m.common_files({ n })} · {bytes(total)} · {percent(done, total)} %{proxyName && ` · ${m.proxy_via({ name: proxyName })}`}
            {eta !== null && (
              <span title={m.pkg_etaTitle({ clock: clockIn(eta) })}>
                {' '}
                · {m.pkg_eta({ time: duration(eta) })}
                <span className="sr-only"> ({m.pkg_etaTitle({ clock: clockIn(eta) })})</span>
              </span>
            )}
            {extract && (
              <span style={{ color: failed ? 'var(--err)' : undefined }} title={failed ? (localize(pkg.extractError) ?? undefined) : undefined}>
                {' '}
                · {extract}
              </span>
            )}
          </div>
          <div className="grow" />
          {pkg.extract === 'running' && (
            <div
              className="extract-bar"
              role="progressbar"
              aria-label={m.pkg_beingExtracted({ name: pkg.name })}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={extractPercent ?? 0}
            >
              <div className="bar">
                <div style={{ width: `${extractPercent ?? 0}%`, background: 'var(--accent)' }} />
              </div>
            </div>
          )}
          {/* Same group and spacing as a file row's actions, so pause/play and delete line up. */}
          <div className="actions">
            <button
              type="button"
              className="icon-btn"
              aria-label={m.pkg_extractName({ name: pkg.name })}
              title={m.pkg_extract()}
              disabled={extracting || !pkg.downloads.every((d) => d.status === 'finished')}
              onClick={() => onAction(`/packages/${pkg.id}/extract`)}
            >
              <IconArchive size={16} />
            </button>
            <button
              type="button"
              className="icon-btn"
              aria-label={running ? m.common_pause({ name: pkg.name }) : m.common_resume({ name: pkg.name })}
              title={running ? m.common_pause({ name: pkg.name }) : m.common_resume({ name: pkg.name })}
              disabled={!running && !resumable}
              onClick={() => onAction(`/packages/${pkg.id}/${running ? 'pause' : 'resume'}`)}
            >
              {running ? <IconPause size={16} /> : <IconPlay size={16} />}
            </button>
            <Menu
              label={m.pkg_more({ name: pkg.name })}
              items={[
                ...queueMoves(place, (to) => onAction(`/packages/${pkg.id}/move`, { to })),
                { label: m.pkg_addLinks(), onPick: onAddLinks },
                { label: m.pkg_edit(), onPick: onEdit },
              ]}
            />
            <button
              type="button"
              className="icon-btn"
              aria-label={m.common_remove({ name: pkg.name })}
              title={m.common_remove({ name: pkg.name })}
              onClick={onDelete}
            >
              <IconTrash size={16} />
            </button>
          </div>
        </div>
      </div>
      {failed && (
        <div className="pkg-error" role="row">
          <div className="pkg-cell" role="cell" aria-colspan={COLUMNS}>
            <span>{localize(pkg.extractError) ?? m.pkg_extractFailed()}</span>
            <button type="button" className="btn small" onClick={() => onAction(`/packages/${pkg.id}/extract`)}>
              <IconArchive size={16} />
              {m.pkg_extractAgain()}
            </button>
          </div>
        </div>
      )}
    </>
  );
}
