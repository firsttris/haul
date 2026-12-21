import * as m from '../paraglide/messages';
import { resolveTheme, setThemeMode, type ThemeMode, useSystemLight, useThemeMode } from '../theme';
import { IconMonitor, IconMoon, IconSun } from './icons';

const OPTIONS: { mode: ThemeMode; icon: typeof IconSun; label: () => string }[] = [
  { mode: 'auto', icon: IconMonitor, label: m.nav_themeAuto },
  { mode: 'light', icon: IconSun, label: m.nav_themeLight },
  { mode: 'dark', icon: IconMoon, label: m.nav_themeDark },
];

/** Auto | Light | Dark as icons next to DE | EN | ZH, like in namarr; the choice holds for this browser. */
export function ThemeSwitch() {
  const mode = useThemeMode();
  const systemLight = useSystemLight();
  const autoHint = resolveTheme('auto', systemLight) === 'light' ? m.nav_themeAutoLight() : m.nav_themeAutoDark();
  return (
    <div className="segments theme-switch" role="group" aria-label={m.nav_theme()}>
      {OPTIONS.map(({ mode: id, icon: Icon, label }) => {
        const name = id === 'auto' ? `${label()} (${autoHint})` : label();
        return (
          <button key={id} type="button" className={mode === id ? 'on' : undefined} aria-pressed={mode === id} title={name} onClick={() => setThemeMode(id)}>
            <Icon size={14} />
            <span className="sr-only">{name}</span>
          </button>
        );
      })}
    </div>
  );
}
