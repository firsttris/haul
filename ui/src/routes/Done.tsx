import { useMutation, useQuery } from '@tanstack/react-query';
import { Link, useSearch } from '@tanstack/react-router';
import { type FormEvent, useEffect, useMemo, useRef, useState } from 'react';
import { api, type FileEntry, type FolderView, post } from '../api';
import { IconArchive, IconChevron, IconFolder, IconPlus, IconTrash } from '../components/icons';
import { PageHeader, useStats } from '../components/Layout';
import { doneDisk } from '../components/storage';
import { VirtualRows } from '../components/VirtualRows';
import { bytes, date } from '../format';
import { localize } from '../i18n';
import { useLive } from '../live';
import * as m from '../paraglide/messages';

type State = { label: string; tone: 'ok' | 'warn' | 'err' | 'muted' };

/** What the folder's state is, from Haul's point of view. */
function folderState(e: FileEntry, topLevel: boolean): State | null {
  if (!e.dir) return e.kind === 'archive' ? { label: m.done_stateArchive(), tone: 'muted' } : null;
  if (e.error) return { label: m.done_stateFailed(), tone: 'err' };
  const p = e.package;
  if (p?.extract === 'failed') return { label: m.done_stateFailed(), tone: 'err' };
  if (e.archives > 0 && p?.extract === 'done') return { label: m.done_stateLeft({ archives: m.done_archives({ n: e.archives }) }), tone: 'warn' };
  if (e.archives > 0) return { label: m.done_stateNotExtracted({ archives: m.done_archives({ n: e.archives }) }), tone: 'warn' };
  if (p) return { label: p.extract === 'done' ? m.done_stateExtracted() : m.done_stateFinished(), tone: 'ok' };
  return topLevel ? { label: m.done_stateForeign(), tone: 'muted' } : null;
}

const toneColor = { ok: 'var(--ok)', warn: 'var(--accent)', err: 'var(--err)', muted: 'var(--muted-2)' };

const displayPath = (p: string) => (p ? `${m.done_root()} / ${p.split('/').join(' / ')}` : m.done_root());

/** The path as links; nothing at the top level, where the one crumb would only repeat the title. */
function Breadcrumbs({ path }: { path: string }) {
  if (!path) return null;
  const parts = path.split('/');
  return (
    <nav className="crumbs" aria-label={m.done_pathAria()}>
      <Link to="/fertig" search={{ path: '' }} className="crumb">
        {m.done_root()}
      </Link>
      {parts.map((part, i) => {
        const to = parts.slice(0, i + 1).join('/');
        return (
          <span key={to} className="crumb-sep">
            /
            <Link to="/fertig" search={{ path: to }} className="crumb" aria-current={i === parts.length - 1 ? 'page' : undefined}>
              {part}
            </Link>
          </span>
        );
      })}
    </nav>
  );
}

/** A modal <dialog> that opens while `open` is true. */
function Modal({ open, onClose, labelledBy, children }: { open: boolean; onClose: () => void; labelledBy: string; children: React.ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) d.showModal();
    if (!open && d.open) d.close();
  }, [open]);
  return (
    <dialog ref={ref} className="dialog" onClose={onClose} aria-labelledby={labelledBy}>
      {open && children}
    </dialog>
  );
}

