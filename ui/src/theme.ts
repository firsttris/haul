/**
 * Light or dark: "auto" follows the system (prefers-color-scheme), "light" and "dark" fix it for this
 * browser. The choice lives in localStorage like the language; styles.css reads data-theme on <html>.
 * index.html sets data-theme before the first paint with the same rules, so no wrong theme flashes.
 */
import { useSyncExternalStore } from 'react';

export const THEME_MODES = ['auto', 'light', 'dark'] as const;
export type ThemeMode = (typeof THEME_MODES)[number];
export type Theme = 'light' | 'dark';

const STORAGE_KEY = 'haul.theme';
/** --bg of each theme, for the browser's own bars */
const THEME_COLOR: Record<Theme, string> = { dark: '#0f1113', light: '#f5f6f8' };

export function parseMode(saved: string | null | undefined): ThemeMode {
  return saved === 'light' || saved === 'dark' ? saved : 'auto';
}

export function resolveTheme(mode: ThemeMode, systemLight: boolean): Theme {
  return mode === 'auto' ? (systemLight ? 'light' : 'dark') : mode;
}

function readMode(): ThemeMode {
  try {
    return parseMode(localStorage.getItem(STORAGE_KEY));
  } catch {
    return 'auto'; // storage blocked
  }
}

const system = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: light)') : null;
let mode: ThemeMode = typeof localStorage === 'undefined' ? 'auto' : readMode();
const listeners = new Set<() => void>();

function apply() {
  if (typeof document === 'undefined') return;
  const theme = resolveTheme(mode, system?.matches ?? false);
  document.documentElement.dataset.theme = theme;
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', THEME_COLOR[theme]);
}

apply();
system?.addEventListener('change', apply);

export function setThemeMode(next: ThemeMode) {
  mode = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    /* storage blocked: the choice holds until the page reloads */
  }
  apply();
  for (const l of listeners) l();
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
