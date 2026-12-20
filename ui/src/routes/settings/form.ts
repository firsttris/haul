import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { api, type Settings, type SettingsView } from '../../api';
import { useSettings } from '../../components/Layout';

/** One card's draft of the settings: shows the server's values with the card's changes on top
 *  and saves only those changes, onto the latest values. So saving one card never sends what
 *  was typed into another, and a change that arrives live keeps the fields not touched here. */
export function useSettingsForm() {
  const qc = useQueryClient();
  const { data } = useSettings();
  const [draft, setDraft] = useState<Partial<Settings>>({});
  const save = useMutation({
    mutationFn: (patch: Partial<Settings>) => {
      const latest = qc.getQueryData<SettingsView>(['settings']);
      return api<Settings>('/settings', { method: 'PUT', body: { ...latest, ...patch } });
    },
    onSuccess: (saved) => {
      qc.setQueryData<SettingsView>(['settings'], (old) => old && { ...old, ...saved });
      setDraft({});
    },
  });
  const dirty = Object.keys(draft).length > 0;
  return {
    s: data ? { ...data, ...draft } : null,
    set: (patch: Partial<Settings>) => setDraft((d) => ({ ...d, ...patch })),
    save: () => save.mutate(draft),
    saving: save.isPending,
    error: save.error,
    /** Saved, and nothing changed since. */
    saved: save.isSuccess && !dirty,
    dirty,
  };
}

export type SettingsForm = ReturnType<typeof useSettingsForm>;
