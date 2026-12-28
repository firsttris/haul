import { describe, expect, it, vi } from 'vitest';
import { ARM_MS, type ConnectState, createRelay, haulBase, READY } from '../src/connect-relay';

const CODE = 'a'.repeat(64);

/** The content script on a page at `origin`, with a clock and a background that answers. */
function setup(origin = 'http://raspberrypi:8080', pathname = '/einstellungen/integration') {
  const self = {};
  const clock = { now: 1000 };
  const open = vi.fn(async () => ({ state: 'opened' as ConnectState }));
  const answer = vi.fn<(state: ConnectState) => void>();
  const relay = createRelay({ self, location: () => ({ origin, pathname }), version: '1.2.3', now: () => clock.now, open, answer });
  const button = { setAttribute: vi.fn() };
  const marked = { closest: (selector: string) => (selector === '[data-haul-connect]' ? button : null) };
  const click = (isTrusted = true, target: unknown = marked) => relay.click({ isTrusted, target });
  const send = (data: unknown = { haulConnect: 'code', code: CODE }, source: unknown = self, from = origin) => relay.message({ source, origin: from, data });
  return { clock, open, answer, button, click, send };
}

describe('the content script of "Connect extension"', () => {
  it('passes the code on after a real click, with the address the browser says', async () => {
    const { click, send, open, answer, button } = setup();
    click();
    expect(button.setAttribute).toHaveBeenCalledWith(READY, '1.2.3');
    // What the page says about the address counts for nothing.
    send({ haulConnect: 'code', code: CODE, base: 'http://evil.example', server: 'http://evil.example' });
    expect(open).toHaveBeenCalledExactlyOnceWith({ type: 'connect', code: CODE, base: 'http://raspberrypi:8080' });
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

describe('haulBase', () => {
  it('is the address Haul was opened with: scheme, port and a path before the settings', () => {
    const base = (origin: string, pathname: string) => haulBase({ origin, pathname });
    expect(base('http://192.168.1.5:8080', '/einstellungen/integration')).toBe('http://192.168.1.5:8080');
    expect(base('https://example.org', '/haul/einstellungen/captchas')).toBe('https://example.org/haul');
    expect(base('https://example.org', '/haul/')).toBe('https://example.org/haul');
  });
});
