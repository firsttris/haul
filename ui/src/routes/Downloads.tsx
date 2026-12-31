import { useMutation } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { createColumnHelper, createExpandedRowModel, flexRender, rowExpandingFeature, tableFeatures, useTable } from '@tanstack/react-table';
import { useEffect, useMemo, useRef, useState } from 'react';
import { api, type Download, fetcherOf, type Package, post } from '../api';
import { AddLinksToPackage } from '../components/AddLinksToPackage';
import { useCaptchas } from '../components/Captchas';
import { drawCell } from '../components/cell';
import { pruneCollapsed, toggled } from '../components/collapsed';
import { EditPackage } from '../components/EditPackage';
import { queueEta } from '../components/eta';
import { fileName, isCalled } from '../components/file-name';
import { HashBadge } from '../components/HashBadge';
import { IconPause, IconPencil, IconPlay, IconPlus, IconX } from '../components/icons';
import { NOT_YET, PageHeader, usePackages, useSettings, useStats } from '../components/Layout';
import { MirrorBadge } from '../components/MirrorBadge';
import { loadExpand, openRows, toggledRow } from '../components/open-packages';
import { ANY_ORIGIN, hasOrigin, originOptions } from '../components/origin';
import { COLUMNS, PackageRow } from '../components/PackageRow';
import { progressOf } from '../components/package-total';
import { RenameFile } from '../components/RenameFile';
import { Select } from '../components/Select';
import { SelectionBar } from '../components/SelectionBar';
import { SpeedTotal, useSpeedSwitch } from '../components/SpeedTotal';
import { StatCards } from '../components/StatCards';
import { StatusCell } from '../components/StatusCell';
import { type MoveTo, movesOf, removePackages } from '../components/selection';
import { describe, diskFull, isActive, isWaiting, toneColor, waitingByLink } from '../components/status';
import { VirtualRows } from '../components/VirtualRows';
import { bytes, duration, percent, speed } from '../format';
import { localize, pickMsg } from '../i18n';
import { useLive } from '../live';
import { msgGroup } from '../msg-groups';
import * as m from '../paraglide/messages';

type Filter = 'all' | 'active' | 'waiting' | 'finished' | 'failed';

type PackageRows = { kind: 'pkg'; pkg: Package; children: Row[]; asked: boolean };
type Row = PackageRows | { kind: 'dl'; d: Download };

const filters: { id: Filter; test: (d: Download) => boolean }[] = [
  { id: 'all', test: () => true },
  { id: 'active', test: isActive },
  { id: 'waiting', test: isWaiting },
  { id: 'finished', test: (d) => d.status === 'finished' },
  { id: 'failed', test: (d) => d.status === 'failed' },
];

