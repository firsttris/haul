import { type MouseEvent, useState } from 'react';
import { post } from '../api';
import * as m from '../paraglide/messages';
import { answered, handOver } from './connect-extension';
import { useAuth } from './Layout';

/** The stores' names, not texts. */
const STORES = [
  ['Chrome Web Store', 'https://chromewebstore.google.com/detail/haul/cflalbdekjhngkhmlncpbknggmlfnhmj'],
  ['Edge Add-ons', 'https://microsoftedge.microsoft.com/addons/detail/haul/eegnpapbdnhfikpohjdoghilmgokiehm'],
  ['Firefox Add-ons', 'https://addons.mozilla.org/en-US/firefox/addon/haul-download-manager/'],
] as const;

type State = { kind: 'idle' | 'waiting' | 'opened' | 'busy' | 'failed' | 'missing' } | { kind: 'error'; message: string };

function Stores() {
  return (
    <span>
      {STORES.map(([name, url]) => (
        <a key={url} href={url} target="_blank" rel="noreferrer" style={{ marginRight: 12, whiteSpace: 'nowrap' }}>
          {name}
        </a>
      ))}
    </span>
  );
}

function Missing() {
  // The desktop app's window is a browser profile of its own: the user's extensions are not in it.
  const desktop = !!useAuth().data?.desktop;
  // Older versions mark Haul's pages once set up, but do not know the button.
  const version = document.documentElement.getAttribute('data-haul-extension');
  if (desktop && !version) {
    return (
      <div className="notice" role="alert">
        {m.extension_desktop({ address: location.origin })}
      </div>
    );
  }
  return (
    <div className="notice" role="alert">
      {version ? m.extension_tooOld({ version }) : m.extension_missing()} <Stores />
    </div>
  );
}

function Note({ state }: { state: State }) {
  if (state.kind === 'idle' || state.kind === 'waiting') return null;
  if (state.kind === 'opened') {
    return (
      <div className="notice info" role="status">
        {m.extension_opened()}
      </div>
    );
  }
  if (state.kind === 'missing') return <Missing />;
  return (
    <div className="notice" role="alert">
      {state.kind === 'error' ? state.message : state.kind === 'busy' ? m.extension_busy() : m.extension_failed()}
    </div>
  );
}

/** "Connect extension": the extension asks the user in its own page before anything is stored. */
export function ConnectExtension() {
  const [state, setState] = useState<State>({ kind: 'idle' });

  async function connect(e: MouseEvent<HTMLButtonElement>) {
    // The extension has marked the button by now, if it is there.
    if (!answered(e.currentTarget)) return setState({ kind: 'missing' });
    setState({ kind: 'waiting' });
    try {
      const { code } = await post<{ code: string }>('/extension/codes', { name: m.extension_tokenName() });
      setState({ kind: await handOver(code) });
    } catch (err) {
      setState({ kind: 'error', message: err instanceof Error ? err.message : String(err) });
    }
  }

  return (
    <>
      <Note state={state} />
      <div className="toolbar">
        <button type="button" className="btn small" data-haul-connect="" onClick={connect} disabled={state.kind === 'waiting'}>
          {m.extension_connect()}
        </button>
      </div>
    </>
  );
}
