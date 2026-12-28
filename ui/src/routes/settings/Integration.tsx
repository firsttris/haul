import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { post, type SettingsView } from '../../api';
import { ApiTokens } from '../../components/ApiTokens';
import { ConnectExtension } from '../../components/ConnectExtension';
import { NotifySettings } from '../../components/NotifySettings';
import { ScriptSettings } from '../../components/ScriptSettings';
import * as m from '../../paraglide/messages';
import { useSettingsForm } from './form';

/** The Click'n'Load forwarder for the desktop (crates/haul-cnl): a program name, not a text. */
const FORWARDER = 'haul-cnl';

type CnlCheck = { ok: boolean; text: string } | null;

/** Checks from *this* browser whether something answers on 127.0.0.1:9666, like a web page would. */
async function checkCnl(): Promise<CnlCheck> {
  // The extension answers Click'n'Load inside the page and sets `jdownloader` like jdcheck.js.
  if ((window as { jdownloader?: unknown }).jdownloader === true) return { ok: true, text: m.settings_cnlExtension() };
  try {
    const res = await fetch('http://127.0.0.1:9666/jdcheck.js', { cache: 'no-store' });
    const body = await res.text();
    if (!body.includes('jdownloader=true')) {
      return { ok: false, text: m.settings_cnlOther({ status: res.status }) };
    }
    const version = /version='([^']*)'/.exec(body)?.[1];
    return {
      ok: true,
      text: version === FORWARDER ? m.settings_cnlForwarder() : m.settings_cnlLocal(),
    };
  } catch {
    return { ok: false, text: m.settings_cnlUnreachable() };
  }
}

function ClickAndLoad({ isSet }: { isSet: boolean }) {
  const [check, setCheck] = useState<CnlCheck>(null);
  const [token, setToken] = useState<string | null>(null);
  const qc = useQueryClient();
  const rotate = useMutation({
    mutationFn: () => post<{ token: string }>('/settings/api-token'),
    onSuccess: (r) => {
      setToken(r.token);
      qc.invalidateQueries({ queryKey: ['settings'] });
    },
  });
  const server = location.origin;
  return (
    <section className="card" aria-labelledby="cnl-title">
      <h2 id="cnl-title">{m.settings_cnlTitle()}</h2>
      <div className="card-sub">
        {m.settings_cnlIntroA()} <span className="mono">127.0.0.1:9666</span> {m.settings_cnlIntroB()} <span className="mono">{FORWARDER}</span>{' '}
        {m.settings_cnlIntroC()}
      </div>
      {token ? (
        <>
          <div className="notice info">{m.settings_tokenOnce()}</div>
          <div className="token">{token}</div>
          <pre className="code">{`HAUL_TOKEN=${token} ${FORWARDER} --server ${server}`}</pre>
        </>
      ) : (
        <div className="subtitle" style={{ fontSize: 13 }}>
          {isSet ? m.settings_tokenSet() : m.settings_tokenNone()}
        </div>
      )}
      <pre className="code">{`${m.settings_sshComment()}\nssh -N -L 9666:localhost:9666 ${location.hostname}`}</pre>
      {check && (
        <div className={check.ok ? 'notice info' : 'notice'} role="status">
          {check.text}
        </div>
      )}
      <div className="toolbar">
        <button type="button" className="btn small" onClick={async () => setCheck(await checkCnl())}>
          {m.settings_cnlTest()}
        </button>
        <button
          type="button"
          className="btn small"
          onClick={() => (!isSet || confirm(m.settings_confirmNewToken())) && rotate.mutate()}
          disabled={rotate.isPending}
        >
          {isSet ? m.settings_newToken() : m.settings_createToken()}
        </button>
      </div>
    </section>
  );
}

function Extension() {
  return (
    <section className="card" aria-labelledby="extension-title">
      <h2 id="extension-title">{m.extension_title()}</h2>
      <div className="card-sub">{m.extension_intro()}</div>
      <ConnectExtension />
    </section>
  );
}

function Scripts() {
  const form = useSettingsForm();
  if (!form.s) return null;
  return <ScriptSettings s={form.s} onChange={form.set} onSave={form.save} saving={form.saving} />;
}

export function IntegrationSection({ data }: { data: SettingsView }) {
  return (
    <>
      <Extension />
      <ClickAndLoad isSet={data.apiTokenSet} />
      <ApiTokens />
      <NotifySettings />
      <Scripts />
    </>
  );
}
