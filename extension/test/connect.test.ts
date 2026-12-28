import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { redeemCode } from '../src/api';
import { browserName } from '../src/browser-name';
import { askedFor, forgetPending, onReplaced, openConnect, pendingConnect } from '../src/connect';
import { manifest } from '../src/manifest';
import { connect, switchNote } from '../src/options-connect';

const CODE = 'a'.repeat(64);
const HAUL = 'http://raspberrypi:8080';

/** `chrome` as far as connecting uses it. */
function browser(local: Record<string, unknown> = {}) {
  const session: Record<string, unknown> = {};
  const area = (data: Record<string, unknown>) => ({
    get: vi.fn(async (keys: string | string[]) => Object.fromEntries([keys].flat().flatMap((k) => (k in data ? [[k, data[k]]] : [])))),
    set: vi.fn(async (values: object) => void Object.assign(data, values)),
    remove: vi.fn(async (key: string) => void delete data[key]),
  });
  const create = vi.fn(async (_: { url: string }) => {
    return { id: create.mock.calls.length };
  });
  const local_ = area(local);
  const changed: ((changes: object, area: string) => void)[] = [];
  vi.stubGlobal('chrome', {
    storage: { session: area(session), local: local_, onChanged: { addListener: (fn: (typeof changed)[number]) => void changed.push(fn) } },
    tabs: { create },
    runtime: { getURL: (path: string) => `chrome-extension://id/${path}` },
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
  });
  return { local, session, create, changed, setLocal: local_.set };
}

const sender = (url = `${HAUL}/einstellungen/integration`, frameId = 0) => ({ url, frameId, tab: { id: 9 } }) as chrome.runtime.MessageSender;
const ask = (code = CODE, from = sender()) => openConnect({ type: 'connect', code }, from);

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('the address asked about', () => {
  it('is the origin the browser names for the sender, top frame only', () => {
    expect(askedFor(sender())).toBe(HAUL);
    expect(askedFor(sender('https://example.org/some/path?x=1'))).toBe('https://example.org');
    expect(askedFor(sender(undefined, 3))).toBeNull();
    expect(askedFor({ frameId: 0, url: HAUL } as chrome.runtime.MessageSender)).toBeNull();
    expect(askedFor(sender('file:///etc'))).toBeNull();
  });
});

describe('opening the page that asks', () => {
  beforeEach(() => vi.useFakeTimers());

  it('opens the options page and stores nothing but the request', async () => {
    const b = browser();
    expect(await ask()).toBe('opened');
    expect(b.create).toHaveBeenCalledExactlyOnceWith({ url: 'chrome-extension://id/options.html#connect' });
    expect(await pendingConnect()).toMatchObject({ base: HAUL, code: CODE });
    expect(b.setLocal).not.toHaveBeenCalled();
  });

  it('tells the page of an older request that a newer one took its place', () => {
    const b = browser();
    const replaced = vi.fn();
    onReplaced(CODE, replaced);
    const change = (code: string | undefined, area = 'session') => {
      for (const fn of b.changed) fn({ connect: code ? { newValue: { code } } : { oldValue: { code: CODE } } }, area);
    };
    change(CODE);
    change(undefined);
    change('b'.repeat(64), 'local');
    expect(replaced).not.toHaveBeenCalled();
    change('b'.repeat(64));
    expect(replaced).toHaveBeenCalledTimes(1);
  });

  it('refuses what is no code, and forgets a request with its own code only', async () => {
    const b = browser();
    expect(await openConnect({ code: 'x" onload="' }, sender())).toBe('failed');
    expect(await openConnect({}, sender())).toBe('failed');
    expect(b.create).not.toHaveBeenCalled();
    await ask();
    await forgetPending('b'.repeat(64));
    expect(await pendingConnect()).toBeDefined();
    await forgetPending(CODE);
    expect(await pendingConnect()).toBeUndefined();
    await ask();
    vi.advanceTimersByTime(5 * 60_000 + 1);
    expect(await pendingConnect()).toBeUndefined();
  });
});

