import { useMutation } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { type Captcha, post } from '../api';
import * as m from '../paraglide/messages';

/**
 * A captcha made of pictures (FileJoker's xcaptcha): the user clicks the ones that match the
 * example. The answer is the chosen pictures' 1-based positions, `1,3,6`.
 */
export function GridRow({ c, minutes }: { c: Captcha; minutes: number }) {
  const [chosen, setChosen] = useState<ReadonlySet<number>>(new Set());
  const answer = useMutation({
    mutationFn: () => post('/captcha/solve', { id: c.id, secret: c.secret, token: [...chosen].sort((a, b) => a - b).join(',') }),
  });
  const cancel = useMutation({ mutationFn: () => post(`/captchas/${c.id}/cancel`) });

  function toggle(position: number) {
    setChosen((now) => {
      const next = new Set(now);
      if (!next.delete(position)) next.add(position);
      return next;
    });
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    if (chosen.size) answer.mutate();
  }

  return (
    <form className="captcha-grid-row" onSubmit={submit}>
      <span className="mono">{m.captcha_item({ host: c.host, plugin: c.pluginName, minutes })}</span>
      <div className="captcha-grid-body">
        {c.image && (
          <figure className="captcha-grid-example">
            <img className="captcha-image" src={c.image} alt="" />
            <figcaption>{m.captcha_gridExample()}</figcaption>
          </figure>
        )}
        <div className="captcha-grid" style={{ gridTemplateColumns: `repeat(${c.columns ?? 4}, max-content)` }}>
          {c.images.map((src, i) => {
            const position = i + 1;
            return (
              <button
                key={position}
                type="button"
                className="captcha-tile"
                aria-pressed={chosen.has(position)}
                aria-label={m.captcha_gridPicture({ n: position })}
                onClick={() => toggle(position)}
              >
                <img src={src} alt="" />
                <span className="captcha-tile-n">{position}</span>
              </button>
            );
          })}
        </div>
      </div>
      <div className="captcha-grid-actions">
        <button type="submit" className="btn small primary" disabled={!chosen.size || answer.isPending}>
          {m.captcha_passwordOk()}
        </button>
        <button type="button" className="btn small" onClick={() => cancel.mutate()} disabled={cancel.isPending}>
          {m.captcha_cancel()}
        </button>
      </div>
    </form>
  );
}
