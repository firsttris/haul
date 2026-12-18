import { describe, expect, it } from 'vitest';
import { parseMode, resolveTheme } from './theme';

describe('theme', () => {
  it('follows the system in auto mode', () => {
    expect(resolveTheme('auto', true)).toBe('light');
    expect(resolveTheme('auto', false)).toBe('dark');
  });

  it('keeps a fixed choice whatever the system says', () => {
    expect(resolveTheme('light', false)).toBe('light');
    expect(resolveTheme('dark', true)).toBe('dark');
  });

  it('reads anything but light or dark as auto', () => {
    expect(parseMode('light')).toBe('light');
    expect(parseMode('dark')).toBe('dark');
    expect(parseMode('auto')).toBe('auto');
    expect(parseMode(null)).toBe('auto');
    expect(parseMode('sepia')).toBe('auto');
  });
});
