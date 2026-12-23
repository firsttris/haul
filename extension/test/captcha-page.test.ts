import { readFileSync } from 'node:fs';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const hash = '#haul-captcha=abc123&secret=s3cret&server=http%3A%2F%2Fraspberrypi%3A8080&kind=turnstile&sitekey=0x4AAA&enterprise=0&lang=en';
const userscript = readFileSync(new URL('../../crates/haul/src/captcha.user.js', import.meta.url), 'utf8');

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
  return { fields, shown: () => made.map((el) => el.textContent).join('\n') };
}

const pages = {
  extension: () => import('../src/captcha-page'),
  userscript: async () => new Function(userscript)(),
};

describe.each(Object.entries(pages))('the captcha page of the %s', (_, open) => {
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
});
