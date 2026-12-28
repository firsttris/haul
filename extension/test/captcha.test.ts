import { afterEach, describe, expect, it, vi } from 'vitest';
import { answerCaptcha } from '../src/api';
import { isHaulPage, parseTask, sameServer, widget } from '../src/captcha-task';
import { manifest } from '../src/manifest';

// What Haul's UI puts into the fragment (Captchas.tsx, captchaUrl).
const hash = '#haul-captcha=abc123&secret=s3cr%2Bet&server=http%3A%2F%2Fraspberrypi%3A8080&kind=turnstile&sitekey=0x4AAA&enterprise=0&lang=de';

describe('parseTask', () => {
  it('reads the task Haul puts into the fragment', () => {
    expect(parseTask(hash)).toEqual({
      id: 'abc123',
      secret: 's3cr+et',
      kind: 'turnstile',
      sitekey: '0x4AAA',
      enterprise: false,
      server: 'http://raspberrypi:8080',
      lang: 'de',
    });
  });

  it('ignores pages without a task and incomplete or unknown ones', () => {
    expect(parseTask('')).toBeNull();
    expect(parseTask('#section-2')).toBeNull();
    expect(parseTask(hash.replace('kind=turnstile', 'kind=grid'))).toBeNull();
    expect(parseTask(hash.replace('&secret=s3cr%2Bet', ''))).toBeNull();
    expect(parseTask(hash.replace('sitekey=0x4AAA', 'sitekey='))).toBeNull();
    expect(parseTask(`${hash}&bad=%E0%A4%A`)).toBeNull();
  });
});

describe('widget', () => {
  it('loads the widget each kind needs and watches its answer field', () => {
    expect(widget({ kind: 'recaptcha', enterprise: true }, true)).toEqual({
      src: 'https://www.google.com/recaptcha/enterprise.js?hl=de',
      cls: 'g-recaptcha',
      field: 'g-recaptcha-response',
    });
    expect(widget({ kind: 'hcaptcha', enterprise: false }, false).field).toBe('h-captcha-response');
    expect(widget({ kind: 'turnstile', enterprise: false }, false).field).toBe('cf-turnstile-response');
  });
});

describe('servers', () => {
  it('compares scheme, host and port only', () => {
    expect(sameServer('http://raspberrypi:8080', 'http://raspberrypi:8080')).toBe(true);
    expect(sameServer('http://raspberrypi:8080/', 'http://raspberrypi:8080/haul')).toBe(true);
    expect(sameServer('https://raspberrypi:8080', 'http://raspberrypi:8080')).toBe(false);
    expect(sameServer('http://evil.example', 'http://raspberrypi:8080')).toBe(false);
    expect(sameServer('', 'http://raspberrypi:8080')).toBe(false);
  });

  it("recognises Haul's own pages only at the configured server", () => {
    expect(isHaulPage('http://raspberrypi:8080/einstellungen#captchas', 'http://raspberrypi:8080')).toBe(true);
    expect(isHaulPage('https://k2s.cc/file/abc', 'http://raspberrypi:8080')).toBe(false);
    expect(isHaulPage('http://raspberrypi:8080/', '')).toBe(false);
  });
});

describe('answerCaptcha', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('posts the answer to the configured server only, without the API token', async () => {
    const fetch = vi.fn(async () => new Response(null, { status: 204 }));
    vi.stubGlobal('fetch', fetch);
    expect(await answerCaptcha({ server: 'http://raspberrypi:8080' }, 'abc123', 's3cret', 'TOKEN')).toBe('taken');
    expect(fetch).toHaveBeenCalledWith('http://raspberrypi:8080/api/captcha/solve', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ id: 'abc123', secret: 's3cret', token: 'TOKEN' }),
      credentials: 'omit',
    });
  });

  it('reports a refused answer and an unreachable server', async () => {
    const refused = async (body: string | null) => {
      vi.stubGlobal('fetch', async () => new Response(body, { status: 403 }));
      return answerCaptcha({ server: 'http://raspberrypi:8080' }, 'a', 'b', 'c');
    };
    expect(await refused('{"reason":"solved"}')).toBe('solved');
    expect(await refused('{"reason":"expired"}')).toBe('expired');
    expect(await refused('{"reason":"unknown"}')).toBe('rejected');
    // An older Haul gives no reason, a reverse proxy its own page.
    expect(await refused(null)).toBe('rejected');
    expect(await refused('<h1>403</h1>')).toBe('rejected');
    vi.stubGlobal('fetch', async () => {
      throw new TypeError('Failed to fetch');
    });
    await expect(answerCaptcha({ server: 'http://raspberrypi:8080' }, 'a', 'b', 'c')).rejects.toMatchObject({ key: 'unreachable' });
    await expect(answerCaptcha({ server: '' }, 'a', 'b', 'c')).rejects.toMatchObject({ key: 'notConfigured' });
  });
});

describe('manifest', () => {
  it('runs the captcha script at document_start in the top frame, in the extension world', () => {
    for (const browser of ['chrome', 'firefox']) {
      const script = manifest(browser, '1.0.0').content_scripts.find((c) => c.js.includes('captcha-page.js'));
      expect(script).toEqual({ matches: ['http://*/*', 'https://*/*'], js: ['captcha-page.js'], run_at: 'document_start' });
    }
  });

  // Chrome refuses the widget's script when the extension's world adds it (its own CSP).
  it("loads the widget in the page's world, before the page is stopped", () => {
    for (const browser of ['chrome', 'firefox']) {
      const scripts = manifest(browser, '1.0.0').content_scripts;
      const widgetAt = scripts.findIndex((c) => c.js.includes('captcha-widget.js'));
      expect(scripts[widgetAt]).toMatchObject({ run_at: 'document_start', world: 'MAIN' });
      expect(widgetAt).toBeLessThan(scripts.findIndex((c) => c.js.includes('captcha-page.js')));
    }
  });
});
