import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { devices, expect, test } from '@playwright/test';

/**
 * docs/screenshot*.png and docs/social-preview.png: packages in a haul that serve.ts started,
 * downloading from its stand-in for the internet. The photo archive finishes and is extracted, a
 * video finishes, three films wait unchecked in the link grabber, five downloads run under a
 * 60 MB/s limit, two wait. Each view is taken on the desktop; the queue also on a phone.
 */

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const DOCS = path.join(ROOT, 'docs');

const PACKAGES = [
  {
    packageName: 'Sintel & Tears of Steel 4K',
    links: ['http://download.blender.org/demo/movies/Sintel.2010.4K.HDR.mkv', 'http://download.blender.org/demo/movies/Tears.of.Steel.2012.2160p.mkv'],
  },
  {
    packageName: 'Linux ISOs',
    links: [
      'http://releases.ubuntu.com/24.04.1/ubuntu-24.04.1-desktop-amd64.iso',
      'http://cdimage.debian.org/debian-cd/13.1.0/amd64/iso-dvd/debian-13.1.0-amd64-DVD-1.iso',
    ],
  },
  {
    packageName: 'Blender Open Movies',
    links: [1, 2, 3].map((n) => `http://download.blender.org/archive/Blender-Open-Movies.part${n}.rar`),
  },
];

test('downloads', async ({ page, browser }) => {
  const api = page.request;
  expect((await api.post('/api/auth/login', { data: { user: 'demo', password: 'demo-password' } })).ok()).toBe(true);
  const settings = await (await api.get('/api/settings')).json();
  const put = await api.put('/api/settings', {
    data: { ...settings, maxParallel: 5, connectionsPerFile: 1, speedLimitKib: 60 * 1024, deleteArchives: true },
  });
  expect(put.ok()).toBe(true);

  await page.goto('/');
  const add = (packageName: string, links: string[]) => api.post('/api/links', { data: { packageName, links: links.join('\n'), start: true } });

  // First the photos, finished and extracted, and a video for the Done view
  expect((await add('Holiday Photos 2025', ['http://nas.example.com/Holiday-Photos-2025.7z'])).ok()).toBe(true);
  await expect(page.getByText(/extracted/)).toBeVisible();
  expect((await add('Big Buck Bunny', ['http://download.blender.org/demo/movies/BBB/bbb_sunflower_1080p_60fps_normal.mp4'])).ok()).toBe(true);
  await expect
    .poll(async () => {
      const packages: { name: string; downloads: { status: string }[] }[] = await (await api.get('/api/packages')).json();
      return packages.find((p) => p.name === 'Big Buck Bunny')?.downloads.every((d) => d.status === 'finished');
    })
    .toBe(true);
  // Films waiting in the link grabber, not started
  const films = ['Cosmos.Laundromat.2015.4K.mkv', 'Spring.2019.4K.mkv', 'Charge.2022.4K.mkv'];
  const grabbed = await api.post('/api/links', {
    data: { packageName: 'Blender Studio Films', links: films.map((f) => `http://download.blender.org/demo/movies/${f}`).join('\n'), start: false },
  });
  expect(grabbed.ok()).toBe(true);

  for (const p of PACKAGES) expect((await add(p.packageName, p.links)).ok()).toBe(true);
  await expect(page.getByText(/5 active · 2 queued/)).toBeVisible();
  // Long enough for every speed and ETA to settle
  await page.waitForTimeout(15_000);
  await page.mouse.move(0, 0);
  const shot = (name: string) => page.screenshot({ path: path.join(DOCS, name), animations: 'disabled', caret: 'hide' });
  await shot('screenshot.png');

  // The same queue on a phone, logged in with the desktop's session
  const phone = await browser.newContext({
    ...devices['iPhone 13'],
    colorScheme: 'dark',
    locale: 'en-US',
    timezoneId: 'Europe/Berlin',
    baseURL: new URL(page.url()).origin,
    storageState: await page.context().storageState(),
  });
  const mobile = await phone.newPage();
  await mobile.goto('/');
  await expect(mobile.getByText('Linux ISOs')).toBeVisible();
  await mobile.waitForTimeout(3_000);
  // From the page title down: speed, filters and the first packages
  await mobile.getByRole('heading', { name: 'Downloads' }).evaluate((h) => window.scrollTo(0, h.getBoundingClientRect().top + window.scrollY - 16));
  await mobile.screenshot({ path: path.join(DOCS, 'screenshot-mobile.png'), animations: 'disabled', caret: 'hide' });
  await phone.close();

  await page.goto('/linksammler');
  await expect(page.getByText('Charge.2022.4K.mkv', { exact: true })).toBeVisible();
  await page.waitForTimeout(3_000);
  // The package with its checked links, not the empty paste form above it
  await page
    .locator('section.card')
    .first()
    .evaluate((el) => window.scrollTo(0, el.getBoundingClientRect().top + window.scrollY - 24));
  await page.mouse.move(0, 0);
  await shot('screenshot-collector.png');

  await page.goto('/fertig');
  await expect(page.getByText('Holiday Photos 2025').first()).toBeVisible();
  await page.mouse.move(0, 0);
  await shot('screenshot-done.png');

  await page.goto('/accounts');
  await expect(page.getByRole('option', { name: 'Rapidgator', includeHidden: true })).toBeAttached();
  await page.waitForTimeout(1_000);
  await page.mouse.move(0, 0);
  await shot('screenshot-accounts.png');
});

// The image for Settings → Social preview on GitHub, with the picture above
test('social preview', async ({ browser }) => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 640 }, deviceScaleFactor: 1 });
  await page.goto(`file://${path.join(ROOT, 'scripts', 'social-preview', 'social-preview.html')}`);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: path.join(DOCS, 'social-preview.png') });
  await page.close();
});