function NewFolderDialog({ open, parent, onClose }: { open: boolean; parent: string; onClose: () => void }) {
  const [name, setName] = useState('');
  const create = useMutation({
    mutationFn: () => post('/files/mkdir', { path: parent, name }),
    onSuccess: () => {
      setName('');
      onClose();
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    create.mutate();
  }
  return (
    <Modal open={open} onClose={onClose} labelledBy="mkdir-title">
      <form onSubmit={submit}>
        <h2 id="mkdir-title">{m.done_newFolder()}</h2>
        <div className="subtitle">{m.done_inFolder({ path: displayPath(parent) })}</div>
        <div className="field">
          <label htmlFor="new-folder">{m.common_name()}</label>
          <input id="new-folder" className="input" value={name} onChange={(e) => setName(e.target.value)} autoFocus required />
        </div>
        {create.error && (
          <div className="notice" role="alert">
            {create.error.message}
          </div>
        )}
        <div className="buttons">
          <button type="button" className="btn small" onClick={onClose}>
            {m.common_cancel()}
          </button>
          <button type="submit" className="btn small primary" disabled={create.isPending}>
            {m.done_create()}
          </button>
        </div>
      </form>
    </Modal>
  );
}

function MoveDialog({
  open,
  selected,
  current,
  onClose,
  onMoved,
}: {
  open: boolean;
  selected: FileEntry[];
  current: string;
  onClose: () => void;
  onMoved: () => void;
}) {
  const folders = useQuery({ queryKey: ['files', 'folders'], queryFn: () => api<string[]>('/files/folders'), enabled: open });
  const [dest, setDest] = useState('');
  const [filter, setFilter] = useState('');
  const [newName, setNewName] = useState('');
  useEffect(() => {
    if (open) {
      setDest(current);
      setFilter('');
      setNewName('');
    }
  }, [open, current]);
  // Nothing may go into itself or where it already is.
  const blocked = (f: string) => selected.some((s) => s.dir && (f === s.path || f.startsWith(`${s.path}/`)));
  const choices = ['', ...(folders.data ?? [])].filter((f) => !blocked(f) && (!filter || f.toLowerCase().includes(filter.toLowerCase())));
  const move = useMutation({
    mutationFn: async () => {
      let to = dest;
      if (newName.trim()) {
        to = (await post<{ path: string }>('/files/mkdir', { path: dest, name: newName })).path;
      }
      await post('/files/move', { paths: selected.map((s) => s.path), to });
    },
    onSuccess: () => {
      onMoved();
      onClose();
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    move.mutate();
  }
  const n = selected.length;
  return (
    <Modal open={open} onClose={onClose} labelledBy="move-title">
      <form onSubmit={submit}>
        <h2 id="move-title">{n === 1 ? m.done_moveOne({ name: selected[0].name }) : m.done_moveMany({ n })}</h2>
        <div className="field">
          <label htmlFor="move-filter">{m.done_targetFolder()}</label>
          <input
            id="move-filter"
            className="input"
            type="search"
            placeholder={m.done_searchFolders()}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
        </div>
        <div className="folder-list" role="radiogroup" aria-label={m.done_targetFolder()}>
          {choices.map((f) => (
            <label key={f || '/'} className={`folder-choice${dest === f ? ' on' : ''}`}>
              <input type="radio" name="dest" value={f} checked={dest === f} onChange={() => setDest(f)} />
              <IconFolder size={16} style={{ color: 'var(--accent)', flexShrink: 0 }} />
              <span>{f ? f.split('/').join(' / ') : m.done_topLevel()}</span>
            </label>
          ))}
        </div>
        <div className="field">
          <label htmlFor="move-new">{m.done_optionalNew()}</label>
          <input id="move-new" className="input" placeholder={m.done_newFolderName()} value={newName} onChange={(e) => setNewName(e.target.value)} />
          <span className="help">{m.done_target({ path: `${displayPath(dest)}${newName.trim() ? ` / ${newName.trim()}` : ''}` })}</span>
        </div>
        {move.error && (
          <div className="notice" role="alert">
            {move.error.message}
          </div>
        )}
        <div className="buttons">
          <button type="button" className="btn small" onClick={onClose}>
            {m.common_cancel()}
          </button>
          <button type="submit" className="btn small primary" disabled={move.isPending || (dest === current && !newName.trim())}>
            {m.done_move()}
          </button>
        </div>
      </form>
    </Modal>
  );
}

// biome-ignore lint/complexity/noExcessiveLinesPerFunction: longer before the check, split in a pull request of its own
export function DonePage() {
  const { path } = useSearch({ from: '/fertig' });
  const live = useLive();
  const stats = useStats().data;
  const view = useQuery({
    queryKey: ['files', path],
    queryFn: () => api<FolderView>(`/files?path=${encodeURIComponent(path)}`),
  });
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [dialog, setDialog] = useState<'none' | 'mkdir' | 'move'>('none');
  // Another folder clears the selection, while rendering (no effect, no extra pass).
  const [selectedIn, setSelectedIn] = useState(path);
  if (selectedIn !== path) {
    setSelectedIn(path);
    setSelected(new Set());
  }

  const data = view.data;
  const entries = useMemo(() => data?.entries ?? [], [data]);
  // Drop selections that no longer exist (deleted, moved).
  useEffect(() => {
    setSelected((sel) => new Set([...sel].filter((p) => entries.some((e) => e.path === p))));
  }, [entries]);
  const chosen = entries.filter((e) => selected.has(e.path));
  const here = live.extractPaths.get(path) ?? data?.extracting ?? undefined;
  const busy = (e: FileEntry) => live.extractPaths.has(e.path) || e.extracting != null || (!e.dir && here !== undefined);

  const act = useMutation({
    mutationFn: async (kind: 'extract' | 'delete-archives' | 'delete') => {
      const paths = chosen.map((e) => e.path);
      if (kind === 'extract') return post('/files/extract', { paths });
      if (kind === 'delete-archives') return post('/files/delete-archives', { paths: chosen.filter((e) => e.dir && e.archives > 0).map((e) => e.path) });
      return post('/files/delete', { paths });
    },
    // Clear the selection after an action, so the next one starts fresh.
    onSuccess: () => setSelected(new Set()),
    onSettled: () => view.refetch(),
  });

  /** Asks first; a cancelled question changes nothing, the selection included. */
  function confirmed(kind: 'delete-archives' | 'delete') {
    const question =
      kind === 'delete-archives'
        ? m.done_confirmDeleteArchives({ folders: chosen.filter((e) => e.dir && e.archives > 0).length })
        : chosen.length === 1
          ? m.done_confirmDeleteOne({ name: chosen[0].name, dir: String(chosen[0].dir) })
          : m.done_confirmDeleteMany({ n: chosen.length });
    if (confirm(question)) act.mutate(kind);
  }

  const toggle = (p: string) =>
    setSelected((sel) => {
      const next = new Set(sel);
      if (next.has(p)) next.delete(p);
      else next.add(p);
      return next;
    });
  const allSelected = entries.length > 0 && chosen.length === entries.length;
  /** Rows above the entries: the head, and in a folder the way up. */
  const above = path ? 2 : 1;
  const canExtract = chosen.some((e) => (e.dir ? e.archives > 0 : e.kind === 'archive')) && !chosen.some(busy);
  const canDeleteArchives = chosen.some((e) => e.dir && e.archives > 0) && !chosen.some(busy);
  const disk = doneDisk(stats?.storage ?? []);
  const total = entries.reduce((n, e) => n + e.size, 0);

  return (
    <>
      <PageHeader
        title={m.done_title()}
        subtitle={
          <>
            <span className="mono">{data ? [data.root.replace(/\/$/, ''), path].filter(Boolean).join('/') : ''}</span>
            {data && ` · ${m.done_entries({ n: entries.length })} · ${bytes(total)}`}
            {disk && ` · ${m.done_free({ amount: bytes(disk.free) })}`}
          </>
        }
      />
      <div className="content">
        <Breadcrumbs path={path} />

        <div className="toolbar files-toolbar" role="group" aria-label={m.done_actionsAria()}>
          {chosen.length === 0 ? (
            <span className="subtitle" style={{ fontSize: 13 }}>
              {m.done_selectHint()}
            </span>
          ) : (
            <>
              <strong style={{ fontSize: 14 }} role="status">
                {m.done_selected({ n: chosen.length })}
              </strong>
              <button type="button" className="btn small" disabled={!canExtract || act.isPending} onClick={() => act.mutate('extract')}>
                <IconArchive size={16} />
                {m.done_extract()}
              </button>
              <button type="button" className="btn small" disabled={chosen.some(busy)} onClick={() => setDialog('move')}>
                {m.done_moveEllipsis()}
              </button>
              {canDeleteArchives && (
                <button type="button" className="btn small" disabled={act.isPending} onClick={() => confirmed('delete-archives')}>
                  {m.done_deleteArchives()}
                </button>
              )}
              <button type="button" className="btn small danger" disabled={chosen.some(busy) || act.isPending} onClick={() => confirmed('delete')}>
                <IconTrash size={16} />
                {m.done_delete()}
              </button>
              <button type="button" className="btn small" onClick={() => setSelected(new Set())}>
                {m.done_clearSelection()}
              </button>
            </>
          )}
          <div className="spacer" />
          <button type="button" className="btn small" onClick={() => setDialog('mkdir')}>
            <IconPlus size={16} />
            {m.done_newFolder()}
          </button>
        </div>

        {view.error && (
          <div className="notice" role="alert">
            {view.error.message}
          </div>
        )}
        {act.error && (
          <div className="notice" role="alert">
            {act.error.message}
          </div>
        )}
        {here !== undefined && (
          <div className="notice info" role="status">
            {m.done_extractingHere({ pct: here })}
          </div>
        )}
        {data?.error && (
          <div className="notice" role="alert">
            {localize(data.error)}
          </div>
        )}

        <div className="table">
          {/* biome-ignore lint/a11y/noNoninteractiveTabindex: a region that scrolls sideways must be reachable by keyboard */}
          <div className="table-scroll" role="table" aria-label={m.done_listAria()} aria-rowcount={entries.length + above} tabIndex={0}>
            <div className="rowgroup" role="rowgroup">
              <div className="frow head" role="row" aria-rowindex={1}>
                <div role="columnheader">
                  <input
                    type="checkbox"
                    className="row-check"
                    aria-label={m.done_selectAll()}
                    checked={allSelected}
                    ref={(el) => {
                      if (el) el.indeterminate = chosen.length > 0 && !allSelected;
                    }}
                    onChange={() => setSelected(allSelected ? new Set() : new Set(entries.map((e) => e.path)))}
                    disabled={entries.length === 0}
                  />
                </div>
                <div role="columnheader">{m.common_name()}</div>
                <div role="columnheader">{m.done_colState()}</div>
                <div role="columnheader">{m.common_size()}</div>
                <div role="columnheader">{m.done_colModified()}</div>
              </div>
            </div>
            <div className="rowgroup" role="rowgroup">
              {path && (
                <div className="frow" role="row" aria-rowindex={2}>
                  <div role="cell" />
                  <div className="fname" role="cell">
                    <Link to="/fertig" search={{ path: path.split('/').slice(0, -1).join('/') }} className="link-btn">
                      <IconFolder size={16} style={{ color: 'var(--muted-2)' }} />
                      <span>..</span>
                    </Link>
                  </div>
                  <div role="cell" />
                  <div role="cell" />
                  <div role="cell" />
                </div>
              )}
              <VirtualRows
                items={entries}
                rowKey={(e) => e.path}
                height={{ wide: 52, narrow: 74 }}
                render={(e, i) => {
                  const state = folderState(e, path === '');
                  const progress = live.extractPaths.get(e.path) ?? e.extracting ?? undefined;
                  const error = localize(e.error ?? e.package?.extractError ?? null);
                  return (
                    <>
                      <div className={`frow${selected.has(e.path) ? ' selected' : ''}`} role="row" aria-rowindex={i + above + 1}>
                        <div role="cell">
                          <input
                            id={`pick-${e.path}`}
                            type="checkbox"
                            className="row-check"
                            aria-label={m.done_select({ name: e.name })}
                            checked={selected.has(e.path)}
                            onChange={() => toggle(e.path)}
                          />
                        </div>
                        <div className="fname" role="cell">
                          {e.dir ? (
                            <Link to="/fertig" search={{ path: e.path }} className="link-btn">
                              <IconFolder size={16} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                              <span>{e.name}</span>
                              <IconChevron size={12} open={false} />
                            </Link>
                          ) : (
                            <label className="file-label" htmlFor={`pick-${e.path}`} title={e.name}>
                              <span className="mono file-name">{e.name}</span>
                            </label>
                          )}
                        </div>
                        <div role="cell" className="fstate">
                          {progress !== undefined ? (
                            <div
                              className="progress"
                              role="progressbar"
                              aria-label={m.done_beingExtracted({ name: e.name })}
                              aria-valuenow={progress}
                              aria-valuemin={0}
                              aria-valuemax={100}
                            >
                              <div className="bar">
                                <div style={{ width: `${progress}%`, background: 'var(--accent)' }} />
                              </div>
                              <span className="pct">{progress} %</span>
                            </div>
                          ) : (
                            state && (
                              <span className="status" style={{ color: toneColor[state.tone] }} title={error ?? state.label}>
                                <span className="dot" style={{ background: toneColor[state.tone] }} />
                                <span>{state.label}</span>
                              </span>
                            )
                          )}
                        </div>
                        <div role="cell" className="cell-mono">
                          {bytes(e.size)}
                        </div>
                        <div role="cell" className="cell-mono">
                          {date(e.modified)}
                        </div>
                      </div>
                      {error && progress === undefined && (
                        <div className="pkg-error" role="row">
                          <span role="cell" aria-colspan={5}>
                            {error}
                          </span>
                        </div>
                      )}
                    </>
                  );
                }}
              />
            </div>
            {data && entries.length === 0 && (
              <div className="empty">
                <strong>{m.done_empty()}</strong>
                {path ? m.done_emptyFolder() : m.done_emptyRoot()}
              </div>
            )}
          </div>
        </div>
      </div>

      <NewFolderDialog open={dialog === 'mkdir'} parent={path} onClose={() => setDialog('none')} />
      <MoveDialog open={dialog === 'move'} selected={chosen} current={path} onClose={() => setDialog('none')} onMoved={() => setSelected(new Set())} />
    </>
  );
}
