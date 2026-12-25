import { describe, expect, it } from 'vitest';
import { expandedRows, loadCollapsed, parseCollapsed, pruneCollapsed, saveCollapsed, toggled } from './collapsed';

describe('collapsed packages in the Linksammler', () => {
  it('ignores broken values', () => {
    expect(parseCollapsed('[3,"x",1.5,4]')).toEqual(new Set([3, 4]));
    expect(parseCollapsed('{"3":1}')).toEqual(new Set());
    expect(parseCollapsed('not json')).toEqual(new Set());
    expect(parseCollapsed(null)).toEqual(new Set());
  });

  it('opens and closes one package without touching the others', () => {
    expect(toggled(new Set([1]), 2)).toEqual(new Set([1, 2]));
    expect(toggled(new Set([1, 2]), 1)).toEqual(new Set([2]));
  });

  it('forgets packages that are gone, and keeps the set when nothing changed', () => {
    const ids = new Set([1, 2]);
    expect(pruneCollapsed(ids, [{ id: 2 }, { id: 3 }])).toEqual(new Set([2]));
    expect(pruneCollapsed(ids, [{ id: 1 }, { id: 2 }])).toBe(ids);
  });

  it('works without browser storage', () => {
    expect(loadCollapsed()).toEqual(new Set());
    expect(() => saveCollapsed(new Set([1]))).not.toThrow();
  });
});

describe('collapsed packages in the downloads', () => {
  const packages = [{ id: 1 }, { id: 2 }, { id: 3 }];

  it('leaves every other package open, also one the filter hides or that comes later', () => {
    expect(expandedRows(packages, new Set())).toEqual({ p1: true, p2: true, p3: true });
    expect(expandedRows([...packages, { id: 4 }], new Set([2]))).toEqual({ p1: true, p3: true, p4: true });
  });
});
