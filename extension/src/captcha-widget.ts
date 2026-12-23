/**
 * Content script in the page's own world: loads the captcha widget's script for `captcha-page.js`.
 * Chrome holds a script element added from the extension's world to the extension's content
 * security policy, which allows no script from another host: the widget never loaded there.
 *
 * It takes nothing from the event but the wish itself: which script it is follows from Haul's task
 * in the URL, so it can only be one of the three widgets.
 */
import { LOAD, LOAD_FAILED, parseTask, widget } from './captcha-task';

const task = window.top === window ? parseTask(location.hash) : null;

if (task) {
  document.addEventListener(
    LOAD,
    () => {
      const script = document.createElement('script');
      script.src = widget(task, (task.lang || navigator.language).toLowerCase().startsWith('de')).src;
      script.async = true;
      // `captcha-page.js` says so on the page.
      script.addEventListener('error', () => document.dispatchEvent(new CustomEvent(LOAD_FAILED)));
      document.head.appendChild(script);
    },
    { once: true },
  );
}
