import { useMutation, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { api, post, type SettingsView } from '../../api';
import { IconFolder } from '../../components/icons';
import { bytes } from '../../format';
import * as m from '../../paraglide/messages';
import { useSettingsForm } from './form';
import { SaveBar, SettingCheck } from './SaveBar';

function NumberField({
  id,
  label,
  help,
  value,
  min,
  max,
  onChange,
}: {
  id: string;
  label: string;
  help?: string;
  value: number;
  min: number;
  max?: number;
  onChange: (v: number) => void;
}) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input id={id} className="input mono" type="number" min={min} max={max} value={value} onChange={(e) => onChange(Number(e.target.value))} />
      {help && <span className="help">{help}</span>}
    </div>
  );
}

function Limits() {
  const form = useSettingsForm();
  const { s, set } = form;
  if (!s) return null;
  function submit(e: FormEvent) {
    e.preventDefault();
    form.save();
  }
  const limitHelp = s.speedLimitKib > 0 ? `${m.settings_limitHelp()} · ${s.speedLimitKib} KiB/s = ${bytes(s.speedLimitKib * 1024)}/s` : m.settings_limitHelp();
  return (
    <form className="card" onSubmit={submit} aria-labelledby="dl-title">
      <h2 id="dl-title">{m.settings_downloads()}</h2>
      <div className="grid-4">
        <NumberField id="par" label={m.settings_parallel()} value={s.maxParallel} min={1} max={20} onChange={(v) => set({ maxParallel: v })} />
        <NumberField
          id="conn"
          label={m.settings_connections()}
          value={s.connectionsPerFile}
          min={1}
          max={16}
          onChange={(v) => set({ connectionsPerFile: v })}
        />
        <NumberField id="limit" label={m.settings_limit()} help={limitHelp} value={s.speedLimitKib} min={0} onChange={(v) => set({ speedLimitKib: v })} />
        <NumberField id="retries" label={m.settings_retries()} value={s.maxRetries} min={0} max={50} onChange={(v) => set({ maxRetries: v })} />
      </div>
      <div className="checks">
        <SettingCheck form={form} name="verifyChecksums" label={m.settings_verifyChecksums()} />
      </div>
      <SaveBar form={form} />
    </form>
  );
}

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

export function DownloadsSection({ data }: { data: SettingsView }) {
  return (
    <>
      <Limits />
      {data.downloadFolder ? <DesktopFolder data={data} /> : <ServerFolders data={data} />}
    </>
  );
}
