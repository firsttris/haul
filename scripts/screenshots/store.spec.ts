import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, expect, type Page, test } from '@playwright/test';

/**
 * extension/store/images: the screenshots and promo tiles of the extension's store listings
 * (Chrome Web Store, Mozilla Add-ons, Edge Add-ons). The built extension (extension/dist/chrome,
 * bun run build:extension) runs in Chromium against the haul that serve.ts started, reached as
 * nas.local:8080. Its popup, its settings and haul's link grabber with the links it sent are
 * captured, then placed into the templates of scripts/store-images. Chrome's context menu cannot be
 * captured; screenshot-2-menu.html draws it. store-logo.png is the app icon at Edge's logo size.
 */

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const OUT = path.join(ROOT, 'extension', 'store', 'images');
const TEMPLATES = path.join(ROOT, 'scripts', 'store-images');
const RAW = path.join(os.tmpdir(), 'haul-store-images');
const EXTENSION = path.join(ROOT, 'extension', 'dist', 'chrome');
const SERVER = 'http://nas.local:8080';
const BASE = 'http://127.0.0.1:8437';

const LINKS = ['Sprite.Fright.2021.4K.mkv', 'Agent.327.2017.4K.mkv', 'Coffee.Run.2020.4K.mkv'].map((f) => `http://download.blender.org/demo/movies/${f}`);

/** Fills img[data-raw] of a template with the captures and saves it at the template's size (with alpha if transparent). */
async function render(page: Page, name: string, width: number, height: number, transparent = false) {
  await page.setViewportSize({ width, height });
  await page.goto(`file://${path.join(TEMPLATES, `${name}.html`)}`);
  await page.evaluate((raw) => {
    for (const img of document.querySelectorAll<HTMLImageElement>('img[data-raw]')) img.src = `file://${raw}/${img.dataset.raw}.png`;
  }, RAW);
  await page.evaluate(() => Promise.all([document.fonts.ready, ...[...document.images].map((i) => i.decode())]));
  await page.screenshot({ path: path.join(OUT, `${name}.png`), omitBackground: transparent });
}

// Extensions need Chromium itself, not the headless shell
const BROWSER = process.env.PLAYWRIGHT_CHROMIUM ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM } : { channel: 'chromium' };

test('store images', async () => {
  const context = await chromium.launchPersistentContext('', {
    ...BROWSER,
    locale: 'en-US',
    colorScheme: 'dark',
    deviceScaleFactor: 2,
    // The extension's texts follow the browser's language, which comes from the environment
    env: { ...process.env, LANG: 'en_US.UTF-8', LANGUAGE: 'en_US', LC_ALL: 'en_US.UTF-8' },
    args: [
      `--disable-extensions-except=${EXTENSION}`,
      `--load-extension=${EXTENSION}`,
      '--lang=en-US',
      '--host-resolver-rules=MAP nas.local:8080 127.0.0.1:8437',
    ],
  });
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent('serviceworker'));
  const id = new URL(worker.url()).host;

  // The API from here, not through Chromium's host mapping: playwright.config.ts's baseURL
  const api = context.request;
  const login = { data: { user: 'demo', password: 'demo-password' } };
  expect((await api.post(`${BASE}/api/auth/login`, login)).ok()).toBe(true);
  const { token } = await (await api.post(`${BASE}/api/settings/api-token`)).json();

  // Settings: stored the way the form does. Save asks permissions.request for the server's address,
  // which waits for a prompt headless Chromium never shows; the pages' http://*/* is granted already.
  const options = await context.newPage();
  await options.setViewportSize({ width: 760, height: 720 });
  await options.goto(`chrome-extension://${id}/options.html`);
  await options.evaluate((s) => chrome.storage.local.set(s), { server: SERVER, token, cnl: true, start: false });
  await options.reload();
  await expect(options.locator('#server')).toHaveValue(SERVER);
  // The line Save shows (Test connection asks permissions.request too): from a real call to haul
  await options.evaluate(
    async ({ server, token }) => {
      const res = await fetch(`${server}/api/stats`, { headers: { Authorization: `Bearer ${token}` } });
      const { active, queued } = await res.json();
      const status = document.getElementById('status') as HTMLElement;
      status.textContent = chrome.i18n.getMessage('connected', [String(active), String(queued)]);
      status.className = res.ok ? 'status ok' : 'status bad';
    },
    { server: SERVER, token },
  );
  await expect(options.locator('#status.ok')).toBeVisible();
  await options.locator('main.page').screenshot({ path: path.join(RAW, 'options.png') });

  // Popup, opened as a page of its size, with three links pasted
  const popup = await context.newPage();
  await popup.setViewportSize({ width: 392, height: 420 });
  await popup.goto(`chrome-extension://${id}/popup.html`);
  await expect(popup.locator('#stats')).not.toBeEmpty();
  await popup.locator('#links').fill(LINKS.join('\n'));
  // Taller, as the user can drag it, so that all three links show
  await popup.locator('#links').evaluate((t: HTMLTextAreaElement) => {
    t.style.height = '150px';
    t.scrollTop = 0;
    t.blur();
  });
  await popup.locator('main.popup').screenshot({ path: path.join(RAW, 'popup.png') });
  await popup.locator('#sendLinks').click();
  await expect(popup.locator('#status.ok')).toHaveText('3 links sent to Haul');

  // The links in haul's link grabber, checked online by the stand-in for the internet
  const web = await context.newPage();
  await web.setViewportSize({ width: 1280, height: 800 });
  await web.goto(SERVER);
  await web.evaluate((l) => fetch('/api/auth/login', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(l.data) }), login);
  await web.goto(`${SERVER}/linksammler`);
  const card = web.locator('section.card').filter({ hasText: 'Sprite.Fright.2021.4K.mkv' });
  await expect(card.getByText('Online', { exact: true })).toHaveCount(3);
  // From the package down: the page is too short to scroll it up, so it is taken taller and cut
  const top = await card.evaluate((el) => Math.round(el.getBoundingClientRect().top + window.scrollY) - 24);
  await web.setViewportSize({ width: 1280, height: top + 800 });
  await web.mouse.move(0, 0);
  await web.screenshot({ path: path.join(RAW, 'grabber.png'), clip: { x: 0, y: top, width: 1280, height: 800 }, animations: 'disabled', caret: 'hide' });

  await context.close();

  // The pictures, at the sizes the stores ask for (in CSS pixels, so at scale 1); Chromium's PNGs
  // carry no alpha channel, which the Chrome Web Store refuses
  const browser = await chromium.launch(BROWSER);
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  for (const name of ['screenshot-1-popup', 'screenshot-2-menu', 'screenshot-3-grabber', 'screenshot-4-options']) {
    await render(page, name, 1280, 800);
  }
  await render(page, 'promo-small', 440, 280);
  await render(page, 'promo-marquee', 1400, 560);
  // Rounded corners, so with alpha (Edge takes it; the Chrome Web Store's icon is the package's)
  await render(page, 'store-logo', 300, 300, true);
  await browser.close();
});
