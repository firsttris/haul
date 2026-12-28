import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { offerConnect, SETTLE_MS } from '../src/options-connect';

const HAUL = 'http://evil.example';
const OLD = 'http://raspberrypi:8080';

/** The elements of options.html as far as the question uses them. */
function element() {
  const listeners = new Map<string, (e: unknown) => void>();
  return {
    hidden: true,
    focus: () => {},
    disabled: true,
    textContent: '',
    className: '',
    listeners,
    addEventListener: (type: string, fn: (e: unknown) => void) => void listeners.set(type, fn),
  };
}

/** The options page opened as `#connect`, with a request waiting and the extension set up for `OLD`. */
async function open(hash = '#connect', waiting = true) {
  const elements = new Map<string, ReturnType<typeof element>>();
  const $ = (id: string) => elements.get(id) ?? elements.set(id, element()).get(id)!;
  const windowEvents = element();
  const local: Record<string, unknown> = { server: OLD, token: 'old' };
  const session = waiting ? { connect: { base: HAUL, code: 'c', expiresAt: Date.now() + 60_000 } } : {};
  const request = vi.fn(async () => false);
  const fetch = vi.fn();
  vi.stubGlobal('location', { hash });
  vi.stubGlobal('document', { getElementById: $, addEventListener: windowEvents.addEventListener });
  vi.stubGlobal('window', windowEvents);
  vi.stubGlobal('fetch', fetch);
  vi.stubGlobal('chrome', {
    storage: {
      local: { get: async () => ({ ...local }), set: vi.fn(async (v: object) => void Object.assign(local, v)) },
      session: { get: async () => session, remove: async () => {} },
      onChanged: { addListener: () => {} },
    },
    permissions: { request },
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
  });
  await offerConnect(async () => {});
  const click = (isTrusted = true) => $('connectYes').listeners.get('click')?.({ isTrusted });
  return { $, local, request, fetch, click, focus: () => windowEvents.listeners.get('focus')?.({}) };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('the question of the extension', () => {
  it('shows the address asked for and the one it would replace, and changes nothing by itself', async () => {
    const page = await open();
    expect(page.$('connectAsk').hidden).toBe(false);
    expect(page.$('connectTitle').textContent).toBe(`connectTitle ${HAUL}`);
    expect(page.$('connectSwitch').textContent).toBe(`connectSwitch ${OLD} ${HAUL}`);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(page.request).not.toHaveBeenCalled();
    expect(page.fetch).not.toHaveBeenCalled();
    expect(page.local).toEqual({ server: OLD, token: 'old' });
  });

  it('takes a click of the user only, and asks for this address only', async () => {
    const page = await open();
    page.click(false);
    expect(page.request).not.toHaveBeenCalled();
    page.click();
    // In the click itself: Firefox allows it nowhere else.
    expect(page.request).toHaveBeenCalledExactlyOnceWith({ origins: ['http://evil.example/*'] });
    await vi.advanceTimersByTimeAsync(0);
    // Refused by the user: nothing is sent or stored.
    expect(page.fetch).not.toHaveBeenCalled();
    expect(page.local).toEqual({ server: OLD, token: 'old' });
    expect(page.$('connectStatus').textContent).toBe('noPermission');
  });

  it('holds the button back for a moment, again whenever the tab comes back', async () => {
    const page = await open();
    const yes = page.$('connectYes');
    expect(yes.disabled).toBe(true);
    await vi.advanceTimersByTimeAsync(SETTLE_MS - 1);
    expect(yes.disabled).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    expect(yes.disabled).toBe(false);
    page.focus();
    expect(yes.disabled).toBe(true);
    await vi.advanceTimersByTimeAsync(SETTLE_MS);
    expect(yes.disabled).toBe(false);
  });

  it('asks nothing without a waiting request, and not on the settings page', async () => {
    const nothing = await open('#connect', false);
    expect(nothing.$('connectAsk').hidden).toBe(true);
    expect(nothing.$('connectStatus').textContent).toBe('connectNothing');
    const settings = await open('');
    expect(settings.$('connect').hidden).toBe(true);
    expect(settings.$('connect').listeners.size).toBe(0);
  });
});
