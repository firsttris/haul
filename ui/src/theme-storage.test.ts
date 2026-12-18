import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';

describe('theme storage', () => {
  afterEach(() => {
    Reflect.deleteProperty(globalThis, 'localStorage');
    vi.resetModules();
  });

  it('loads when the browser blocks storage', async () => {
    // Blocked site data: reading window.localStorage itself throws a SecurityError
    Object.defineProperty(globalThis, 'localStorage', {
      configurable: true,
      get() {
        throw new Error('blocked');
      },
    });
    vi.resetModules();
    const theme = await import('./theme');
    expect(() => theme.setThemeMode('dark')).not.toThrow();
  });

  it('index.html applies the same key and colours before the first paint', async () => {
    const { STORAGE_KEY, THEME_COLOR } = await import('./theme');
    const html = readFileSync(join(__dirname, '../index.html'), 'utf8');
    expect(html).toContain(`'${STORAGE_KEY}'`);
    expect(html).toContain(`content="${THEME_COLOR.dark}"`);
    expect(html).toContain(`'${THEME_COLOR.light}'`);
  });
});
