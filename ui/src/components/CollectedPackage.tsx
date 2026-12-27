import { useMutation } from '@tanstack/react-query';
import { memo, useEffect, useRef, useState } from 'react';
import { api, fetcherOf, type Package, post } from '../api';
import { bytes } from '../format';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';
import { partialArchives } from './archive';
import { IconChevron, IconPlay, IconRefresh, IconTrash } from './icons';
import { MirrorBadge } from './MirrorBadge';
import { sourceName } from './origin';
import { ProxyPicker } from './ProxyPicker';
import { describe, toneColor } from './status';
import { removeChecked } from './unchecked';
import { VirtualRows } from './VirtualRows';

// Unchecked files per package (components/unchecked): everything starts checked (like JD's
// Linkgrabber), so "start" without touching a checkbox loads the whole package.

/** Starts the checked files of a package; all checked: the whole package. */
export function startPackage(pkg: Package, unchecked: Set<number>) {
  const checked = pkg.downloads.filter((d) => !unchecked.has(d.id));
  if (checked.length === pkg.downloads.length) return post(`/packages/${pkg.id}/start`);
  return post(`/packages/${pkg.id}/start`, { downloadIds: checked.map((d) => d.id) });
}

/** Drawn again only when its own package or view changes: ticking a file must not draw hundreds. */
// biome-ignore lint/complexity/noExcessiveLinesPerFunction: longer before the check, split in a pull request of its own
export const CollectedPackage = memo(function CollectedPackage({
  pkg,
  unchecked,
  onUnchecked,
  open,
  onToggle,
  crowded,
}: {
  pkg: Package;
  unchecked: Set<number>;
  onUnchecked: (id: number, s: Set<number>) => void;
  open: boolean;
  onToggle: (id: number) => void;
  /** The packages on the page have too many links to draw them all. */
  crowded: boolean;
}) {
  const setUnchecked = (s: Set<number>) => onUnchecked(pkg.id, s);
  const [name, setName] = useState(pkg.name);
  const [targetDir, setTargetDir] = useState(pkg.targetDir);
  const last = useRef<number | null>(null);
  // Each field follows the server on its own: a new folder must not reset a name being typed.
  useEffect(() => setName(pkg.name), [pkg.name]);
  useEffect(() => setTargetDir(pkg.targetDir), [pkg.targetDir]);

  const save = useMutation({ mutationFn: (body: object) => api(`/packages/${pkg.id}`, { method: 'PATCH', body }) });
  const act = useMutation({ mutationFn: (path: string) => post(path) });
  const start = useMutation({ mutationFn: () => startPackage(pkg, unchecked), onSuccess: () => setUnchecked(new Set()) });
  const remove = useMutation({ mutationFn: () => api(`/packages/${pkg.id}`, { method: 'DELETE' }) });
  const removeOne = useMutation({ mutationFn: (id: number) => api(`/downloads/${id}`, { method: 'DELETE' }) });
  const removePicked = useMutation({
    mutationFn: () => removeChecked(pkg.downloads, unchecked, (id) => api(`/downloads/${id}`, { method: 'DELETE' })),
    // What is left is what the user wants: checked again, ready to start.
    onSuccess: () => {
      last.current = null;
      setUnchecked(new Set());
    },
  });
  const failed = [start, save, act, remove, removeOne, removePicked].find((x) => x.error)?.error;

  const total = pkg.downloads.reduce((n, d) => n + (d.size ?? 0), 0);
  const offline = pkg.downloads.filter((d) => d.online === 'offline').length;
  const checked = pkg.downloads.filter((d) => !unchecked.has(d.id));
  const allChecked = checked.length === pkg.downloads.length;
  const startable = checked.filter((d) => d.online !== 'offline').length;
  const online = pkg.downloads.length - offline;
  const partial = partialArchives(pkg.downloads, unchecked);

  /** Click (or shift-click for the range since the last click) flips the files' checkboxes. */
  function toggle(i: number, range: boolean) {
    const on = unchecked.has(pkg.downloads[i].id);
    const from = range && last.current !== null ? Math.min(last.current, i) : i;
    const to = range && last.current !== null ? Math.max(last.current, i) : i;
    const next = new Set(unchecked);
    for (const { id } of pkg.downloads.slice(from, to + 1)) {
      if (on) next.delete(id);
      else next.add(id);
    }
    last.current = i;
    setUnchecked(next);
  }

  /** One link is pasted again in a moment; a whole package is asked about. */
  function discard() {
    const n = pkg.downloads.length;
    if (n <= 1 || confirm(m.collector_confirmDiscard({ name: pkg.name, n }))) remove.mutate();
  }

  function discardChecked() {
    const n = checked.length;
    if (n <= 1 || confirm(m.collector_confirmRemoveChecked({ name: pkg.name, n }))) removePicked.mutate();
  }

  const startButton = (
    <button
      type="button"
      className="btn primary small"
      aria-describedby={open ? undefined : `head-${pkg.id}`}
      disabled={startable === 0 || start.isPending || removePicked.isPending}
      onClick={() => start.mutate()}
    >
      <IconPlay size={16} />
      {!allChecked ? m.collector_startSome({ n: startable, total: online }) : offline > 0 ? m.collector_startN({ n: startable }) : m.collector_start()}
    </button>
  );

  return (
    <section className="card" aria-label={m.collector_packageAria({ name: pkg.name })}>
      <div className="collected-head">
        <button type="button" className="icon-btn toggle" aria-expanded={open} aria-label={m.pkg_toggle({ name: pkg.name })} onClick={() => onToggle(pkg.id)}>
          <IconChevron size={14} strokeWidth={2.5} open={open} />
        </button>
        {open ? (
          <div className="meta grow">
            {sourceName(pkg.source)}
            {pkg.category && ` · ${pkg.category}`}
            {pkg.sourcePage && (
              <>
                {' '}
                {m.collector_from()} <span className="mono">{pkg.sourcePage}</span>
              </>
            )}
            {' · '}
            {m.common_files({ n: pkg.downloads.length })} · {bytes(total)}
            {pkg.hasPasswords && ` · ${m.collector_withPassword()}`}
            {offline > 0 && <span style={{ color: 'var(--err)' }}> · {m.collector_offline({ n: offline })}</span>}
          </div>
        ) : (
          <>
            <h2 id={`head-${pkg.id}`} title={pkg.name}>
              {pkg.name}
            </h2>
            <div className="meta">
              {m.common_files({ n: pkg.downloads.length })} · {bytes(total)}
              {offline > 0 && <span style={{ color: 'var(--err)' }}> · {m.collector_offline({ n: offline })}</span>} ·{' '}
              {m.collector_checkedOf({ n: checked.length, total: pkg.downloads.length })}
            </div>
            <button
              type="button"
              className="icon-btn"
              aria-label={m.collector_discard()}
              aria-describedby={`head-${pkg.id}`}
              title={m.collector_discard()}
              disabled={remove.isPending}
              onClick={discard}
            >
              <IconTrash size={16} />
            </button>
            {startButton}
          </>
        )}
      </div>
      {open && (
        <>
          <div className="grid-2">
            <div className="field">
              <label htmlFor={`name-${pkg.id}`}>{m.collector_packageName()}</label>
              <input
                id={`name-${pkg.id}`}
                className="input"
                value={name}
                onChange={(e) => setName(e.target.value)}
                onBlur={() => name !== pkg.name && save.mutate({ name })}
              />
            </div>
            <div className="field">
              <label htmlFor={`dir-${pkg.id}`}>{m.collector_target()}</label>
              <input
                id={`dir-${pkg.id}`}
                className="input mono"
                value={targetDir}
                onChange={(e) => setTargetDir(e.target.value)}
                onBlur={() => targetDir !== pkg.targetDir && save.mutate({ targetDir })}
              />
            </div>
          </div>
          <ProxyPicker id={`proxy-${pkg.id}`} value={pkg.proxyId ?? 0} onChange={(proxy) => save.mutate({ proxy })} />
          <div className="list">
            {pkg.downloads.length > 1 && (
              <label className="list-row pick-all">
                <input
                  type="checkbox"
                  className="row-check"
                  checked={allChecked}
                  ref={(el) => {
                    if (el) el.indeterminate = checked.length > 0 && !allChecked;
                  }}
                  onChange={() => {
                    last.current = null;
                    setUnchecked(allChecked ? new Set(pkg.downloads.map((d) => d.id)) : new Set());
                  }}
                />
                <span className="grow">
                  <span className="title">{m.collector_checkAll()}</span>
                </span>
                <span className="subtitle" style={{ fontSize: 13 }}>
                  {m.collector_checkedOf({ n: checked.length, total: pkg.downloads.length })}
                </span>
              </label>
            )}
            <VirtualRows
              items={pkg.downloads}
              rowKey={(d) => d.id}
              height={{ wide: 69, narrow: 93 }}
              crowded={crowded}
              render={(d, i) => {
                const s = describe(d);
                const on = !unchecked.has(d.id);
                return (
                  // biome-ignore lint/a11y/noStaticElementInteractions: the row is a bigger mouse target for its checkbox
                  // biome-ignore lint/a11y/useKeyWithClickEvents: the keyboard uses the checkbox in the row
                  <div className={`list-row pick${on ? '' : ' unchecked'}`} onClick={(e) => toggle(i, e.shiftKey)}>
                    <input
                      type="checkbox"
                      className="row-check"
                      aria-label={m.collector_include({ name: d.name })}
                      checked={on}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggle(i, e.shiftKey);
                      }}
                      onChange={() => {}}
                    />
                    <div className="grow">
                      <div className="name-with-badge">
                        <span className="cell-name">
                          {d.subdir && <span className="cell-dir">{d.subdir}/</span>}
                          {d.name}
                        </span>
                        <MirrorBadge d={d} />
                      </div>
                      <span className="sub mono" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                        {d.url}
                      </span>
                    </div>
                    <span className="pill">{fetcherOf(d)}</span>
                    <span className="cell-mono pick-size">{bytes(d.size)}</span>
                    <div className="status pick-status" style={{ color: toneColor[s.tone].color }} title={localize(d.error) ?? s.label}>
                      <span className="dot" style={{ background: toneColor[s.tone].color }} />
                      <span>{s.label}</span>
                    </div>
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={m.common_remove({ name: d.name })}
                      title={m.common_remove({ name: d.name })}
                      onClick={(e) => {
                        e.stopPropagation();
                        removeOne.mutate(d.id);
                      }}
                    >
                      <IconTrash size={16} />
                    </button>
                  </div>
                );
              }}
            />
          </div>
        </>
      )}
      {partial.map((a) => (
        <div className="notice" role="status" key={a.label}>
          {m.collector_partialArchive({ name: a.label, n: a.checked, total: a.total })}{' '}
          <button
            type="button"
            className="btn small"
            onClick={() => {
              const next = new Set(unchecked);
              for (const id of a.ids) next.delete(id);
              setUnchecked(next);
            }}
          >
            {m.collector_checkAllParts()}
          </button>
        </div>
      ))}
      {failed && (
        <div className="notice" role="alert">
          {localize(failed.message)}
        </div>
      )}
      {open && (
        <div className="toolbar">
          <button type="button" className="btn small" onClick={() => act.mutate(`/packages/${pkg.id}/check`)}>
            <IconRefresh size={16} />
            {m.collector_check()}
          </button>
          <button type="button" className="btn small danger" onClick={discard}>
            <IconTrash size={16} />
            {m.collector_discard()}
          </button>
          {checked.length > 0 && !allChecked && (
            <button type="button" className="btn small danger" disabled={removePicked.isPending || start.isPending} onClick={discardChecked}>
              <IconTrash size={16} />
              {m.collector_removeSome({ n: checked.length, total: pkg.downloads.length })}
            </button>
          )}
          <div className="spacer" />
          {startButton}
        </div>
      )}
    </section>
  );
});