describe('after the user said yes', () => {
  const pending = { base: HAUL, code: CODE, expiresAt: Date.now() + 1000 };
  const answers = (response: Response) => {
    const fetch = vi.fn(async (_url: string, _init: RequestInit) => response);
    vi.stubGlobal('fetch', fetch);
    vi.stubGlobal('navigator', { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Chrome/140', brave: {} });
    return fetch;
  };

  it('exchanges the code at the confirmed address and stores both', async () => {
    const b = browser({ server: 'http://old:8080', token: 'old', proxy: 3 });
    const fetch = answers(Response.json({ token: 'fresh' }));
    await connect(pending, Promise.resolve(true));
    expect(fetch).toHaveBeenCalledExactlyOnceWith(`${HAUL}/api/extension/connect`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${CODE}` },
      body: JSON.stringify({ browser: 'Brave, Linux' }),
      redirect: 'manual',
      credentials: 'omit',
    });
    // Another Haul: its proxy profiles are others.
    expect(b.local).toEqual({ server: HAUL, token: 'fresh', proxy: null });
  });

  it('keeps the proxy of the same Haul', async () => {
    const b = browser({ server: HAUL, token: 'old', proxy: 3 });
    answers(Response.json({ token: 'fresh' }));
    await connect(pending, Promise.resolve(true));
    expect(b.local).toEqual({ server: HAUL, token: 'fresh', proxy: 3 });
  });

  it('sends and stores nothing without the permission', async () => {
    const b = browser();
    const fetch = answers(Response.json({ token: 'fresh' }));
    await expect(connect(pending, Promise.resolve(false))).rejects.toMatchObject({ key: 'noPermission' });
    expect(fetch).not.toHaveBeenCalled();
    expect(b.setLocal).not.toHaveBeenCalled();
  });

  it('keeps the old connection when Haul refuses', async () => {
    for (const [response, key] of [
      [Response.json({ error: 'expired' }, { status: 403 }), 'codeRejected'],
      // The login page of a reverse proxy, or a Haul without the endpoint
      [new Response('<h1>Sign in</h1>'), 'noToken'],
      [new Response('{}', { status: 404 }), 'noToken'],
      [new Response('{"token":""}'), 'noToken'],
    ] as const) {
      const b = browser({ server: 'http://old:8080', token: 'old' });
      answers(response);
      await expect(connect(pending, Promise.resolve(true))).rejects.toMatchObject({ key });
      expect(b.local).toEqual({ server: 'http://old:8080', token: 'old' });
    }
    vi.stubGlobal('fetch', async () => {
      throw new TypeError('Failed to fetch');
    });
    await expect(redeemCode(HAUL, CODE, 'x')).rejects.toMatchObject({ key: 'unreachable' });
  });

  it('says when another address is replaced, with both', () => {
    browser();
    expect(switchNote('', HAUL)).toBe('');
    expect(switchNote(HAUL, HAUL)).toBe('connectSame');
    expect(switchNote('http://old:8080', HAUL)).toBe(`connectSwitch http://old:8080 ${HAUL}`);
  });
});

describe('browserName', () => {
  it('names browser and system', () => {
    const chrome = (brand: string, system: string) => ({
      userAgent: `Mozilla/5.0 (${system}) AppleWebKit/537.36 Chrome/140`,
      userAgentData: { brands: [{ brand: 'Chromium' }, { brand }] },
    });
    expect(browserName(chrome('Google Chrome', 'Windows NT 10.0'))).toBe('Chrome, Windows');
    expect(browserName(chrome('Microsoft Edge', 'Macintosh; Intel Mac OS X 10_15_7'))).toBe('Edge, macOS');
    expect(browserName({ userAgent: 'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0' })).toBe('Firefox, Linux');
    expect(browserName({ userAgent: 'Mozilla/5.0 (Linux; Android 14) Firefox/140.0' })).toBe('Firefox, Android');
    expect(browserName({ userAgent: 'something' })).toBe('Chromium');
  });
});

describe('manifest', () => {
  it('asks for no new permission, and runs the connect script in the top frame only', () => {
    for (const name of ['chrome', 'firefox']) {
      const m = manifest(name, '1.0.0');
      expect(m.permissions).toEqual(['contextMenus', 'storage']);
      expect(m.optional_host_permissions).toEqual(['http://*/*', 'https://*/*']);
      expect(m.content_scripts.find((c) => c.js.includes('connect-page.js'))).toEqual({
        matches: ['http://*/*', 'https://*/*'],
        js: ['connect-page.js'],
        run_at: 'document_start',
      });
      expect(m).not.toHaveProperty('externally_connectable');
      expect(m).not.toHaveProperty('web_accessible_resources');
    }
  });
});
