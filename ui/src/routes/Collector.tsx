import { useMutation } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { type FormEvent, useEffect, useState } from 'react';
import { type Package, post } from '../api';
import { CollectedPackage, startPackage } from '../components/CollectedPackage';
import { loadCollapsed, pruneCollapsed, saveCollapsed, toggled } from '../components/collapsed';
import { IconPlay } from '../components/icons';
import { PageHeader, usePackages } from '../components/Layout';
import { ProxyPicker } from '../components/ProxyPicker';
import { loadUnchecked, pruneUnchecked, saveUnchecked, startChecked, type Unchecked } from '../components/unchecked';
import { VirtualRows } from '../components/VirtualRows';
import * as m from '../paraglide/messages';

function AddLinksForm() {
  const navigate = useNavigate();
  const [links, setLinks] = useState('');
  const [packageName, setPackageName] = useState('');
  const [targetDir, setTargetDir] = useState('');
  // One password for the protected download and the archive; the server uses it as both.
  const [password, setPassword] = useState('');
  const [start, setStart] = useState(false);
  // null: the default profile of the settings.
  const [proxy, setProxy] = useState<number | null>(null);
  const add = useMutation({
    mutationFn: () => post<{ packageId: number }>('/links', { links, packageName, targetDir, password, start, proxy: proxy ?? undefined }),
    onSuccess: () => {
      setLinks('');
      setPackageName('');
      setTargetDir('');
      setPassword('');
      if (start) navigate({ to: '/' });
    },
  });
  const count = links.split(/\s+/).filter((l) => /^https?:\/\//.test(l)).length;

  function submit(e: FormEvent) {
    e.preventDefault();
    add.mutate();
  }

  return (
    <form className="card" onSubmit={submit}>
      <h2>{m.collector_paste()}</h2>
      <div className="field">
        <label htmlFor="links">{m.collector_linksLabel()}</label>
        <textarea
          id="links"
          className="textarea"
          placeholder={m.collector_linksPlaceholder()}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          value={links}
          onChange={(e) => setLinks(e.target.value)}
          required
        />
      </div>
      <div className="grid-2">
        <div className="field">
          <label htmlFor="pkg">{m.collector_packageName()}</label>
          <input
            id="pkg"
            className="input"
            placeholder={m.collector_packageNamePlaceholder()}
            value={packageName}
            onChange={(e) => setPackageName(e.target.value)}
          />
        </div>
        <div className="field">
          <label htmlFor="dir">{m.collector_targetDir()}</label>
          <input id="dir" className="input" placeholder={m.collector_targetDirPlaceholder()} value={targetDir} onChange={(e) => setTargetDir(e.target.value)} />
        </div>
      </div>
      <div className="field">
        <label htmlFor="pw">{m.collector_password()}</label>
        <input
          id="pw"
          className="input"
          autoComplete="off"
          placeholder={m.collector_passwordPlaceholder()}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
        <span className="help">{m.collector_passwordHelp()}</span>
      </div>
      <ProxyPicker id="proxy" value={proxy} onChange={setProxy} />
      {add.error && (
        <div className="notice" role="alert">
          {add.error.message}
        </div>
      )}
      <div className="toolbar">
        <label className="checkbox">
          <input type="checkbox" checked={start} onChange={(e) => setStart(e.target.checked)} />
          {m.collector_startNow()}
        </label>
        <div className="spacer" />
        <button type="submit" className="btn primary" disabled={add.isPending || count === 0}>
          {count > 0 ? m.collector_addN({ n: count }) : m.collector_add()}
        </button>
      </div>
    </form>
  );
}

export function CollectorPage() {
  const { data: packages = [], isSuccess } = usePackages('collector');
  // Kept in this browser, so a reload does not check everything again.
  const [unchecked, setUnchecked] = useState<Unchecked>(loadUnchecked);
  useEffect(() => saveUnchecked(unchecked), [unchecked]);
  const [collapsed, setCollapsed] = useState<Set<number>>(loadCollapsed);
  useEffect(() => saveCollapsed(collapsed), [collapsed]);
  // Started, discarded or deleted: forget their view (only once the list is loaded).
  useEffect(() => {
    if (!isSuccess) return;
    setUnchecked((prev) => pruneUnchecked(prev, packages));
    setCollapsed((prev) => pruneCollapsed(prev, packages));
  }, [isSuccess, packages]);
  const uncheckedOf = (p: Package) => unchecked.get(p.id) ?? new Set<number>();
  const someUnchecked = packages.some((p) => p.downloads.some((d) => uncheckedOf(p).has(d.id)));
  const startAll = useMutation({
    // Only what was started is forgotten: a package left out stays unchecked.
    mutationFn: () => startChecked(packages, unchecked, startPackage, (id) => setUnchecked((prev) => new Map([...prev].filter(([p]) => p !== id)))),
  });
  const allCollapsed = packages.every((p) => collapsed.has(p.id));
  const links = packages.reduce((n, p) => n + p.downloads.length, 0);
  // Of the usual package, until it has been measured: its head and fields, and the rows of its files.
  const openLinks = packages.reduce((n, p) => n + (collapsed.has(p.id) ? 0 : p.downloads.length), 0);
  const openShare = packages.filter((p) => !collapsed.has(p.id)).length / packages.length;
  const height = {
    wide: Math.round(96 + openShare * 240 + (openLinks / packages.length) * 69),
    narrow: Math.round(120 + openShare * 300 + (openLinks / packages.length) * 93),
  };
  return (
    <>
      <PageHeader title={m.collector_title()} subtitle={m.collector_subtitle({ packages: packages.length, links })}>
        {packages.length > 0 && (
          <button type="button" className="btn primary" onClick={() => startAll.mutate()} disabled={startAll.isPending}>
            <IconPlay size={16} />
            {someUnchecked ? m.collector_startChecked() : m.collector_startAll()}
          </button>
        )}
      </PageHeader>
      <div className="content">
        {startAll.error && (
          <div className="notice" role="alert">
            {startAll.error.message}
          </div>
        )}
        <AddLinksForm />
        {packages.length > 1 && (
          <div className="toolbar">
            <div className="spacer" />
            <button type="button" className="btn small" onClick={() => setCollapsed(allCollapsed ? new Set() : new Set(packages.map((p) => p.id)))}>
              {allCollapsed ? m.collector_expandAll() : m.collector_collapseAll()}
            </button>
          </div>
        )}
        <div className="packages">
          <VirtualRows
            items={packages}
            rowKey={(p) => p.id}
            height={height}
            render={(p) => (
              <CollectedPackage
                pkg={p}
                links={links}
                unchecked={uncheckedOf(p)}
                setUnchecked={(s) => setUnchecked((prev) => new Map(prev).set(p.id, s))}
                open={!collapsed.has(p.id)}
                onToggle={() => setCollapsed((prev) => toggled(prev, p.id))}
              />
            )}
          />
        </div>
      </div>
    </>
  );
}
