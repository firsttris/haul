import type { ReactNode } from 'react';
import * as m from '../paraglide/messages';
import { IconMoveDown, IconMoveFirst, IconMoveUp, IconTrash } from './icons';
import type { Moves, MoveTo } from './selection';

/** What can be done with the selected packages. It takes the place of the filters (`children`), which
 *  keep their room below it: the list must not move away under the pointer while someone selects. */
export function SelectionBar({
  selected,
  moves,
  busy,
  onMove,
  onRemove,
  onSelectAll,
  onClear,
  children,
}: {
  selected: number;
  moves: Moves;
  busy: boolean;
  onMove: (to: MoveTo) => void;
  onRemove: () => void;
  /** None while all are selected. */
  onSelectAll?: () => void;
  onClear: () => void;
  children: ReactNode;
}) {
  const picking = selected > 0;
  // The buttons stay focusable (`aria-disabled`): a disabled one would drop the keyboard focus after each move.
  return (
    <div className={`list-bar${picking ? ' picking' : ''}`}>
      <div className="filters" inert={picking}>
        {children}
      </div>
      {picking && (
        <div className="toolbar" role="group" aria-label={m.done_actionsAria()}>
          <strong role="status">{m.done_selected({ n: selected })}</strong>
          <button type="button" className="btn small" aria-disabled={busy || !moves.first} onClick={() => !busy && moves.first && onMove('first')}>
            <IconMoveFirst size={16} />
            {m.pkg_moveFirst()}
          </button>
          <button type="button" className="btn small" aria-disabled={busy || !moves.up} onClick={() => !busy && moves.up && onMove('up')}>
            <IconMoveUp size={16} />
            {m.pkg_moveUp()}
          </button>
          <button type="button" className="btn small" aria-disabled={busy || !moves.down} onClick={() => !busy && moves.down && onMove('down')}>
            <IconMoveDown size={16} />
            {m.pkg_moveDown()}
          </button>
          <button type="button" className="btn small danger" aria-disabled={busy} onClick={() => !busy && onRemove()}>
            <IconTrash size={16} />
            {m.downloads_removeSelected()}
          </button>
          {/* On a narrow window the table has no head with the checkbox for all */}
          {onSelectAll && (
            <button type="button" className="btn small narrow" onClick={onSelectAll}>
              {m.done_selectAll()}
            </button>
          )}
          <button type="button" className="btn small" onClick={onClear}>
            {m.done_clearSelection()}
          </button>
        </div>
      )}
    </div>
  );
}
