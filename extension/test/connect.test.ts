import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { answerCaptcha, forwardCnl, redeemCode, sendLinks, stats } from '../src/api';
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
  /** The question pages that are open, by the id in their address. */
  const pages = new Set<string>();
  /** The addresses asked about, in the order the user saw them come up. */
  const shown: string[] = [];
  const create = vi.fn(async ({ url }: { url: string }) => {
    pages.add(url.split('=')[1]!);
    shown.push((session.connect as { base: string }).base);
    return { id: create.mock.calls.length };
  });
  /** The window that has the focus, and whether the user is on the question page right now. */
  const screen = { window: 1, onQuestion: false };
  const sendMessage = vi.fn(async ({ type, id }: { type: string; id: string }) => {
    if (!pages.has(id)) throw new Error('Could not establish connection');
    if (type === 'connectLooking') return { looking: screen.onQuestion };
    shown.push((session.connect as { base: string }).base);
    return { shown: true };
  });
  const local_ = area(local);
  const changed: ((changes: object, area: string) => void)[] = [];
  vi.stubGlobal('chrome', {
    storage: { session: area(session), local: local_, onChanged: { addListener: (fn: (typeof changed)[number]) => void changed.push(fn) } },
    tabs: { create },
    windows: { get: async (id: number) => ({ focused: id === screen.window }) },
    runtime: { getURL: (path: string) => `chrome-extension://id/${path}`, sendMessage },
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
  });
  return { local, session, create, changed, pages, shown, screen, setLocal: local_.set };
}

const sender = (url = `${HAUL}/einstellungen/integration`, frameId = 0, tab: object = {}) =>
  ({ url, frameId, tab: { id: 9, active: true, windowId: 1, ...tab } }) as chrome.runtime.MessageSender;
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

  it('opens the options page for this request and stores nothing else', async () => {
    const b = browser();
    expect(await ask()).toBe('opened');
    const pending = await pendingConnect();
    expect(pending).toMatchObject({ base: HAUL, code: CODE, replaces: undefined });
    // The tab is bound to the request it was opened for.
    expect(b.create).toHaveBeenCalledExactlyOnceWith({ url: `chrome-extension://id/options.html#connect=${pending!.id}` });
    expect(b.setLocal).not.toHaveBeenCalled();
  });

  it('brings the open question forward for the same address, keeping its request', async () => {
    const b = browser();
    await ask();
    const first = await pendingConnect();
    expect(await ask('b'.repeat(64))).toBe('opened');
    expect(b.create).toHaveBeenCalledTimes(1);
    expect(await pendingConnect()).toEqual(first);
    // Closed, or used for another page: a new one
    b.pages.clear();
    await ask('c'.repeat(64));
    expect(b.create).toHaveBeenCalledTimes(2);
    expect((await pendingConnect())?.code).toBe('c'.repeat(64));
  });

  it('a click in the own Haul never shows the question of another site', async () => {
    const b = browser();
    const evil = sender('http://evil.example/');
    await Promise.all([ask(CODE, evil), ask('b'.repeat(64))]);
    expect(b.shown.at(-1)).toBe(HAUL);
    await ask(CODE, evil);
    await ask('d'.repeat(64));
    expect(b.shown.at(-1)).toBe(HAUL);
    // The new question says which one it took the place of.
    expect(await pendingConnect()).toMatchObject({ base: HAUL, code: 'd'.repeat(64), replaces: 'http://evil.example' });
  });

  // A click arms a page for a while: it can keep its code and send it once the user is elsewhere.
  const evil = (tab: object) => ask('e'.repeat(64), sender('http://evil.example/', 0, tab));

  it('takes no request of a page in the background', async () => {
    const b = browser();
    expect(await ask()).toBe('opened');
    expect(await evil({ active: false })).toBe('failed');
    expect(b.create).toHaveBeenCalledTimes(1);
    expect((await pendingConnect())?.base).toBe(HAUL);
  });

  it('takes no request of a window without the focus, such as a popup of a page', async () => {
    const b = browser();
    await ask();
    expect(await evil({ active: true, windowId: 2 })).toBe('failed');
    expect(b.create).toHaveBeenCalledTimes(1);
  });

  it('takes no request while the user is on the question page', async () => {
    const b = browser();
    await ask();
    b.screen.onQuestion = true;
    expect(await evil({})).toBe('failed');
    expect(b.create).toHaveBeenCalledTimes(1);
    expect((await pendingConnect())?.base).toBe(HAUL);
  });

  it('lets the own Haul in front replace a question left behind by another site', async () => {
    const b = browser();
    await evil({});
    expect(await ask()).toBe('opened');
    expect(b.shown.at(-1)).toBe(HAUL);
  });

  it('does not speak of a question the user has closed', async () => {
    const b = browser();
    await evil({});
    b.pages.clear();
    await ask();
    expect((await pendingConnect())?.replaces).toBeUndefined();
  });

  it('a website cannot write into the address with its path', async () => {
    browser();
    await ask(CODE, sender(`http://evil.example/${'-'.repeat(3000)}/Connect/with/Haul/at/${HAUL}`));
    expect((await pendingConnect())?.base).toBe('http://evil.example');
  });

  it('tells the page of an older request that a newer one took its place', () => {
    const b = browser();
    const replaced = vi.fn();
    onReplaced('one', replaced);
    const change = (id: string | undefined, area = 'session') => {
      for (const fn of b.changed) fn({ connect: id ? { newValue: { id } } : { oldValue: { id: 'one' } } }, area);
    };
    change('one');
    change(undefined);
    change('two', 'local');
    expect(replaced).not.toHaveBeenCalled();
    change('two');
    expect(replaced).toHaveBeenCalledTimes(1);
  });

  it('refuses what is no code, and forgets its own request only', async () => {
    const b = browser();
    expect(await openConnect({ code: 'x" onload="' }, sender())).toBe('failed');
    expect(await openConnect({}, sender())).toBe('failed');
    expect(b.create).not.toHaveBeenCalled();
    await ask();
    await forgetPending('another');
    const pending = await pendingConnect();
    expect(pending).toBeDefined();
    await forgetPending(pending!.id);
    expect(await pendingConnect()).toBeUndefined();
    await ask();
    vi.advanceTimersByTime(5 * 60_000 + 1);
    expect(await pendingConnect()).toBeUndefined();
  });
});

