import { useMutation } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { type Package, post } from '../api';
import * as m from '../paraglide/messages';
import { Modal } from './Modal';

/** Links added to a package that already exists (`pkg` null while the dialog is closed). */
export function AddLinksToPackage({ pkg, onClose }: { pkg: Package | null; onClose: () => void }) {
  return (
    <Modal open={pkg !== null} onClose={onClose} labelledBy="add-links-title">
      {pkg && <AddForm pkg={pkg} onClose={onClose} />}
    </Modal>
  );
}

function AddForm({ pkg, onClose }: { pkg: Package; onClose: () => void }) {
  const [links, setLinks] = useState('');
  const add = useMutation({
    mutationFn: () => post<{ packageId: number }>('/links', { links, packageId: pkg.id }),
    onSuccess: onClose,
  });
  const count = links.split(/\s+/).filter((l) => /^https?:\/\//.test(l)).length;

  function submit(e: FormEvent) {
    e.preventDefault();
    add.mutate();
  }

  return (
    <form onSubmit={submit}>
      <h2 id="add-links-title">{m.addLinks_title({ name: pkg.name })}</h2>
      <div className="field">
        <label htmlFor="add-links-links">{m.collector_linksLabel()}</label>
        <textarea
          id="add-links-links"
          className="textarea"
          placeholder={m.collector_linksPlaceholder()}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          value={links}
          onChange={(e) => setLinks(e.target.value)}
          required
          autoFocus
        />
        <span className="help">{m.addLinks_help()}</span>
      </div>
      {add.error && (
        <div className="notice" role="alert">
          {add.error.message}
        </div>
      )}
      <div className="buttons">
        <button type="button" className="btn small" onClick={onClose}>
          {m.common_cancel()}
        </button>
        <button type="submit" className="btn small primary" disabled={add.isPending || count === 0}>
          {count > 0 ? m.collector_addN({ n: count }) : m.collector_add()}
        </button>
      </div>
    </form>
  );
}
