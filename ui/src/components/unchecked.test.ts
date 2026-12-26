import { describe, expect, it } from 'vitest';
import { loadUnchecked, parseUnchecked, pruneUnchecked, removeChecked, saveUnchecked, serializeUnchecked, startChecked } from './unchecked';

describe('unchecked files in the Linksammler', () => {
  it('survives a round trip and ignores broken values', () => {
    const m = new Map([
      [3, new Set([10, 11])],
      [4, new Set<number>()],
    ]);
    const raw = serializeUnchecked(m);
    expect(raw).toBe('{"3":[10,11]}');
    expect(parseUnchecked(raw)).toEqual(new Map([[3, new Set([10, 11])]]));
    expect(serializeUnchecked(new Map())).toBeNull();
    expect(parseUnchecked('not json')).toEqual(new Map());
    expect(parseUnchecked('{"x":[1],"5":"no","6":[1.5,"a",7]}')).toEqual(new Map([[6, new Set([7])]]));
  });

  it('drops started, discarded and deleted files, and keeps the map when nothing changed', () => {
    const m = new Map([
      [1, new Set([10, 11])],
      [2, new Set([20])],
    ]);
    const packages = [{ id: 1, downloads: [{ id: 10 }, { id: 12 }] }];
    expect(pruneUnchecked(m, packages)).toEqual(new Map([[1, new Set([10])]]));
    const same = new Map([[1, new Set([10])]]);
    expect(pruneUnchecked(same, packages)).toBe(same);
  });

  it('works without browser storage (tests, blocked storage)', () => {
    expect(loadUnchecked()).toEqual(new Map());
    expect(() => saveUnchecked(new Map([[1, new Set([2])]]))).not.toThrow();
  });
});

describe('starting what is checked', () => {
  const packages = [1, 2, 3].map((id) => ({ id, downloads: [{ id: id * 10 }, { id: id * 10 + 1 }] }));

  it('leaves out a package with nothing checked and does not report it as started', async () => {
    const started: number[] = [];
    const unchecked = new Map([
      [1, new Set([10])],
      [2, new Set([20, 21])],
    ]);
    await startChecked(
      packages,
      unchecked,
      async () => {},
      (id) => started.push(id),
    );
    expect(started).toEqual([1, 3]);
  });

  it('starts the others when one fails, and tells the error', async () => {
    const started: number[] = [];
    const start = async (p: { id: number }) => {
      if (p.id === 1) throw new Error('disk is broken');
    };
    await expect(startChecked(packages, new Map(), start, (id) => started.push(id))).rejects.toThrow('disk is broken');
    expect(started).toEqual([2, 3]);
  });
});

describe('removing what is checked', () => {
  const downloads = [10, 11, 12, 13].map((id) => ({ id }));

  it('removes the checked files, one after the other, and leaves the unchecked ones', async () => {
    const calls: string[] = [];
    await removeChecked(downloads, new Set([12]), async (id) => {
      calls.push(`start ${id}`);
      await Promise.resolve();
      calls.push(`end ${id}`);
    });
    expect(calls).toEqual(['start 10', 'end 10', 'start 11', 'end 11', 'start 13', 'end 13']);
  });

  it('stops at the first that fails and tells the error', async () => {
    const removed: number[] = [];
    const remove = async (id: number) => {
      if (id === 11) throw new Error('server is gone');
      removed.push(id);
    };
    await expect(removeChecked(downloads, new Set(), remove)).rejects.toThrow('server is gone');
    expect(removed).toEqual([10]);
  });
});
