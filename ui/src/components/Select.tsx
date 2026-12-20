import { type KeyboardEvent, type RefObject, useEffect, useId, useRef, useState } from 'react';
import { IconCheck, IconChevron } from './icons';

interface SelectOption<T> {
  value: T;
  label: string;
}

type Props<T> = {
  id?: string;
  value: T;
  options: SelectOption<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
  'aria-labelledby'?: string;
  'aria-describedby'?: string;
};

/** Below or above the button, as wide as it, never past the window's edge. */
function place(anchor: HTMLElement, pop: HTMLElement) {
  const r = anchor.getBoundingClientRect();
  const below = window.innerHeight - r.bottom;
  const up = below < 240 && r.top > below;
  pop.style.minWidth = `${r.width}px`;
  pop.style.left = `${Math.max(8, Math.min(r.left, window.innerWidth - r.width - 8))}px`;
  pop.style.top = up ? '' : `${r.bottom + 4}px`;
  pop.style.bottom = up ? `${window.innerHeight - r.top + 4}px` : '';
  pop.style.maxHeight = `${Math.min(320, (up ? r.top : below) - 12)}px`;
}

/** The option a key moves to; typing a letter jumps to the next option that starts with it. */
function next<T>(options: SelectOption<T>[], from: number, key: string): number | null {
  const last = options.length - 1;
  if (key === 'ArrowDown') return Math.min(last, from + 1);
  if (key === 'ArrowUp') return Math.max(0, from - 1);
  if (key === 'Home' || key === 'PageUp') return 0;
  if (key === 'End' || key === 'PageDown') return last;
  if (key.length !== 1) return null;
  const letter = key.toLowerCase();
  const order = [...options.keys()].map((i) => (from + 1 + i) % options.length);
  return order.find((i) => options[i].label.toLowerCase().startsWith(letter)) ?? null;
}

/** Opening and closing the options: placed before they show, focused when open, the focus
 *  back on the button when closed; closed on scrolling and resizing, which would leave them behind. */
function usePopover(trigger: RefObject<HTMLButtonElement | null>, list: RefObject<HTMLDivElement | null>, onOpen: () => void) {
  const [open, setOpen] = useState(false);
  const opened = useRef(onOpen);
  opened.current = onOpen;
  useEffect(() => {
    const pop = list.current;
    if (!pop) return;
    const before = (e: Event) => {
      if ((e as ToggleEvent).newState !== 'open' || !trigger.current) return;
      place(trigger.current, pop);
      opened.current();
    };
    const toggled = (e: Event) => {
      const isOpen = (e as ToggleEvent).newState === 'open';
      setOpen(isOpen);
      if (isOpen) pop.focus();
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
  }, [trigger, list]);
  return open;
}

type OptionsProps<T> = {
  options: SelectOption<T>[];
  current: number;
  active: number;
  listId: string;
  onActive: (i: number) => void;
  onPick: (i: number) => void;
};

function Options<T>({ options, current, active, listId, onActive, onPick }: OptionsProps<T>) {
  return options.map((o, i) => (
    // biome-ignore lint/a11y/useKeyWithClickEvents: the listbox handles the keys (aria-activedescendant)
    <div
      key={String(o.value)}
      id={`${listId}-${i}`}
      role="option"
      aria-selected={i === current}
      className={i === active ? 'select-option active' : 'select-option'}
      onPointerMove={() => onActive(i)}
      onClick={() => onPick(i)}
    >
      <span>{o.label}</span>
      {i === current && <IconCheck size={16} />}
    </div>
  ));
}

/** A select in the style of shadcn/ui: a button that opens its options in the top layer
 *  (popover), the same on every browser and system. Keyboard as in a native select: arrows,
 *  Home/End, Enter or Space, Escape, first letters. */
export function Select<T extends string | number>({ id, value, options, onChange, disabled, ...aria }: Props<T>) {
  const auto = useId();
  const triggerId = id ?? auto;
  const listId = `${triggerId}-list`;
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState(0);
  const current = options.findIndex((o) => o.value === value);
  const open = usePopover(trigger, list, () => setActive(Math.max(0, current)));

  useEffect(() => {
    if (open) document.getElementById(`${listId}-${active}`)?.scrollIntoView({ block: 'nearest' });
  }, [open, active, listId]);

  function pick(i: number) {
    const option = options[i];
    if (option && option.value !== value) onChange(option.value);
    trigger.current?.focus();
    list.current?.hidePopover();
  }

  function onListKey(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      pick(active);
    } else if (e.key === 'Tab') {
      list.current?.hidePopover();
    } else {
      const to = next(options, active, e.key);
      if (to === null) return;
      e.preventDefault();
      setActive(to);
    }
  }

  return (
    <>
      <button
        ref={trigger}
        id={triggerId}
        type="button"
        className="select"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        disabled={disabled}
        popoverTarget={listId}
        onKeyDown={(e) => {
          if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
          e.preventDefault();
          list.current?.showPopover();
        }}
        {...aria}
      >
        <span className="select-value">{options[current]?.label ?? ''}</span>
        <IconChevron size={16} open />
      </button>
      <div
        ref={list}
        id={listId}
        popover="auto"
        role="listbox"
        tabIndex={-1}
        className="select-list"
        aria-labelledby={aria['aria-labelledby'] ?? triggerId}
        aria-activedescendant={open ? `${listId}-${active}` : undefined}
        onKeyDown={onListKey}
      >
        <Options options={options} current={current} active={active} listId={listId} onActive={setActive} onPick={pick} />
      </div>
    </>
  );
}
