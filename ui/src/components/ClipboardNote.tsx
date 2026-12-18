import { Link } from '@tanstack/react-router';
import { useEffect, useState } from 'react';
import { CLIPBOARD_NOTE_MS, useLive } from '../live';
import * as m from '../paraglide/messages';

/** "3 links from the clipboard" for a few seconds after Haul took copied links (desktop mode). */
export function ClipboardNote() {
  const { clipboard } = useLive();
  const [, tick] = useState(0);
  const left = clipboard ? clipboard.at + CLIPBOARD_NOTE_MS - Date.now() : 0;
  useEffect(() => {
    if (left <= 0) return;
    const t = setTimeout(() => tick((n) => n + 1), left);
    return () => clearTimeout(t);
  }, [left]);
  return (
    <div className="clip-note-region" role="status">
      {clipboard && left > 0 && (
        <div className="clip-note">
          {m.clipboard_added({ n: clipboard.n })}
          <Link to="/linksammler" className="clip-note-show">
            {m.clipboard_show()}
          </Link>
        </div>
      )}
    </div>
  );
}
