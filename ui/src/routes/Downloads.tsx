import { useMutation } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import {
  createColumnHelper,
  createExpandedRowModel,
  type ExpandedState,
  flexRender,
  rowExpandingFeature,
  tableFeatures,
  useTable,
} from '@tanstack/react-table';
import { useMemo, useState } from 'react';
import { api, type Download, fetcherOf, type Package, post } from '../api';
import { useCaptchas } from '../components/Captchas';
import { HashBadge } from '../components/HashBadge';
import { IconArchive, IconChevron, IconFolder, IconPause, IconPlay, IconPlus, IconTrash, IconX } from '../components/icons';
import { PageHeader, usePackages, useSettings, useStats } from '../components/Layout';
import { ANY_ORIGIN, hasOrigin, originLabel, originOptions } from '../components/origin';
import { useProxyName } from '../components/ProxyPicker';
import { Select } from '../components/Select';
import { StatCards } from '../components/StatCards';
import { describe, diskFull, isActive, isWaiting, toneColor, waitingByLink } from '../components/status';
import { VirtualRows } from '../components/VirtualRows';
import { bytes, duration, percent, speed } from '../format';
import { localize, pickMsg } from '../i18n';
import { type LiveProgress, useLive } from '../live';
import { msgGroup } from '../msg-groups';
import * as m from '../paraglide/messages';

type Filter = 'all' | 'active' | 'waiting' | 'finished' | 'failed';

type Row = { kind: 'pkg'; pkg: Package; children: Row[] } | { kind: 'dl'; d: Download };

const filters: { id: Filter; test: (d: Download) => boolean }[] = [
  { id: 'all', test: () => true },
  { id: 'active', test: isActive },
  { id: 'waiting', test: isWaiting },
  { id: 'finished', test: (d) => d.status === 'finished' },
  { id: 'failed', test: (d) => d.status === 'failed' },
];

function progressOf(d: Download, live: Map<number, LiveProgress>) {
  const l = live.get(d.id);
  const done = l?.bytesDone ?? d.bytesDone;
  const size = l?.size ?? d.size;
  return { done, size, speed: l?.speed ?? 0 };
}

// TanStack Table 9 exposes only the features registered here: packages expand into their downloads.
const features = tableFeatures({ rowExpandingFeature, expandedRowModel: createExpandedRowModel() });
const col = createColumnHelper<typeof features, Row>();
/** Name, hoster, size, progress, speed, ETA, status, actions: what a row across the table spans */
const COLUMNS = 8;

