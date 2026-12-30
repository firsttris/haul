import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { api, type SettingsView } from '../../api';
import { Select } from '../../components/Select';
import * as m from '../../paraglide/messages';
import { useSettingsForm } from './form';
import { SaveBar, SettingCheck } from './SaveBar';

function Extraction({ data }: { data: SettingsView }) {
  const form = useSettingsForm();
  function submit(e: FormEvent) {
    e.preventDefault();
    form.save();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="ex-title">
      <h2 id="ex-title">{m.settings_sectionExtraction()}</h2>
      <div className="checks">
        <SettingCheck form={form} name="autoExtract" label={m.settings_autoExtract()} />
        {form.s?.autoExtract && <SettingCheck form={form} name="extractEarly" label={m.settings_extractEarly()} />}
        <SettingCheck form={form} name="deleteArchives" label={m.settings_deleteArchives()} />
        <SettingCheck form={form} name="removeArchiveDownloads" label={m.settings_removeArchiveDownloads()} />
        <SettingCheck form={form} name="askArchivePassword" label={m.settings_askArchivePassword()} />
      </div>
      <div className="field" style={{ maxWidth: 320 }}>
        <label htmlFor="extract-at-once">{m.settings_extractAtOnce()}</label>
        <Select
          id="extract-at-once"
          aria-describedby="extract-at-once-help"
          value={form.s?.extractAtOnce ?? 1}
          onChange={(extractAtOnce) => form.set({ extractAtOnce })}
          options={[1, 2].map((n) => ({ value: n, label: String(n) }))}
        />
        <span className="help" id="extract-at-once-help">
          {m.settings_extractAtOnceHelp()}
        </span>
      </div>
      <div className="list">
        <div className="list-row">
          <div className="grow">
            <span className="title">{m.settings_extractors()}</span>
          </div>
          <span className="mono cell-mono">{data.extractors.length ? data.extractors.join(', ') : m.settings_noExtractor()}</span>
        </div>
      </div>
      <SaveBar form={form} />
    </form>
  );
}

/** The archive password list; saved on its own, so the settings form never overwrites a
 *  password extraction just added (see db::ARCHIVE_PASSWORDS). */
function ArchivePasswords() {
  const qc = useQueryClient();
  const { data } = useQuery({
    queryKey: ['settings', 'archive-passwords'],
    queryFn: () => api<{ passwords: string[] }>('/settings/archive-passwords'),
  });
  const [text, setText] = useState<string | null>(null);
  const saved = data?.passwords.join('\n') ?? '';
  const save = useMutation({
    mutationFn: (passwords: string[]) => api<{ passwords: string[] }>('/settings/archive-passwords', { method: 'PUT', body: { passwords } }),
    onSuccess: (r) => {
      qc.setQueryData(['settings', 'archive-passwords'], r);
      setText(null);
    },
  });
  // Untouched, the field follows the server (a password found while extracting shows up).
  const value = text ?? saved;
  const count = value.split('\n').filter((l) => l.trim()).length;
  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate(value.split('\n'));
  }
  return (
    <form className="card" id="archive-passwords" onSubmit={submit} aria-labelledby="apw-title">
      <h2 id="apw-title">{m.settings_archivePasswords()}</h2>
      <div className="card-sub">{m.settings_archivePasswordsIntro()}</div>
      <div className="field">
        <label htmlFor="apw">{m.settings_archivePasswordsLabel()}</label>
        <textarea
          id="apw"
          className="textarea mono"
          style={{ minHeight: 96 }}
          autoComplete="off"
          spellCheck={false}
          value={value}
          onChange={(e) => setText(e.target.value)}
        />
      </div>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
      <div className="toolbar">
        <span className="subtitle" style={{ fontSize: 13 }}>
          {m.settings_archivePasswordsCount({ n: count })}
        </span>
        <div className="spacer" />
        {save.isSuccess && text === null && (
          <span className="subtitle" style={{ fontSize: 13 }}>
            {m.settings_saved()}
          </span>
        )}
        <button type="submit" className="btn primary small" disabled={save.isPending || text === null}>
          {m.common_save()}
        </button>
      </div>
    </form>
  );
}

export function ExtractionSection({ data }: { data: SettingsView }) {
  return (
    <>
      <Extraction data={data} />
      <ArchivePasswords />
    </>
  );
}
