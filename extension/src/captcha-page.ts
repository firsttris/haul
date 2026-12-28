/**
 * Content script in the extension's own world: solves Haul's reCaptcha, hCaptcha and Turnstile on
 * the hoster's page, like the userscript `haul-captcha.user.js` but without a userscript manager.
 *
 * Haul opens the hoster page with the task after `#haul-captcha=…` (the fragment never reaches the
 * hoster). This script replaces the page with the widget, which is valid there because it runs on
 * the hoster's domain, and hands the answer with the task's one-time secret to the background, which
 * sends it to the Haul server set up in the extension, never to an address the page names.
 *
 * Both this script and the userscript start at document_start. The one that shows the captcha marks
 * the page's root element (`CLAIM`); the userscript waits a moment and stands back when it finds the
 * mark. When the extension is not set up after all, it lets go (`RELEASE`) and the userscript takes
 * over. On Haul's own pages it leaves a mark (`PRESENT`), so Settings → Captchas knows it is there.
 */
import type { CaptchaResult } from './api';
import { CLAIM, isHaulPage, LOAD, LOAD_FAILED, PRESENT, parseTask, RELEASE, sameServer, type Task, widget } from './captcha-task';
import { t } from './i18n';
import { loadSettings } from './settings';

const task = window.top === window ? parseTask(location.hash) : null;
const root = document.documentElement;
const NOTE_COLOR = '#f0a43a';

if (task && root && !root.hasAttribute(CLAIM)) {
  root.setAttribute(CLAIM, 'extension');
  // Before the hoster's scripts run: they could redirect. The page is replaced in any case.
  stop();
  void loadSettings().then((s) => {
    if (s.captcha && s.server) return show(task, s.server);
    // Not set up here: the userscript, if there is one, takes over; else say what is missing.
    root.setAttribute(CLAIM, 'released');
    document.dispatchEvent(new CustomEvent(RELEASE));
    setTimeout(() => {
      if (root.getAttribute(CLAIM) === 'released') page(t('captchaNotSetUp'));
    }, 1000);
  });
} else if (!task) {
  void loadSettings().then((s) => {
    if (s.captcha && isHaulPage(location.href, s.server)) document.documentElement?.setAttribute(PRESENT, chrome.runtime.getManifest().version);
  });
}

function stop() {
  try {
    window.stop();
  } catch {
    /* already loaded */
  }
}

/** Replaces the page with Haul's: a heading, the hoster's name, and `note` below. */
function page(note: string) {
  const html = document.documentElement;
  // Through the parser: in a page stopped before its <body>, Chromium paints nothing when the new
  // one comes from createElement. The captcha would be there, but invisible.
  html.innerHTML = '<head></head><body></body>';
  const { head, body } = document;
  const meta = head.appendChild(document.createElement('meta'));
  meta.setAttribute('charset', 'utf-8');
  document.title = t('captchaTitle');
  body.setAttribute(
    'style',
    'margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0f1113;color:#e7e9ec;font:15px system-ui,sans-serif',
  );
  const box = body.appendChild(document.createElement('div'));
  box.setAttribute('style', 'max-width:420px;padding:24px;text-align:center');
  const h1 = box.appendChild(document.createElement('h1'));
  h1.setAttribute('style', 'font-size:20px;margin:0 0 6px');
  h1.textContent = t('captchaSolve');
  const host = box.appendChild(document.createElement('p'));
  host.setAttribute('style', 'color:#9aa1ab;margin:0 0 18px');
  host.textContent = location.hostname;
  const slot = box.appendChild(document.createElement('div'));
  slot.setAttribute('style', 'display:inline-block');
  const status = box.appendChild(document.createElement('p'));
  status.setAttribute('style', `margin:18px 0 0;color:${NOTE_COLOR}`);
  status.textContent = note;
  return { slot, status };
}

/** How long the widget may take to put its answer field on the page. */
const LOAD_MS = 15_000;

/** Says when the widget's script is blocked or shows nothing: the page would just stay empty. */
function watchLoading(field: string, say: () => void) {
  const failed = () => {
    if (document.getElementsByName(field).length === 0) say();
  };
  document.addEventListener(LOAD_FAILED, failed);
  setTimeout(failed, LOAD_MS);
}

/** What the page says about Haul's reply, and whether the captcha is done with. */
function outcome(r: { result?: CaptchaResult; error?: string } | undefined): { ok: boolean; text: string } {
  if (r?.error) return { ok: false, text: t('captchaUnreachable', r.error) };
  switch (r?.result) {
    case 'taken':
      return { ok: true, text: t('captchaDone') };
    case 'solved':
      return { ok: true, text: t('captchaAlreadySolved') };
    case 'expired':
      return { ok: false, text: t('captchaExpired') };
    case 'rejected':
      return { ok: false, text: t('captchaRejected') };
    default:
      return { ok: false, text: t('captchaNoReply') };
  }
}

/** Shows the widget and sends its answer on. */
function show(task: Task, server: string) {
  const de = (task.lang || navigator.language).toLowerCase().startsWith('de');
  const w = widget(task, de);
  const note = task.server && !sameServer(task.server, server) ? t('captchaOtherServer', server) : '';
  const { slot, status } = page(note);
  const el = slot.appendChild(document.createElement('div'));
  el.className = w.cls;
  el.setAttribute('data-sitekey', task.sitekey);
  const setStatus = (ok: boolean, text: string) => {
    status.style.color = ok ? '#6fcf97' : '#f07a6a';
    status.textContent = text;
  };
  const notLoaded = t('captchaNotLoaded', new URL(w.src).host);
  watchLoading(w.field, () => setStatus(false, notLoaded));
  // `captcha-widget.js` adds the widget's script: from this world Chrome does not let it load.
  document.dispatchEvent(new CustomEvent(LOAD));

  // The widget writes its answer into a form field: watched here, since a callback from the
  // extension's world cannot be handed to the widget in the page's world (Chrome and Firefox).
  const timer = setInterval(() => {
    const fields = [...document.getElementsByName(w.field)];
    // Only slow, not blocked: the widget is there after all.
    if (fields.length > 0 && status.textContent === notLoaded) {
      status.style.color = NOTE_COLOR;
      status.textContent = note;
    }
    const answer = fields.map((f) => (f as HTMLTextAreaElement).value).find(Boolean);
    if (!answer) return;
    clearInterval(timer);
    status.textContent = t('captchaSending');
    void chrome.runtime
      .sendMessage({ type: 'captcha', id: task.id, secret: task.secret, token: answer })
      .then((r: Parameters<typeof outcome>[0]) => {
        const { ok, text } = outcome(r);
        setStatus(ok, text);
        if (ok) setTimeout(() => window.close(), 1500);
      })
      .catch((e: unknown) => {
        // The background ended before it replied: the answer may have reached Haul all the same.
        console.error(e);
        setStatus(false, t('captchaNoReply'));
      });
  }, 400);
}
