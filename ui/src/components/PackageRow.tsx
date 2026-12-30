import type { Package } from '../api';
import { bytes, clockIn, duration, speed } from '../format';
import { localize } from '../i18n';
import { type LiveProgress, useLive } from '../live';
import * as m from '../paraglide/messages';
import { packageEta } from './eta';
import { IconArchive, IconChevron, IconFolder, IconPause, IconPlay, IconTrash } from './icons';
import { Menu, type MenuItem } from './Menu';
import { originLabel } from './origin';
import { useProxyName } from './ProxyPicker';
import { describePackage, packageTotal, speaker } from './package-total';
import { StatusCell } from './StatusCell';
import { describe, isActive, toneColor, type Waiting } from './status';

/** Name, hoster, size, progress, speed, ETA, status, actions: what a row across the table spans */
export const COLUMNS = 8;

/** The moves in the queue that change something. */
function queueMoves(place: { first: boolean; last: boolean } | undefined, move: (to: 'first' | 'up' | 'down') => void): MenuItem[] {
  return [
    { label: m.pkg_moveFirst(), onPick: () => move('first'), disabled: place?.first },
    { label: m.pkg_moveUp(), onPick: () => move('up'), disabled: !place || place.first },
    { label: m.pkg_moveDown(), onPick: () => move('down'), disabled: !place || place.last },
  ];
}

/** A name such as `Show.S01.German-GROUP` has no spaces: a new line may start after its dots and dashes. */
function Breakable({ name }: { name: string }) {
  const parts = name.split(/(?<=[._-])(?=[^._-])/);
  // biome-ignore lint/suspicious/noArrayIndexKey: the parts of one name, always drawn together
  return parts.map((part, i) => [i > 0 && <wbr key={i} />, part]);
}

/** The time left, with the time of day it ends at. */
function TimeLeft({ eta, text }: { eta: number; text: string }) {
  const end = m.pkg_etaTitle({ clock: clockIn(eta) });
  return (
    <span title={end}>
      {text}
      <span className="sr-only"> ({end})</span>
    </span>
  );
}

export function PackageRow({
  pkg,
  rowIndex,
  live,
  waiting,
  place,
  selected,
  onSelect,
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
  /** Links that wait for a captcha. */
  waiting: Map<string, Waiting>;
  /** Where it is in the queue; none while only a part of the queue is shown. */
  place?: { first: boolean; last: boolean };
  selected: boolean;
  onSelect: () => void;
  open: boolean;
  onToggle: () => void;
  onAction: (path: string, body?: unknown) => void;
  onEdit: () => void;
  onAddLinks: () => void;
  onDelete: () => void;
}) {
  const total = packageTotal(pkg, live);
  const file = speaker(pkg, waiting);
  const state = file ? describe(file, waiting, live.get(file.id)) : describePackage(pkg);
  const running = pkg.downloads.some((d) => isActive(d) || d.status === 'queued');
  const resumable = pkg.downloads.some((d) => d.status === 'paused' || d.status === 'failed');
  const extractPercent = useLive().extract.get(pkg.id);
  const proxyName = useProxyName(pkg.proxyId);
  const from = originLabel(pkg);
  const eta = packageEta(pkg.downloads, live);
  // An archive can be extracted while the rest still loads; the package is not `running` then.
  const extracting = pkg.extract === 'running' || extractPercent !== undefined;
  const failed = pkg.extract === 'failed' && !extracting;
  // Once every file is there the bar goes on with the extraction; no percent until that tells one.
  const bar =
    pkg.status === 'extracting'
      ? { pct: extractPercent, label: pkg.extractWaiting ? state.label : m.pkg_beingExtracted({ name: pkg.name }) }
      : { pct: total.pct, label: m.downloads_progressOf({ name: pkg.name }) };
  const extract = pkg.extractWaiting
    ? m.pkg_extractWaiting()
    : extracting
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
      <div className={`trow pkg-row${selected ? ' selected' : ''}`} role="row" aria-rowindex={rowIndex}>
        {/* A package has no hoster of its own: its name takes that column too. */}
        <div className="col-name" role="cell" aria-colspan={2}>
          <label className="pick">
            <input type="checkbox" className="row-check" aria-label={m.done_select({ name: pkg.name })} checked={selected} onChange={onSelect} />
          </label>
          <button type="button" className="icon-btn toggle" aria-expanded={open} aria-label={m.pkg_toggle({ name: pkg.name })} onClick={onToggle}>
            <IconChevron size={14} strokeWidth={2.5} open={open} />
          </button>
          <IconFolder size={16} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          <div className="title">
            <div className="name" title={pkg.name}>
              <Breakable name={pkg.name} />
            </div>
            <div className="meta">
              {from && `${from} · `}
              {m.common_files({ n })}
              {/* On a narrow window, where the columns for size and time left give way */}
              <span className="narrow">
                {total.size !== null && ` · ${bytes(total.size)}`}
                {eta !== null && (
                  <>
                    {' · '}
                    <TimeLeft eta={eta} text={m.pkg_eta({ time: duration(eta) })} />
                  </>
                )}
              </span>
              {proxyName && ` · ${m.proxy_via({ name: proxyName })}`}
              {extract && pkg.status !== 'extracting' && (
                <span style={{ color: failed ? 'var(--err)' : undefined }} title={failed ? (localize(pkg.extractError) ?? undefined) : undefined}>
                  {' '}
                  · {extract}
                </span>
              )}
            </div>
          </div>
        </div>
        <div className="col-size" role="cell">
          <span className="cell-mono">{bytes(total.size)}</span>
        </div>
        <div className="col-progress" role="cell">
          <div className="progress" role="progressbar" aria-valuenow={bar.pct} aria-valuemin={0} aria-valuemax={100} aria-label={bar.label}>
            <div className="bar">
              <div style={{ width: `${bar.pct ?? 0}%`, background: toneColor[state.tone].bar }} />
            </div>
            <span className="pct">{bar.pct === undefined ? '…' : `${bar.pct} %`}</span>
          </div>
        </div>
        <div className="col-speed" role="cell">
          <span className="cell-mono strong">{speed(total.speed)}</span>
        </div>
        <div className="col-eta" role="cell">
          <span className="cell-mono">{eta === null ? duration(eta) : <TimeLeft eta={eta} text={duration(eta)} />}</span>
        </div>
        <div className="col-status" role="cell">
          {file ? (
            <StatusCell d={file} waiting={waiting} live={live.get(file.id)} />
          ) : (
            <div className="status" style={{ color: toneColor[state.tone].color }} title={state.label}>
              <span className="dot" style={{ background: toneColor[state.tone].color }} />
              <span>{state.label}</span>
            </div>
          )}
        </div>
        <div className="col-actions" role="cell">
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