// TanStack Table 9 exposes only the features registered here: packages expand into their downloads.
const features = tableFeatures({ rowExpandingFeature, expandedRowModel: createExpandedRowModel() });
const col = createColumnHelper<typeof features, Row>();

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
  const [editing, setEditing] = useState<Package | null>(null);
  const [renaming, setRenaming] = useState<Download | null>(null);
  const [adding, setAdding] = useState<Package | null>(null);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const list = useRef<HTMLDivElement>(null);
  const [expand] = useState(loadExpand);
  // By hand, open or closed
  const [chosen, setChosen] = useState<Map<number, boolean>>(new Map());

  const action = useMutation({ mutationFn: ({ path, body }: { path: string; body?: unknown }) => post(path, body) });
  const remove = useMutation({ mutationFn: (path: string) => api(path, { method: 'DELETE' }) });
  // Only what the filter shows: the finished packages of a program are not cleared with one's own.
  const clear = useMutation({
    mutationFn: () => {
      const downloadIds = shown.filter((d) => d.status === 'finished').map((d) => d.id);
      return post('/downloads/clear-finished', origin === ANY_ORIGIN ? undefined : { downloadIds });
    },
  });

  const all = packages.flatMap((p) => p.downloads);
  const shown = packages.filter((p) => hasOrigin(p, origin)).flatMap((p) => p.downloads);
  const counts = Object.fromEntries(filters.map((f) => [f.id, shown.filter(f.test).length])) as Record<Filter, number>;
  const origins = originOptions(packages, origin);

  const rows = useMemo<PackageRows[]>(() => {
    const test = filters.find((f) => f.id === filter)!.test;
    const q = search.trim().toLowerCase();
    return packages
      .filter((pkg) => hasOrigin(pkg, origin))
      .map((pkg) => ({
        kind: 'pkg' as const,
        pkg,
        children: pkg.downloads.filter((d) => test(d) && (!q || isCalled(d, q) || pkg.name.toLowerCase().includes(q))).map((d) => ({ kind: 'dl' as const, d })),
        asked: filter === 'failed' || !pkg.name.toLowerCase().includes(q),
      }))
      .filter((r) => r.children.length > 0);
  }, [packages, filter, search, origin]);
  const expanded = useMemo(() => openRows(rows, chosen, expand), [rows, chosen, expand]);

  const columns = useMemo(
    // biome-ignore lint/complexity/noExcessiveLinesPerFunction: longer before the check, split in a pull request of its own
    () => [
      col.display({
        id: 'name',
        header: m.common_name(),
        cell: ({ row }) =>
          row.original.kind === 'dl' && (
            <div className="name-with-badge">
              <div className="cell-name" title={[...new Set([fileName(row.original.d), row.original.d.name]), row.original.d.url].join('\n')}>
                {row.original.d.subdir && <span className="cell-dir">{row.original.d.subdir}/</span>}
                {fileName(row.original.d)}
              </div>
              <MirrorBadge d={row.original.d} />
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
              aria-label={m.downloads_progressOf({ name: fileName(d) })}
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
        cell: ({ row }) => row.original.kind === 'dl' && <StatusCell d={row.original.d} waiting={captchaLinks} live={live.items.get(row.original.d.id)} />,
      }),
      col.display({
        id: 'actions',
        header: () => <span className="sr-only">{m.common_actions()}</span>,
        cell: ({ row }) => {
          if (row.original.kind !== 'dl') return null;
          const d = row.original.d;
          const running = isActive(d) || d.status === 'queued';
          const canResume = d.status === 'paused' || d.status === 'failed';
          const name = fileName(d);
          const toggleLabel = running ? m.common_pause({ name }) : m.common_resume({ name });
          return (
            <div className="actions">
              {d.status !== 'finished' && d.status !== 'crawling' && (
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={m.downloads_rename({ name })}
                  title={m.downloads_rename({ name })}
                  onClick={() => setRenaming(d)}
                >
                  <IconPencil size={16} />
                </button>
              )}
              <button
                type="button"
                className="icon-btn"
                aria-label={toggleLabel}
                title={toggleLabel}
                disabled={!running && !canResume}
                onClick={() => action.mutate({ path: `/downloads/${d.id}/${running ? 'pause' : 'resume'}` })}
              >
                {running ? <IconPause size={16} /> : <IconPlay size={16} />}
              </button>
              <button
                type="button"
                className="icon-btn"
                aria-label={m.common_remove({ name })}
                title={m.common_remove({ name })}
                onClick={() => {
                  // A finished download only leaves the list; one that is still loading loses its progress
                  if (d.status === 'finished' || confirm(m.downloads_confirmRemove({ name }))) remove.mutate(`/downloads/${d.id}`);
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

  const speedSwitch = useSpeedSwitch();

  // Only what the list shows: nothing happens to a package that a filter hides. Removed, or changed so
  // that the filter hides it, it does not come back selected later.
  const kept = pruneCollapsed(
    selected,
    rows.map((r) => r.pkg),
  );
  if (kept !== selected) setSelected(kept);
  const picked = rows.filter((r) => kept.has(r.pkg.id)).map((r) => r.pkg);
  // The bar goes with the selection, and with it the button that had the focus.
  const bar = picked.length > 0;
  useEffect(() => {
    if (!bar) return;
    return () => {
      if (document.activeElement === document.body) list.current?.focus({ preventScroll: true });
    };
  }, [bar]);
  const allPicked = rows.length > 0 && picked.length === rows.length;
  const pickAll = () => setSelected(new Set(rows.map((r) => r.pkg.id)));
  const move = useMutation({ mutationFn: (to: MoveTo) => post('/packages/move', { ids: picked.map((p) => p.id), to }) });
  const removePicked = useMutation({
    mutationFn: (pkgs: Package[]) => removePackages(pkgs, (id) => api(`/packages/${id}`, { method: 'DELETE' })),
  });
  function confirmRemove() {
    const files = picked.reduce((n, p) => n + p.downloads.length, 0);
    const question =
      picked.length === 1
        ? m.downloads_confirmRemovePackage({ name: picked[0].name, n: files })
        : m.downloads_confirmRemovePackages({ packages: picked.length, n: files });
    if (confirm(question)) removePicked.mutate(picked);
  }

  /** After a dialog: the row it was opened from may be gone, filtered out or no longer drawn. */
  function keepFocus() {
    const at = document.activeElement;
    if (at === document.body || at?.closest('dialog')) list.current?.focus({ preventScroll: true });
  }

  const table = useTable({
    features,
    data: rows,
    columns,
    state: { expanded },
    // The table resets the expanded rows whenever the data changes, i.e. on every SSE update; the
    // row ids are stable (getRowId), so keep what the user opened and closed (#56).
    autoResetExpanded: false,
    getSubRows: (r) => (r.kind === 'pkg' ? r.children : undefined),
    getRowId: (r) => (r.kind === 'pkg' ? `p${r.pkg.id}` : `d${r.d.id}`),
  });

  const wholeQueue = filter === 'all' && !search.trim() && origin === ANY_ORIGIN;
  const active = all.filter(isActive).length;
  const noRoom = diskFull(all);
  const waiting = all.filter((d) => d.status === 'queued').length;
  const failed = all.filter((d) => d.status === 'failed').length;
  const anyRunning = all.some((d) => isActive(d) || d.status === 'queued');
  // Failed ones are retried one by one or per package.
  const resumable = all.some((d) => d.status === 'paused');

  return (
    <>
      <PageHeader title={m.downloads_title()} subtitle={isPending ? NOT_YET : m.downloads_subtitle({ active, queued: waiting, failed })}>
        <SpeedTotal change={speedSwitch} eta={queueEta(packages, live.items, live.totalSpeed)} />
        <button
          type="button"
          className="btn"
          disabled={!anyRunning && !resumable}
          onClick={() => action.mutate({ path: anyRunning ? '/downloads/pause-all' : '/downloads/resume-all' })}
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
        {Object.entries({ action, clear, remove, move, removePicked, speedSwitch }).map(
          ([name, { error }]) =>
            error && (
              <div key={name} className="notice" role="alert">
                {error.message}
              </div>
            ),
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
        <StatCards
          stats={stats}
          counts={isPending ? undefined : { active, queued: waiting, paused: all.filter((d) => d.status === 'paused').length, failed }}
        />

        <SelectionBar
          selected={picked.length}
          moves={movesOf(packages, new Set(picked.map((p) => p.id)), wholeQueue)}
          busy={move.isPending || removePicked.isPending}
          onMove={(to) => move.mutate(to)}
          onRemove={confirmRemove}
          onSelectAll={allPicked ? undefined : pickAll}
          onClear={() => setSelected(new Set())}
        >
          <div className="toolbar" role="group" aria-label={m.downloads_filterAria()}>
            {filters.map((f) => (
              <button
                key={f.id}
                type="button"
                className={`chip${filter === f.id ? ' on' : ''}${f.id === 'failed' && counts.failed ? ' err' : ''}`}
                aria-pressed={filter === f.id}
                onClick={() => setFilter(f.id)}
              >
                {pickMsg(msgGroup.downloads_filters, f.id)} {!isPending && counts[f.id]}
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
        </SelectionBar>

        <div className="table">
          <div
            ref={list}
            className="table-scroll"
            role="table"
            aria-label={m.downloads_listAria()}
            aria-rowcount={table.getRowModel().rows.length + 1}
            // biome-ignore lint/a11y/noNoninteractiveTabindex: a region that scrolls sideways must be reachable by keyboard
            tabIndex={0}
          >
            <div className="rowgroup" role="rowgroup">
              <div className="trow head" role="row" aria-rowindex={1}>
                {table.getHeaderGroups()[0].headers.map((h) => (
                  <div key={h.id} role="columnheader" className={`col-${h.column.id}`}>
                    {h.column.id === 'name' && (
                      <input
                        type="checkbox"
                        className="row-check"
                        aria-label={m.done_selectAll()}
                        checked={allPicked}
                        ref={(el) => {
                          if (el) el.indeterminate = picked.length > 0 && !allPicked;
                        }}
                        onChange={() => (allPicked ? setSelected(new Set()) : pickAll())}
                        disabled={rows.length === 0}
                      />
                    )}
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
                      waiting={captchaLinks}
                      place={wholeQueue ? { first: row.original.pkg === packages[0], last: row.original.pkg === packages.at(-1) } : undefined}
                      selected={selected.has(row.original.pkg.id)}
                      onSelect={() => row.original.kind === 'pkg' && setSelected(toggled(selected, row.original.pkg.id))}
                      open={row.getIsExpanded()}
                      onToggle={() => row.original.kind === 'pkg' && setChosen(toggledRow(row.original, chosen, expand))}
                      onAction={(path, body) => action.mutate({ path, body })}
                      onEdit={() => row.original.kind === 'pkg' && setEditing(row.original.pkg)}
                      onAddLinks={() => row.original.kind === 'pkg' && setAdding(row.original.pkg)}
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
                            {drawCell(cell.column.columnDef.cell, cell.getContext())}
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

      <EditPackage
        pkg={editing}
        onClose={() => {
          setEditing(null);
          keepFocus();
        }}
      />

      <RenameFile
        file={renaming}
        onClose={() => {
          setRenaming(null);
          keepFocus();
        }}
      />

      <AddLinksToPackage pkg={adding} onClose={() => setAdding(null)} />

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