describe('after the user said yes', () => {
  const pending = { id: 'q1', base: HAUL, code: CODE, expiresAt: Date.now() + 1000 };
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

  it('a login page of a proxy is no "Haul is not reachable", its refusal no expired code', async () => {
    // A browser throws on a redirect with `redirect: 'error'`, and hides it with `'manual'`.
    const redirected = async (_url: string, init: RequestInit) => {
      if (init.redirect !== 'manual') throw new TypeError('Failed to fetch');
      return { ok: false, status: 0, json: async () => JSON.parse('') };
    };
    for (const fetch of [redirected, async () => new Response('<h1>Forbidden</h1>', { status: 403 })]) {
      vi.stubGlobal('fetch', fetch);
      await expect(redeemCode(HAUL, CODE, 'x')).rejects.toMatchObject({ key: 'noToken' });
    }
  });

  // Single sign-on answers with its login page, also after a redirect: that is not Haul.
  it("takes a web page for no answer of Haul, for links, Click'n'Load, the status and captchas", async () => {
    const page = () => new Response('<!doctype html><form>Sign in</form>', { headers: { 'Content-Type': 'text/html; charset=utf-8' } });
    vi.stubGlobal('fetch', async () => page());
    const s = { server: HAUL, token: 't', start: false, proxy: null } as never;
    for (const call of [
      () => stats(s),
      () => sendLinks(s, ['http://example.com/a']),
      () => forwardCnl(s, 'add', 'urls=x', 'http://example.com/'),
      () => answerCaptcha(s, 'id', 'secret', 'answer'),
    ]) {
      await expect(call()).rejects.toMatchObject({ key: 'loginPage' });
    }
    vi.stubGlobal('fetch', async () => new Response('success\r\n', { headers: { 'Content-Type': 'text/plain' } }));
    await expect(forwardCnl(s, 'add', 'urls=x', 'http://example.com/')).resolves.toBeUndefined();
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
