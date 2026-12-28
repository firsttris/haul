import { useEffect, useState } from 'react';
import { CaptchaSolverSettings } from '../../components/CaptchaSolver';
import { ConnectExtension } from '../../components/ConnectExtension';
import * as m from '../../paraglide/messages';

/** Set by Haul's browser extension on Haul's own pages (extension/src/captcha-page.ts). */
const EXTENSION_MARK = 'data-haul-extension';

/** Whether Haul's browser extension runs in this browser; it marks the page shortly after load. */
function useExtension(): boolean {
  const [found, setFound] = useState(() => document.documentElement.hasAttribute(EXTENSION_MARK));
  useEffect(() => {
    if (found) return;
    const observer = new MutationObserver(() => setFound(document.documentElement.hasAttribute(EXTENSION_MARK)));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: [EXTENSION_MARK] });
    return () => observer.disconnect();
  }, [found]);
  return found;
}

function Captchas() {
  const [permission, setPermission] = useState(() => ('Notification' in window ? Notification.permission : 'denied'));
  const extension = useExtension();
  return (
    <section className="card" aria-labelledby="captcha-title">
      <h2 id="captcha-title">{m.captcha_title()}</h2>
      <div className="card-sub">{m.captcha_intro()}</div>
      {extension ? (
        <div className="notice info" role="status">
          {m.captcha_extensionFound()}
        </div>
      ) : (
        <>
          <ol className="steps">
            <li>
              {m.captcha_extensionStep()}{' '}
              <a href="https://firsttris.github.io/haul/browser-extension.html" target="_blank" rel="noreferrer">
                {m.captcha_extensionDocs()}
              </a>
            </li>
          </ol>
          <ConnectExtension />
          <span className="subtitle">{m.captcha_alternative()}</span>
          <ol className="steps">
            <li>{m.captcha_step1()}</li>
            <li>
              {m.captcha_step2()}{' '}
              <a href="/api/captcha/haul-captcha.user.js" target="_blank" rel="noreferrer">
                {m.captcha_install()}
              </a>
            </li>
          </ol>
        </>
      )}
      <span className="subtitle">{m.captcha_step3()}</span>
      <div className="toolbar">
        <span className="subtitle" style={{ fontSize: 13 }}>
          {m.captcha_notifications()}:{' '}
          {permission === 'granted' ? m.captcha_notificationsOn() : permission === 'denied' ? m.captcha_notificationsBlocked() : ''}
        </span>
        {permission === 'default' && (
          <button type="button" className="btn small" onClick={async () => setPermission(await Notification.requestPermission())}>
            {m.captcha_notificationsEnable()}
          </button>
        )}
      </div>
    </section>
  );
}

export function CaptchasSection() {
  return (
    <>
      <Captchas />
      <CaptchaSolverSettings />
    </>
  );
}
