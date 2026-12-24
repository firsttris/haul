import { type KeyboardEvent, useId, useLayoutEffect, useRef } from 'react';
import { IconMore } from './icons';
import { usePopover } from './popover';

export interface MenuItem {
  label: string;
  onPick: () => void;
  disabled?: boolean;
}

/** The item a key moves the focus to, past the disabled ones and round at the ends. */
function next(items: HTMLElement[], key: string): HTMLElement | undefined {
  const at = items.indexOf(document.activeElement as HTMLElement);
  if (key === 'ArrowDown') return items[(at + 1) % items.length];
  if (key === 'ArrowUp') return items.at(at <= 0 ? -1 : at - 1);
  if (key === 'Home') return items[0];
  if (key === 'End') return items.at(-1);
  return undefined;
}

/** The less frequent actions of a row behind one button (`⋯`), in the top layer. */
export function Menu({ label, items }: { label: string; items: MenuItem[] }) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const open = usePopover(trigger, list, { end: true });

  // An action that moves the row takes the focus from the button: give it back once. In a long
  // list the row may no longer be drawn: then the list around it gets the focus.
  const picked = useRef(false);
  useLayoutEffect(() => {
    if (!picked.current || document.activeElement === trigger.current) return;
    picked.current = false;
    if (document.activeElement === document.body) trigger.current?.focus({ preventScroll: true });
  });

  useLayoutEffect(() => {
    const around = trigger.current?.parentElement?.closest<HTMLElement>('[tabindex="0"]');
    return () => {
      if (picked.current) around?.focus({ preventScroll: true });
    };
  }, []);

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Tab') return list.current?.hidePopover();
    const to = next([...(list.current?.querySelectorAll<HTMLElement>('[role=menuitem]:not(:disabled)') ?? [])], e.key);
    if (!to) return;
    e.preventDefault();
    to.focus();
  }

  return (
    <>
      <button ref={trigger} type="button" className="icon-btn" aria-haspopup="menu" aria-expanded={open} aria-label={label} title={label} popoverTarget={id}>
        <IconMore size={16} />
      </button>
      <div ref={list} id={id} popover="auto" role="menu" tabIndex={-1} className="select-list" aria-label={label} onKeyDown={onKey}>
        {items.map((item) => (
          <button
            key={item.label}
            type="button"
            role="menuitem"
            tabIndex={-1}
            className="select-option menu-item"
            disabled={item.disabled}
            onClick={() => {
              list.current?.hidePopover();
              picked.current = true;
              item.onPick();
            }}
          >
            {item.label}
          </button>
        ))}
      </div>
    </>
  );
}
