import { describe, expect, it } from 'vitest';
import { shownAfterRemoval } from './api-tokens';

describe('the token shown once after its creation', () => {
  const created = { id: 2, name: 'Quasarr', token: 'secret' };

  it('stays when another token is removed: nobody can see it again', () => {
    expect(shownAfterRemoval(created, 1)).toBe(created);
  });

  it('goes when it is removed itself', () => {
    expect(shownAfterRemoval(created, 2)).toBeNull();
    expect(shownAfterRemoval(null, 2)).toBeNull();
  });
});
