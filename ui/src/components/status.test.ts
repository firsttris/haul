import { expect, describe as group, it } from 'vitest';
import type { Captcha, Download } from '../api';
import * as m from '../paraglide/messages';
import { countsDown, describe, diskFull, ticksEverySecond, waitingByLink } from './status';

const done = { status: 'downloading', hashType: 'sha256', size: 100, bytesDone: 100, error: null, retryAt: null } as unknown as Download;

group('status after the last byte', () => {
  it('shows the phase the core reports', () => {
    expect(describe(done, undefined, { bytesDone: 100, size: 100, speed: 0, phase: 'hashWait' })).toEqual({
      label: m.status_verifyWait(),
      tone: 'wait',
    });
    expect(describe(done, undefined, { bytesDone: 100, size: 100, speed: 0, phase: 'hashing' }).label).toBe(m.status_verifying());
  });

  it('does not claim a check the core does not run (checking switched off)', () => {
    expect(describe(done, undefined, { bytesDone: 100, size: 100, speed: 0 }).label).toBe(m.status_downloading());
  });

  it('guesses from the stored state before live data arrives', () => {
    expect(describe(done).label).toBe(m.status_verifying());
  });
});

group('waiting for a captcha', () => {
  const resolving = { status: 'resolving', url: 'https://k2s.cc/file/a', error: null, retryAt: null } as unknown as Download;
  const captcha = (solver: boolean) => ({ link: resolving.url, kind: 'image', solver }) as Captcha;

  it('says whether the person or the solving service has it', () => {
    expect(describe(resolving, waitingByLink([captcha(false)])).label).toBe(m.status_captcha());
    expect(describe(resolving, waitingByLink([captcha(true)])).label).toBe(m.status_captchaSolver());
  });
});

group('a full disk', () => {
  const error = `\u0002${JSON.stringify(['server_download_noRoom', { path: '/downloads', needed: '7.2 GB', free: '1.0 GB' }])}\u0003`;
  const waiting = { status: 'queued', error, retryAt: 1 } as unknown as Download;

  it('is told once for all that wait for room', () => {
    expect(diskFull([done, waiting, waiting])).toContain('7.2 GB');
  });

  it('is what the row says too, instead of the time of the next try', () => {
    expect(describe({ ...waiting, retryAt: 90_000 }, undefined, undefined, 0).label).toBe(m.status_noRoom());
  });

  it('is told for a size from the list too', () => {
    const listed = { ...waiting, error: error.replace('noRoom', 'noRoomListed') };
    expect(describe({ ...listed, retryAt: 90_000 }, undefined, undefined, 0).label).toBe(m.status_noRoom());
  });

  it('is no longer told once they load', () => {
    expect(diskFull([{ ...waiting, status: 'downloading' }])).toBeNull();
  });
});

group('the time to the next try', () => {
  const waiting = { status: 'queued', error: null, retryAt: 60_000 } as unknown as Download;

  it('goes down, until the try is due', () => {
    expect(describe(waiting, undefined, undefined, 0).label).toBe(m.status_retryIn({ time: '1:00' }));
    expect(describe(waiting, undefined, undefined, 1000).label).toBe(m.status_retryIn({ time: '0:59' }));
    expect([0, 59_999, 60_000].map((now) => countsDown(waiting, now))).toEqual([true, true, false]);
  });

  it('is not told for what waits for something else', () => {
    const noRoom = '\u0002["server_download_noRoom",{}]\u0003';
    expect(countsDown({ ...waiting, error: noRoom }, 0)).toBe(false);
    expect(countsDown({ ...waiting, status: 'paused' }, 0)).toBe(false);
  });
});

group('a link the multihoster did not take', () => {
  const freeReason = 'Debrid-Link: daily traffic limit for this hoster reached';
  const free = { ...done, hashType: null, freeReason } as Download;

  it('says why it loads without premium', () => {
    expect(describe(free).label).toBe(m.status_free({ reason: freeReason }));
  });

  it('still says it while the hoster makes the free download wait', () => {
    const waiting = { ...free, status: 'queued', error: 'hourly limit', retryAt: 90_000 } as Download;
    expect(describe(waiting, undefined, undefined, 0).label).toMatch(new RegExp(`hourly limit · ${freeReason}$`));
  });
});

group('waiting for an active download of the same hoster', () => {
  it('shows a neutral waiting label with or without a timed check', () => {
    const base = { status: 'queued', error: null, retryAt: null, freeReason: null } as unknown as Download;
    const untimed = { ...base, waitingOn: { downloadId: 1, hoster: '1fichier' } };
    expect(describe(untimed, undefined, undefined, 0)).toEqual({
      label: m.status_waitingForHoster({ hoster: '1fichier' }),
      tone: 'wait',
    });
    expect(ticksEverySecond(untimed, 0)).toBe(false);

    const timed = { ...base, waitingOn: { downloadId: 1, hoster: 'RapidGator', retryAt: 60_000 } };
    expect(describe(timed, undefined, undefined, 0)).toEqual({
      label: m.status_waitingForHosterTimed({ hoster: 'RapidGator', time: '1:00' }),
      tone: 'wait',
    });
    expect(ticksEverySecond(timed, 0)).toBe(true);
    expect(ticksEverySecond(timed, 60_000)).toBe(false);
  });
});
