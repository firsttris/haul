import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { api, post, type YtdlpState } from '../api';
import { dateTime } from '../format';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';

const KEY = ['ytdlp'];

/** yt-dlp's version and whether it is current, ffmpeg, and **Update now**. */
export function VideoSettings() {
  const qc = useQueryClient();
  const { data } = useQuery({
    queryKey: KEY,
    queryFn: () => api<YtdlpState>('/ytdlp'),
    // While the start-up update runs, look again until it is done.
    refetchInterval: (q) => (q.state.data?.busy ? 2000 : false),
  });
  const update = useMutation({
    mutationFn: () => post<YtdlpState>('/ytdlp/update'),
    onSuccess: (s) => qc.setQueryData(KEY, s),
  });
  if (!data) return null;
  const busy = data.busy || update.isPending;
  const status = !data.path
    ? m.videos_missing()
    : !data.managed
      ? m.videos_fixed()
      : data.checkedAt
        ? m.videos_checked({ time: dateTime(data.checkedAt) })
        : '';
  return (
    <section className="card" aria-labelledby="videos-title">
      <h2 id="videos-title">{m.videos_title()}</h2>
      <div className="card-sub">{m.videos_intro()}</div>
      <div className="list">
        <div className="list-row">
          <div className="grow">
            <span className="title">{m.videos_version()}</span>
            {status && <span className="subtitle"> · {status}</span>}
          </div>
          <span className="mono cell-mono">{data.version ?? '–'}</span>
        </div>
        <div className="list-row">
          <div className="grow">
            <span className="title">{m.videos_ffmpeg()}</span>
          </div>
          <span className="mono cell-mono">{data.ffmpeg ?? m.videos_ffmpegMissing()}</span>
        </div>
        <div className="list-row">
          <div className="grow">
            <span className="title">{m.videos_deno()}</span>
          </div>
          <span className="mono cell-mono">{data.deno ?? m.videos_denoMissing()}</span>
        </div>
      </div>
      {(data.error || update.error) && (
        <div className="notice" role="alert">
          {update.error ? update.error.message : localize(data.error)}
        </div>
      )}
      <div className="toolbar">
        <div className="spacer" />
        <span className="subtitle" style={{ fontSize: 13 }} role="status">
          {busy && m.videos_updating()}
        </span>
        <button type="button" className="btn small" disabled={busy} onClick={() => update.mutate()}>
          {m.videos_update()}
        </button>
      </div>
    </section>
  );
}