// biome-ignore lint/complexity/noExcessiveLinesPerFunction: longer before the check, split in a pull request of its own
export function DownloadsPage() {
  const { data: packages = [], isPending } = usePackages('queue');
  const captchas = useCaptchas().data;
  const captchaLinks = useMemo(() => waitingByLink(captchas ?? []), [captchas]);
  const stats = useStats().data;
  const settings = useSettings().data;
  const live = useLive();
  const [filter, setFilter] = useState<Filter>('all');
  const [search, setSearch] = useState('');
  const [origin, setOrigin] = useState(ANY_ORIGIN);
  const [expanded, setExpanded] = useState<ExpandedState>(true);

  const action = useMutation({ mutationFn: (path: string) => post(path) });
  const remove = useMutation({ mutationFn: (path: string) => api(path, { method: 'DELETE' }) });
  // Only what the filter shows: the finished packages of a program are not cleared with one's own.
  const clear = useMutation({
    mutationFn: async () => {
      if (origin === ANY_ORIGIN) return post('/downloads/clear-finished');
      for (const d of shown) if (d.status === 'finished') await api(`/downloads/${d.id}`, { method: 'DELETE' });
    },
  });

  const all = packages.flatMap((p) => p.downloads);
  const shown = packages.filter((p) => hasOrigin(p, origin)).flatMap((p) => p.downloads);
  const counts = Object.fromEntries(filters.map((f) => [f.id, shown.filter(f.test).length])) as Record<Filter, number>;
  const origins = originOptions(packages, origin);

  const rows = useMemo<Row[]>(() => {
    const test = filters.find((f) => f.id === filter)!.test;
    const q = search.trim().toLowerCase();
    return packages
      .filter((pkg) => hasOrigin(pkg, origin))
      .map((pkg) => ({
        kind: 'pkg' as const,
        pkg,
        children: pkg.downloads
          .filter((d) => test(d) && (!q || d.name.toLowerCase().includes(q) || pkg.name.toLowerCase().includes(q)))
          .map((d) => ({ kind: 'dl' as const, d })),
      }))
      .filter((r) => r.children.length > 0);
  }, [packages, filter, search, origin]);

  const columns = useMemo(
    // biome-ignore lint/complexity/noExcessiveLinesPerFunction: longer before the check, split in a pull request of its own
    () => [
      col.display({
        id: 'name',
        header: m.common_name(),
        cell: ({ row }) =>
          row.original.kind === 'dl' && (
            <div className="name-with-badge">
              <div className="cell-name" title={`${row.original.d.name}\n${row.original.d.url}`}>
                {row.original.d.subdir && <span className="cell-dir">{row.original.d.subdir}/</span>}
                {row.original.d.name}
              </div>
              <HashBadge d={row.original.d} />
            </div>
          ),
      }),
      col.display({
        id: 'hoster',
        header: m.downloads_colHoster(),
        cell: ({ row }) => row.original.kind === 'dl' && <span className="pill">{fetcherOf(row.original.d)}</span>,
      }),
      col.display({
        id: 'size',
        header: m.common_size(),
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          return <span className="cell-mono">{bytes(progressOf(row.original.d, live.items).size)}</span>;
        },
      }),
      col.display({
        id: 'progress',
        header: m.downloads_colProgress(),
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          const d = row.original.d;
          const p = progressOf(d, live.items);
          const pct = d.status === 'finished' ? 100 : percent(p.done, p.size);
          const tone = describe(d, undefined, live.items.get(d.id)).tone;
          return (
            <div
              className="progress"
              role="progressbar"
              aria-valuenow={pct}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-label={m.downloads_progressOf({ name: d.name })}
            >
              <div className="bar">
                <div style={{ width: `${pct}%`, background: toneColor[tone].bar }} />
              </div>
              <span className="pct">{pct} %</span>
            </div>
          );
        },
      }),
      col.display({
        id: 'speed',
        header: m.downloads_colSpeed(),
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          const p = progressOf(row.original.d, live.items);
          return <span className="cell-mono strong">{isActive(row.original.d) ? speed(p.speed) : '—'}</span>;
        },
      }),
      col.display({
        id: 'eta',
        header: m.downloads_colEta(),
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          const p = progressOf(row.original.d, live.items);
          const eta = p.speed > 0 && p.size ? (p.size - p.done) / p.speed : null;
          return <span className="cell-mono">{isActive(row.original.d) ? duration(eta) : '—'}</span>;
        },
      }),
      col.display({
        id: 'status',
        header: m.common_status(),
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          const s = describe(row.original.d, captchaLinks, live.items.get(row.original.d.id));
          // Its reason has a line of its own below
          const label = row.original.d.status === 'failed' ? m.status_error() : s.label;
          return (
            <div className="status" style={{ color: toneColor[s.tone].color }} title={localize(row.original.d.error) ?? s.label}>
              <span className="dot" style={{ background: toneColor[s.tone].color }} />
              <span>{label}</span>
            </div>
          );
        },
      }),
      col.display({
        id: 'actions',
        header: () => <span className="sr-only">{m.common_actions()}</span>,
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          const d = row.original.d;
          const running = isActive(d) || d.status === 'queued';
          const canResume = d.status === 'paused' || d.status === 'failed';
          const toggleLabel = running ? m.common_pause({ name: d.name }) : m.common_resume({ name: d.name });
          return (
            <div className="actions">
              <button
                type="button"
                className="icon-btn"
                aria-label={toggleLabel}
                title={toggleLabel}
                disabled={!running && !canResume}
                onClick={() => action.mutate(`/downloads/${d.id}/${running ? 'pause' : 'resume'}`)}
              >
                {running ? <IconPause size={16} /> : <IconPlay size={16} />}
              </button>
              <button
                type="button"
                className="icon-btn"
                aria-label={m.common_remove({ name: d.name })}
                title={m.common_remove({ name: d.name })}
                onClick={() => {
                  // A finished download only leaves the list; one that is still loading loses its progress
                  if (d.status === 'finished' || confirm(m.downloads_confirmRemove({ name: d.name }))) remove.mutate(`/downloads/${d.id}`);
                }}
              >
                <IconX size={16} />
              </button>
            </div>
          );
        },
      }),
    ],
    [live.items, action, remove, captchaLinks],
  );

  const table = useTable({
    features,
    data: rows,
    columns,
    state: { expanded },
    onExpandedChange: setExpanded,
    // The table resets the expanded rows whenever the data changes, i.e. on every SSE update; the
    // row ids are stable (getRowId), so keep what the user opened and closed (#56).
    autoResetExpanded: false,
    getSubRows: (r) => (r.kind === 'pkg' ? r.children : undefined),
    getRowId: (r) => (r.kind === 'pkg' ? `p${r.pkg.id}` : `d${r.d.id}`),
  });

  const active = all.filter(isActive).length;
  const noRoom = diskFull(all);
  const waiting = all.filter((d) => d.status === 'queued').length;
  const failed = all.filter((d) => d.status === 'failed').length;
  const anyRunning = all.some((d) => isActive(d) || d.status === 'queued');
  // Failed ones are retried one by one or per package.
  const resumable = all.some((d) => d.status === 'paused');

  return (
    <>
      <PageHeader title={m.downloads_title()} subtitle={m.downloads_subtitle({ active, queued: waiting, failed })}>
        <div className="speed-total">
          <div className="value">
            {speed(live.totalSpeed).replace('/s', '')} <small>/s</small>
          </div>
          <div className="hint">
            {m.downloads_total()} · {stats?.speedLimitKib ? m.downloads_limit({ value: `${bytes(stats.speedLimitKib * 1024)}/s` }) : m.downloads_noLimit()}
          </div>
        </div>
        <button
          type="button"
          className="btn"
          disabled={!anyRunning && !resumable}
          onClick={() => action.mutate(anyRunning ? '/downloads/pause-all' : '/downloads/resume-all')}
        >
          {anyRunning ? <IconPause size={16} /> : <IconPlay size={16} />}
          {anyRunning ? m.downloads_pauseAll() : m.downloads_resumeAll()}
        </button>
        <Link to="/linksammler" className="btn primary">
          <IconPlus size={16} strokeWidth={2.5} />
          {m.downloads_addLinks()}
        </Link>
      </PageHeader>

      <div className="content">
        {action.error && (
          <div className="notice" role="alert">
            {action.error.message}
          </div>
        )}
        {clear.error && (
          <div className="notice" role="alert">
            {clear.error.message}
          </div>
        )}
        {remove.error && (
          <div className="notice" role="alert">
            {remove.error.message}
          </div>
        )}
        {noRoom && (
          <div className="notice" role="status">
            {noRoom}
          </div>
        )}
        {settings?.autoExtract && settings.extractors.length === 0 && (
          <div className="notice">
            <strong>{m.downloads_noExtractorTitle()}</strong> {m.downloads_noExtractorText()} <code className="mono">sudo apt install 7zip unrar</code>.{' '}
            {m.downloads_noExtractorThen()}
          </div>
        )}
        {settings?.autoExtract && settings.extractors.length > 0 && !settings.extractors.some((p) => /(^|\/)(unrar|unar)$/.test(p)) && (
          <div className="notice info">
            <strong>{m.downloads_noUnrarTitle()}</strong> {m.downloads_noUnrarText()} <code className="mono">sudo apt install unrar</code>.{' '}
            {m.downloads_noExtractorThen()}
          </div>
        )}
        <StatCards stats={stats} counts={{ active, queued: waiting, paused: all.filter((d) => d.status === 'paused').length, failed }} />

        <div className="toolbar" role="group" aria-label={m.downloads_filterAria()}>
          {filters.map((f) => (
            <button
              key={f.id}
              type="button"
              className={`chip${filter === f.id ? ' on' : ''}${f.id === 'failed' && counts.failed ? ' err' : ''}`}
              aria-pressed={filter === f.id}
              onClick={() => setFilter(f.id)}
            >
              {pickMsg(msgGroup.downloads_filters, f.id)} {counts[f.id]}
            </button>
          ))}
          {origins.length > 0 && (
            <div className="origin">
              <span id="origin-label" className="sr-only">
                {m.downloads_originAria()}
              </span>
              <Select value={origin} onChange={setOrigin} options={origins} aria-labelledby="origin-label" />
            </div>
          )}
          <div className="spacer" />
          {counts.finished > 0 && (
            <button type="button" className="btn small" disabled={clear.isPending} onClick={() => clear.mutate()}>
              {m.downloads_clearFinished()}
            </button>
          )}
          <label htmlFor="search" className="subtitle" style={{ fontSize: 13 }}>
            {m.downloads_search()}
          </label>
          <input
            id="search"
            type="search"
            className="input search"
            placeholder={m.downloads_searchPlaceholder()}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>

        <div className="table">
          {/* biome-ignore lint/a11y/noNoninteractiveTabindex: a region that scrolls sideways must be reachable by keyboard */}
          <div className="table-scroll" role="table" aria-label={m.downloads_listAria()} aria-rowcount={table.getRowModel().rows.length + 1} tabIndex={0}>
            <div className="rowgroup" role="rowgroup">
              <div className="trow head" role="row" aria-rowindex={1}>
                {table.getHeaderGroups()[0].headers.map((h) => (
                  <div key={h.id} role="columnheader" className={`col-${h.column.id}`}>
                    {flexRender(h.column.columnDef.header, h.getContext())}
                  </div>
                ))}
              </div>
            </div>
            <div className="rowgroup" role="rowgroup">
              <VirtualRows
                items={table.getRowModel().rows}
                rowKey={(row) => row.id}
                height={{ wide: 52, narrow: 79 }}
                render={(row, index) =>
                  row.original.kind === 'pkg' ? (
                    <PackageRow
                      pkg={row.original.pkg}
                      rowIndex={index + 2}
                      live={live.items}
                      open={row.getIsExpanded()}
                      onToggle={row.getToggleExpandedHandler()}
                      onAction={(p) => action.mutate(p)}
                      onDelete={() => {
                        const pkg = row.original.kind === 'pkg' ? row.original.pkg : undefined;
                        if (pkg && confirm(m.downloads_confirmRemovePackage({ name: pkg.name, n: pkg.downloads.length }))) remove.mutate(`/packages/${pkg.id}`);
                      }}
                    />
                  ) : (
                    <>
                      <div className="trow" role="row" aria-rowindex={index + 2}>
                        {row.getAllCells().map((cell) => (
                          <div key={cell.id} role="cell" className={`col-${cell.column.id}`} style={{ minWidth: 0 }}>
                            {flexRender(cell.column.columnDef.cell, cell.getContext())}
                          </div>
                        ))}
                      </div>
                      {row.original.d.status === 'failed' && row.original.d.error && (
                        <div className="pkg-error dl-error" role="row">
                          <span role="cell" aria-colspan={COLUMNS}>
                            {localize(row.original.d.error)}
                          </span>
                        </div>
                      )}
                    </>
                  )
                }
              />
            </div>
            {!isPending && rows.length === 0 && (
              <div className="empty">
                <strong>{all.length ? m.downloads_nothingFound() : m.downloads_empty()}</strong>
                {all.length ? m.downloads_adjustFilter() : <Link to="/linksammler">{m.downloads_emptyHint()}</Link>}
              </div>
            )}
          </div>
        </div>
      </div>

      <footer className="footer">
        <span>
          {m.downloads_parallel({ n: settings?.maxParallel ?? '–' })} · {m.downloads_connections({ n: settings?.connectionsPerFile ?? '–' })}
        </span>
        <span>
          {m.downloads_tmpDir()} → {settings?.tmpDir}
        </span>
        <span>
          {m.downloads_doneDir()} → {settings?.doneDir}
        </span>
      </footer>
    </>
  );
}

