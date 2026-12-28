import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import userscript from '../../crates/haul/src/captcha.user.js?raw';
import { answerCaptcha } from '../src/api';

const GREEN = '#6fcf97';
const RED = '#f07a6a';

const hash = '#haul-captcha=abc123&secret=s3cret&server=http%3A%2F%2Fraspberrypi%3A8080&kind=turnstile&sitekey=0x4AAA&enterprise=0&lang=en';

/** As much of an element as the captcha pages use. */
class El {
  style: Record<string, string> = {};
  attributes = new Map<string, string>();
  textContent = '';
  constructor(readonly tag: string) {}
  setAttribute = (k: string, v: string) => void this.attributes.set(k, v);
  getAttribute = (k: string) => this.attributes.get(k) ?? null;
  hasAttribute = (k: string) => this.attributes.has(k);
  appendChild = <T>(child: T) => child;
  replaceChildren = () => {};
}

/** The hoster's page; `fields` are the answer fields the widget has put on it. */
function hosterPage() {
  const made: El[] = [];
  const byId = new Map<string, El>();
  const fields: { value: string }[] = [];
  const create = (tag: string) => {
    const el = new El(tag);
    made.push(el);
    return el;
  };
  const document = Object.assign(new EventTarget(), {
    title: '',
    documentElement: new El('html'),
    head: new El('head'),
    body: new El('body'),
    createElement: create,
    querySelector: create,
    getElementById: (id: string) => {
      const el = byId.get(id) ?? create(id);
      byId.set(id, el);
      return el;
    },
    getElementsByName: () => fields,
  });
  const window = { stop: () => {}, close: () => {}, top: null as unknown };
  window.top = window;
  vi.stubGlobal('window', window);
  vi.stubGlobal('document', document);
  vi.stubGlobal('location', { hash, hostname: 'hoster.example', href: `https://hoster.example/file${hash}` });
  vi.stubGlobal('chrome', {
    i18n: { getMessage: (key: string, subs: string[]) => [key, ...subs].join(' ') },
    storage: { local: { get: async () => ({ server: 'http://raspberrypi:8080', captcha: true }) } },
    runtime: { getManifest: () => ({ version: '1' }), sendMessage: async () => ({ ok: true }) },
  });
  return {
    fields,
    root: document.documentElement as El & { innerHTML?: string },
    tags: () => made.map((el) => el.tag),
    shown: () => made.map((el) => el.textContent).join('\n'),
    color: (text: string) => made.find((el) => el.textContent.includes(text))?.style.color,
  };
}

const pages = {
  extension: () => import('../src/captcha-page'),
  userscript: async () => new Function(userscript)(),
};

describe.each(Object.entries(pages))('the captcha page of the %s', (name, open) => {
  beforeEach(() => {
    vi.resetModules();
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('takes the "did not load" message back when a slow widget appears after all', async () => {
    const { fields, shown } = hosterPage();
    await open();
    await vi.advanceTimersByTimeAsync(16_000);
    expect(shown()).toContain('challenges.cloudflare.com');
    fields.push({ value: '' });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(shown()).not.toContain('challenges.cloudflare.com');
  });

  // In a page stopped before its <body>, Chromium paints nothing when the new one comes from
  // createElement, only when the parser makes it: the captcha was there, but invisible.
  it('lets the parser make the new body, so that the browser paints it', async () => {
    const { root, tags } = hosterPage();
    await open();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(root.innerHTML).toMatch(/<body\b/);
    expect(tags()).not.toContain('body');
  });

  // [Haul's status and body, the extension's text, the userscript's text, colour]
  it.each([
    [204, '', 'captchaDone', 'Solved. Haul continues', GREEN],
    [403, '{"reason":"solved"}', 'captchaAlreadySolved', 'already solved, you can close', GREEN],
    [403, '{"reason":"expired"}', 'captchaExpired', 'has expired or was cancelled', RED],
    [403, '', 'captchaRejected', 'did not accept the answer', RED],
  ])('says what became of the answer: %i %s', async (status, body, key, text, expected) => {
    const { fields, color } = hosterPage();
    vi.stubGlobal('fetch', async () => new Response(body || null, { status }));
    chrome.runtime.sendMessage = (async (m: { id: string; secret: string; token: string }) => ({
      result: await answerCaptcha({ server: 'http://raspberrypi:8080' }, m.id, m.secret, m.token),
    })) as typeof chrome.runtime.sendMessage;
    await open();
    fields.push({ value: 'TOKEN' });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(color(name === 'extension' ? key : text)).toBe(expected);
  });
});

describe('the way of the answer', () => {
  beforeEach(() => {
    vi.resetModules();
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const refusal = (reason: string) => JSON.stringify({ reason });

  it.each([
    ['is not there', async () => undefined],
    // Chrome's promise when it stops the worker after the listener said it would answer.
    ['ends before it replies', () => Promise.reject(new Error('message channel closed before a response was received'))],
  ])('does not blame Haul when the background %s', async (_, sendMessage) => {
    const { fields, shown } = hosterPage();
    chrome.runtime.sendMessage = sendMessage as typeof chrome.runtime.sendMessage;
    await pages.extension();
    fields.push({ value: 'TOKEN' });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(shown()).toContain('captchaNoReply');
  });

  it.each([
    ['solved', 'captchaAlreadySolved'],
    ['expired', 'captchaExpired'],
    ['unknown', 'captchaRejected'],
  ])('brings the reason "%s" through the background', async (reason, key) => {
    const { fields, shown } = hosterPage();
    const listeners: ((msg: unknown, sender: unknown, reply: (v: unknown) => void) => unknown)[] = [];
    const event = { addListener: () => {} };
    Object.assign(chrome, { contextMenus: { onClicked: event } });
    Object.assign(chrome.runtime, {
      onInstalled: event,
      onStartup: event,
      onMessage: { addListener: (l: (typeof listeners)[number]) => listeners.push(l) },
      sendMessage: (msg: unknown) =>
        new Promise((reply) => {
          for (const l of listeners) l(msg, { tab: {} }, reply);
        }),
    });
    vi.stubGlobal('fetch', async () => new Response(refusal(reason), { status: 403 }));
    await import('../src/background');
    await pages.extension();
    fields.push({ value: 'TOKEN' });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(shown()).toContain(key);
  });

  it.each([
    ['solved', 'already solved, you can close'],
    ['expired', 'has expired or was cancelled'],
  ])('brings the reason "%s" through the userscript manager', async (reason, text) => {
    const { fields, shown } = hosterPage();
    vi.stubGlobal('GM_xmlhttpRequest', (o: { onload: (r: unknown) => void }) => o.onload({ status: 403, responseText: refusal(reason) }));
    await pages.userscript();
    fields.push({ value: 'TOKEN' });
    await vi.advanceTimersByTimeAsync(1_000);
    expect(shown()).toContain(text);
  });
});
