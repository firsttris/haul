import { useMutation, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useRef, useState } from 'react';
import { post } from '../api';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';

function download(file: unknown) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(file, null, 2)], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = `haul-backup-${new Date().toLocaleDateString('sv')}.json`;
  link.click();
  URL.revokeObjectURL(url);
}

type PasswordProps = { id: string; label: string; help: string; autoComplete: string; minLength?: number; value: string; onChange: (value: string) => void };

function PasswordField({ id, label, help, onChange, ...input }: PasswordProps) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input id={id} className="input" type="password" required aria-describedby={`${id}-help`} {...input} onChange={(e) => onChange(e.target.value)} />
      <span id={`${id}-help`} className="help">
        {help}
      </span>
    </div>
  );
}

function ErrorNotice({ error }: { error: Error | null }) {
  if (!error) return null;
  return (
    <div className="notice" role="alert">
      {error.message}
    </div>
  );
}

/** `own`: Haul has a password, which then also protects the file. */
function SaveBackup({ own }: { own: boolean }) {
  const [password, setPassword] = useState('');
  const save = useMutation({
    mutationFn: () => post<{ file: unknown; unreadable: string[] }>('/backup', { password }),
    onSuccess: (r) => {
      download(r.file);
      setPassword('');
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="backup-title">
      <h2 id="backup-title">{m.backup_title()}</h2>
      <div className="card-sub">{m.backup_intro()}</div>
      <div className="grid-2">
        <PasswordField
          id="backup-password"
          label={own ? m.backup_password() : m.backup_newPassword()}
          help={own ? m.backup_passwordHelp() : m.backup_newPasswordHelp()}
          autoComplete={own ? 'current-password' : 'new-password'}
          minLength={own ? undefined : 8}
          value={password}
          onChange={setPassword}
        />
      </div>
      <ErrorNotice error={save.error} />
      {save.data && (
        <div className={save.data.unreadable.length ? 'notice' : 'notice info'} role="status">
          {m.backup_saved()}
          {save.data.unreadable.length > 0 && <> · {m.backup_unreadable({ names: save.data.unreadable.map((name) => localize(name)).join(', ') })}</>}
        </div>
      )}
      <div className="toolbar">
        <button type="submit" className="btn small" disabled={save.isPending}>
          {m.backup_save()}
        </button>
      </div>
    </form>
  );
}

function RestoreBackup() {
  const qc = useQueryClient();
  const picker = useRef<HTMLInputElement>(null);
  const [password, setPassword] = useState('');
  const restore = useMutation({
    mutationFn: async () => {
      const text = (await picker.current?.files?.[0]?.text()) ?? '';
      return post<{ accounts: number; proxies: number }>('/backup/restore', { password, file: parse(text) });
    },
    onSuccess: () => {
      setPassword('');
      if (picker.current) picker.current.value = '';
      return qc.invalidateQueries();
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    if (confirm(m.backup_restoreConfirm())) restore.mutate();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="restore-title">
      <h2 id="restore-title">{m.backup_restoreTitle()}</h2>
      <div className="card-sub">{m.backup_restoreIntro()}</div>
      <div className="grid-2">
        <div className="field">
          <label htmlFor="restore-file">{m.backup_file()}</label>
          <input ref={picker} id="restore-file" className="input" type="file" accept=".json,application/json" required />
        </div>
        <PasswordField
          id="restore-password"
          label={m.backup_filePassword()}
          help={m.backup_filePasswordHelp()}
          autoComplete="off"
          value={password}
          onChange={setPassword}
        />
      </div>
      <ErrorNotice error={restore.error} />
      {restore.data && (
        <div className="notice info" role="status">
          {m.backup_restored(restore.data)}
        </div>
      )}
      <div className="toolbar">
        <button type="submit" className="btn small" disabled={restore.isPending}>
          {m.backup_restore()}
        </button>
      </div>
    </form>
  );
}

/** The server says what is wrong with a file that is none of Haul's. */
function parse(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

/** Settings → General: settings and logins in one encrypted file, and back (`backup.rs`). */
export function Backup({ own }: { own: boolean }) {
  return (
    <>
      <SaveBackup own={own} />
      <RestoreBackup />
    </>
  );
}
