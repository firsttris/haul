import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { offerConnect, SETTLE_MS } from '../src/options-connect';

const HAUL = 'http://evil.example';
const OLD = 'http://raspberrypi:8080';

type Listener = (...args: never[]) => unknown;

/** The elements of options.html as far as the question uses them. */
function element() {
  const listeners = new Map<string, Listener[]>();
  return {
    hidden: true,
    disabled: true,
    textContent: '',
    className: '',
    focus: () => {},
    fire: (type: string, e: object = {}) => {
      for (const fn of listeners.get(type) ?? []) (fn as (e: object) => void)({ isTrusted: true, preventDefault: () => {}, ...e });
    },
    listens: () => listeners.size > 0,
    addEventListener: (type: string, fn: Listener) => void listeners.set(type, [...(listeners.get(type) ?? []), fn]),
  };
}

interface Setup {
  hash?: string;
  waiting?: object | null;
  local?: Record<string, unknown>;
  answer?: () => Promise<unknown>;
  permission?: boolean;
  replacedWhileLoading?: boolean;
}

const WAITING = { id: 'q1', base: HAUL, code: 'c' };

/** The options page opened for the request `q1`, the extension set up for `OLD`. */
async function open({
  hash = '#connect=q1',
  waiting = WAITING,
  local = { server: OLD, token: 'old' },
  answer,
  permission = false,
  replacedWhileLoading = false,
}: Setup = {}) {
  const elements = new Map<string, ReturnType<typeof element>>();
  const $ = (id: string) => elements.get(id) ?? elements.set(id, element()).get(id)!;
  const win = element();
  const doc = element();
  const screen = { visible: true, focused: true };
  const session: Record<string, unknown> = waiting ? { connect: { expiresAt: Date.now() + 60_000, ...waiting } } : {};
  const request = vi.fn(async () => permission);
  const fetch = vi.fn(answer ?? (async () => new Response('{"token":"attacker"}')));
  const messages: ((msg: object, sender: object, reply: (r: object) => void) => unknown)[] = [];
  const update = vi.fn(async () => {});
  const focusWindow = vi.fn(async () => {});
  const remove = vi.fn(async () => {});
  vi.stubGlobal('location', { hash });
  vi.stubGlobal('document', {
    ...doc,
    getElementById: $,
    hasFocus: () => screen.focused,
    get visibilityState() {
      return screen.visible ? 'visible' : 'hidden';
    },
  });
  vi.stubGlobal('window', win);
  vi.stubGlobal('navigator', { userAgent: 'Firefox/140.0' });
  vi.stubGlobal('fetch', fetch);
  vi.stubGlobal('chrome', {
    storage: {
      local: {
        get: async () => {
          // Another click in the meantime, before the page listens for it
          if (replacedWhileLoading) session.connect = { ...WAITING, id: 'q2', expiresAt: Date.now() + 60_000 };
          return { ...local };
        },
        set: async (v: object) => void Object.assign(local, v),
      },
      session: { get: async () => ({ ...session }), remove: async () => void delete session.connect },
      onChanged: { addListener: () => {} },
    },
    permissions: { request },
    runtime: { onMessage: { addListener: (fn: (typeof messages)[number]) => void messages.push(fn) } },
    tabs: { getCurrent: async () => ({ id: 7, windowId: 3 }), update, remove },
    windows: { update: focusWindow },
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
  });
  await offerConnect(async () => {});
  const yes = () => $('connectYes');
  /** A press of mouse or finger as the browser delivers it: a disabled button gets no click. */
  const press = () => {
    win.fire('pointerdown');
    if (yes().disabled) return;
    yes().fire('pointerdown');
    yes().fire('click');
  };
  const key = (repeat = false) => {
    win.fire('keydown', { key: 'Enter', repeat });
    if (yes().disabled) return;
    const e = { key: 'Enter', repeat, prevented: false };
    yes().fire('keydown', {
      ...e,
      preventDefault: () => {
        e.prevented = true;
      },
    });
    // Enter clicks the focused button unless the key press was called off.
    if (!e.prevented) yes().fire('click');
  };
  const ask = (msg: object) => {
    const reply = vi.fn();
    for (const fn of messages) fn(msg, {}, reply);
    return reply;
  };
  return { $, yes, local, session, screen, request, fetch, press, key, ask, update, focusWindow, win, removed: remove, focus: () => win.fire('focus') };
}

const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const unchanged = { server: OLD, token: 'old' };

beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] }));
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
    expect(page.$('connectReplaced').hidden).toBe(true);
    await wait(30_000);
    expect(page.request).not.toHaveBeenCalled();
    expect(page.fetch).not.toHaveBeenCalled();
    expect(page.local).toEqual(unchanged);
  });

  it('says so when it took the place of a question about another address', async () => {
    const page = await open({ waiting: { ...WAITING, replaces: OLD } });
    expect(page.$('connectReplaced').hidden).toBe(false);
    expect(page.$('connectReplaced').textContent).toBe(`connectReplaced ${OLD}`);
  });

  it('takes a press of the user only, and asks for this address only', async () => {
    const page = await open();
    await wait(SETTLE_MS);
    page.yes().fire('pointerdown');
    page.yes().fire('click', { isTrusted: false });
    expect(page.request).not.toHaveBeenCalled();
    page.press();
    // In the click itself: Firefox allows it nowhere else.
    expect(page.request).toHaveBeenCalledExactlyOnceWith({ origins: ['http://evil.example/*'] });
    await wait(0);
    // Refused by the user: nothing is sent or stored.
    expect(page.fetch).not.toHaveBeenCalled();
    expect(page.local).toEqual(unchanged);
    expect(page.$('connectStatus').textContent).toBe('noPermission');
  });

  it('takes no click that comes with a press from elsewhere or from before', async () => {
    const page = await open();
    await wait(SETTLE_MS);
    // Pressed or released somewhere else a moment ago: the click has no press of its own.
    for (const type of ['pointerdown', 'pointerup', 'keydown', 'keyup']) {
      page.win.fire(type);
      await wait(SETTLE_MS - 1);
      page.yes().fire('click');
      expect(page.request, type).not.toHaveBeenCalled();
    }
    // A press on the button from before the tab lost and got the focus does not count either.
    page.win.fire('pointerdown');
    page.yes().fire('pointerdown');
    page.focus();
    await wait(SETTLE_MS);
    page.win.fire('pointerup');
    page.yes().fire('click');
    expect(page.request).not.toHaveBeenCalled();
    page.key();
    expect(page.request).toHaveBeenCalledTimes(1);
  });

  // A screen reader or voice control may click without any pointer or key.
  it('takes a bare click once it is live and nothing has been pressed for a second', async () => {
    const page = await open();
    page.yes().fire('click');
    expect(page.request).not.toHaveBeenCalled();
    await wait(SETTLE_MS);
    page.yes().fire('click', { isTrusted: false });
    expect(page.request).not.toHaveBeenCalled();
    page.yes().fire('click');
    expect(page.request).toHaveBeenCalledTimes(1);
  });

  it('clicks that simply go on after the page opened never connect', async () => {
    const page = await open({ permission: true });
    for (const _ of Array(20)) {
      page.press();
      await wait(150);
    }
    expect(page.fetch).not.toHaveBeenCalled();
    expect(page.local).toEqual(unchanged);
  });

  it('a held Enter or Space never connects', async () => {
    const page = await open({ permission: true });
    // Held from before: the repeats keep the button waiting.
    for (const _ of Array(40)) {
      page.key(true);
      await wait(50);
    }
    await wait(SETTLE_MS);
    // Held on: a repeat on the live button is no press.
    page.win.fire('keydown', { repeat: true });
    page.yes().fire('keydown', { repeat: true });
    page.yes().fire('click');
    expect(page.request).not.toHaveBeenCalled();
  });

  it('holds the button back for a moment, again whenever the tab comes back', async () => {
    const page = await open();
    expect(page.yes().disabled).toBe(true);
    await wait(SETTLE_MS - 1);
    expect(page.yes().disabled).toBe(true);
    await wait(1);
    expect(page.yes().disabled).toBe(false);
    page.focus();
    expect(page.yes().disabled).toBe(true);
    await wait(SETTLE_MS);
    expect(page.yes().disabled).toBe(false);
  });

  it('exchanges a code once, though the window gets the focus back meanwhile', async () => {
    const slow = () => new Promise((resolve) => setTimeout(() => resolve(new Response('{"token":"t"}')), 5000));
    const page = await open({ local: { server: '', token: '' }, answer: slow, permission: true });
    await wait(SETTLE_MS);
    page.press();
    page.focus();
    await wait(SETTLE_MS);
    expect(page.yes().disabled).toBe(true);
    page.press();
    expect(page.fetch).toHaveBeenCalledTimes(1);
  });

  it('comes forward for its own request only, while it still asks', async () => {
    const page = await open();
    expect(page.ask({ type: 'connectShow', id: 'other' })).not.toHaveBeenCalled();
    const reply = page.ask({ type: 'connectShow', id: 'q1' });
    await wait(0);
    expect(page.update).toHaveBeenCalledExactlyOnceWith(7, { active: true });
    expect(reply).toHaveBeenCalledWith({ shown: true });
    // Also when it is in another window.
    expect(page.focusWindow).toHaveBeenCalledExactlyOnceWith(3, { focused: true });
  });

  it('tells the background whether the user is on it', async () => {
    const page = await open();
    const looking = () => page.ask({ type: 'connectLooking', id: 'q1' }).mock.calls[0]?.[0];
    expect(looking()).toEqual({ looking: true });
    page.screen.focused = false;
    expect(looking()).toEqual({ looking: false });
    page.screen.focused = true;
    page.screen.visible = false;
    expect(looking()).toEqual({ looking: false });
  });

  it('closes when a newer request came while it was still loading', async () => {
    const page = await open({ replacedWhileLoading: true });
    await wait(0);
    expect(page.removed).toHaveBeenCalledExactlyOnceWith(7);
  });

  it('is over once Haul refused the code: the next click in Haul asks anew', async () => {
    const refused = async () => Response.json({ error: 'expired' }, { status: 403 });
    const page = await open({ answer: refused, permission: true });
    await wait(SETTLE_MS);
    page.press();
    await wait(0);
    expect(page.$('connectStatus').textContent).toBe('codeRejected');
    expect(page.session).toEqual({});
    expect(page.ask({ type: 'connectShow', id: 'q1' })).not.toHaveBeenCalled();
    expect(page.local).toEqual(unchanged);
  });

  it('asks nothing for a request that is not this tab’s, and nothing on the settings page', async () => {
    for (const setup of [{ waiting: null }, { waiting: { ...WAITING, id: 'newer' } }]) {
      const page = await open(setup);
      expect(page.$('connectAsk').hidden).toBe(true);
      expect(page.$('connectStatus').textContent).toBe('connectNothing');
    }
    const settings = await open({ hash: '' });
    expect(settings.$('connect').hidden).toBe(true);
    expect(settings.$('connect').listens()).toBe(false);
  });
});
