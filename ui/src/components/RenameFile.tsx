import { useMutation } from '@tanstack/react-query';
import { type FormEvent, useRef, useState } from 'react';
import { api, type Download } from '../api';
import * as m from '../paraglide/messages';
import { renaming } from './file-name';
import { Modal } from './Modal';

/** Another name for a file that is not finished: `file` as it was when the dialog opened, null while it is closed. */
export function RenameFile({ file, onClose }: { file: Download | null; onClose: () => void }) {
  return (
    <Modal open={file !== null} onClose={onClose} labelledBy="rename-title">
      {file && <RenameForm file={file} onClose={onClose} />}
    </Modal>
  );
}

function RenameForm({ file, onClose }: { file: Download; onClose: () => void }) {
  const { stem, ending, archive } = renaming(file);
  const [name, setName] = useState(stem);
  const field = useRef<HTMLInputElement>(null);
  const save = useMutation({
    mutationFn: (name: string | null) => api(`/downloads/${file.id}`, { method: 'PATCH', body: { name } }),
    onSuccess: onClose,
    // The button that was pressed is off while it is sent, and loses the focus.
    onError: () => field.current?.focus(),
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    if (archive || name === stem) onClose();
    else save.mutate(name);
  }
  const hint = ending ? m.downloads_renameEnding({ ending }) : file.kind === 'video' ? m.downloads_renameVideo() : m.downloads_renameUnknown();
  return (
    <form onSubmit={submit}>
      <h2 id="rename-title">{m.downloads_renameTitle()}</h2>
      {archive ? (
        <div id="rename-archive" className="subtitle">
          {m.server_rename_archive({ name: file.name })}
        </div>
      ) : (
        <div className="field">
          <label htmlFor="rename-name">{m.common_name()}</label>
          <div className="with-ending">
            <input
              ref={field}
              id="rename-name"
              className="input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              aria-invalid={save.isError}
              aria-describedby={`${save.isError ? 'rename-error ' : ''}rename-hint rename-original`}
              autoComplete="off"
              spellCheck={false}
              autoFocus
              required
            />
            {ending && <span className="mono">{ending}</span>}
          </div>
          <div id="rename-hint" className="subtitle">
            {hint}
          </div>
          <div className="original-name">
            <span id="rename-original" className="subtitle">
              {m.downloads_renameOriginal({ name: file.name })}
            </span>
            {file.newName !== null && (
              <button type="button" className="btn small" disabled={save.isPending} onClick={() => save.mutate(null)}>
                {m.downloads_renameReset()}
              </button>
            )}
          </div>
        </div>
      )}
      {save.error && (
        <div id="rename-error" className="notice" role="alert">
          {save.error.message}
        </div>
      )}
      <div className="buttons">
        {!archive && (
          <button type="button" className="btn small" onClick={onClose}>
            {m.common_cancel()}
          </button>
        )}
        <button type="submit" className="btn small primary" disabled={save.isPending} aria-describedby={archive ? 'rename-archive' : undefined}>
          {archive ? m.common_close() : m.common_save()}
        </button>
      </div>
    </form>
  );
}
