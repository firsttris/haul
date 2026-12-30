import { afterEach, describe, expect, it, vi } from 'vitest';
import { loadExpand, openRows, saveExpand, toggledRow } from './open-packages';

/** A package with `files` files, of which the filter shows `shown`. */
const row = (id: number, files = 2, shown = files) => ({ pkg: { id, downloads: Array(files).fill(0) }, children: Array(shown).fill(0) });

describe('open packages in the downloads', () => {
  it('are none at first, also when another one comes in', () => {
    expect(openRows([row(1), row(2)], new Map(), false)).toEqual({});
    expect(openRows([row(1), row(2), row(3)], new Map([[2, true]]), false)).toEqual({ p2: true });
  });

  it('are all but the closed ones with the setting', () => {
    expect(openRows([row(1), row(2), row(3)], new Map([[2, false]]), true)).toEqual({ p1: true, p3: true });
  });

  it('are those with only some of their files in the filter, unless closed by hand', () => {
    const rows = [row(1, 5, 1), row(2, 5, 5), row(3, 5, 1)];
    expect(openRows(rows, new Map([[3, false]]), false)).toEqual({ p1: true });
  });

  it('show what a search finds, also after being opened and closed again', () => {
    const opened = toggledRow(row(1, 5), new Map([[2, true]]), false);
    expect(openRows([row(1, 5), row(2)], opened, false)).toEqual({ p1: true, p2: true });
    const closed = toggledRow(row(1, 5), opened, false);
    expect(openRows([row(1, 5), row(2)], closed, false)).toEqual({ p2: true });
    expect(openRows([row(1, 5, 1)], closed, false)).toEqual({ p1: true });
  });

  it('can be closed with the setting', () => {
    const closed = toggledRow(row(1), new Map(), true);
    expect(openRows([row(1), row(2)], closed, true)).toEqual({ p2: true });
    expect(openRows([row(1), row(2)], toggledRow(row(1), closed, true), true)).toEqual({ p1: true, p2: true });
  });
});

describe('the setting to expand packages', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('is off until it is switched on, and can be switched off again', () => {
    const stored = new Map<string, string>();
    vi.stubGlobal('localStorage', {
      getItem: (k: string) => stored.get(k) ?? null,
      setItem: (k: string, v: string) => stored.set(k, v),
      removeItem: (k: string) => stored.delete(k),
    });
    expect(loadExpand()).toBe(false);
    saveExpand(true);
    expect(loadExpand()).toBe(true);
    saveExpand(false);
    expect(loadExpand()).toBe(false);
  });

  it('is off without browser storage', () => {
    vi.stubGlobal('localStorage', undefined);
    expect(() => saveExpand(true)).not.toThrow();
    expect(loadExpand()).toBe(false);
  });
});
