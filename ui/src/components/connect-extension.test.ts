import { afterEach, describe, expect, it, vi } from 'vitest';
import { answered, handOver, newToken } from './connect-extension';

/** A window that records what is posted and lets the test answer. */
function fakeWindow() {
  const listeners = new Set<(e: unknown) => void>();
  const win = {
    location: { origin: 'http://raspberrypi:8080' },
    postMessage: vi.fn(),
    addEventListener: (_: string, fn: (e: unknown) => void) => void listeners.add(fn),
    removeEventListener: (_: string, fn: (e: unknown) => void) => void listeners.delete(fn),
  };
  const say = (data: unknown, source: unknown = win) => {
    for (const fn of listeners) fn({ source, data });
  };
  return { win: win as unknown as Window, post: win.postMessage, say, listeners };
}

afterEach(() => vi.useRealTimers());

describe('answered', () => {
  it('sees the extension by its mark and takes it off again', () => {
    const marks = new Map([['data-haul-connect-ready', '1.0.0']]);
    const button = { getAttribute: (k: string) => marks.get(k) ?? null, removeAttribute: (k: string) => void marks.delete(k) };
    expect(answered(button)).toBe(true);
    expect(answered(button)).toBe(false);
  });
});

describe('newToken', () => {
  it('sees the token the extension got, not one from before or of another program', () => {
    const tokens = [
      { id: 3, name: 'Browser extension, Brave, Linux' },
      { id: 4, name: 'Quasarr' },
    ];
    expect(newToken(tokens, 3, 'Browser extension')).toBeUndefined();
    const added = { id: 5, name: 'Browser extension, Firefox, Linux' };
    expect(newToken([...tokens, added], 3, 'Browser extension')).toBe(added);
  });
});

describe('handOver', () => {
  it('posts the code to its own origin only and reports what the extension says', async () => {
    const { win, post, say, listeners } = fakeWindow();
    const result = handOver('c0de', win);
    expect(post).toHaveBeenCalledWith({ haulConnect: 'code', code: 'c0de' }, 'http://raspberrypi:8080');
    // Its own message comes back to the window, and another frame may talk too.
    say({ haulConnect: 'code', code: 'c0de' });
    say({ haulConnect: 'result', state: 'failed' }, {});
    say({ haulConnect: 'result', state: 'opened' });
    expect(await result).toBe('opened');
    expect(listeners.size).toBe(0);
  });

  it('does not wait for ever', async () => {
    vi.useFakeTimers();
    const { win, listeners } = fakeWindow();
    const result = handOver('c0de', win, 100);
    await vi.advanceTimersByTimeAsync(100);
    expect(await result).toBe('failed');
    expect(listeners.size).toBe(0);
  });
});
