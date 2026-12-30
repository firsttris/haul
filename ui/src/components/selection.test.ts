import { describe, expect, it } from 'vitest';
import { pruneCollapsed } from './collapsed';
import { movesOf, removePackages } from './selection';

const queue = [1, 2, 3, 4].map((id) => ({ id }));
const moves = (ids: number[], whole = true) =>
  Object.entries(movesOf(queue, new Set(ids), whole))
    .filter(([, can]) => can)
    .map(([to]) => to);

describe('moving the selected packages', () => {
  it('offers only what changes the queue', () => {
    expect(moves([])).toEqual([]);
    expect(moves([2])).toEqual(['first', 'up', 'down']);
    expect(moves([1, 2])).toEqual(['down']);
    expect(moves([3, 4])).toEqual(['first', 'up']);
    expect(moves([1, 4])).toEqual(['first', 'up', 'down']);
    expect(moves([1, 2, 3, 4])).toEqual([]);
  });

  it('goes only to the top while the list shows a part of the queue', () => {
    expect(moves([2], false)).toEqual(['first']);
    expect(moves([1], false)).toEqual([]);
  });
});

describe('a selected package that a filter hides', () => {
  it('is not selected when it comes back', () => {
    const hidden = pruneCollapsed(new Set([1, 2]), [{ id: 2 }]);
    expect(pruneCollapsed(hidden, [{ id: 1 }, { id: 2 }])).toEqual(new Set([2]));
  });
});

describe('removing the selected packages', () => {
  it('stops at the first one that fails', async () => {
    const gone: number[] = [];
    const remove = async (id: number) => {
      if (id === 3) throw new Error('no');
      gone.push(id);
    };
    await expect(removePackages(queue, remove)).rejects.toThrow('no');
    expect(gone).toEqual([1, 2]);
  });
});
