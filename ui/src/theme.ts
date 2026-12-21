/**
 * Light or dark: "auto" follows the system (prefers-color-scheme), "light" and "dark" fix it for this
 * browser. The choice lives in localStorage like the language; styles.css reads data-theme on <html>.
 * index.html sets data-theme before the first paint with the same rules, so no wrong theme flashes.
 */
import { useSyncExternalStore } from 'react';

const THEME_MODES = ['auto', 'light', 'dark'] as const;
export type ThemeMode = (typeof THEME_MODES)[number];
export type Theme = 'light' | 'dark';

export const STORAGE_KEY = 'haul.theme';
/** --bg of each theme in @firsttris/design, for the browser's own bars (theme-storage.test.ts checks both against tokens.css) */
export const THEME_COLOR: Record<Theme, string> = { dark: '#0f1113', light: '#f5f6f8' };

export function parseMode(saved: string | null | undefined): ThemeMode {
  return saved === 'light' || saved === 'dark' ? saved : 'auto';
}

export function resolveTheme(mode: ThemeMode, systemLight: boolean): Theme {
  return mode === 'auto' ? (systemLight ? 'light' : 'dark') : mode;
}

function readMode(): ThemeMode {
  // Blocked site data throws on reading window.localStorage itself, so the whole access sits in try
  try {
    return parseMode(globalThis.localStorage?.getItem(STORAGE_KEY));
  } catch {
    return 'auto';
  }
}

const system = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: light)') : null;
let mode: ThemeMode = readMode();
const listeners = new Set<() => void>();

function apply() {
  if (typeof document === 'undefined') return;
  const theme = resolveTheme(mode, system?.matches ?? false);
  document.documentElement.dataset.theme = theme;
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', THEME_COLOR[theme]);
}

function change(next: ThemeMode) {
  mode = next;
  apply();
  for (const l of listeners) l();
}

apply();
system?.addEventListener('change', apply);
// A choice made in another tab of Haul
if (typeof window !== 'undefined')
  window.addEventListener('storage', (e) => {
    if (e.key === STORAGE_KEY) change(parseMode(e.newValue));
  });

export function setThemeMode(next: ThemeMode) {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, next);
  } catch {
    /* storage blocked: the choice holds until the page reloads */
  }
  change(next);
}

/** The chosen mode; re-renders when it changes. */
export function useThemeMode(): ThemeMode {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => mode,
  );
}

/** Whether the system asks for light right now; re-renders when it changes (the hint of "auto"). */
export function useSystemLight(): boolean {
  return useSyncExternalStore(
    (l) => {
      system?.addEventListener('change', l);
      return () => system?.removeEventListener('change', l);
    },
    () => system?.matches ?? false,
  );
}
