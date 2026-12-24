import { useMutation } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { api, type Package } from '../api';
import * as m from '../paraglide/messages';
import { Modal } from './Modal';

/** Name and folder of a package in the queue: `pkg` as it was when the dialog opened, null while it is closed. */
export function EditPackage({ pkg, onClose }: { pkg: Package | null; onClose: () => void }) {
  return (
    <Modal open={pkg !== null} onClose={onClose} labelledBy="edit-pkg-title">
      {pkg && <EditForm pkg={pkg} onClose={onClose} />}
    </Modal>
  );
}

function EditForm({ pkg, onClose }: { pkg: Package; onClose: () => void }) {
  const [name, setName] = useState(pkg.name);
  const [targetDir, setTargetDir] = useState(pkg.targetDir);
  const extracted = pkg.extracted;
  const save = useMutation({
    mutationFn: () =>
      api(`/packages/${pkg.id}`, {
        method: 'PATCH',
        // Only what was changed here: Haul may have changed the other in the meantime.
        body: { name: name === pkg.name ? undefined : name, targetDir: targetDir === pkg.targetDir ? undefined : targetDir },
      }),
    onSuccess: onClose,
  });

  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate();
  }

  return (
    <form onSubmit={submit}>
      <h2 id="edit-pkg-title">{m.pkg_editTitle()}</h2>
      <div className="field">
        <label htmlFor="edit-pkg-name">{m.collector_packageName()}</label>
        <input id="edit-pkg-name" className="input" value={name} onChange={(e) => setName(e.target.value)} autoFocus required />
      </div>
      <div className="field">
        <label htmlFor="edit-pkg-dir">{m.collector_target()}</label>
        <input
          id="edit-pkg-dir"
          className="input mono"
          value={targetDir}
          onChange={(e) => setTargetDir(e.target.value)}
          disabled={extracted}
          aria-describedby="edit-pkg-hint"
        />
        <div id="edit-pkg-hint" className="subtitle">
          {extracted ? m.server_package_extracted() : m.pkg_folderHint()}
        </div>
      </div>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
      <div className="buttons">
        <button type="button" className="btn small" onClick={onClose}>
          {m.common_cancel()}
        </button>
        <button type="submit" className="btn small primary" disabled={save.isPending}>
          {m.common_save()}
        </button>
      </div>
    </form>
  );
}
