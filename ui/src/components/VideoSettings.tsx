import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { FormEvent } from 'react';
import { api, post, type Settings } from '../api';
import { dateTime } from '../format';
import { localize } from '../i18n';
import * as m from '../paraglide/messages';
import { Select } from './Select';

/** yt-dlp for video sites (`GET /api/ytdlp`). */
interface YtdlpState {
  /** The program in use; null: yt-dlp is missing. */
  path: string | null;
  version: string | null;
  /** Whether Haul updates this program (its own copy). */
  managed: boolean;
  /** When the last update check succeeded (ms). */
  checkedAt: number | null;
  error: string | null;
  busy: boolean;
  /** ffmpeg's path; null: missing. */
  ffmpeg: string | null;
  /** Deno's path, the JavaScript runtime yt-dlp needs for YouTube; null: missing. */
  deno: string | null;
}

const KEY = ['ytdlp'];

const QUALITY: Settings['videoQuality'][] = ['best', 'max1080', 'audio'];
const SPONSORBLOCK: Settings['videoSponsorblock'][] = ['off', 'mark', 'remove'];

const qualityText = (q: Settings['videoQuality']) =>
  q === 'best' ? m.videos_qualityBest() : q === 'max1080' ? m.videos_quality1080() : m.videos_qualityAudio();
const sponsorText = (v: Settings['videoSponsorblock']) =>
  v === 'off' ? m.videos_sponsorOff() : v === 'mark' ? m.videos_sponsorMark() : m.videos_sponsorRemove();

/** Quality and SponsorBlock (saved with the settings form's values); yt-dlp's version and
 * whether it is current, ffmpeg and Deno, and **Update now**. */
export function VideoSettings({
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
  function submit(e: FormEvent) {
    e.preventDefault();
    onSave();
  }
  return (
    <form className="card" onSubmit={submit} aria-labelledby="videos-title">
      <h2 id="videos-title">{m.videos_title()}</h2>
      <div className="card-sub">{m.videos_intro()}</div>
      <div className="grid-2">
        <div className="field">
          <label htmlFor="video-quality">{m.videos_quality()}</label>
          <Select
            id="video-quality"
            value={s.videoQuality}
            onChange={(videoQuality) => onChange({ videoQuality })}
            options={QUALITY.map((q) => ({ value: q, label: qualityText(q) }))}
          />
        </div>
        <div className="field">
          <label htmlFor="video-sponsorblock">{m.videos_sponsorblock()}</label>
          <Select
            id="video-sponsorblock"
            value={s.videoSponsorblock}
            onChange={(videoSponsorblock) => onChange({ videoSponsorblock })}
            options={SPONSORBLOCK.map((v) => ({ value: v, label: sponsorText(v) }))}
          />
          <span className="help">{m.videos_sponsorblockHelp()}</span>
        </div>
      </div>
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
        <button type="submit" className="btn primary small" disabled={saving}>
          {m.common_save()}
        </button>
      </div>
    </form>
  );
}
