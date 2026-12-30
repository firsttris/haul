import { useMutation, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { api, post, type SettingsView } from '../../api';
import { IconFolder } from '../../components/icons';
import { loadExpand, saveExpand } from '../../components/open-packages';
import * as m from '../../paraglide/messages';
import { Limits } from './Limits';

/** Desktop: the download folder, changed here; Haul's own folder for running downloads. */
function DesktopFolder({ data }: { data: SettingsView }) {
  const folder = data.downloadFolder!;
  const qc = useQueryClient();
  const [path, setPath] = useState<string | null>(null);
  const change = useMutation({
    mutationFn: (to: string | null) => api('/desktop/download-folder', { method: 'PUT', body: { path: to } }),
    onSuccess: () => {
      setPath(null);
      qc.invalidateQueries({ queryKey: ['settings'] });
      qc.invalidateQueries({ queryKey: ['files'] });
    },
  });
  const open = useMutation({ mutationFn: () => post('/desktop/open-folder') });
  const value = path ?? folder.path;
  function submit(e: FormEvent) {
    e.preventDefault();
    change.mutate(value);
  }
  const error = change.error ?? open.error;
  return (
    <form className="card" onSubmit={submit} aria-labelledby="folder-title">
      <h2 id="folder-title">{m.settings_folderTitle()}</h2>
      <div className="field">
        <label htmlFor="done-dir">{m.settings_folderLabel()}</label>
        <input
          id="done-dir"
          className="input mono"
          spellCheck={false}
          autoCapitalize="off"
          autoComplete="off"
          value={value}
          disabled={folder.fixed}
          aria-describedby="done-dir-help"
          onChange={(e) => setPath(e.target.value)}
        />
        <span className="help" id="done-dir-help">
          {folder.fixed ? m.settings_folderFixedHelp() : m.settings_folderHelp()}
        </span>
      </div>
      {error && (
        <div className="notice" role="alert">
          {error.message}
        </div>
      )}
      <div className="toolbar">
        <button type="button" className="btn small" onClick={() => open.mutate()} disabled={open.isPending}>
          <IconFolder size={16} />
          {m.settings_folderOpen()}
        </button>
        {!folder.fixed && folder.path !== folder.defaultPath && (
          <button type="button" className="btn small" onClick={() => change.mutate(null)} disabled={change.isPending} title={folder.defaultPath}>
            {m.settings_folderReset()}
          </button>
        )}
        <div className="spacer" />
        {!folder.fixed && (
          <button type="submit" className="btn primary small" disabled={change.isPending || value.trim() === folder.path}>
            {m.common_save()}
          </button>
        )}
      </div>
      <FolderRows rows={[[m.settings_tmpDir(), data.tmpDir]]} />
    </form>
  );
}

function FolderRows({ rows }: { rows: [string, string][] }) {
  return (
    <div className="list">
      {rows.map(([k, v]) => (
        <div className="list-row" key={k}>
          <div className="grow">
            <span className="title">{k}</span>
          </div>
          <span className="mono cell-mono">{v}</span>
        </div>
      ))}
    </div>
  );
}

/** Server: the folders come from the environment (Docker volumes); shown, not changed. */
function ServerFolders({ data }: { data: SettingsView }) {
  return (
    <section className="card" aria-labelledby="folder-title">
      <h2 id="folder-title">{m.settings_folderTitle()}</h2>
      <div className="card-sub">{m.settings_folderServerHelp()}</div>
      <FolderRows
        rows={[
          [m.settings_doneDir(), data.doneDir],
          [m.settings_tmpDir(), data.tmpDir],
        ]}
      />
    </section>
  );
}

/** How the Downloads page looks in this browser; holds at once, like the language. */
function ListView() {
  const [expand, setExpand] = useState(loadExpand);
  function change(on: boolean) {
    saveExpand(on);
    setExpand(on);
  }
  return (
    <section className="card" aria-labelledby="view-title">
      <h2 id="view-title">{m.settings_viewTitle()}</h2>
      <div className="field">
        <label className="checkbox">
          <input type="checkbox" checked={expand} aria-describedby="view-help" onChange={(e) => change(e.target.checked)} />
          {m.settings_viewExpand()}
        </label>
        <span className="help" id="view-help">
          {m.settings_viewExpandHelp()}
        </span>
      </div>
    </section>
  );
}

export function DownloadsSection({ data }: { data: SettingsView }) {
  return (
    <>
      <Limits />
      <ListView />
      {data.downloadFolder ? <DesktopFolder data={data} /> : <ServerFolders data={data} />}
    </>
  );
}
