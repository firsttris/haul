import { HaulError, proxies, stats } from './api';
import { localize, t } from './i18n';
import { offerConnect } from './options-connect';
import { chosenProxy, fillProxySelect } from './proxy-select';
import { loadSettings, normalizeServer, originPattern, type Settings, saveSettings } from './settings';

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const form = $<HTMLFormElement>('form');
const server = $<HTMLInputElement>('server');
const token = $<HTMLInputElement>('token');
const cnl = $<HTMLInputElement>('cnl');
const start = $<HTMLInputElement>('start');
const captcha = $<HTMLInputElement>('captcha');
const proxy = $<HTMLSelectElement>('proxy');
const status = $<HTMLDivElement>('status');

function show(ok: boolean, text: string) {
  status.textContent = text;
  status.className = `status ${ok ? 'ok' : 'bad'}`;
}

/** The form's settings; throws on a missing or invalid address. */
function current(): Settings {
  const address = normalizeServer(server.value);
  if (!address) throw new Error('no address');
  return { server: address, token: token.value.trim(), cnl: cnl.checked, start: start.checked, captcha: captcha.checked, proxy: chosenProxy(proxy) };
}

const PAGES = ['http://*/*', 'https://*/*'];

/** Host permissions the extension has; Chrome grants the pages with the content scripts on install. */
let granted: string[] = [];
const refreshGranted = () =>
  void chrome.permissions.getAll().then((p) => {
    granted = p.origins ?? [];
  });
refreshGranted();
chrome.permissions.onAdded.addListener(refreshGranted);
chrome.permissions.onRemoved.addListener(refreshGranted);

/**
 * Asks for the Haul server and, for Click'n'Load and captchas, the pages when they are missing
 * (Firefox leaves them to the user). Called synchronously from the click: Firefox allows `permissions.request`
 * only while handling user input, not after an `await`. Already granted ones resolve without asking.
 */
function requestPermissions(s: Settings): Promise<boolean> {
  const origins = [originPattern(s.server)];
  if ((s.cnl || s.captcha) && !PAGES.every((p) => granted.includes(p))) origins.push(...PAGES);
  return chrome.permissions.request({ origins });
}

/** The profiles of the server in the proxy choice; it stays hidden when they cannot be read. */
async function loadProxies(s: Settings) {
  try {
    fillProxySelect(proxy, await proxies(s), s.proxy, true);
  } catch {
    /* the status line says what is wrong */
  }
}

async function check(s: Settings) {
  try {
    const st = await stats(s);
    show(true, t('connected', String(st.active), String(st.queued)));
    await loadProxies(s);
  } catch (e) {
    show(false, e instanceof HaulError ? t(e.key) : String(e));
  }
}

form.addEventListener('submit', (e) => {
  e.preventDefault();
  let s: Settings;
  try {
    s = current();
  } catch {
    show(false, t('badServer'));
    return;
  }
  const allowed = requestPermissions(s);
  void (async () => {
    if (!(await allowed)) {
      show(false, t('noPermission'));
      return;
    }
    await saveSettings(s);
    server.value = s.server;
    await check(s);
  })();
});

$<HTMLButtonElement>('test').addEventListener('click', () => {
  let s: Settings;
  try {
    s = current();
  } catch {
    show(false, t('badServer'));
    return;
  }
  const allowed = requestPermissions(s);
  void (async () => {
    if (!(await allowed)) return show(false, t('noPermission'));
    await check(s);
  })();
});

async function fill() {
  const s = await loadSettings();
  server.value = s.server;
  token.value = s.token;
  cnl.checked = s.cnl;
  start.checked = s.start;
  captcha.checked = s.captcha;
  if (s.server && s.token) await loadProxies(s);
}

localize();
void fill();
void offerConnect(async () => {
  await fill();
  await check(await loadSettings());
});