function PackageRow({
  pkg,
  rowIndex,
  live,
  open,
  onToggle,
  onAction,
  onDelete,
}: {
  pkg: Package;
  /** Its place in the whole table, for screen readers. */
  rowIndex: number;
  live: Map<number, LiveProgress>;
  open: boolean;
  onToggle: () => void;
  onAction: (path: string) => void;
  onDelete: () => void;
}) {
  const total = pkg.downloads.reduce((n, d) => n + (progressOf(d, live).size ?? 0), 0);
  const done = pkg.downloads.reduce((n, d) => n + (d.status === 'finished' ? (d.size ?? 0) : progressOf(d, live).done), 0);
  const running = pkg.downloads.some((d) => isActive(d) || d.status === 'queued');
  const resumable = pkg.downloads.some((d) => d.status === 'paused' || d.status === 'failed');
  const extractPercent = useLive().extract.get(pkg.id);
  const proxyName = useProxyName(pkg.proxyId);
  const from = originLabel(pkg);
  const extract =
    pkg.extract === 'running'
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
            {extract && (
              <span style={{ color: pkg.extract === 'failed' ? 'var(--err)' : undefined }} title={localize(pkg.extractError) ?? undefined}>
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
              disabled={pkg.extract === 'running' || !pkg.downloads.every((d) => d.status === 'finished')}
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
      {pkg.extract === 'failed' && (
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
