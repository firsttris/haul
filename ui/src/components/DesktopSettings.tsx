import { useMutation, useQueryClient } from '@tanstack/react-query';
import { api, post } from '../api';
import * as m from '../paraglide/messages';

/** Settings of the desktop mode (the AppImage): start at login, and quitting Haul, which has no tray icon. */
export function DesktopSettings({ autostart }: { autostart: boolean }) {
  const qc = useQueryClient();
  const save = useMutation({
    mutationFn: (enabled: boolean) => api('/desktop/autostart', { method: 'PUT', body: { enabled } }),
    onSettled: () => qc.invalidateQueries({ queryKey: ['settings'] }),
  });
  const quit = useMutation({ mutationFn: () => post('/desktop/quit') });
  if (quit.isSuccess)
    return (
      <section className="card" aria-labelledby="desktop-title">
        <h2 id="desktop-title">{m.settings_desktopTitle()}</h2>
        <div className="notice info" role="status">
          {m.settings_quitDone()}
        </div>
      </section>
    );
  return (
    <section className="card" aria-labelledby="desktop-title">
      <h2 id="desktop-title">{m.settings_desktopTitle()}</h2>
      <div className="checks">
        <label className="checkbox">
          <input
            type="checkbox"
            checked={save.isPending ? save.variables : autostart}
            disabled={save.isPending}
            onChange={(e) => save.mutate(e.target.checked)}
          />
          {m.settings_autostart()}
        </label>
      </div>
      <span className="help">{m.settings_autostartHelp()}</span>
      {(save.error ?? quit.error) && (
        <div className="notice" role="alert">
          {(save.error ?? quit.error)?.message}
        </div>
      )}
      <div className="toolbar">
        <div className="spacer" />
        <button type="button" className="btn small" onClick={() => quit.mutate()} disabled={quit.isPending}>
          {m.settings_quit()}
        </button>
      </div>
    </section>
  );
}
