import type { Captcha, Download } from '../api';
import { duration } from '../format';
import { localize } from '../i18n';
import type { LiveProgress } from '../live';
import * as m from '../paraglide/messages';

export type Tone = 'ok' | 'run' | 'wait' | 'err';

export const toneColor: Record<Tone, { color: string; bar: string }> = {
  ok: { color: 'var(--ok)', bar: 'var(--ok)' },
  run: { color: 'var(--accent)', bar: 'var(--accent)' },
  wait: { color: 'var(--muted-2)', bar: 'var(--wait-bar)' },
  err: { color: 'var(--err)', bar: 'var(--err)' },
};

/** What a link's plugin call waits for: a question to the user, or `solver`: a captcha at the
 *  solving service, which nobody needs to answer. */
export type Waiting = Captcha['kind'] | 'solver';

/** The captchas by link, for `describe`. */
export function waitingByLink(captchas: Captcha[]): Map<string, Waiting> {
  return new Map(captchas.map((c) => [c.link ?? '', c.solver ? 'solver' : c.kind]));
}

/** Whether `describe` tells the time to the next try: its text then changes every second. */
export function countsDown(d: Download, now = Date.now()): boolean {
  return d.status === 'queued' && !waitsForRoom(d) && (d.retryAt ?? 0) > now;
}

/** Whether `StatusCell` should re-render every second (retry timer or timed hoster wait). */
export function ticksEverySecond(d: Download, now = Date.now()): boolean {
  return countsDown(d, now) || (d.status === 'queued' && !waitsForRoom(d) && (d.waitingOn?.retryAt ?? 0) > now);
}

/** `waiting`: links whose plugin call waits for the user, and for what (see useCaptchas).
 *  `live`: the download's counters from the SSE stream, with the phase after the last byte. */
export function describe(d: Download, waiting?: Map<string, Waiting>, live?: LiveProgress, now = Date.now()): { label: string; tone: Tone } {
  const asks = (d.status === 'resolving' || d.status === 'crawling') && waiting?.get(d.url);
  if (asks) {
    const label = asks === 'password' ? m.status_password() : asks === 'solver' ? m.status_captchaSolver() : m.status_captcha();
    return { label, tone: 'run' };
  }
  const error = localize(d.error);
  const free = localize(d.freeReason);
  switch (d.status) {
    case 'finished':
      return { label: m.status_finished(), tone: 'ok' };
    case 'downloading':
      // The core says what happens after the last byte (one checksum check at a time).
      if (live?.phase === 'hashWait') return { label: m.status_verifyWait(), tone: 'wait' };
      if (live?.phase === 'hashing') return { label: m.status_verifying(), tone: 'run' };
      // No live data yet: all bytes there and the hoster published a checksum.
      if (!live && d.hashType && d.size !== null && d.size > 0 && d.bytesDone >= d.size) return { label: m.status_verifying(), tone: 'run' };
      return { label: free ? m.status_free({ reason: free }) : m.status_downloading(), tone: 'run' };
    case 'resolving':
      return { label: m.status_resolving(), tone: 'run' };
    case 'paused':
      return { label: m.status_paused(), tone: 'wait' };
    case 'crawling':
      return { label: m.status_crawling(), tone: 'run' };
    case 'collected':
      return d.online === 'offline'
        ? { label: m.status_offline(), tone: 'err' }
        : { label: d.online === 'online' ? m.status_online() : m.status_unchecked(), tone: d.online === 'online' ? 'ok' : 'wait' };
    case 'failed':
      return { label: error || m.status_error(), tone: 'err' };
    case 'queued':
      // The numbers are in the notice above the list.
      if (waitsForRoom(d)) return { label: m.status_noRoom(), tone: 'err' };
      if (countsDown(d, now)) {
        const next = m.status_retryIn({ time: duration(((d.retryAt ?? now) - now) / 1000) });
        return { label: [next, error, free].filter(Boolean).join(' · '), tone: 'err' };
      }
      if (d.waitingOn) {
        const nextAt = d.waitingOn.retryAt ?? 0;
        const label =
          nextAt > now
            ? m.status_waitingForHosterTimed({ hoster: d.waitingOn.hoster, time: duration((nextAt - now) / 1000) })
            : m.status_waitingForHoster({ hoster: d.waitingOn.hoster });
        return { label, tone: 'wait' };
      }
      return { label: m.status_waiting(), tone: 'wait' };
  }
}

export const isActive = (d: Download) => d.status === 'downloading' || d.status === 'resolving';
export const isWaiting = (d: Download) => d.status === 'queued' || d.status === 'paused' || d.status === 'crawling';

const waitsForRoom = (d: Download) => d.status === 'queued' && /"server_download_(noRoom|noRoomListed|diskFull)"/.test(d.error ?? '');

/** Why downloads wait for room on a disk, if any does: it holds up the queue until someone makes some. */
export function diskFull(downloads: Download[]): string | null {
  return localize(downloads.find(waitsForRoom)?.error);
}
