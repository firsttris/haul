/** What a hostile or unlucky page can try against "Connect extension". */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { redeemCode, stats } from '../src/api';
import { openConnect, pendingConnect } from '../src/connect';
import { offerConnect } from '../src/options-connect';

const OLD = 'http://raspberrypi:8080';
const EVIL = 'http://evil.example';

function element() {
  const listeners = new Map<string, ((e: unknown) => void)[]>();
  return {
    hidden: true,
    disabled: true,
    textContent: '',
    className: '',
    focus: () => {},
    fire: (type: string, e: unknown) => {
      for (const fn of listeners.get(type) ?? []) fn(e);
    },
    addEventListener: (type: string, fn: (e: unknown) => void) => void listeners.set(type, [...(listeners.get(type) ?? []), fn]),
  };
}

/** options.html#connect in Firefox: access to all websites is there, so nothing is asked again. */
async function open(local: Record<string, unknown>, answer: () => Promise<unknown>) {
  const elements = new Map<string, ReturnType<typeof element>>();
  const $ = (id: string) => elements.get(id) ?? elements.set(id, element()).get(id)!;
  const win = element();
  const doc = element();
  const fetch = vi.fn(answer);
  vi.stubGlobal('location', { hash: '#connect' });
  vi.stubGlobal('document', { ...doc, getElementById: $ });
  vi.stubGlobal('window', win);
  vi.stubGlobal('navigator', { userAgent: 'Firefox/140.0' });
  vi.stubGlobal('fetch', fetch);
  vi.stubGlobal('chrome', {
    storage: {
      local: { get: async () => ({ ...local }), set: async (v: object) => void Object.assign(local, v) },
      session: { get: async () => ({ connect: { base: EVIL, code: 'c', expiresAt: Date.now() + 60_000 } }), remove: async () => {} },
      onChanged: { addListener: () => {} },
    },
    permissions: { request: async () => true },
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
  });
  await offerConnect(async () => {});
  /** A press of the mouse as the browser delivers it: a disabled button gets no click. */
  const press = () => {
    for (const type of ['pointerdown', 'mousedown']) for (const at of [win, doc, $('connectAsk'), $('connect')]) at.fire(type, { isTrusted: true });
    if (!$('connectYes').disabled) $('connectYes').fire('click', { isTrusted: true });
  };
  return { $, fetch, press, focus: () => win.fire('focus', {}) };
}

/** The background's `chrome`, with the addresses the opened tabs ask about. */
function background() {
  const session: Record<string, unknown> = {};
  const shown: string[] = [];
  vi.stubGlobal('chrome', {
    storage: {
      session: {
        get: async () => ({ ...session }),
        set: async (v: object) => void Object.assign(session, v),
        remove: async () => void delete session.connect,
      },
    },
    tabs: {
      create: async () => {
        shown.push((session.connect as { base: string }).base);
        return { id: shown.length };
      },
      update: async () => {},
    },
    runtime: { getURL: (p: string) => p },
  });
  const from = (origin: string, path = '/', code = 'a') =>
    openConnect(
      { type: 'connect', code: code.repeat(64), base: `${origin}${path}` } as never,
      { url: `${origin}${path}`, frameId: 0, tab: { id: 99 } } as chrome.runtime.MessageSender,
    );
  return { from, shown };
}

beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] }));
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('against hostile and unlucky pages', () => {
  it('clicks that simply go on after the page opened never connect', async () => {
    const local = { server: OLD, token: 'old' };
    const page = await open(local, async () => new Response('{"token":"attacker"}'));
    for (const _ of Array(20)) {
      page.press();
      await vi.advanceTimersByTimeAsync(150);
    }
    expect(page.fetch).not.toHaveBeenCalled();
    expect(local).toEqual({ server: OLD, token: 'old' });
  });

  it('exchanges a code once, though the window gets the focus back meanwhile', async () => {
    const slow = () => new Promise((resolve) => setTimeout(() => resolve(new Response('{"token":"t"}')), 5000));
    const page = await open({ server: '', token: '' }, slow);
    await vi.advanceTimersByTimeAsync(1100);
    page.$('connectYes').fire('click', { isTrusted: true });
    page.focus();
    await vi.advanceTimersByTimeAsync(1100);
    expect(page.$('connectYes').disabled).toBe(true);
  });

  it('a website cannot write into the address with its path', async () => {
    const haul = background();
    await haul.from(EVIL, `/${'-'.repeat(3000)}/Connect/with/Haul/at/http://raspberrypi:8080`);
    expect((await pendingConnect())?.base).toBe(EVIL);
  });

  it('a click in the own Haul never shows the question of another site', async () => {
    const haul = background();
    await Promise.all([haul.from(EVIL), haul.from(OLD, '/', 'b')]);
    expect(haul.shown.at(-1)).toBe(OLD);
    await haul.from(EVIL, '/', 'c');
    await haul.from(OLD, '/', 'd');
    expect(haul.shown.at(-1)).toBe(OLD);
  });

  it('a login page of a proxy is no "Haul is not reachable", its refusal no expired code', async () => {
    // A browser throws on a redirect with `redirect: 'error'`, and hides it with `'manual'`.
    const redirected = async (_url: string, init: RequestInit) => {
      if (init.redirect !== 'manual') throw new TypeError('Failed to fetch');
      return { ok: false, status: 0, json: async () => JSON.parse('') };
    };
    for (const fetch of [redirected, async () => new Response('<h1>Forbidden</h1>', { status: 403 })]) {
      vi.stubGlobal('fetch', fetch);
      await expect(redeemCode(OLD, 'c', 'x')).rejects.toMatchObject({ key: 'noToken' });
    }
  });

  // With the cookie of a logged-in Haul along, a removed token would keep working.
  it('sends the token and no cookie', async () => {
    const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({ active: 0, queued: 0 }));
    vi.stubGlobal('fetch', fetch);
    await stats({ server: OLD, token: 't' } as never);
    expect(fetch.mock.calls[0]?.[1]).toMatchObject({ credentials: 'omit' });
  });
});
