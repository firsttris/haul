import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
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

  it('THEME_COLOR is --bg of @firsttris/design in each theme', async () => {
    const { THEME_COLOR } = await import('./theme');
    const tokens = readFileSync(createRequire(import.meta.url).resolve('@firsttris/design/tokens.css'), 'utf8');
    const bg = /^\s*--bg:\s*light-dark\((#[0-9a-f]{6}),\s*(#[0-9a-f]{6})\);/im.exec(tokens);
    expect(bg, '--bg in tokens.css is no light-dark() pair of hex colours').not.toBeNull();
    expect(THEME_COLOR).toEqual({ light: bg?.[1], dark: bg?.[2] });
  });
});
