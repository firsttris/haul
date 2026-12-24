import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from 'react';

/** Below or above the button, at least as wide as it, never past the window's edge; `end`: the
 *  right edges line up instead of the left ones. */
function place(anchor: HTMLElement, pop: HTMLElement, end: boolean) {
  const r = anchor.getBoundingClientRect();
  const below = window.innerHeight - r.bottom;
  const up = below < 240 && r.top > below;
  pop.style.minWidth = `${r.width}px`;
  pop.style.left = end ? '' : `${Math.max(8, Math.min(r.left, window.innerWidth - r.width - 8))}px`;
  pop.style.right = end ? `${Math.max(8, document.documentElement.clientWidth - r.right)}px` : '';
  pop.style.top = up ? '' : `${r.bottom + 4}px`;
  pop.style.bottom = up ? `${window.innerHeight - r.top + 4}px` : '';
  pop.style.maxHeight = `${Math.min(320, (up ? r.top : below) - 12)}px`;
}

/** Opening and closing a list or menu: placed before it shows, focused when open, the focus
 *  back on the button when closed; closed on scrolling and resizing, which would leave them behind. */
export function usePopover(
  trigger: RefObject<HTMLButtonElement | null>,
  list: RefObject<HTMLDivElement | null>,
  { end = false, onOpen = () => {} }: { end?: boolean; onOpen?: () => void } = {},
) {
  const [open, setOpen] = useState(false);
  const opened = useRef(onOpen);
  opened.current = onOpen;
  useEffect(() => {
    const pop = list.current;
    if (!pop) return;
    const before = (e: Event) => {
      if ((e as ToggleEvent).newState !== 'open' || !trigger.current) return;
      place(trigger.current, pop, end);
      opened.current();
    };
    const toggled = (e: Event) => {
      const isOpen = (e as ToggleEvent).newState === 'open';
      setOpen(isOpen);
      if (isOpen) (pop.querySelector<HTMLElement>('[role=menuitem]:not(:disabled)') ?? pop).focus();
      else if (pop.contains(document.activeElement) || document.activeElement === document.body) trigger.current?.focus();
    };
    const close = (e: Event) => pop.matches(':popover-open') && !pop.contains(e.target as Node) && pop.hidePopover();
    pop.addEventListener('beforetoggle', before);
    pop.addEventListener('toggle', toggled);
    window.addEventListener('scroll', close, true);
    window.addEventListener('resize', close);
    return () => {
      pop.removeEventListener('beforetoggle', before);
      pop.removeEventListener('toggle', toggled);
      window.removeEventListener('scroll', close, true);
      window.removeEventListener('resize', close);
    };
  }, [trigger, list, end]);
  // Moved in the page while it is open, the browser closes it without telling.
  useLayoutEffect(() => {
    if (open && !list.current?.matches(':popover-open')) setOpen(false);
  });
  return open;
}
