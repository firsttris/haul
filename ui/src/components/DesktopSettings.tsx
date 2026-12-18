import { useMutation, useQueryClient } from '@tanstack/react-query';
import { api, type ClipboardState, post } from '../api';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';

const VIA = { wayland: 'Wayland (data-control)', x11: 'X11' };

/** Watching the clipboard for links: the switch, and how it works on this desktop or why not. */
function Clipboard({ state }: { state: ClipboardState }) {
  const qc = useQueryClient();
  const save = useMutation({
    mutationFn: (enabled: boolean) => api('/desktop/clipboard', { method: 'PUT', body: { enabled } }),
    onSettled: () => qc.invalidateQueries({ queryKey: ['settings'] }),
  });
  return (
    <>
      <label className="checkbox">
        <input
          type="checkbox"
          checked={save.isPending ? save.variables : state.enabled}
          disabled={save.isPending}
          aria-describedby="clipboard-help"
          onChange={(e) => save.mutate(e.target.checked)}
        />
        {m.settings_clipboard()}
      </label>
      <span className="help" id="clipboard-help">
        {m.settings_clipboardHelp()} {state.state === 'watching' && state.enabled && m.settings_clipboardVia({ via: VIA[state.via] })}
        {state.state === 'unavailable' && <strong>{m.settings_clipboardOff({ reason: localize(state.reason) })}</strong>}
      </span>
      {save.error && (
        <div className="notice" role="alert">
          {save.error.message}
        </div>
      )}
    </>
  );
}

/** Settings of the desktop mode (the AppImage): start at login, the clipboard, and quitting Haul, which has no tray icon. */
export function DesktopSettings({ autostart, clipboard }: { autostart: boolean; clipboard: ClipboardState | null }) {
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
      {clipboard && (
        <div className="checks">
          <Clipboard state={clipboard} />
        </div>
      )}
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
