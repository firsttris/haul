// ==UserScript==
// @name         Haul Captcha
// @namespace    https://github.com/firsttris/haul
// @version      4
// @description  Solves captchas for Haul on the hoster's own page.
// @match        *://*/*
// @run-at       document-start
// @grant        GM_xmlhttpRequest
// @connect      *
// @noframes
// ==/UserScript==
//
// Haul opens the hoster page with the challenge after "#haul-captcha=…". The fragment never
// reaches the hoster. Only then this script replaces the page with the captcha widget; the
// token is valid because the widget runs on the hoster's domain. The token goes back to Haul
// with the challenge's one-time secret. GM_xmlhttpRequest, because a https page may not call
// a http server in the home network itself.
//
// Haul's browser extension does the same. When both are installed, the one that shows the
// captcha marks the page's root element (data-haul-captcha). This script waits up to WAIT_MS for
// the extension's mark and stands back when it finds it, unless the extension lets go again
// (`haul-captcha-release`, when it is not set up). It must not stop the page before that: a
// stopped page gets no content scripts, so the extension would never see it.
(function () {
  'use strict';
  if (!/[#&]haul-captcha=/.test(location.hash)) return;
  var CLAIM = 'data-haul-captcha';
  var WAIT_MS = 300;
  var claimed = function () {
    var v = document.documentElement && document.documentElement.getAttribute(CLAIM);
    return !!v && v !== 'released';
  };
  document.addEventListener('haul-captcha-release', start, { once: true });
  var waited = 0;
  var wait = setInterval(function () {
    waited += 20;
    if (claimed()) {
      clearInterval(wait);
    } else if (waited >= WAIT_MS) {
      clearInterval(wait);
      start();
    }
  }, 20);

  function start() {
    if (claimed()) return;
    try {
      window.stop();
    } catch (e) {
      /* already loaded */
    }
    var p = {};
    location.hash.slice(1).split('&').forEach(function (kv) {
      var i = kv.indexOf('=');
      if (i > 0) p[kv.slice(0, i)] = decodeURIComponent(kv.slice(i + 1));
    });
    var de = (p.lang || navigator.language || '').toLowerCase().indexOf('de') === 0;
    var T = de
      ? { title: 'Captcha für Haul', solve: 'Captcha lösen', sending: 'Wird an Haul geschickt …', done: 'Gelöst. Haul lädt weiter, dieser Tab kann zu.', solved: 'Dieses Captcha ist schon gelöst, dieser Tab kann zu.', expired: 'Dieses Captcha ist abgelaufen oder wurde abgebrochen. Drücke in Haul noch einmal „Lösen“, sobald dort wieder eines wartet.', failed: 'Haul hat die Antwort nicht angenommen (Captcha abgelaufen oder schon gelöst?).', unreachable: 'Haul ist nicht erreichbar: ', blocked: 'Das Captcha wurde nicht geladen. Vielleicht blockiert ein Werbeblocker, eine Datenschutz-Erweiterung oder ein DNS-Filter diese Adresse: ' }
      : { title: 'Captcha for Haul', solve: 'Solve the captcha', sending: 'Sending to Haul …', done: 'Solved. Haul continues, you can close this tab.', solved: 'This captcha is already solved, you can close this tab.', expired: 'This captcha has expired or was cancelled. Press “Solve” in Haul again as soon as one is waiting there.', failed: 'Haul did not accept the answer (captcha expired or already solved?).', unreachable: 'Haul is not reachable: ', blocked: 'The captcha did not load. An ad blocker, a privacy extension or a DNS filter may be blocking this address: ' };
    var widgets = {
      recaptcha: {
        src: (p.enterprise === '1' ? 'https://www.google.com/recaptcha/enterprise.js' : 'https://www.google.com/recaptcha/api.js') + '?hl=' + (de ? 'de' : 'en'),
        cls: 'g-recaptcha',
        field: 'g-recaptcha-response',
      },
      hcaptcha: { src: 'https://js.hcaptcha.com/1/api.js?hl=' + (de ? 'de' : 'en'), cls: 'h-captcha', field: 'h-captcha-response' },
      turnstile: { src: 'https://challenges.cloudflare.com/turnstile/v0/api.js', cls: 'cf-turnstile', field: 'cf-turnstile-response' },
    };
    var w = widgets[p.kind];
    if (!w || !p.sitekey || !p.server) return;

    var root = document.documentElement || document.appendChild(document.createElement('html'));
    root.setAttribute(CLAIM, 'userscript');
    root.innerHTML =
      '<head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title></title></head>' +
      '<body style="margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0f1113;color:#e7e9ec;font:15px system-ui,sans-serif">' +
      '<div style="max-width:420px;padding:24px;text-align:center"><h1 style="font-size:20px;margin:0 0 6px"></h1>' +
      '<p id="haul-host" style="color:#9aa1ab;margin:0 0 18px"></p><div id="haul-widget" style="display:inline-block"></div>' +
      '<p id="haul-status" style="margin:18px 0 0;color:#f0a43a"></p></div></body>';
    document.title = T.title;
    document.querySelector('h1').textContent = T.solve;
    document.getElementById('haul-host').textContent = location.hostname;
    var status = document.getElementById('haul-status');
    var box = document.createElement('div');
    box.className = w.cls;
    box.setAttribute('data-sitekey', p.sitekey);
    document.getElementById('haul-widget').appendChild(box);
    var script = document.createElement('script');
    script.src = w.src;
    script.async = true;
    // A blocked script would leave the page empty without a word.
    var blocked = T.blocked + new URL(w.src).host;
    var notLoaded = function () {
      if (document.getElementsByName(w.field).length) return;
      status.style.color = '#f07a6a';
      status.textContent = blocked;
    };
    script.onerror = notLoaded;
    setTimeout(notLoaded, 15000);
    document.head.appendChild(script);

    function send(token) {
      status.textContent = T.sending;
      var body = JSON.stringify({ id: p['haul-captcha'], secret: p.secret, token: token });
      var url = p.server.replace(/\/+$/, '') + '/api/captcha/solve';
      // `answer`: Haul's reply, with the reason when it did not take the captcha.
      var done = function (code, err, answer) {
        var reason = '';
        try {
          reason = JSON.parse(answer).reason;
        } catch (e) {
          /* no reason: taken, or an older Haul */
        }
        if (code === 204 || reason === 'solved') {
          status.style.color = '#6fcf97';
          status.textContent = code === 204 ? T.done : T.solved;
          setTimeout(function () {
            window.close();
          }, 1500);
        } else {
          status.style.color = '#f07a6a';
          status.textContent = err ? T.unreachable + err : reason === 'expired' ? T.expired : T.failed;
        }
      };
      if (typeof GM_xmlhttpRequest === 'function') {
        GM_xmlhttpRequest({
          method: 'POST',
          url: url,
          headers: { 'Content-Type': 'application/json' },
          data: body,
          onload: function (r) {
            done(r.status, '', r.responseText);
          },
          onerror: function () {
            done(0, url);
          },
        });
      } else {
        fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: body })
          .then(function (r) {
            return r.text().then(function (answer) {
              done(r.status, '', answer);
            });
          })
          .catch(function (e) {
            done(0, String(e));
          });
      }
    }

    // The widget writes its answer into a form field; watch it instead of a page-world callback,
    // which a sandboxed userscript cannot pass to the widget.
    var sent = false;
    var timer = setInterval(function () {
      var fields = document.getElementsByName(w.field);
      // Only slow, not blocked: the widget is there after all.
      if (fields.length && status.textContent === blocked) {
        status.style.color = '#f0a43a';
        status.textContent = '';
      }
      for (var i = 0; i < fields.length; i++) {
        if (!sent && fields[i].value) {
          sent = true;
          clearInterval(timer);
          send(fields[i].value);
        }
      }
    }, 400);
  }
})();
