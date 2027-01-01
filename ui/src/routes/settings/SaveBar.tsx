import type { ReactNode } from 'react';
import * as m from '../../paraglide/messages';
import type { SettingsForm } from './form';

/** A card's error, **Saved.** and the save button, enabled once something changed. */
export function SaveBar({ form, children }: { form: SettingsForm; children?: ReactNode }) {
  return (
    <>
      {form.error && (
        <div className="notice" role="alert">
          {form.error.message}
        </div>
      )}
      <div className="toolbar">
        {children}
        <div className="spacer" />
        <span className="subtitle" style={{ fontSize: 13 }} role="status">
          {form.saved && m.settings_saved()}
        </span>
        <button type="submit" className="btn primary small" disabled={form.saving || !form.dirty}>
          {m.common_save()}
        </button>
      </div>
    </>
  );
}

/** A checkbox bound to one setting of the form. */
export function SettingCheck({
  form,
  name,
  label,
  help,
}: {
  form: SettingsForm;
  name:
    | 'autoExtract'
    | 'extractEarly'
    | 'deleteArchives'
    | 'removeArchiveDownloads'
    | 'askArchivePassword'
    | 'verifyChecksums'
    | 'disableFreeDownloads'
    | 'checkVersion'
    | 'restartOnIpChange';
  label: string;
  help?: string;
}) {
  const box = (
    <label className="checkbox">
      <input type="checkbox" checked={form.s?.[name] ?? false} onChange={(e) => form.set({ [name]: e.target.checked })} />
      {label}
    </label>
  );
  return help ? (
    <div className="field">
      {box}
      <span className="help">{help}</span>
    </div>
  ) : (
    box
  );
}
