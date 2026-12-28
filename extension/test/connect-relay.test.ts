import { afterEach, describe, expect, it, vi } from 'vitest';
import { ARM_MS, type ConnectState, createRelay, READY } from '../src/connect-relay';

const CODE = 'a'.repeat(64);

/** The content script on a page at `origin`, with a clock and a background that answers. */
function setup(origin = 'http://raspberrypi:8080') {
  const self = {};
  const clock = { now: 1000 };
  const open = vi.fn(async () => ({ state: 'opened' as ConnectState }));
  const answer = vi.fn<(state: ConnectState) => void>();
  const screen = { focused: true };
  const relay = createRelay({ self, origin: () => origin, now: () => clock.now, focused: () => screen.focused, open, answer });
  const button = { setAttribute: vi.fn() };
  const marked = { closest: (selector: string) => (selector === '[data-haul-connect]' ? button : null) };
  const click = (isTrusted = true, target: unknown = marked) => relay.click({ isTrusted, target });
  const send = (data: unknown = { haulConnect: 'code', code: CODE }, source: unknown = self, from = origin) => relay.message({ source, origin: from, data });
  return { relay, screen, clock, open, answer, button, click, send };
}

describe('the content script of "Connect extension"', () => {
  it('passes on the code alone after a real click', async () => {
    const { click, send, open, answer, button } = setup();
    click();
    expect(button.setAttribute).toHaveBeenCalledWith(READY, '');
    // What the page says about the address counts for nothing.
    send({ haulConnect: 'code', code: CODE, base: 'http://evil.example', server: 'http://evil.example' });
    expect(open).toHaveBeenCalledExactlyOnceWith({ type: 'connect', code: CODE });
    await vi.waitFor(() => expect(answer).toHaveBeenCalledWith('opened'));
  });

  it('does nothing without a click by the user', () => {
    const { click, send, open, button } = setup();
    send();
    // `button.click()` of a script
    click(false);
    send();
    // A real click somewhere else on the page
    click(true, { closest: () => null });
    click(true, null);
    send();
    expect(button.setAttribute).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
  });

  it('opens once for each click, and not long after it', () => {
    const { click, send, open, clock } = setup();
    click();
    send();
    send();
    send();
    expect(open).toHaveBeenCalledTimes(1);
    click();
    clock.now += ARM_MS + 1;
    send();
    expect(open).toHaveBeenCalledTimes(1);
  });

  it('stays armed a few seconds only', () => {
    const { click, send, open, clock } = setup();
    expect(ARM_MS).toBeLessThanOrEqual(5000);
    click();
    clock.now += ARM_MS + 1;
    send();
    expect(open).not.toHaveBeenCalled();
  });

  it('sends nothing once the user has left the page, also when they come back', () => {
    const { relay, click, send, open } = setup();
    click();
    relay.away();
    send();
    expect(open).not.toHaveBeenCalled();
  });

  it('sends nothing while the page does not have the focus', () => {
    const { screen, click, send, open } = setup();
    click();
    screen.focused = false;
    send();
    expect(open).not.toHaveBeenCalled();
  });

  it('takes messages of its own window and origin only', () => {
    const { click, send, open } = setup();
    click();
    send({ haulConnect: 'code', code: CODE }, {});
    send({ haulConnect: 'code', code: CODE }, undefined, 'http://evil.example');
    send(null);
    send({ haulConnect: 'result', state: 'opened' });
    send({ haulConnect: 'code', code: 7 });
    expect(open).not.toHaveBeenCalled();
  });

  it('tells the page when the background does not answer', async () => {
    const { click, send, open, answer } = setup();
    open.mockRejectedValueOnce(new Error('no background'));
    click();
    send();
    await vi.waitFor(() => expect(answer).toHaveBeenCalledWith('failed'));
  });
});

describe('connect-page', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('disarms when the page loses the focus, is hidden or is left', async () => {
    const listeners = new Map<string, (e?: unknown) => void>();
    const add = (type: string, fn: (e?: unknown) => void) => void listeners.set(type, fn);
    const win = { addEventListener: add, postMessage: vi.fn() };
    const open = vi.fn(async () => ({ state: 'opened' }));
    vi.stubGlobal('window', win);
    vi.stubGlobal('document', { addEventListener: add, hasFocus: () => true });
    vi.stubGlobal('location', { origin: 'http://raspberrypi:8080' });
    vi.stubGlobal('chrome', { runtime: { sendMessage: open } });
    await import('../src/connect-page');
    const marked = { closest: () => ({ setAttribute: () => {} }) };
    for (const leave of ['blur', 'visibilitychange', 'pagehide']) {
      listeners.get('click')?.({ isTrusted: true, target: marked });
      listeners.get(leave)?.();
      listeners.get('message')?.({ source: win, origin: 'http://raspberrypi:8080', data: { haulConnect: 'code', code: CODE } });
      expect(open, leave).not.toHaveBeenCalled();
    }
    listeners.get('click')?.({ isTrusted: true, target: marked });
    listeners.get('message')?.({ source: win, origin: 'http://raspberrypi:8080', data: { haulConnect: 'code', code: CODE } });
    expect(open).toHaveBeenCalledTimes(1);
  });
});
