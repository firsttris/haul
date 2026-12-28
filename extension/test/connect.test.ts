import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { redeemCode } from '../src/api';
import { browserName } from '../src/browser-name';
import { askedFor, openConnect, pendingConnect } from '../src/connect';
import { manifest } from '../src/manifest';
import { connect, switchNote } from '../src/options-connect';

const CODE = 'a'.repeat(64);
const HAUL = 'http://raspberrypi:8080';

/** `chrome` as far as connecting uses it. */
function browser(local: Record<string, unknown> = {}) {
  const session: Record<string, unknown> = {};
  const tabs = new Set<number>();
  const area = (data: Record<string, unknown>) => ({
    get: vi.fn(async (keys: string | string[]) => Object.fromEntries([keys].flat().flatMap((k) => (k in data ? [[k, data[k]]] : [])))),
    set: vi.fn(async (values: object) => void Object.assign(data, values)),
    remove: vi.fn(async (key: string) => void delete data[key]),
  });
  const create = vi.fn(async (_: { url: string }) => {
    const id = create.mock.calls.length;
    tabs.add(id);
    return { id };
  });
  const update = vi.fn(async (id: number) => {
    if (!tabs.has(id)) throw new Error('no tab');
  });
  const local_ = area(local);
  vi.stubGlobal('chrome', {
    storage: { session: area(session), local: local_ },
    tabs: { create, update },
    runtime: { getURL: (path: string) => `chrome-extension://id/${path}` },
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
  });
  return { local, session, tabs, create, update, setLocal: local_.set };
}

const sender = (url = `${HAUL}/einstellungen/integration`, frameId = 0) => ({ url, frameId, tab: { id: 9 } }) as chrome.runtime.MessageSender;
const ask = (base = HAUL, from = sender()) => openConnect({ type: 'connect', code: CODE, base }, from);

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('the address asked about', () => {
  it('is of the origin the browser names for the sender, top frame only', () => {
    expect(askedFor({ base: HAUL }, sender())).toBe(HAUL);
    expect(askedFor({ base: 'https://example.org/haul/' }, sender('https://example.org/haul/einstellungen/integration'))).toBe('https://example.org/haul');
    // A page that names another server than its own
    expect(askedFor({ base: HAUL }, sender('http://evil.example/'))).toBeNull();
    expect(askedFor({ base: 'http://evil.example' }, sender())).toBeNull();
    expect(askedFor({ base: 'https://raspberrypi:8080' }, sender())).toBeNull();
    expect(askedFor({ base: HAUL }, sender(undefined, 3))).toBeNull();
    expect(askedFor({ base: HAUL }, { frameId: 0, url: HAUL } as chrome.runtime.MessageSender)).toBeNull();
    expect(askedFor({ base: 'nonsense' }, sender())).toBeNull();
    expect(askedFor({ base: 'file:///etc' }, sender('file:///etc'))).toBeNull();
  });
});

describe('opening the page that asks', () => {
  beforeEach(() => vi.useFakeTimers());

  it('opens the options page and stores nothing but the request', async () => {
    const b = browser();
    expect(await ask()).toBe('opened');
    expect(b.create).toHaveBeenCalledExactlyOnceWith({ url: 'chrome-extension://id/options.html#connect' });
    expect(await pendingConnect()).toMatchObject({ base: HAUL, code: CODE, tabId: 1 });
    expect(b.setLocal).not.toHaveBeenCalled();
  });

  it('opens one at a time and never swaps what the user is reading', async () => {
    const b = browser();
    const evil = () => ask('http://evil.example', sender('http://evil.example/'));
    const [first, second] = await Promise.all([ask(), evil()]);
    expect([first, second]).toEqual(['opened', 'busy']);
    expect(await evil()).toBe('busy');
    expect(b.create).toHaveBeenCalledTimes(1);
    expect(b.update).toHaveBeenLastCalledWith(1, { active: true });
    expect((await pendingConnect())?.base).toBe(HAUL);
    // The tab was closed: the next click opens a new one.
    b.tabs.clear();
    expect(await ask()).toBe('opened');
    expect(b.create).toHaveBeenCalledTimes(2);
  });

  it('refuses what is no code, and forgets a request with the code', async () => {
    const b = browser();
    expect(await openConnect({ code: 'x" onload="', base: HAUL }, sender())).toBe('failed');
    expect(await openConnect({ base: HAUL }, sender())).toBe('failed');
    expect(b.create).not.toHaveBeenCalled();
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
      redirect: 'error',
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
      [new Response('{}', { status: 403 }), 'codeRejected'],
      [new Response('{}', { status: 429 }), 'tooManyCodes'],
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
