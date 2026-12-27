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

it('does not call a missing reply of the extension a refusal', async () => {
  vi.resetModules();
  vi.useFakeTimers();
  const { fields, shown } = hosterPage();
  chrome.runtime.sendMessage = (async () => undefined) as typeof chrome.runtime.sendMessage;
  await pages.extension();
  fields.push({ value: 'TOKEN' });
  await vi.advanceTimersByTimeAsync(1_000);
  expect(shown()).toContain('captchaNoReply');
  expect(shown()).not.toContain('captchaRejected');
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
