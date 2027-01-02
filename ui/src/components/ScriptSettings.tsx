import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { api, post, type Script, type ScriptEvent, type ScriptRun, type ScriptsState, type Settings } from '../api';
import { dateTime } from '../format';
import * as m from '../paraglide/messages';

const EVENT_TEXT: Record<ScriptEvent, () => string> = {
  'queue.started': m.scripts_eventQueueStarted,
  'package.started': m.scripts_eventPackageStarted,
  'download.started': m.scripts_eventDownloadStarted,
  'download.finished': m.scripts_eventDownloadFinished,
  'download.failed': m.scripts_eventDownloadFailed,
  'captcha.waiting': m.scripts_eventCaptchaWaiting,
  'extract.started': m.scripts_eventExtractStarted,
  'extract.failed': m.scripts_eventExtractFailed,
  'package.finished': m.scripts_eventPackageFinished,
  'queue.finished': m.scripts_eventQueueFinished,
  'hoster.limit': m.scripts_eventHosterLimit,
};

const outcomeText = (r: ScriptRun) =>
  r.outcome === 'ok'
    ? m.scripts_outcomeOk()
    : r.outcome === 'timeout'
      ? m.scripts_outcomeTimeout()
      : r.outcome === 'error'
        ? m.scripts_outcomeError()
        : r.exitCode === null
          ? m.scripts_outcomeFailedSignal()
          : m.scripts_outcomeFailed({ code: r.exitCode });

/** Settings → Scripts: the executable files of `/config/scripts`. They are only switched on and
 * given their events here; a script is never created or edited from the browser. The time limit
 * is saved with the settings form's values. */
export function ScriptSettings({
  s,
  onChange,
  onSave,
  saving,
}: {
  s: Settings;
  onChange: (patch: Partial<Settings>) => void;
  onSave: () => void;
  saving: boolean;
}) {
  const { data } = useQuery({ queryKey: ['scripts'], queryFn: () => api<ScriptsState>('/scripts') });
  if (!data) return null;
  return (
    <section className="card" id="scripts" aria-labelledby="scripts-title">
      <h2 id="scripts-title">{m.scripts_title()}</h2>
      <div className="card-sub">{m.scripts_intro()}</div>
      <div className="subtitle mono wrap-any" style={{ fontSize: 13 }}>
        {m.scripts_folder({ path: data.dir })}
      </div>
      {data.scripts.length === 0 ? (
        <div className="subtitle">{m.scripts_empty()}</div>
      ) : (
        <div className="list">
          {data.scripts.map((script) => (
            <ScriptRow key={script.name} script={script} events={data.events} />
          ))}
        </div>
      )}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onSave();
        }}
      >
        <div className="field">
          <label htmlFor="script-timeout">{m.scripts_timeout()}</label>
          <input
            id="script-timeout"
            className="input mono"
            type="number"
            min={1}
            max={86400}
            value={s.scriptTimeoutSecs}
            onChange={(e) => onChange({ scriptTimeoutSecs: Number(e.target.value) })}
          />
          <span className="help">{m.scripts_timeoutHelp()}</span>
        </div>
        <div className="toolbar">
          <div className="spacer" />
          <button type="submit" className="btn primary small" disabled={saving}>
            {m.common_save()}
          </button>
        </div>
      </form>
    </section>
  );
}

function ScriptRow({ script, events }: { script: Script; events: ScriptEvent[] }) {
  const qc = useQueryClient();
  const refresh = () => qc.invalidateQueries({ queryKey: ['scripts'] });
  const choose = useMutation({
    mutationFn: (next: { enabled: boolean; events: ScriptEvent[] }) => api(`/scripts/${encodeURIComponent(script.name)}`, { method: 'PUT', body: next }),
    onSuccess: refresh,
  });
  const test = useMutation({ mutationFn: () => post(`/scripts/${encodeURIComponent(script.name)}/test`), onSuccess: refresh });
  const toggle = (event: ScriptEvent, on: boolean) =>
    choose.mutate({ enabled: script.enabled, events: events.filter((e) => (e === event ? on : script.events.includes(e))) });
  const error = choose.error ?? test.error;
  return (
    <div className="list-row" style={{ flexDirection: 'column', alignItems: 'stretch', gap: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <span className="title mono grow wrap-any">{script.name}</span>
        <label className="checkbox">
          <input
            type="checkbox"
            checked={script.enabled}
            disabled={!script.executable || choose.isPending}
            onChange={(e) => choose.mutate({ enabled: e.target.checked, events: script.events })}
          />
          {m.scripts_enabled()}
        </label>
        <button type="button" className="btn small" title={m.scripts_testHelp()} disabled={!script.executable || test.isPending} onClick={() => test.mutate()}>
          {m.scripts_test()}
        </button>
      </div>
      {!script.executable && <div className="notice">{m.scripts_notExecutable()}</div>}
      <fieldset
        className="checks"
        style={{ border: 0, padding: 0, margin: 0, flexDirection: 'row', flexWrap: 'wrap', gap: '4px 20px' }}
        aria-label={m.scripts_events()}
      >
        {events.map((event) => (
          <label className="checkbox" key={event}>
            <input type="checkbox" checked={script.events.includes(event)} disabled={choose.isPending} onChange={(e) => toggle(event, e.target.checked)} />
            {EVENT_TEXT[event]()}
          </label>
        ))}
      </fieldset>
      {error && (
        <div className="notice" role="alert">
          {error.message}
        </div>
      )}
      <details className="patterns">
        <summary>{m.scripts_runs({ count: script.runs.length })}</summary>
        {script.runs.length === 0 ? <div className="subtitle">{m.scripts_noRuns()}</div> : script.runs.map((run) => <Run key={run.id} run={run} />)}
      </details>
    </div>
  );
}

function Run({ run }: { run: ScriptRun }) {
  return (
    <div style={{ marginTop: 8 }}>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center', fontSize: 13 }}>
        <span className="cell-mono">{dateTime(run.startedAt)}</span>
        <span className="pill">{run.event}</span>
        {run.test && <span className="pill">{m.scripts_testRun()}</span>}
        <span className={run.outcome === 'ok' ? 'cell-mono' : 'cell-mono strong'}>{outcomeText(run)}</span>
        <span className="cell-mono">{m.scripts_seconds({ seconds: (run.durationMs / 1000).toFixed(1) })}</span>
      </div>
      {run.output ? (
        <>
          <div className="subtitle" style={{ fontSize: 12, marginTop: 4 }}>
            {m.scripts_output()}
          </div>
          <pre className="mono wrap-any" style={{ fontSize: 12, margin: '2px 0 0', maxHeight: 240, overflow: 'auto', whiteSpace: 'pre-wrap' }}>
            {run.output}
          </pre>
        </>
      ) : (
        <div className="subtitle" style={{ fontSize: 12 }}>
          {m.scripts_noOutput()}
        </div>
      )}
    </div>
  );
}
