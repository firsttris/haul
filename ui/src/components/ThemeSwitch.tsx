import * as m from '../paraglide/messages';
import { setThemeMode, type ThemeMode, useThemeMode } from '../theme';
import { IconMonitor, IconMoon, IconSun } from './icons';

const OPTIONS: { mode: ThemeMode; icon: typeof IconSun; label: () => string; hint?: () => string }[] = [
  { mode: 'auto', icon: IconMonitor, label: m.nav_themeAuto, hint: m.nav_themeAutoHint },
  { mode: 'light', icon: IconSun, label: m.nav_themeLight },
  { mode: 'dark', icon: IconMoon, label: m.nav_themeDark },
];

/** Auto | Light | Dark in the sidebar; the choice holds for this browser. */
export function ThemeSwitch() {
  const mode = useThemeMode();
  return (
    <div className="theme-switch" role="group" aria-label={m.nav_theme()}>
      {OPTIONS.map(({ mode: id, icon: Icon, label, hint }) => (
        <button key={id} type="button" className={mode === id ? 'on' : undefined} aria-pressed={mode === id} title={hint?.()} onClick={() => setThemeMode(id)}>
          <Icon size={14} />
          {label()}
          {hint && <span className="sr-only">({hint()})</span>}
        </button>
      ))}
    </div>
  );
}
